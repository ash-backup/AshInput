//! One activation per TSF apartment. All external callbacks use weak references:
//! a document, composition or queued lock cannot keep its processor alive.
use crate::edit::{self, Composition};
use crate::factory::ModuleGuard;
use crate::profiles::{ProfileSession, Profiles};
use crate::session::{CandidateView, InputKey, Panel, PanelKind, SymbolCategory};
pub(crate) use crate::session::UiAction;
use crate::shell::{self, Action, Anchor, Click, LanguageBar, MenuState, Modes, SettingsPage};
use crate::shortcut::{Bindings, Shortcut};
use pinyin_engine::{CandidateKind, KeyEvent};
use pinyin_profiles::{AccountId, Appearance, Shortcuts};
use std::cell::{Cell, OnceCell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::core::{implement, Error, Interface, Ref, Result, BOOL, GUID, IUnknown};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx,
    GetAncestor, GetForegroundWindow, IsIconic, GA_ROOT, HC_ACTION, HHOOK, MSG, PM_REMOVE, WH_GETMESSAGE,
    WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_SYSKEYDOWN, WM_SYSKEYUP};

#[cfg(test)]
#[path = "host_tests.rs"]
mod host_tests;

/// A non-activating window can retain this for mouse-down/up. The selection
/// index is absolute in `view.labels` and `view.preedit.candidates`.
/// The anchor is in screen pixels.
#[derive(Clone)]
pub(crate) struct CandidateFrame {
    pub view: CandidateView,
    pub anchor: RECT,
    pub appearance: Appearance,
    pub modes: ModeSnapshot,
    pub panel: Option<Panel>,
    /// Confirmed corrected spelling, indexed by absolute candidate index.
    pub corrections: Vec<Option<String>>,
    owner: Weak<Focus>,
    generation: u64,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct ModeSnapshot {
    pub account: AccountId,
    pub english: bool,
    pub western_punctuation: bool,
    pub traditional: bool,
    pub full_width: bool,
    pub rare: bool,
    pub shortcuts: Shortcuts,
}

impl ModeSnapshot {
    fn from_session(session: &ProfileSession) -> Self {
        let (english, western_punctuation, traditional) = session.input.modes();
        Self {
            account: session.account, english, western_punctuation, traditional,
            full_width: session.input.full_width(), rare: session.input.rare_active(),
            shortcuts: session.shortcuts.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct StatusFrame {
    pub host: HWND,
    pub anchor: Option<RECT>,
    pub appearance: Appearance,
    pub modes: ModeSnapshot,
    owner: Weak<Focus>,
    version: (u64, u64),
}

impl StatusFrame {
    pub fn version(&self) -> (u64, u64) { self.version }

    pub fn action(&self, action: UiAction) -> bool {
        let Some(focus) = self.owner.upgrade().filter(|focus| focus.status_current(self.version)) else {
            return false;
        };
        match action {
            UiAction::ToggleLanguage | UiAction::TogglePunctuation | UiAction::ToggleWidth
            | UiAction::ToggleScript | UiAction::ToggleRareCharacter | UiAction::Handwriting | UiAction::Symbols => {
                focus.input(KeyDispatch::status(action, self.version), Mode::Click)
            }
            UiAction::Settings => focus.request_status_settings(self.version),
            _ => false,
        }
    }

    fn open_settings(&self, focus: &Rc<Focus>, launch: impl FnOnce() -> Result<()>) -> bool {
        if !focus.status_current(self.version) { return false; }
        match launch() {
            Ok(()) => true,
            Err(error) => {
                if focus.status_current(self.version) {
                    let message = error.message();
                    let detail = message.lines().last().unwrap_or("无法启动设置中心");
                    let fallback = self.anchor.or_else(|| {
                        crate::candidate_window::status_notice_anchor(self.host)
                    });
                    focus.notify_at(format!("打开设置失败 · {detail}"), fallback);
                    focus.layout(false);
                }
                false
            }
        }
    }

    pub fn refresh(&self) {
        if let Some(focus) = self.owner.upgrade().filter(|focus| focus.status_version(self.version)) {
            focus.layout(true);
        }
    }
}

impl CandidateFrame {
    pub fn version(&self) -> (u64, u64) {
        (self.view.revision, self.generation)
    }

    pub(crate) fn same_presentation(&self, other: &Self) -> bool {
        self.same_view(other) && self.anchor == other.anchor
    }

    pub(crate) fn same_view(&self, other: &Self) -> bool {
        self.same_composition_context(other) && self.version() == other.version()
            && self.corrections == other.corrections
    }

    pub(crate) fn extends_spelling(&self, previous: &Self) -> bool {
        let raw = &self.view.preedit.raw;
        let prior = &previous.view.preedit.raw;
        self.same_composition_context(previous)
            && !self.view.rare_active && !previous.view.rare_active
            && self.view.preedit.syllable.is_none() && previous.view.preedit.syllable.is_none()
            && !prior.is_empty() && raw.len() > prior.len() && raw.starts_with(prior)
    }

    fn same_composition_context(&self, other: &Self) -> bool {
        self.panel.is_none() && other.panel.is_none()
            && self.owner.ptr_eq(&other.owner)
            && self.appearance == other.appearance
            && self.modes == other.modes
    }

    pub fn select(&self, index: usize) -> bool {
        self.action(UiAction::Select(index))
    }

    /// Returns whether the action was applied or accepted for an edit lock.
    pub fn action(&self, action: UiAction) -> bool {
        if let UiAction::Select(index) = action {
            let visible = self.panel.as_ref().map_or_else(|| {
                (self.view.page_start..(self.view.page_start + self.view.page_size).min(self.view.labels.len())).contains(&index)
            }, |panel| panel.range().contains(&index));
            if !visible { return false; }
        }
        let selected_settings = match &action {
            UiAction::Settings => true,
            UiAction::Select(index) => self.panel.as_ref().and_then(|panel| panel.choose(*index))
                == Some(UiAction::Settings),
            _ => false,
        };
        if action == UiAction::Menu || selected_settings {
            let Some(focus) = self.owner.upgrade() else { return false };
            if !focus.frame_current(self.generation, self.view.revision, self.modes.account) { return false; }
            let Some(owner) = focus.owner.upgrade() else { return false };
            let anchor = Anchor::at_pointer();
            return if selected_settings { owner.open_settings(SettingsPage::Settings, anchor).is_ok() }
                else { owner.shell_click(Click::Menu(anchor.point), anchor).is_ok() };
        }
        self.dispatch(action)
    }

    pub fn available_capacity(&self, capacity: usize) -> bool {
        self.owner.upgrade().is_some_and(|focus|
            focus.report_capacity(self.generation, self.view.revision, self.modes.account, capacity.clamp(1, 9)))
    }

    fn dispatch(&self, action: UiAction) -> bool {
        let Some(focus) = self.owner.upgrade() else { return false };
        if !focus.frame_current(self.generation, self.view.revision, self.modes.account) {
            return false;
        }
        focus.input(KeyDispatch::frame(action, self.view.revision, self.modes.account), Mode::Click)
    }

    pub fn refresh(&self) {
        if let Some(focus) = self.owner.upgrade().filter(|f| f.current(self.generation)) {
            focus.layout(true);
        }
    }

    pub fn association(&self) -> Option<String> {
        let candidate = self.view.preedit.candidates.first().filter(|c| c.kind == CandidateKind::Association)?;
        let word = if self.modes.traditional { &candidate.entry.traditional } else { &candidate.entry.simplified };
        word.strip_suffix(&candidate.text).filter(|prefix| !prefix.is_empty()).map(str::to_owned)
    }
}

pub(crate) trait CandidatePresenter {
    fn show(&self, frame: CandidateFrame);
    fn hide(&self);
    fn candidates_visible(&self) -> bool { true }

    fn show_notice(&self, _anchor: RECT, _notice: crate::candidate_window::Notice) {}
    fn show_status(&self, _frame: StatusFrame) -> bool { false }
    fn hide_status(&self) {}

    #[cfg(test)]
    fn has_native_scene(&self) -> bool { false }

    #[cfg(test)]
    fn native_revision(&self) -> Option<u64> { None }

    #[cfg(test)]
    fn native_click(&self, _action: UiAction) -> bool { false }
}

#[implement(ITfTextInputProcessorEx, Agile = false)]
struct Processor {
    active: RefCell<Option<Rc<Activation>>>,
    presenter: Option<Rc<dyn CandidatePresenter>>,
    _module: ModuleGuard,
}

pub(crate) fn create_processor() -> Result<ITfTextInputProcessorEx> {
    create_processor_with_presenter(Some(crate::candidate_window::CandidateWindow::new()))
}

pub(crate) fn create_processor_with_presenter(
    presenter: Option<Rc<dyn CandidatePresenter>>,
) -> Result<ITfTextInputProcessorEx> {
    Ok(Processor {
        active: RefCell::new(None),
        presenter,
        _module: ModuleGuard::new(),
    }.into())
}

impl Processor {
    fn stop(&self) {
        let old = self.active.take();
        if let Some(old) = old {
            old.stop();
        }
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        self.stop();
    }
}

impl ITfTextInputProcessor_Impl for Processor_Impl {
    fn Activate(&self, mgr: Ref<'_, ITfThreadMgr>, client: u32) -> Result<()> {
        self.ActivateEx(mgr, client, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        self.stop();
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for Processor_Impl {
    fn ActivateEx(&self, mgr: Ref<'_, ITfThreadMgr>, client: u32, flags: u32) -> Result<()> {
        self.stop();
        let manager = mgr.ok()?.clone();
        // In secure mode do not even construct an engine or install a key sink.
        if flags & TF_TMF_SECUREMODE != 0 {
            return Ok(());
        }
        let presenter = (flags & TF_TMF_UIELEMENTENABLEDONLY == 0)
            .then(|| self.presenter.clone()).flatten();
        let active = Activation::new(manager, client, presenter);
        self.active.replace(Some(active.clone()));
        if let Err(error) = active.start(flags & TF_TMF_UIELEMENTENABLEDONLY == 0) {
            active.stop();
            if self.active.borrow().as_ref().is_some_and(|a| Rc::ptr_eq(a, &active)) {
                self.active.take();
            }
            return Err(error);
        }
        Ok(())
    }
}

const SHIFT_RELEASE: GUID = GUID::from_u128(0x91da5164_3d6a_4277_a83f_1a86cce153e8);
const SHIFT_RELEASE_KEY: TF_PRESERVEDKEY = TF_PRESERVEDKEY {
    uVKey: VK_SHIFT.0 as u32,
    uModifiers: TF_MOD_ON_KEYUP,
};

enum Subscription {
    Source(ITfSource, u32),
    Keys(ITfKeystrokeMgr, u32),
    ShiftRelease(ITfKeystrokeMgr),
    SystemKeys(HHOOK),
}

thread_local! {
    static SYSTEM_KEYS_OWNER: RefCell<Option<Weak<Activation>>> = const { RefCell::new(None) };
}

impl Subscription {
    fn advise(source: &ITfSource, iid: &GUID, sink: &IUnknown) -> Result<Self> {
        let cookie = unsafe { source.AdviseSink(iid, sink) }?;
        Ok(Self::Source(source.clone(), cookie))
    }

    fn system_keys(owner: &Rc<Activation>) -> Option<Self> {
        SYSTEM_KEYS_OWNER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_some() { return None; }
            let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(system_key_message), None, GetCurrentThreadId()) }.ok()?;
            *slot = Some(Rc::downgrade(owner));
            Some(Self::SystemKeys(hook))
        })
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        unsafe {
            let _ = match self {
                Self::Source(source, cookie) => source.UnadviseSink(*cookie),
                Self::Keys(manager, client) => manager.UnadviseKeyEventSink(*client),
                Self::ShiftRelease(manager) => manager.UnpreserveKey(&SHIFT_RELEASE, &SHIFT_RELEASE_KEY),
                Self::SystemKeys(hook) => {
                    let _ = SYSTEM_KEYS_OWNER.try_with(|slot| slot.take());
                    UnhookWindowsHookEx(*hook)
                }
            };
        }
    }
}

struct Activation {
    manager: ITfThreadMgr,
    client: u32,
    presenter: Option<Rc<dyn CandidatePresenter>>,
    enabled: Cell<bool>,
    foreground: Cell<bool>,
    thread_focus: Cell<bool>,
    focus: RefCell<Option<Rc<Focus>>>,
    sinks: RefCell<Vec<Subscription>>,
    profiles: OnceCell<Profiles>,
    language_bar: RefCell<Option<LanguageBar>>,
    status_poll: RefCell<Option<shell::StatusPoll>>,
    #[cfg(test)]
    status_test_host: Cell<Option<HWND>>,
    shell_open: Cell<bool>,
    system_alt: Cell<Option<HWND>>,
}

impl Activation {
    fn new(manager: ITfThreadMgr, client: u32, presenter: Option<Rc<dyn CandidatePresenter>>) -> Rc<Self> {
        Rc::new(Self {
            manager, client, presenter,
            enabled: Cell::new(true),
            foreground: Cell::new(true),
            thread_focus: Cell::new(true),
            focus: RefCell::new(None),
            sinks: RefCell::new(Vec::new()),
            profiles: OnceCell::new(),
            language_bar: RefCell::new(None),
            status_poll: RefCell::new(None),
            #[cfg(test)]
            status_test_host: Cell::new(None),
            shell_open: Cell::new(false),
            system_alt: Cell::new(None),
        })
    }

    fn subscribe(self: &Rc<Self>) -> Result<ITfKeyEventSink> {
        let sink: ITfKeyEventSink = ThreadSink {
            owner: Rc::downgrade(self),
            _module: ModuleGuard::new(),
        }.into();
        let source: ITfSource = self.manager.cast()?;
        let unknown = sink.cast()?;
        let subscriptions = vec![
            Subscription::advise(&source, &ITfThreadMgrEventSink::IID, &unknown)?,
            Subscription::advise(&source, &ITfThreadFocusSink::IID, &unknown)?,
        ];
        self.sinks.replace(subscriptions);
        Ok(sink)
    }

    fn start(self: &Rc<Self>, show_shell: bool) -> Result<()> {
        let sink = self.subscribe()?;
        let keys: ITfKeystrokeMgr = self.manager.cast()?;
        unsafe { keys.AdviseKeyEventSink(self.client, &sink, true)? };
        let subscription = Subscription::Keys(keys.clone(), self.client);
        if self.enabled.get() {
            self.sinks.borrow_mut().push(subscription);
            // Some hosts route modifier releases through the TSF preserved-key path.
            // Keep the regular callbacks for hosts that dispatch them directly.
            if unsafe { keys.PreserveKey(self.client, &SHIFT_RELEASE, &SHIFT_RELEASE_KEY,
                windows::core::w!("Shift").as_wide()) }.is_ok() {
                let release = Subscription::ShiftRelease(keys);
                if self.enabled.get() { self.sinks.borrow_mut().push(release); }
            }
            if !self.enabled.get() { return Ok(()); }
            if self.presenter.is_some() {
                if let Some(subscription) = Subscription::system_keys(self) {
                    self.sinks.borrow_mut().push(subscription);
                }
            }
            self.thread_focus.set(unsafe { self.manager.IsThreadFocus() }?.as_bool());
            self.refresh();
            if show_shell {
                let weak = Rc::downgrade(self);
                let focus = self.focus.borrow().clone();
                let english = if focus.as_ref().is_some_and(|focus| focus.session.borrow().is_some()) {
                    self.menu_state(focus.as_ref()).modes.english
                } else {
                    self.idle_english()
                };
                let bar = LanguageBar::attach(&self.manager, english, move |click| {
                    let Some(owner) = weak.upgrade() else { return Ok(()); };
                    let point = match click { Click::Toggle(point) | Click::Menu(point) => point };
                    owner.shell_click(click, Anchor::from_point(point))
                });
                // Some hosts decline the optional item. The key sink is already active.
                if let Ok(bar) = bar {
                    if self.enabled.get() { self.language_bar.replace(Some(bar)); }
                }
            }
        }
        Ok(())
    }

    fn stop(&self) {
        self.enabled.set(false);
        self.blur();
        drop(self.language_bar.take());
        drop(self.sinks.take());
    }

    fn menu_state(&self, focus: Option<&Rc<Focus>>) -> MenuState {
        let frozen_account = focus.and_then(|focus| {
            let slot = focus.session.borrow();
            slot.as_ref().filter(|s| s.input.composing() || focus.panel.borrow().is_some()).map(|s| s.account)
        });
        let account = self.profiles().ok().and_then(|profiles| profiles.account(frozen_account).ok().flatten());
        let mut modes = account.as_ref().map_or_else(Modes::default, |profile| Modes {
            english: profile.data.input.english, western_punctuation: profile.data.input.western_punctuation,
            traditional: profile.data.input.traditional, rare: false,
        });
        let mut bindings = account.as_ref().map(|profile| Bindings::new(&profile.data.shortcuts));
        let editable = focus.is_some_and(|focus| focus.can_edit());
        if let Some(focus) = focus {
            if let Some(session) = focus.session.borrow().as_ref() {
                let frozen = session.input.composing() || focus.panel.borrow().is_some();
                if frozen {
                    let (english, western_punctuation, traditional) = session.input.modes();
                    modes = Modes { english, western_punctuation, traditional, rare: session.input.rare_active() };
                    bindings = Some(session.bindings.clone());
                }
            }
        }
        MenuState { editable, account, modes, bindings }
    }

    fn idle_english(&self) -> bool {
        self.profiles().ok().and_then(|profiles| profiles.idle_profile(true).ok())
            .is_some_and(|profile| profile.input.english)
    }

    fn update_language(&self, english: bool) {
        let sink = self.language_bar.borrow().as_ref().and_then(|bar| bar.update(english));
        if let Some(sink) = sink {
            let _ = unsafe { sink.OnUpdate(TF_LBI_ICON | TF_LBI_TEXT | TF_LBI_TOOLTIP) };
        }
    }

    fn shell_click(&self, click: Click, anchor: Anchor) -> Result<()> {
        let focus = self.focus.borrow().clone();
        if !self.enabled.get() || focus.as_ref().is_some_and(|focus| focus.busy.get()) {
            return Ok(());
        }
        if self.shell_open.replace(true) { return Ok(()); }
        if let Some(focus) = &focus { focus.direct_word.take(); }
        let generation = focus.as_ref().map(|focus| focus.generation.get());
        let state = self.menu_state(focus.as_ref());
        self.update_language(state.modes.english);
        let action = match click {
            Click::Toggle(_) => Ok(state.editable.then_some(Action::Language)),
            Click::Menu(_) => shell::choose(&state, anchor),
        };
        let result = action.and_then(|action| action.map_or(Ok(()), |action| {
            if action.ui_action().is_some() && state.editable
                && !focus.as_ref().zip(generation).is_some_and(|(focus, generation)| focus.current(generation)) {
                return Ok(());
            }
            self.perform_shell(action, focus.as_ref(), SettingsPage::launch)
        }));
        if let Err(error) = &result { shell::report_error(anchor, &error.message()); }
        self.shell_open.set(false);
        result
    }

    fn perform_shell(&self, action: Action, focus: Option<&Rc<Focus>>,
        launch: impl FnOnce(SettingsPage) -> Result<()>) -> Result<()> {
        if !self.enabled.get() { return Ok(()); }
        if let Some(page) = action.settings_page() {
            if action != Action::Account || !focus.is_some_and(|focus| focus.can_edit()) {
                return launch(page);
            }
        }
        let focus = focus.filter(|focus| focus.can_edit())
            .ok_or_else(|| Error::new(E_ACCESSDENIED, shell::FOCUS_HINT))?;
        if !focus.input(KeyDispatch::ui(action.ui_action().ok_or(E_FAIL)?), Mode::Click) {
            return Err(Error::new(E_FAIL, "输入操作未能应用，请重试。"));
        }
        Ok(())
    }

    fn open_settings(&self, page: SettingsPage, anchor: Anchor) -> Result<()> {
        if !self.enabled.get() || self.focus.borrow().as_ref().is_some_and(|focus| focus.busy.get()) { return Ok(()); }
        let result = page.launch();
        if let Err(error) = &result { shell::report_error(anchor, &error.message()); }
        result
    }

    fn blur(&self) {
        drop(self.status_poll.take());
        self.system_alt.take();
        let old = self.focus.take();
        if let Some(old) = old {
            if self.shell_open.get() { let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::EndMenu() }; }
            old.retire();
        }
    }

    fn top(&self) -> Option<ITfContext> {
        if !self.has_focus() {
            return None;
        }
        unsafe { self.manager.GetFocus().and_then(|doc| doc.GetTop()).ok() }
    }

    fn has_focus(&self) -> bool {
        self.enabled.get() && self.foreground.get() && self.thread_focus.get()
    }

    fn refresh(self: &Rc<Self>) {
        self.set_context(self.top());
    }

    fn set_context(self: &Rc<Self>, context: Option<ITfContext>) {
        let Some(context) = context.filter(|_| self.has_focus()) else {
            self.blur();
            return;
        };
        if self.for_context(&context).is_some() {
            return;
        }
        self.blur();
        if self.focus.borrow().is_some() || !self.has_focus() {
            return; // A newer focus notification reentered during detach.
        }
        static NEXT_STATUS_ID: AtomicU64 = AtomicU64::new(1);
        let focus = Rc::new(Focus {
            owner: Rc::downgrade(self),
            context,
            generation: Cell::new(1),
            live: Cell::new(true),
            busy: Cell::new(false),
            pending_click: Cell::new(None),
            shift: Cell::new(None),
            held_keys: RefCell::new(Vec::new()),
            anchor: Cell::new(None),
            status_id: NEXT_STATUS_ID.fetch_add(1, Ordering::Relaxed),
            status_revision: Cell::new(0),
            status: RefCell::new(None),
            status_visible: Cell::new(false),
            status_settings: Cell::new(None),
            layout_pending: Cell::new(false),
            layout_live: Cell::new(true),
            association_caret: RefCell::new(None),
            direct_word: RefCell::new(None),
            session: RefCell::new(None),
            panel: RefCell::new(None),
            notice: RefCell::new(None),
            shown_notice: Cell::new(None),
            composition: RefCell::new(None),
            sinks: RefCell::new(Vec::new()),
        });
        self.focus.replace(Some(focus.clone()));
        focus.subscribe();
        if self.language_bar.borrow().is_some() {
            self.update_language(self.idle_english());
        }
        if self.presenter.is_some() && focus.live.get() {
            let weak = Rc::downgrade(&focus);
            self.status_poll.replace(shell::StatusPoll::start(move |refresh_profile| {
                if let Some(focus) = weak.upgrade() {
                    if refresh_profile { focus.launch_status_settings(); }
                    focus.layout(refresh_profile);
                }
            }));
            focus.layout(true);
        }
    }

    fn for_context(&self, context: &ITfContext) -> Option<Rc<Focus>> {
        let focus = self.focus.borrow().clone()?;
        (focus.context == *context && focus.live.get()).then_some(focus)
    }

    fn profiles(&self) -> Result<&Profiles> {
        if self.profiles.get().is_none() {
            let profiles = Profiles::open_local().map_err(|_| E_FAIL)?;
            let _ = self.profiles.set(profiles);
        }
        self.profiles.get().ok_or_else(|| E_FAIL.into())
    }
}

unsafe extern "system" fn system_key_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 == PM_REMOVE.0 as usize && lparam.0 != 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let message = unsafe { &mut *(lparam.0 as *mut MSG) };
            if !matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP) { return; }
            let owner = SYSTEM_KEYS_OWNER.with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade));
            if owner.is_some_and(|owner| owner.system_key(message, unsafe { GetFocus() })) {
                message.message = WM_NULL;
                message.wParam = WPARAM(0);
                message.lParam = LPARAM(0);
            }
        }));
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

impl Activation {
    // Some hosts leave Ctrl+Alt messages in their queue without dispatching
    // the letter to TSF. Handle paging, tool panels and rare-character mode here.
    fn system_key(&self, message: &MSG, focused: HWND) -> bool {
        let key = VIRTUAL_KEY(message.wParam.0 as u16);
        let same_editor = !focused.is_invalid() && message.hwnd == focused;
        // Hosts may omit either TSF modifier callback. Share the pending press
        // with TSF so only the first release can act on it.
        let scan = ((message.lParam.0 >> 16) & 0xff) as u32;
        let context_alt = message.lParam.0 & (1 << 29) != 0;
        let repeat = message.lParam.0 & (1 << 30) != 0;
        let up = matches!(message.message, WM_KEYUP | WM_SYSKEYUP);
        let current = self.focus.borrow().clone();
        if let Some(focus) = current {
            if let Some(shift) = shift_key(key, scan) {
                if same_editor && !self.shell_open.get() && focus.current(focus.generation.get()) {
                    if let Some(state) = keyboard_state() {
                        return focus.handle_shift(shift, &state, context_alt, repeat, up, Mode::Key);
                    }
                }
            }
            // A chord may also bypass the TSF sink entirely.
            focus.shift.set(None);
        }
        if up {
            if same_editor && self.system_alt.get() == Some(message.hwnd) && !self.shell_open.get() {
                if let Some(focus) = self.top().and_then(|context| self.for_context(&context)) {
                    if focus.holds_key(key) {
                        focus.release_key(key);
                        return focus.can_edit();
                    }
                }
            }
            // An Alt release by itself can activate the host menu after the
            // chord was consumed. Suppress it only for that editor and press.
            return matches!(key, VK_MENU | VK_LMENU | VK_RMENU)
                && self.system_alt.take() == Some(message.hwnd)
                && same_editor && self.has_focus() && !self.shell_open.get();
        }
        if !context_alt && message.message != WM_SYSKEYDOWN { return false; }
        self.system_alt.take();
        if !same_editor || !self.has_focus() || self.shell_open.get() { return false; }
        let Some(state) = keyboard_state() else { return false; };
        if state[VK_CONTROL.0 as usize] & 0x80 == 0
            || (!context_alt && state[VK_MENU.0 as usize] & 0x80 == 0) {
            return false;
        }
        let Some(dispatch) = KeyDispatch::key_down(key, scan, &state, context_alt, repeat) else { return false; };
        let Some(chord) = dispatch.chord else { return false; };
        let Some(focus) = self.top().and_then(|context| self.for_context(&context)) else { return false; };
        if focus.session.borrow().is_none() {
            // Avoid loading the lexicon for an unrelated chord in an idle editor.
            let action = self.profiles().ok().and_then(|profiles| profiles.idle_profile(true).ok())
                .and_then(|profile| Bindings::new(&profile.shortcuts).action(chord));
            if !matches!(action, Some(UiAction::ToggleRareCharacter | UiAction::Handwriting | UiAction::Symbols)) { return false; }
        }
        let handled = focus.input(dispatch, Mode::SystemKey);
        if handled { self.system_alt.set(Some(message.hwnd)); }
        handled
    }
}

fn keyboard_state() -> Option<[u8; 256]> {
    // The generated binding passes a shared pointer to this writable buffer.
    // Use a mutable pointer so optimized builds observe the bytes User32 wrote.
    #[link(name = "user32")]
    extern "system" {
        #[link_name = "GetKeyboardState"]
        fn read_keyboard_state(state: *mut u8) -> BOOL;
    }
    let mut state = [0; 256];
    unsafe { read_keyboard_state(state.as_mut_ptr()) }.as_bool().then_some(state)
}

#[implement(ITfKeyEventSink, ITfThreadMgrEventSink, ITfThreadFocusSink, Agile = false)]
struct ThreadSink {
    owner: Weak<Activation>,
    _module: ModuleGuard,
}

impl ITfThreadMgrEventSink_Impl for ThreadSink_Impl {
    fn OnInitDocumentMgr(&self, _: Ref<'_, ITfDocumentMgr>) -> Result<()> { Ok(()) }

    fn OnUninitDocumentMgr(&self, doc: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            let focus = owner.focus.borrow().clone();
            if let Some(focus) = focus {
                if unsafe { focus.context.GetDocumentMgr() }.ok().as_ref() == doc.as_ref() {
                    owner.blur();
                }
            }
        }
        Ok(())
    }

    fn OnSetFocus(&self, doc: Ref<'_, ITfDocumentMgr>, _: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            // Use the notification's document even if GetFocus still reports the old one.
            owner.set_context(doc.as_ref().and_then(|doc| unsafe { doc.GetTop().ok() }));
        }
        Ok(())
    }

    fn OnPushContext(&self, _: Ref<'_, ITfContext>) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() { owner.refresh(); }
        Ok(())
    }

    fn OnPopContext(&self, context: Ref<'_, ITfContext>) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            let top = owner.top().filter(|top| Some(top) != context.as_ref());
            owner.set_context(top);
        }
        Ok(())
    }
}

impl ITfThreadFocusSink_Impl for ThreadSink_Impl {
    fn OnSetThreadFocus(&self) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            owner.thread_focus.set(true);
            owner.refresh();
        }
        Ok(())
    }
    fn OnKillThreadFocus(&self) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            owner.thread_focus.set(false);
            owner.blur();
        }
        Ok(())
    }
}

#[derive(Copy, Clone, PartialEq)]
enum Mode { Probe, Key, SystemKey, Click }

struct KeyDispatch {
    fallback: Option<InputKey>,
    chord: Option<Shortcut>,
    physical_key: Option<VIRTUAL_KEY>,
    repeat: bool,
    ui: Option<UiAction>,
    frame: Option<(u64, AccountId)>,
    status: Option<(u64, u64)>,
}

impl KeyDispatch {
    fn key_down(vk: VIRTUAL_KEY, scan: u32, state: &[u8; 256], context_alt: bool, repeat: bool) -> Option<Self> {
        let fallback = if context_alt { None } else { translate(vk, scan, state) };
        let chord = Shortcut::key_down(vk, state, context_alt, fallback.as_ref());
        (chord.is_some() || fallback.is_some()).then_some(Self {
            fallback, chord, physical_key: Some(vk), repeat, ui: None, frame: None, status: None,
        })
    }

    fn frame(action: UiAction, revision: u64, account: AccountId) -> Self {
        Self { frame: Some((revision, account)), ..Self::ui(action) }
    }

    fn status(action: UiAction, version: (u64, u64)) -> Self {
        Self { status: Some(version), ..Self::ui(action) }
    }

    fn ui(action: UiAction) -> Self {
        Self { fallback: None, chord: None, physical_key: None, repeat: false, ui: Some(action), frame: None, status: None }
    }

    fn starts_pinyin(&self) -> bool {
        matches!(self.fallback, Some(InputKey::Engine(KeyEvent::Char(ch)))
            if ch.is_ascii_alphabetic() || matches!(ch, 'ü' | 'Ü'))
    }

    fn letter(&self) -> Option<char> {
        match self.fallback {
            Some(InputKey::Engine(KeyEvent::Char(ch))) if ch.is_ascii_alphabetic() => Some(ch),
            _ => None,
        }
    }
}

impl From<InputKey> for KeyDispatch {
    fn from(key: InputKey) -> Self {
        Self { fallback: Some(key), chord: None, physical_key: None, repeat: false, ui: None, frame: None, status: None }
    }
}

fn translate(vk: VIRTUAL_KEY, scan: u32, state: &[u8; 256]) -> Option<InputKey> {
    use InputKey::*;
    let down = |code: VIRTUAL_KEY| state[code.0 as usize] & 0x80 != 0;
    if [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(down) {
        return None;
    }
    let shift = down(VK_SHIFT);
    let key = match vk {
        VK_LEFT if !shift => Left,
        VK_RIGHT if !shift => Right,
        VK_UP if !shift => Up,
        VK_DOWN if !shift => Down,
        VK_BACK if !shift => Engine(KeyEvent::Backspace),
        VK_ESCAPE if !shift => Engine(KeyEvent::Escape),
        VK_RETURN if !shift => Engine(KeyEvent::Enter),
        VK_SPACE if !shift => Engine(KeyEvent::Space),
        VK_NUMPAD0 if !shift => Engine(KeyEvent::Char('0')),
        VIRTUAL_KEY(0x61..=0x69) if !shift => Digit((vk.0 - VK_NUMPAD0.0) as u8),
        VIRTUAL_KEY(0x41..=0x5a) if !shift && state[VK_CAPITAL.0 as usize] & 1 == 0 =>
            Engine(KeyEvent::Char((vk.0 as u8).to_ascii_lowercase() as char)),
        VIRTUAL_KEY(0x30..=0x39 | 0x41..=0x5a | 0xba..=0xc0 | 0xdb..=0xdf | 0xe2) => {
            // Bit 2 keeps the keyboard layout's dead-key buffer unchanged.
            let mut buf = [0; 4];
            let count = unsafe { ToUnicode(vk.0 as u32, scan, Some(state), &mut buf, 4) };
            let ch = (count == 1).then(|| char::from_u32(u32::from(buf[0]))).flatten();
            // Some layouts place an unshifted paging character on the digit row.
            // Keep the existing candidate numbers for the other unshifted digit keys.
            if !shift && (VK_1.0..=VK_9.0).contains(&vk.0)
                && !ch.is_some_and(Shortcut::is_paging_punctuation)
            {
                return Some(Digit((vk.0 - VK_0.0) as u8));
            }
            let ch = ch?;
            if !(ch.is_ascii_punctuation() || ch.is_ascii_alphanumeric() || matches!(ch, 'ü' | 'Ü')) {
                return None;
            }
            Engine(KeyEvent::Char(ch))
        }
        _ => return None,
    };
    Some(key)
}

impl ThreadSink {
    fn key_focus(&self, context: &ITfContext) -> Option<Rc<Focus>> {
        let owner = self.owner.upgrade()?;
        if !owner.thread_focus.get() && owner.foreground.get()
            && unsafe { owner.manager.IsThreadFocus() }.is_ok_and(|focus| focus.as_bool()) {
            owner.thread_focus.set(true);
        }
        owner.refresh();
        let focus = owner.for_context(context)?;
        if owner.shell_open.get() {
            focus.shift.set(None);
            focus.held_keys.borrow_mut().clear();
            return None;
        }
        Some(focus)
    }

    fn dispatch(&self, ctx: Ref<'_, ITfContext>, w: WPARAM, l: LPARAM, up: bool, mode: Mode) -> bool {
        let Some(focus) = ctx.as_ref().and_then(|context| self.key_focus(context)) else { return false };
        let vk = VIRTUAL_KEY(w.0 as u16);
        let repeat = l.0 & (1 << 30) != 0;
        if focus.holds_key(vk) {
            focus.shift.set(None);
            if up {
                if mode == Mode::Key { focus.release_key(vk); }
                return focus.can_edit();
            }
            if repeat { return focus.can_edit(); }
            if mode == Mode::Key { focus.release_key(vk); }
        }
        let Some(state) = keyboard_state() else {
            focus.shift.set(None);
            return false;
        };
        let context_alt = l.0 & (1 << 29) != 0;
        let scan = ((l.0 >> 16) & 0xff) as u32;
        if let Some(shift) = shift_key(vk, scan) {
            return focus.handle_shift(shift, &state, context_alt, repeat, up, mode);
        }
        // Even when the host processed the down event itself, a release of a
        // different key proves Shift was part of a chord.
        focus.shift.set(None);
        if up { return false; }
        let key = KeyDispatch::key_down(vk, scan, &state, context_alt, repeat).or_else(|| {
            // Navigation and other host keys can end a direct word even when
            // the engine has no translation for them. Modifier changes alone do not.
            (!matches!(vk, VK_CAPITAL | VK_CONTROL | VK_LCONTROL | VK_RCONTROL
                | VK_MENU | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN)
                && focus.direct_word.borrow().is_some()).then_some(KeyDispatch {
                    fallback: None, chord: None, physical_key: Some(vk), repeat, ui: None, frame: None, status: None,
                })
        });
        key.is_some_and(|key| focus.input(key, mode))
    }
}

fn shift_key(vk: VIRTUAL_KEY, scan: u32) -> Option<VIRTUAL_KEY> {
    match (vk, scan) {
        (VK_SHIFT, 0x2a) | (VK_LSHIFT, _) => Some(VK_LSHIFT),
        (VK_SHIFT, 0x36) | (VK_RSHIFT, _) => Some(VK_RSHIFT),
        (VK_SHIFT, _) => Some(VK_SHIFT),
        _ => None,
    }
}

fn shift_alone(shift: VIRTUAL_KEY, state: &[u8; 256]) -> bool {
    let down = |key: VIRTUAL_KEY| state[key.0 as usize] & 0x80 != 0;
    if (shift == VK_LSHIFT && down(VK_RSHIFT)) || (shift == VK_RSHIFT && down(VK_LSHIFT))
        || (down(VK_LSHIFT) && down(VK_RSHIFT)) {
        return false;
    }
    // The queue snapshot also contains mouse buttons and synthetic dispatch codes.
    !state.iter().enumerate().skip(VK_BACK.0 as usize).any(|(key, flags)| {
        flags & 0x80 != 0 && !matches!(VIRTUAL_KEY(key as u16),
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_PROCESSKEY | VK_PACKET)
    })
}

impl ITfKeyEventSink_Impl for ThreadSink_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        if let Some(owner) = self.owner.upgrade() {
            owner.foreground.set(foreground.as_bool());
            owner.refresh();
        }
        Ok(())
    }
    fn OnTestKeyDown(&self, c: Ref<'_, ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        Ok(self.dispatch(c, w, l, false, Mode::Probe).into())
    }
    fn OnKeyDown(&self, c: Ref<'_, ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        Ok(self.dispatch(c, w, l, false, Mode::Key).into())
    }
    fn OnTestKeyUp(&self, c: Ref<'_, ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        Ok(self.dispatch(c, w, l, true, Mode::Probe).into())
    }
    fn OnKeyUp(&self, c: Ref<'_, ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        Ok(self.dispatch(c, w, l, true, Mode::Key).into())
    }
    fn OnPreservedKey(&self, ctx: Ref<'_, ITfContext>, guid: *const GUID) -> Result<BOOL> {
        if unsafe { guid.as_ref() } != Some(&SHIFT_RELEASE) { return Ok(false.into()); }
        let Some(focus) = ctx.as_ref().and_then(|context| self.key_focus(context)) else { return Ok(false.into()); };
        let shift = focus.shift.get().filter(|&shift| {
            keyboard_state().is_some_and(|state| shift_alone(shift, &state))
        });
        Ok(focus.release_shift(shift, Mode::Key).into())
    }
}

struct Focus {
    owner: Weak<Activation>,
    context: ITfContext,
    generation: Cell<u64>,
    live: Cell<bool>,
    busy: Cell<bool>,
    pending_click: Cell<Option<u64>>,
    shift: Cell<Option<VIRTUAL_KEY>>,
    // Retain physical presses across redraws, syllable changes and association.
    held_keys: RefCell<Vec<VIRTUAL_KEY>>,
    anchor: Cell<Option<RECT>>,
    status_id: u64,
    status_revision: Cell<u64>,
    status: RefCell<Option<StatusFrame>>,
    status_visible: Cell<bool>,
    status_settings: Cell<Option<StatusSettings>>,
    layout_pending: Cell<bool>,
    layout_live: Cell<bool>,
    association_caret: RefCell<Option<ITfRange>>,
    direct_word: RefCell<Option<DirectWord>>,
    session: RefCell<Option<ProfileSession>>,
    panel: RefCell<Option<Panel>>,
    notice: RefCell<Option<FocusNotice>>,
    shown_notice: Cell<Option<Instant>>,
    composition: RefCell<Option<HostComposition>>,
    sinks: RefCell<Vec<Subscription>>,
}

#[derive(Clone)]
struct FocusNotice {
    text: String,
    until: Instant,
    fallback: Option<RECT>,
}

#[derive(Clone, Copy, PartialEq)]
struct StatusSettings {
    version: (u64, u64),
    ready: bool,
}

#[derive(Clone)]
struct DirectWord {
    account: AccountId,
    caret: ITfRange,
    letters: usize,
}

impl DirectWord {
    fn at_caret(ec: u32, caret: ITfRange, account: AccountId, letters: usize) -> Result<Self> {
        // Keep the saved position before any subsequent insertion by the host.
        unsafe { caret.SetGravity(ec, TF_GRAVITY_BACKWARD, TF_GRAVITY_BACKWARD)? };
        Ok(Self { account, caret, letters })
    }

    fn matches_caret(&self, ec: u32, selection: &ITfRange) -> bool {
        unsafe {
            selection.IsEmpty(ec).is_ok_and(|empty| empty.as_bool())
                && selection.CompareStart(ec, &self.caret, TF_ANCHOR_START).is_ok_and(|p| p == 0)
        }
    }

    fn at_boundary(ec: u32, selection: &ITfRange) -> Result<bool> {
        let before = unsafe { selection.Clone()? };
        let mut moved = 0;
        unsafe {
            before.Collapse(ec, TF_ANCHOR_START)?;
            before.ShiftStart(ec, -1, &mut moved, std::ptr::null())?;
            if moved == 0 { return Ok(true); }
            let mut text = [0];
            let mut len = 0;
            before.GetText(ec, 0, &mut text, &mut len)?;
            Ok(len == 1 && !u8::try_from(text[0]).is_ok_and(|ch| ch.is_ascii_alphanumeric()))
        }
    }
}

#[derive(Clone)]
struct HostComposition {
    handle: Composition,
    // In-flight writes share this with any reset queued by a reentrant callback.
    draft: Rc<Cell<bool>>,
}

impl HostComposition {
    fn cancel(&self, ec: u32, focused_context: Option<&ITfContext>) -> Result<()> {
        if self.draft.get() {
            if let Ok(range) = self.handle.range() {
                if unsafe { range.SetText(ec, 0, &[]) }.is_ok() {
                    if let Some(context) = focused_context {
                        let _ = edit::set_caret(context, ec, &range, 0);
                    }
                }
            }
        }
        self.handle.end(ec)
    }
}

struct PendingClick {
    focus: Weak<Focus>,
    generation: u64,
}

impl Drop for PendingClick {
    fn drop(&mut self) {
        if let Some(focus) = self.focus.upgrade() {
            if focus.pending_click.get() == Some(self.generation) {
                focus.pending_click.set(None);
            }
        }
    }
}

impl Focus {
    fn subscribe(self: &Rc<Self>) {
        let Ok(source) = self.context.cast::<ITfSource>() else { return };
        let sink: IUnknown = ContextSink {
            owner: Rc::downgrade(self),
            _module: ModuleGuard::new(),
        }.into();
        for iid in [ITfTextLayoutSink::IID, ITfStatusSink::IID, ITfTextEditSink::IID] {
            if !self.live.get() { break; }
            if let Ok(link) = Subscription::advise(&source, &iid, &sink) {
                if self.live.get() { self.sinks.borrow_mut().push(link); }
            }
        }
    }

    fn current(&self, generation: u64) -> bool {
        self.live.get() && self.generation.get() == generation
            && self.owner.upgrade().and_then(|a| a.top()).as_ref() == Some(&self.context)
            && self.live.get() && self.generation.get() == generation
    }

    fn can_edit(self: &Rc<Self>) -> bool {
        let generation = self.generation.get();
        if self.busy.get() || !self.current(generation) { return false; }
        let Some(owner) = self.owner.upgrade() else { return false; };
        let context = self.context.clone();
        let result = edit::request(&self.context, owner.client, TF_ES_SYNC | TF_ES_READ,
            move |ec| edit::selection(&context, ec).map(|_| ()));
        matches!(result, Ok(code) if code.is_ok() && code != TF_S_ASYNC) && self.current(generation)
    }

    fn holds_key(&self, key: VIRTUAL_KEY) -> bool {
        self.held_keys.borrow().contains(&key)
    }

    fn release_key(&self, key: VIRTUAL_KEY) {
        self.held_keys.borrow_mut().retain(|&held| held != key);
    }

    fn advance(&self) -> u64 {
        let next = self.generation.get().wrapping_add(1);
        self.generation.set(next);
        next
    }

    fn hide(&self) {
        self.shown_notice.set(None);
        if self.anchor.take().is_some() {
            self.advance();
        }
        if let Some(owner) = self.owner.upgrade() {
            if let Some(ui) = &owner.presenter { ui.hide(); }
        }
    }

    fn retire(&self) {
        self.live.set(false);
        self.reset();
        drop(self.sinks.take());
    }

    fn reset(&self) {
        self.reset_with_edit(None);
    }

    fn reset_with_edit(&self, ec: Option<u32>) {
        self.advance();
        self.shift.set(None);
        self.held_keys.borrow_mut().clear();
        if let Some(session) = self.session.borrow_mut().as_mut() {
            session.input.reset();
        }
        let composition = self.composition.take();
        self.panel.take();
        self.notice.take();
        self.association_caret.take();
        self.direct_word.take();
        self.hide_status();
        self.hide();
        if let Some(comp) = composition {
            if let Some(ec) = ec {
                let _ = comp.cancel(ec, Some(&self.context));
            } else if let Some(owner) = self.owner.upgrade() {
                // The original context still owns the composition on focus changes.
                let _ = edit::request(&self.context, owner.client, TF_ES_READWRITE | TF_ES_ASYNC,
                    move |ec| comp.cancel(ec, None));
            }
        }
    }

    fn frame_current(&self, generation: u64, revision: u64, account: AccountId) -> bool {
        self.current(generation) && self.anchor.get().is_some()
            && self.session.borrow().as_ref().is_some_and(|s| s.account == account && s.input.revision() == revision)
    }

    fn status_host(&self) -> Option<HWND> {
        if !self.layout_live.get() { return None; }
        #[cfg(test)]
        if let Some(host) = self.owner.upgrade().and_then(|owner| owner.status_test_host.get()) {
            return Some(host);
        }
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.is_invalid() || unsafe { IsIconic(foreground) }.as_bool() { return None; }
        let focused = unsafe { GetFocus() };
        if unsafe { GetAncestor(focused, GA_ROOT) } != foreground { return None; }
        let view = unsafe { self.context.GetActiveView() }.ok()?;
        if let Ok(hwnd) = unsafe { view.GetWnd() } {
            if !hwnd.is_invalid() && unsafe { GetAncestor(hwnd, GA_ROOT) } != foreground { return None; }
        }
        Some(foreground)
    }

    fn status_version(&self, version: (u64, u64)) -> bool {
        self.live.get() && self.status.borrow().as_ref().is_some_and(|frame| frame.version() == version)
    }

    fn status_current(&self, version: (u64, u64)) -> bool {
        if !self.status_visible.get() || !self.status_version(version)
            || !self.current(self.generation.get()) {
            return false;
        }
        let host = self.status_host();
        let profile = self.status_profile(true);
        self.status.borrow().as_ref().is_some_and(|frame| {
            frame.version() == version && host == Some(frame.host)
                && !crate::candidate_window::fullscreen_host(frame.host)
                && profile.is_some_and(|(appearance, modes, enabled)| {
                    enabled && appearance == frame.appearance && modes == frame.modes
                })
        })
    }

    fn status_profile(&self, check_revision: bool) -> Option<(Appearance, ModeSnapshot, bool)> {
        if let Some(session) = self.session.borrow().as_ref() {
            return Some((session.appearance.clone(), ModeSnapshot::from_session(session), session.show_status_window));
        }
        // Idle focus only needs stored defaults. Load the lexicon on the first input action.
        let profile = self.owner.upgrade()?.profiles().ok()?.idle_profile(check_revision).ok()?;
        let input = profile.input;
        let modes = ModeSnapshot {
            account: profile.account, english: input.english, western_punctuation: input.western_punctuation,
            traditional: input.traditional, full_width: input.full_width, rare: false, shortcuts: profile.shortcuts,
        };
        Some((profile.appearance, modes, input.show_status_window))
    }

    fn hide_status(&self) {
        self.status_visible.set(false);
        self.status_settings.set(None);
        if self.status.take().is_some() {
            if let Some(owner) = self.owner.upgrade() {
                if let Some(ui) = &owner.presenter { ui.hide_status(); }
            }
        }
    }

    fn request_status_settings(self: &Rc<Self>, version: (u64, u64)) -> bool {
        if self.busy.get() || self.status_settings.get().is_some() { return false; }
        let Some(owner) = self.owner.upgrade() else { return false; };
        let pending = StatusSettings { version, ready: false };
        self.status_settings.set(Some(pending));
        let weak = Rc::downgrade(self);
        let result = edit::request(&self.context, owner.client, TF_ES_ASYNCDONTCARE | TF_ES_READ, move |ec| {
            let Some(focus) = weak.upgrade() else { return Ok(()); };
            if focus.status_settings.get() == Some(pending) {
                let allowed = edit::selection(&focus.context, ec).is_ok() && focus.status_current(version);
                focus.status_settings.set(allowed.then_some(StatusSettings { ready: true, ..pending }));
            }
            Ok(())
        });
        if matches!(result, Ok(TF_S_ASYNC)) { return true; }
        if self.status_settings.get() == Some(pending) { self.status_settings.set(None); }
        self.launch_status_settings()
    }

    fn launch_status_settings(self: &Rc<Self>) -> bool {
        let Some(pending) = self.status_settings.get().filter(|request| request.ready && !self.busy.get()) else {
            return false;
        };
        self.status_settings.set(None);
        let frame = self.status.borrow().clone();
        frame.filter(|frame| frame.version() == pending.version)
            .is_some_and(|frame| frame.open_settings(self, || SettingsPage::Settings.launch()))
    }

    fn render_status(self: &Rc<Self>, generation: u64, check_revision: bool,
        get_anchor: impl FnOnce() -> Option<RECT>) -> bool {
        let Some(owner) = self.owner.upgrade() else { return false; };
        let Some(ui) = &owner.presenter else { return false; };
        let Some(host) = self.status_host() else {
            if self.current(generation) { self.hide_status(); }
            return false;
        };
        let Some((appearance, modes, enabled)) = self.status_profile(check_revision) else {
            if self.current(generation) { self.hide_status(); }
            return false;
        };
        if !self.current(generation) { return false; }
        owner.update_language(modes.english);
        if !self.current(generation) { return false; }
        if !enabled || crate::candidate_window::fullscreen_host(host) {
            self.hide_status();
            return false;
        }
        let anchor = get_anchor();
        if !self.current(generation) { return false; }
        if self.status_host() != Some(host) {
            self.hide_status();
            return false;
        }
        let same = self.status_visible.get() && self.status.borrow().as_ref().is_some_and(|frame| {
            frame.host == host && frame.appearance == appearance && frame.modes == modes
        });
        if !same { self.status_revision.set(self.status_revision.get().wrapping_add(1)); }
        let frame = StatusFrame {
            host, anchor, appearance, modes, owner: Rc::downgrade(self),
            version: (self.status_revision.get(), self.status_id),
        };
        self.status.replace(Some(frame.clone()));
        let shown = ui.show_status(frame.clone());
        if !self.status_version(frame.version()) { return false; }
        self.status_visible.set(shown);
        shown
    }

    fn notify(&self, text: impl Into<String>) {
        self.notify_at(text, None);
    }

    fn notify_at(&self, text: impl Into<String>, fallback: Option<RECT>) {
        self.notice.replace(Some(FocusNotice {
            text: text.into(),
            until: Instant::now() + Duration::from_millis(900),
            fallback,
        }));
    }

    fn notify_mode(&self, text: String) {
        if self.session.borrow().as_ref().is_some_and(|session| session.mode_indicator) {
            self.notify(text);
        }
    }

    fn report_capacity(self: &Rc<Self>, generation: u64, revision: u64, account: AccountId, capacity: usize) -> bool {
        if !self.frame_current(generation, revision, account) { return false; }
        let Some(owner) = self.owner.upgrade() else { return false };
        let weak = Rc::downgrade(self);
        edit::request(&self.context, owner.client, TF_ES_ASYNC | TF_ES_READ, move |ec| {
            let Some(focus) = weak.upgrade().filter(|f| f.frame_current(generation, revision, account)) else { return Ok(()) };
            if let Some(panel) = focus.panel.borrow_mut().as_mut() {
                panel.capacity = capacity;
            } else if let Some(session) = focus.session.borrow_mut().as_mut() {
                session.input.set_available_capacity(Some(capacity));
            }
            focus.redraw(ec);
            Ok(())
        }).is_ok_and(|code| code.is_ok())
    }

    fn handle_shift(self: &Rc<Self>, shift: VIRTUAL_KEY, state: &[u8; 256], context_alt: bool,
        repeat: bool, up: bool, mode: Mode) -> bool {
        let alone = !context_alt && shift_alone(shift, state);
        if !up {
            if !alone || self.shift.get().is_some_and(|down| down != shift) {
                self.shift.set(None);
            } else if !repeat {
                self.shift.set(Some(shift));
            }
            return false;
        }
        self.release_shift(alone.then_some(shift), mode)
    }

    fn release_shift(self: &Rc<Self>, released: Option<VIRTUAL_KEY>, mode: Mode) -> bool {
        let tap = self.shift.get().zip(released).is_some_and(|(pressed, released)| {
            pressed == released || pressed == VK_SHIFT || released == VK_SHIFT
        });
        if mode == Mode::Key || !tap { self.shift.set(None); }
        tap && self.input(KeyDispatch {
            fallback: None, chord: Some(Shortcut::SHIFT_TAP), physical_key: None, repeat: false, ui: None, frame: None, status: None,
        }, mode)
    }

    fn input(self: &Rc<Self>, key: impl Into<KeyDispatch>, mode: Mode) -> bool {
        let Some(owner) = self.owner.upgrade() else { return false };
        let generation = self.generation.get();
        if self.busy.get() || !self.current(generation) { return false; }
        let pending_click = if mode == Mode::Click {
            if self.pending_click.replace(Some(generation)) == Some(generation) { return false; }
            Some(PendingClick { focus: Rc::downgrade(self), generation })
        } else {
            None
        };
        let key = key.into();
        if matches!(mode, Mode::Key | Mode::SystemKey) {
            if let Some(vk) = key.physical_key {
                if key.repeat && self.holds_key(vk) { return self.can_edit(); }
                if !key.repeat { self.release_key(vk); }
            }
        }
        // Idle keyboard bindings only change engine/UI state. A language toggle
        // with active composition can commit its raw text and still needs write access.
        let idle_shortcut = key.chord.is_some() && key.fallback.is_none()
            && self.composition.borrow().is_none()
            && self.session.borrow().as_ref().is_none_or(|s| s.input.raw().is_empty());
        let association_space = matches!(key.fallback, Some(InputKey::Engine(KeyEvent::Space)))
            && self.panel.borrow().is_none() && self.composition.borrow().is_none()
            && self.session.borrow().as_ref().is_some_and(|s| s.input.associating());
        let flags = match mode {
            Mode::Probe => TF_ES_SYNC | TF_ES_READ,
            Mode::Key | Mode::SystemKey if idle_shortcut || association_space => TF_ES_SYNC | TF_ES_READ,
            Mode::Key | Mode::SystemKey => TF_ES_SYNC | TF_ES_READWRITE,
            Mode::Click => TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
        };
        let answer = Rc::new(Cell::new(false));
        let eaten = answer.clone();
        let launch = Rc::new(Cell::new(false));
        let launch_after_edit = launch.clone();
        let weak = Rc::downgrade(self);
        let result = edit::request(&self.context, owner.client, flags, move |ec| {
            let _pending_click = pending_click;
            let Some(focus) = weak.upgrade() else { return Ok(()) };
            if !focus.current(generation) || focus.busy.replace(true) { return Ok(()) }
            let result = focus.locked(ec, generation, key, mode, &launch_after_edit);
            focus.busy.set(false);
            if let Ok(handled) = result { eaten.set(handled); }
            result.map(|_| ())
        });
        if launch.get() { let _ = owner.open_settings(SettingsPage::Settings, Anchor::at_pointer()); }
        answer.get() || (mode == Mode::Click && matches!(result, Ok(TF_S_ASYNC)))
    }

    fn locked(self: &Rc<Self>, ec: u32, generation: u64, mut key: KeyDispatch, mode: Mode,
        launch_after_edit: &Cell<bool>) -> Result<bool> {
        let selection = match edit::selection(&self.context, ec) {
            Ok(range) => range,
            Err(error) => {
                if self.current(generation) { self.reset(); }
                return Err(error);
            }
        };
        if !self.current(generation) { return Ok(false); }
        let owner = self.owner.upgrade().ok_or(TF_E_DISCONNECTED)?;
        let profiles = owner.profiles()?;
        let panel_kind = self.panel.borrow().as_ref().map(|panel| panel.kind);
        let tool_open = panel_kind.is_some();
        // Keep suggestions bound to the account and view that produced them.
        // A probe must leave them selectable until the next composition starts.
        let refresh = !tool_open && self.session.borrow().as_ref().is_none_or(|session| {
            !session.input.composing()
                && (!session.input.associating() || (mode != Mode::Probe && key.starts_pinyin()))
        });
        if refresh {
            let english = {
                let mut session = self.session.borrow_mut();
                let previous_account = session.as_ref().map(|s| s.account);
                profiles.refresh(&mut session).map_err(|_| E_FAIL)?;
                let session = session.as_ref().ok_or(E_FAIL)?;
                if previous_account.is_some_and(|account| account != session.account) {
                    self.held_keys.borrow_mut().clear();
                    self.direct_word.take();
                }
                session.input.modes().0
            };
            owner.update_language(english);
            if !self.current(generation) { return Ok(false); }
        }
        if key.status.is_some_and(|version| !self.status_current(version)) {
            if self.current(generation) { self.render(ec, generation); }
            return Ok(false);
        }
        if let Some((revision, account)) = key.frame {
            if !self.frame_current(generation, revision, account) {
                if self.current(generation) { self.render(ec, generation); }
                return Ok(false);
            }
        }
        let bound = key.chord.and_then(|chord| self.session.borrow().as_ref()?.bindings.action(chord));
        let panel_page = key.chord.and_then(|chord| {
            if !matches!(panel_kind, Some(PanelKind::Symbols(_) | PanelKind::Handwriting)) { return None; }
            self.session.borrow().as_ref()?.bindings.page_key(chord)
        });
        if mode == Mode::SystemKey && !matches!(bound, Some(UiAction::ToggleRareCharacter | UiAction::Handwriting | UiAction::Symbols))
            && panel_page.is_none()
            && (bound.is_some() || tool_open
                || !matches!(self.candidate_input(key.chord, None), Some((InputKey::PageUp | InputKey::PageDown, false)))) {
            return Ok(false);
        }
        if let Some(action) = key.ui.take().or(bound) {
            let tool = matches!(action, UiAction::Accounts | UiAction::Handwriting | UiAction::Symbols);
            if tool && owner.presenter.is_none() { return Ok(false); }
            if matches!(action, UiAction::ToggleSyllable | UiAction::CommitRaw) && key.frame.is_none() {
                return Ok(false);
            }
            if mode == Mode::Probe || key.repeat { return Ok(true); }
            self.direct_word.take();
            let handled = self.ui_action(ec, generation, &selection, action, launch_after_edit)?;
            if handled && mode == Mode::SystemKey && self.current(self.generation.get()) {
                if let Some(vk) = key.physical_key {
                    self.held_keys.borrow_mut().push(vk);
                }
            }
            return Ok(handled);
        }
        let space = matches!(key.fallback, Some(InputKey::Engine(KeyEvent::Space)));
        let physical_key = key.physical_key;
        let repeat = key.repeat;
        let capture = |handled, one_press| {
            if handled && one_press && matches!(mode, Mode::Key | Mode::SystemKey) && self.current(self.generation.get()) {
                if let Some(vk) = physical_key {
                    self.held_keys.borrow_mut().push(vk);
                }
            }
            handled
        };
        if tool_open {
            let paging = panel_page.is_some();
            let page = if panel_kind == Some(PanelKind::Accounts) {
                key.chord.and_then(Shortcut::panel_page_key)
            } else {
                panel_page
            };
            let Some(key) = page.or(key.fallback) else {
                return Ok(false);
            };
            if paging && repeat { return Ok(true); }
            let (handled, action) = self.panel.borrow_mut().as_mut()
                .map_or((false, None), |panel| panel.key(&key, mode == Mode::Probe));
            if paging && !handled {
                return Ok(capture(true, true));
            }
            if mode == Mode::Probe { return Ok(handled); }
            if let Some(action) = action {
                return self.ui_action(ec, generation, &selection, action, launch_after_edit)
                    .map(|handled| capture(handled, space));
            }
            if handled { self.redraw(ec); }
            return Ok(capture(handled, paging));
        }
        if physical_key.is_some()
            && matches!(key.fallback, Some(InputKey::Engine(KeyEvent::Char(ch))) if ch.is_ascii_digit())
            && !self.session.borrow().as_ref().is_some_and(|s| s.input.full_width())
        {
            self.direct_word.take();
            return Ok(false);
        }
        if let Some(handled) = self.direct_input(ec, &selection, &key, mode)? {
            return Ok(handled);
        }
        let has_chord = key.chord.is_some();
        let Some((key, passthrough)) = self.candidate_input(key.chord, key.fallback) else {
            return Ok(false);
        };
        let paging = matches!(key, InputKey::PageUp | InputKey::PageDown);
        // A bound key at either edge must not commit the candidate or insert punctuation.
        if paging && has_chord && self.session.borrow().as_ref().is_some_and(|s| !s.input.would_handle(&key)) {
            return Ok(capture(true, true));
        }
        let digit = matches!(key, InputKey::Digit(_));
        let syllable_active = || self.session.borrow().as_ref().is_some_and(|s| s.input.syllable_active());
        let one_press = space
            || paging || matches!(key, InputKey::Engine(KeyEvent::ToggleSyllable))
            || (digit && syllable_active());
        if mode == Mode::Probe || (repeat && one_press) {
            // Some TSF hosts call KeyDown only after a positive TestKeyDown.
            // The actual callback can dismiss suggestions and still pass the key through.
            return Ok(self.session.borrow().as_ref().is_some_and(|s| s.input.needs_key_callback(&key)));
        }
        self.engine_key(ec, &selection, key, 0)
            .map(|handled| capture(handled && !passthrough, one_press || (digit && syllable_active())))
    }

    fn direct_input(self: &Rc<Self>, ec: u32, selection: &ITfRange, key: &KeyDispatch,
        mode: Mode) -> Result<Option<bool>> {
        if key.physical_key.is_none() { return Ok(None); }
        let (account, available, associating) = {
            let slot = self.session.borrow();
            let session = slot.as_ref().ok_or(E_FAIL)?;
            let input = &session.input;
            (session.account, !input.modes().0 && !input.composing() && !input.rare_active(), input.associating())
        };
        let direct_word = self.direct_word.borrow().clone();
        let letters = direct_word.as_ref()
            .filter(|word| available && word.account == account && word.matches_caret(ec, selection))
            .map(|word| word.letters);
        let letter = key.letter();
        let starts = letters.is_none() && available && letter.is_some_and(|ch| ch.is_ascii_uppercase())
            && DirectWord::at_boundary(ec, selection).unwrap_or(false);
        if !starts && letters.is_none() {
            if mode == Mode::Key { self.direct_word.take(); }
            return Ok(None);
        }
        let (character, count) = match key.fallback {
            Some(InputKey::Engine(KeyEvent::Char(ch))) => {
                let count = if ch.is_ascii_alphabetic() { letters.unwrap_or(0).saturating_add(1) } else { 0 };
                (Some(ch), count)
            }
            Some(InputKey::Digit(n)) if self.session.borrow().as_ref().is_some_and(|s| s.input.full_width()) => {
                (Some(char::from(b'0' + n)), 0)
            }
            Some(InputKey::Engine(KeyEvent::Space)) => (Some(' '), 0),
            Some(InputKey::Engine(KeyEvent::Backspace)) => (None, letters.unwrap_or(0).saturating_sub(1)),
            _ => {
                // A host key ends the word here. TSF may omit OnKeyDown when
                // the test callback lets the key reach the application.
                self.direct_word.take();
                return Ok(Some(false));
            }
        };
        if mode == Mode::Probe { return Ok(Some(true)); }

        self.direct_word.take();
        if starts && associating {
            self.engine_key(ec, selection, InputKey::Engine(KeyEvent::Escape), 0)?;
        }
        let generation = self.generation.get();
        let range = if character.is_some() { selection.clone() } else {
            let range = unsafe { selection.Clone()? };
            let mut moved = 0;
            unsafe { range.ShiftStart(ec, -1, &mut moved, std::ptr::null())? };
            if moved != -1 { return Ok(Some(false)); }
            range
        };
        let mut buffer = [0; 4];
        let character = character.map(|ch| {
            self.session.borrow().as_ref().map_or(ch, |session| session.input.apply_width(ch))
        });
        let text = character.map_or("", |ch| ch.encode_utf8(&mut buffer));
        // WinForms can discard the original key after a positive test callback.
        // Commit the literal in the real TSF edit session and consume the key once.
        let caret = self.write(ec, generation, &range, Replacement { text, finish: true }, 0, false)?;
        if self.current(generation) {
            if count > 0 {
                self.direct_word.replace(caret.and_then(|caret| DirectWord::at_caret(ec, caret, account, count).ok()));
            }
            self.render(ec, generation);
        }
        Ok(Some(true))
    }

    fn candidates_visible(&self) -> bool {
        self.anchor.get().is_some() && self.owner.upgrade()
            .is_some_and(|owner| owner.presenter.as_ref().is_some_and(|ui| ui.candidates_visible()))
    }

    fn candidate_input(&self, chord: Option<Shortcut>, fallback: Option<InputKey>) -> Option<(InputKey, bool)> {
        let slot = self.session.borrow();
        let session = slot.as_ref()?;
        let space = matches!(fallback, Some(InputKey::Engine(KeyEvent::Space)));
        if chord == Some(Shortcut::TOGGLE_SYLLABLE) {
            let key = InputKey::Engine(KeyEvent::ToggleSyllable);
            return (self.candidates_visible() && session.input.would_handle(&key)).then_some((key, false));
        }
        if session.input.associating() {
            let dismiss = chord.is_some_and(|chord| session.bindings.dismisses_association(chord))
                && self.candidates_visible();
            if dismiss || (space && !session.input.full_width()) {
                return Some((InputKey::Engine(KeyEvent::Escape), !dismiss));
            }
        }
        if let Some(page) = chord.and_then(|chord| session.bindings.page_key(chord)) {
            if self.candidates_visible() && session.input.has_candidates() {
                return Some((page, false));
            }
        }
        if matches!(fallback, Some(InputKey::Left | InputKey::Right)) && !self.candidates_visible() {
            return None;
        }
        if space && !session.input.composing() && !session.input.full_width() { return None; }
        fallback.map(|key| (key, false))
    }

    fn redraw(self: &Rc<Self>, ec: u32) {
        let generation = self.advance();
        self.render(ec, generation);
    }

    fn ui_action(self: &Rc<Self>, ec: u32, generation: u64, selection: &ITfRange, action: UiAction,
        launch_after_edit: &Cell<bool>) -> Result<bool> {
        let owner = self.owner.upgrade().ok_or(TF_E_DISCONNECTED)?;
        let profiles = owner.profiles()?;
        let configured = || self.session.borrow().as_ref().map_or(5, |s| usize::from(s.appearance.candidate_limit));
        let composing = self.session.borrow().as_ref().is_some_and(|s| !s.input.raw().is_empty());
        let choose = |index| self.panel.borrow().as_ref().map(|panel| panel.choose(index));
        let action = match action {
            UiAction::Select(index) => match choose(index) {
                Some(Some(choice)) => choice,
                Some(None) => return Ok(false),
                None => UiAction::Select(index),
            },
            action => action,
        };
        let entering_rare = action == UiAction::ToggleRareCharacter
            && self.session.borrow().as_ref().is_some_and(|s| !s.input.rare_active());
        if composing && (entering_rare || matches!(action, UiAction::Accounts | UiAction::SwitchAccount(_))) {
            self.panel.take();
            self.notify("请先选词，或按 Esc 取消当前输入");
            self.redraw(ec);
            return Ok(true);
        }
        let key = match action {
            UiAction::Select(index) => {
                let revision = self.session.borrow().as_ref().ok_or(E_FAIL)?.input.revision();
                Some(InputKey::Select { revision, index })
            }
            UiAction::PageUp | UiAction::PageDown => {
                let key = if action == UiAction::PageUp { InputKey::PageUp } else { InputKey::PageDown };
                let handled = self.panel.borrow_mut().as_mut().map(|panel| panel.key(&key, false).0);
                if let Some(handled) = handled {
                    if handled { self.redraw(ec); }
                    return Ok(handled);
                }
                Some(key)
            }
            UiAction::ToggleLanguage => Some(InputKey::Engine(KeyEvent::ToggleLanguage)),
            UiAction::TogglePunctuation => Some(InputKey::Engine(KeyEvent::TogglePunctuation)),
            UiAction::ToggleScript => Some(InputKey::Engine(KeyEvent::ToggleScript)),
            UiAction::ToggleWidth => Some(InputKey::Engine(KeyEvent::ToggleWidth)),
            UiAction::ToggleSyllable => {
                if self.panel.borrow().is_some() { return Ok(false); }
                let Some((key, _)) = self.candidate_input(Some(Shortcut::TOGGLE_SYLLABLE), None) else {
                    return Ok(false);
                };
                Some(key)
            }
            UiAction::CommitRaw => {
                if !composing || self.panel.borrow().is_some() || !self.candidates_visible()
                    || self.session.borrow().as_ref().is_some_and(|s| s.input.rare_active()) {
                    return Ok(false);
                }
                Some(InputKey::Engine(KeyEvent::Enter))
            }
            UiAction::ToggleRareCharacter => Some(InputKey::Engine(KeyEvent::ToggleRareCharacter)),
            UiAction::InsertSymbol(ref symbol) => {
                if symbol.is_empty() { return Ok(false); }
                self.panel.take();
                let paired = matches!(symbol.as_str(), "“”" | "‘’" | "《》" | "（）");
                return self.engine_key(ec, selection, InputKey::Engine(KeyEvent::InsertSymbol(symbol.clone())), if paired { 1 } else { 0 });
            }
            UiAction::Handwriting => {
                let open = self.panel.borrow().as_ref().is_some_and(|p| p.kind == PanelKind::Handwriting);
                self.panel.replace((!open).then(|| Panel::new(PanelKind::Handwriting, Vec::new(), 0, 9)));
                None
            }
            UiAction::Stroke(_) | UiAction::UndoStroke | UiAction::ClearStrokes => {
                if !self.panel.borrow_mut().as_mut().is_some_and(|p| p.update_handwriting(&action)) {
                    return Ok(false);
                }
                None
            }
            UiAction::Symbols | UiAction::SymbolCategory(_) => {
                let category = match action { UiAction::SymbolCategory(category) => category, _ => SymbolCategory::Common };
                let rows = category.choices().iter().map(|&symbol| (symbol.into(), UiAction::InsertSymbol(symbol.into()))).collect();
                self.panel.replace(Some(Panel::new(PanelKind::Symbols(category), rows, 0, configured())));
                None
            }
            UiAction::Accounts => {
                let current = self.session.borrow().as_ref().ok_or(E_FAIL)?.account;
                match profiles.accounts() {
                    Ok(accounts) => {
                        let selection = accounts.iter().position(|(id, _)| *id == current).unwrap_or(0);
                        let mut rows: Vec<_> = accounts.into_iter().map(|(id, name)| {
                            (if id == current { format!("✓  {name}") } else { name }, UiAction::SwitchAccount(id))
                        }).collect();
                        rows.push(("管理账号".into(), UiAction::Settings));
                        self.panel.replace(Some(Panel::new(PanelKind::Accounts, rows, selection, 6)));
                    }
                    Err(error) => self.notify(format!("读取账号失败 · {error}")),
                }
                None
            }
            UiAction::SwitchAccount(id) => {
                if self.session.borrow().as_ref().is_some_and(|s| s.account == id) {
                    self.panel.take();
                } else {
                    match profiles.switch(id) {
                        Ok((session, name)) => {
                            let (english, _, _) = session.input.modes();
                            self.session.replace(Some(session));
                            self.held_keys.borrow_mut().clear();
                            self.panel.take();
                            self.association_caret.take();
                            self.notify_mode(format!("已切换到 {name}"));
                            owner.update_language(english);
                        }
                        Err(error) => self.notify(format!("切换账号失败 · {error}")),
                    }
                }
                None
            }
            UiAction::Menu => return Ok(false),
            UiAction::Settings => {
                self.panel.take();
                launch_after_edit.set(true);
                None
            }
            UiAction::Dismiss => { self.panel.take(); self.notice.take(); None }
        };
        if let Some(key) = key {
            if matches!(action, UiAction::ToggleLanguage | UiAction::ToggleRareCharacter) { self.panel.take(); }
            return self.engine_key(ec, selection, key, 0);
        }
        if self.current(generation) { self.redraw(ec); }
        Ok(true)
    }

    fn engine_key(self: &Rc<Self>, ec: u32, selection: &ITfRange, key: InputKey, caret_back: i32) -> Result<bool> {
        let owner = self.owner.upgrade().ok_or(TF_E_DISCONNECTED)?;
        let toggle_language = matches!(key, InputKey::Engine(KeyEvent::ToggleLanguage));
        let toggle = match &key {
            InputKey::Engine(event @ (KeyEvent::ToggleLanguage | KeyEvent::TogglePunctuation
                | KeyEvent::ToggleScript | KeyEvent::ToggleWidth)) => Some(event.clone()),
            _ => None,
        };
        let (previous_display, result, account, commit_info, switched) = {
            let mut slot = self.session.borrow_mut();
            let session = slot.as_mut().ok_or(E_FAIL)?;
            let previous_display = session.input.display_text().to_owned();
            let result = session.input.handle(key);
            // Keep the receipt local to this edit attempt. SetText can reenter TSF.
            let commit_info = result.commit.as_ref().and_then(|_| session.take_commit_info());
            let switched = toggle.filter(|_| result.handled).map(|event| (event, ModeSnapshot::from_session(session)));
            (previous_display, result, session.account, commit_info, switched)
        };
        let generation = self.advance();
        let association = result.preedit.candidates.first()
            .is_some_and(|candidate| candidate.kind == CandidateKind::Association);
        if !association {
            self.association_caret.take();
        }
        let display = result.preedit.display_text();
        let draft = result.preedit.syllable.is_some();
        if let Some(change) = replacement(&previous_display, display, result.commit.as_deref()) {
            match self.write(ec, generation, selection, change, caret_back, draft) {
                Ok(caret) if association && self.current(generation) => {
                    self.association_caret.replace(caret);
                }
                Ok(_) => (),
                Err(error) => {
                    if self.current(generation) {
                        if toggle_language {
                            if let Some(session) = self.session.borrow_mut().as_mut() {
                                session.input.handle(InputKey::Engine(KeyEvent::ToggleLanguage));
                            }
                        }
                        self.reset_with_edit(Some(ec));
                        if toggle_language && self.current(self.generation.get()) {
                            self.notify("切换语言失败 · 无法写入当前输入");
                            self.render(ec, self.generation.get());
                        }
                    }
                    return Err(error);
                }
            }
        } else if let Some(comp) = self.composition.borrow().as_ref() {
            comp.draft.set(draft);
        }
        if let Some(info) = commit_info {
            // SetText accepted the commit. A storage failure cannot replay it or change its owner.
            let current = self.current(generation);
            let mut slot = self.session.try_borrow_mut().ok();
            let session = slot.as_deref_mut().and_then(Option::as_mut).filter(|_| current);
            let _ = owner.profiles()?.record_session_commit(account, session, info);
        }
        // Publish only after the host accepted any pending text, even if SetText moved focus.
        let saved = switched.as_ref().is_none_or(|(event, modes)| {
            owner.profiles().is_ok_and(|profiles| profiles.save_mode(event, modes).is_ok())
        });
        if self.current(generation) {
            if let Some((_, modes)) = switched {
                let (english, western, traditional) = (modes.english, modes.western_punctuation, modes.traditional);
                owner.update_language(english);
                if !self.current(generation) { return Ok(result.handled); }
                let message = format!("{} · {} · {} · {}", if english { "英文" } else { "中文" },
                    if western { "英文标点" } else { "中文标点" },
                    if modes.full_width { "全角" } else { "半角" }, if traditional { "繁体" } else { "简体" });
                if !saved {
                    self.notify("输入模式未能保存，仅当前窗口生效");
                    self.render(ec, generation);
                } else if toggle_language {
                    let shown = self.render(ec, generation);
                    let generation = self.generation.get();
                    if !shown && edit::selection(&self.context, ec).and_then(|range| edit::anchor(&self.context, ec, &range))
                        .is_ok_and(|rect| rect.is_some()) && self.current(generation) {
                        self.notify_mode(message);
                        self.render(ec, generation);
                    }
                } else {
                    self.notify_mode(message);
                    self.render(ec, generation);
                }
            } else {
                self.render(ec, generation);
            }
        }
        Ok(result.handled)
    }

    fn write(self: &Rc<Self>, ec: u32, generation: u64, selection: &ITfRange,
             change: Replacement<'_>, caret_back: i32, draft: bool) -> Result<Option<ITfRange>> {
        if !change.finish && self.composition.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let comp = Composition::begin(&self.context, ec, selection, move |ended| {
                if let Some(focus) = weak.upgrade() {
                    let active = focus.composition.borrow().as_ref().is_some_and(|c| c.handle.matches(ended));
                    // Host termination owns the text. Do not echo or delete it.
                    if active && focus.live.get() {
                        focus.composition.take();
                        focus.reset();
                    }
                }
            })?;
            if !self.current(generation) {
                let _ = comp.end(ec);
                return Err(TF_E_DISCONNECTED.into());
            }
            self.composition.replace(Some(HostComposition { handle: comp, draft: Rc::new(Cell::new(false)) }));
        }
        let comp = self.composition.borrow().clone();
        let range = match &comp {
            Some(comp) => comp.handle.range()?,
            None => selection.clone(), // standalone punctuation or association
        };
        let text: Vec<_> = change.text.encode_utf16().collect();
        if !self.current(generation) { return Err(TF_E_DISCONNECTED.into()); }
        if draft {
            if let Some(comp) = &comp { comp.draft.set(true); }
        }
        // Exactly one mutation, including when a commit also contains punctuation.
        unsafe { range.SetText(ec, 0, &text)? };
        if let Some(comp) = &comp { comp.draft.set(draft); }
        // Once the host accepted the text, caret/cleanup errors must not make
        // OnKeyDown return false: that would insert the original key again.
        let caret = self.current(generation)
            .then(|| edit::set_caret(&self.context, ec, &range, caret_back).ok()).flatten();
        if change.finish && self.current(generation) {
            if let Some(comp) = comp {
                if comp.handle.end(ec).is_err() {
                    self.reset();
                } else {
                    self.composition.take();
                }
            }
        }
        Ok(caret)
    }

    #[cfg(test)]
    fn view(&self) -> Option<CandidateView> {
        let view = self.session.borrow().as_ref()?.input.view();
        view.has_content().then_some(view)
    }

    fn visible(&self) -> bool {
        self.panel.borrow().is_some() || self.notice.borrow().is_some()
            || self.session.borrow().as_ref().is_some_and(|s| s.input.has_view())
    }

    fn render(self: &Rc<Self>, ec: u32, generation: u64) -> bool {
        if !self.current(generation) { return false; }
        if !self.owner.upgrade().is_some_and(|owner| owner.presenter.is_some()) { return false; }
        // A write can change the caret. Validate the post-write selection once.
        let Ok(range) = edit::selection(&self.context, ec) else {
            if self.current(generation) {
                if self.visible() { self.reset(); } else { self.hide_status(); }
            }
            return false;
        };
        self.render_selected(ec, generation, &range, true)
    }

    fn render_selected(self: &Rc<Self>, ec: u32, generation: u64, range: &ITfRange,
        check_revision: bool) -> bool {
        if !self.current(generation) { return false; }
        let Some(owner) = self.owner.upgrade() else { return false; };
        let Some(ui) = &owner.presenter else { return false; };
        if self.notice.borrow().as_ref().is_some_and(|notice| Instant::now() >= notice.until) {
            self.notice.take();
        }
        if !self.visible() {
            if self.anchor.get().is_some() || self.shown_notice.get().is_some() { self.hide(); }
            return self.render_status(self.generation.get(), check_revision,
                || edit::anchor(&self.context, ec, range).ok().flatten());
        }
        // Both popups use this edit cookie's geometry. Never pass the range
        // through a window callback or reuse a stale rectangle for status.
        let anchor = edit::anchor(&self.context, ec, range);
        if !self.current(generation) { return false; }
        let status_anchor = anchor.as_ref().ok().copied().flatten();
        self.render_candidates(generation, ui.as_ref(), anchor);
        if !self.current(generation) { return false; }
        self.render_status(generation, check_revision, || status_anchor)
    }

    fn render_candidates(self: &Rc<Self>, generation: u64, ui: &dyn CandidatePresenter,
        anchor: Result<Option<RECT>>) {
        let anchor = match anchor {
            Ok(rect) => rect,
            // Layout may lag the write. A previous rectangle belongs to this Focus only.
            Err(error) if error.code() == TS_E_NOLAYOUT => self.anchor.get(),
            Err(_) => None,
        };
        let notice = self.notice.borrow().clone()
            .filter(|notice| self.shown_notice.get() != Some(notice.until));
        if let Some(anchor) = anchor {
            let Some((view, appearance, modes, corrections)) = self.session.borrow().as_ref().map(|session| {
                let modes = ModeSnapshot::from_session(session);
                let view = session.input.view();
                let corrections = (0..view.preedit.candidates.len())
                    .map(|index| session.input.corrected_spelling(index).map(str::to_owned))
                    .collect();
                (view, session.appearance.clone(), modes, corrections)
            }) else { self.hide(); return; };
            self.anchor.set(Some(anchor));
            let panel = self.panel.borrow().clone();
            if view.has_content() || panel.is_some() {
                ui.show(CandidateFrame {
                    view, anchor, appearance: appearance.clone(), modes, owner: Rc::downgrade(self), generation,
                    panel, corrections,
                });
            } else if notice.is_some() {
                ui.hide();
            }
            if let Some(notice) = notice {
                self.show_pending_notice(ui, anchor, appearance, notice);
            }
        } else {
            if let Some(notice) = notice {
                self.hide();
                let appearance = self.session.borrow().as_ref().map(|session| session.appearance.clone());
                if let Some((anchor, appearance)) = notice.fallback.zip(appearance) {
                    self.show_pending_notice(ui, anchor, appearance, notice);
                }
            } else if !self.notice.borrow().as_ref().is_some_and(|notice| notice.fallback.is_some()) {
                self.hide();
            }
        }
    }

    fn show_pending_notice(&self, ui: &dyn CandidatePresenter, anchor: RECT, appearance: Appearance, notice: FocusNotice) {
        let text = notice.text;
        let error = text.contains("失败") || text.starts_with("请先") || text.starts_with("无法");
        self.shown_notice.set(Some(notice.until));
        ui.show_notice(anchor, crate::candidate_window::Notice { text, appearance, error });
    }

    fn queue_layout(self: &Rc<Self>) {
        let Some(owner) = self.owner.upgrade() else { return };
        if owner.presenter.is_none() || self.busy.get() || self.layout_pending.get() { return; }
        // Some stores report a protected input scope only via layout changes.
        // Never coalesce away a transition that should cancel an active edit.
        if self.anchor.get().is_some() || self.composition.borrow().is_some() || self.visible() {
            self.layout(false);
            return;
        }
        let queued = owner.status_poll.borrow().as_ref().is_some_and(shell::StatusPoll::queue_layout);
        if !queued { self.layout(true); }
    }

    fn layout(self: &Rc<Self>, refresh_profile: bool) {
        let Some(owner) = self.owner.upgrade() else { return };
        if owner.presenter.is_none() || !self.live.get() || !self.layout_live.get() || self.busy.get() { return; }
        if !self.visible() && self.status_host().is_none() {
            self.hide_status();
            return;
        }
        if self.layout_pending.replace(true) { return; }
        let weak = Rc::downgrade(self);
        let result = edit::request(&self.context, owner.client, TF_ES_ASYNCDONTCARE | TF_ES_READ, move |ec| {
            if let Some(focus) = weak.upgrade() {
                focus.layout_locked(ec, refresh_profile);
                focus.layout_pending.set(false);
            }
            Ok(())
        });
        if !result.is_ok_and(|code| code.is_ok()) {
            self.layout_pending.set(false);
            if self.current(self.generation.get()) { self.hide_status(); self.hide(); }
        }
    }

    fn layout_locked(self: &Rc<Self>, ec: u32, refresh_profile: bool) {
        let generation = self.generation.get();
        if !self.layout_live.get() || !self.current(generation) { return; }
        let Ok(selection) = edit::selection(&self.context, ec) else {
            if self.current(generation) {
                self.hide_status();
                if self.visible() { self.reset(); }
            }
            return;
        };
        // An active composition must still observe a protected scope immediately.
        // During the modal loop defer only geometry, after the check above.
        if !refresh_profile && shell::moving_window() {
            if self.owner.upgrade().is_some_and(|owner|
                owner.status_poll.borrow().as_ref().is_some_and(shell::StatusPoll::queue_layout)) {
                return;
            }
        }
        if refresh_profile && self.session.borrow().is_some() && !self.refresh_profile() {
            if self.current(generation) { self.hide_status(); }
            return;
        }
        self.render_selected(ec, generation, &selection, refresh_profile);
    }

    fn refresh_profile(&self) -> bool {
        let Some(owner) = self.owner.upgrade() else { return false; };
        let Ok(profiles) = owner.profiles() else { return false; };
        let (english, account_changed) = {
            let mut session = self.session.borrow_mut();
            let previous = session.as_ref().map(|session| session.account);
            let refreshed = match session.as_mut() {
                Some(active) if active.input.composing() || active.input.associating() || self.panel.borrow().is_some() =>
                    profiles.refresh_appearance(active),
                _ => profiles.refresh(&mut session),
            };
            if refreshed.is_err() { return false; }
            let Some(session) = session.as_ref() else { return false; };
            (session.input.modes().0, previous.is_some_and(|id| id != session.account))
        };
        if account_changed {
            self.held_keys.borrow_mut().clear();
            self.direct_word.take();
        }
        owner.update_language(english);
        true
    }
}

#[derive(Debug, PartialEq)]
struct Replacement<'a> {
    text: &'a str,
    finish: bool,
}

fn replacement<'a>(previous: &str, display: &'a str, commit: Option<&'a str>) -> Option<Replacement<'a>> {
    if let Some(text) = commit {
        return Some(Replacement { text, finish: true });
    }
    (previous != display).then_some(Replacement { text: display, finish: display.is_empty() })
}

#[implement(ITfTextLayoutSink, ITfStatusSink, ITfTextEditSink, Agile = false)]
struct ContextSink {
    owner: Weak<Focus>,
    _module: ModuleGuard,
}

impl ContextSink {
    fn focused(&self, context: Ref<'_, ITfContext>) -> Option<Rc<Focus>> {
        let focus = self.owner.upgrade()?;
        (focus.live.get() && context.as_ref() == Some(&focus.context)).then_some(focus)
    }
}

impl ITfTextLayoutSink_Impl for ContextSink_Impl {
    fn OnLayoutChange(&self, ctx: Ref<'_, ITfContext>, code: TfLayoutCode,
                      _: Ref<'_, ITfContextView>) -> Result<()> {
        if let Some(focus) = self.focused(ctx) {
            if code == TF_LC_DESTROY {
                focus.layout_live.set(false);
                focus.advance();
                focus.direct_word.take();
                focus.hide_status();
                focus.hide();
            } else {
                focus.layout_live.set(true);
                focus.queue_layout();
            }
        }
        Ok(())
    }
}

impl ITfStatusSink_Impl for ContextSink_Impl {
    fn OnStatusChange(&self, ctx: Ref<'_, ITfContext>, _: u32) -> Result<()> {
        if let Some(focus) = self.focused(ctx) {
            if !edit::editable(&focus.context).unwrap_or(false) { focus.reset(); }
            else { focus.layout(false); }
        }
        Ok(())
    }
}

impl ITfTextEditSink_Impl for ContextSink_Impl {
    fn OnEndEdit(&self, ctx: Ref<'_, ITfContext>, ec: u32, record: Ref<'_, ITfEditRecord>) -> Result<()> {
        let Some(focus) = self.focused(ctx) else { return Ok(()) };
        if focus.busy.get() || !unsafe { record.ok()?.GetSelectionStatus()? }.as_bool() { return Ok(()); }
        let Ok(selection) = edit::selection(&focus.context, ec) else {
            focus.reset();
            return Ok(());
        };
        let direct_word = focus.direct_word.borrow().clone();
        let direct_caret = direct_word.map(|word| word.matches_caret(ec, &selection));
        match direct_caret {
            Some(true) => { focus.layout(false); return Ok(()); }
            Some(false) => { focus.direct_word.take(); }
            None => (),
        }
        if !focus.visible() { focus.layout(false); return Ok(()); }
        // Moving outside a composition or association invalidates its pending choice.
        let comp = focus.composition.borrow().clone();
        let range = comp.and_then(|comp| comp.handle.range().ok())
            .or_else(|| focus.association_caret.borrow().clone());
        let inside = range.is_some_and(|r| unsafe {
            selection.CompareStart(ec, &r, TF_ANCHOR_START).is_ok_and(|p| p >= 0)
                && selection.CompareEnd(ec, &r, TF_ANCHOR_END).is_ok_and(|p| p <= 0)
        });
        if !inside { focus.reset(); }
        focus.layout(false);
        Ok(())
    }
}
