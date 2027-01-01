//! Native candidate and status popups. All HWND and presentation state is
//! confined to the TSF apartment that owns the presenter.
mod accessibility;
mod layout;
mod paint;
mod status;
pub(crate) use status::{fullscreen_host, notice_anchor as status_notice_anchor};
#[cfg(test)]
pub(crate) use status::tests::exercise_window as exercise_status_window;
#[cfg(test)]
pub(crate) use status::TEST_FOREGROUND_HOST;
#[cfg(test)]
pub(crate) mod tests;
mod theme;

use crate::factory::ModuleGuard;
use crate::service::{CandidateFrame, CandidatePresenter, StatusFrame};
use crate::session::{Panel, SymbolCategory, UiAction as ServiceAction};
use layout::{Fit, Layout, Measure, Placement, Scale, Target};
use paint::Fonts;
use pinyin_profiles::{Appearance, Shortcuts};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use theme::Palette;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiAction {
    ToggleLanguage,
    TogglePunctuation,
    ToggleScript,
    ToggleSyllable,
    CommitRaw,
    Menu,
    PageUp,
    PageDown,
    Category(SymbolCategory),
    UndoStroke,
    ClearStrokes,
    Dismiss,
}

impl UiAction {
    fn service_action(self) -> ServiceAction {
        match self {
            Self::ToggleLanguage => ServiceAction::ToggleLanguage,
            Self::TogglePunctuation => ServiceAction::TogglePunctuation,
            Self::ToggleScript => ServiceAction::ToggleScript,
            Self::ToggleSyllable => ServiceAction::ToggleSyllable,
            Self::CommitRaw => ServiceAction::CommitRaw,
            Self::Menu => ServiceAction::Menu,
            Self::PageUp => ServiceAction::PageUp,
            Self::PageDown => ServiceAction::PageDown,
            Self::UndoStroke => ServiceAction::UndoStroke,
            Self::ClearStrokes => ServiceAction::ClearStrokes,
            Self::Dismiss => ServiceAction::Dismiss,
            Self::Category(category) => ServiceAction::SymbolCategory(category),
        }
    }
}

#[derive(Default)]
struct Modes {
    pub english: bool,
    pub western_punctuation: bool,
    pub traditional: bool,
    pub shortcuts: Shortcuts,
}

/// Snapshots and callbacks for one TSF frame. The service should tie the
/// callbacks to its current focus and view revision, just as it does `select`.
#[derive(Default)]
struct Presentation {
    pub appearance: Appearance,
    pub modes: Modes,
    pub association: Option<String>,
    /// Indexed by absolute candidate index. `None` means there is no confirmed correction.
    pub corrections: Vec<Option<String>>,
    pub action: Option<Rc<dyn Fn(UiAction) -> bool>>,
    /// Updates session page boundaries while retaining the absolute highlight.
    /// Return true if the service will supply a replacement frame.
    pub resize_page: Option<Rc<dyn Fn(usize) -> bool>>,
    pub panel: Option<Panel>,
}

pub(crate) struct Notice {
    pub text: String,
    pub appearance: Appearance,
    pub error: bool,
}

pub(crate) struct CandidateWindow {
    core: Rc<Core>,
}

impl CandidateWindow {
    pub(crate) fn new() -> Rc<dyn CandidatePresenter> {
        Rc::new(Self {
            core: Rc::new(Core::default()),
        })
    }
}

impl CandidatePresenter for CandidateWindow {
    fn show(&self, frame: CandidateFrame) {
        // End-edit and layout notifications can present the same frame again
        // on the keystroke's thread. Only reuse a frame that is already visible.
        let already_drawn = {
            let state = self.core.state.borrow();
            state.scene.as_ref().zip(state.latest.as_ref()).is_some_and(|(scene, latest)| {
                Rc::ptr_eq(&scene.frame, latest) && latest.tsf.same_presentation(&frame)
            })
        };
        if already_drawn && unsafe { IsWindowVisible(self.core.hwnd.get()) }.as_bool() {
            return;
        }

        let frame = Rc::new(frame);
        let actions = Rc::clone(&frame);
        let sizing = Rc::clone(&frame);
        let presentation = Presentation {
            appearance: frame.appearance.clone(),
            modes: Modes {
                english: frame.modes.english,
                western_punctuation: frame.modes.western_punctuation,
                traditional: frame.modes.traditional,
                shortcuts: frame.modes.shortcuts.clone(),
            },
            association: frame.association(),
            corrections: frame.corrections.clone(),
            panel: frame.panel.clone(),
            action: Some(Rc::new(move |action| {
                actions.action(action.service_action())
            })),
            resize_page: Some(Rc::new(move |capacity| sizing.available_capacity(capacity))),
        };
        self.core.show(Rc::new(Frame {
            tsf: frame,
            presentation,
        }));
    }

    fn show_notice(&self, anchor: RECT, notice: Notice) {
        self.core.notice(anchor, notice);
        self.core.status.sync(&self.core);
    }

    fn hide(&self) {
        self.core.hide();
        self.core.status.sync(&self.core);
    }

    fn show_status(&self, frame: StatusFrame) -> bool {
        self.core.status.show(&self.core, frame)
    }

    fn hide_status(&self) {
        self.core.status.hide();
    }

    fn candidates_visible(&self) -> bool {
        self.core.state.borrow().scene.is_some()
            && unsafe { IsWindowVisible(self.core.hwnd.get()).as_bool() }
    }

    #[cfg(test)]
    fn has_native_scene(&self) -> bool {
        self.candidates_visible()
    }

    #[cfg(test)]
    fn native_revision(&self) -> Option<u64> {
        self.core.state.borrow().scene.as_ref().map(|scene| scene.frame.tsf.view.revision)
    }

    #[cfg(test)]
    fn native_click(&self, action: ServiceAction) -> bool {
        let scene = self.core.state.borrow().scene.clone();
        let Some(scene) = scene else { return false };
        let Some(item) = scene
            .layout
            .items()
            .find(|item| {
                item.enabled && match item.target {
                    Target::Candidate(index) => action == ServiceAction::Select(index),
                    Target::Action(button) => action == button.service_action(),
                }
            })
        else {
            return false;
        };
        let hwnd = self.core.hwnd.get();
        let point = tests::item_point(hwnd, scene.origin, item.bounds);
        unsafe {
            SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(point));
            SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(point));
            SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(point));
        }
        true
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        self.core.close();
    }
}

struct Frame {
    tsf: Rc<CandidateFrame>,
    presentation: Presentation,
}

struct Scene {
    frame: Rc<Frame>,
    layout: Rc<Layout>,
    fonts: Rc<Fonts>,
    origin: POINT,
    scale: Scale,
    work: RECT,
}

struct Press {
    scene: Rc<Scene>,
    target: Option<Target>,
    ink: pinyin_handwriting::Stroke,
}

impl Press {
    fn sample(&mut self, point: POINT) -> bool {
        let Some(pad) = self.scene.layout.pad.filter(|_| self.target.is_none()) else {
            return false;
        };
        let side = pad.right - pad.left - 1;
        let normalize = |v: i32| ((v.clamp(0, side) * 255 + side / 2) / side) as u8;
        let sample = (normalize(point.x - pad.left), normalize(point.y - pad.top));
        if self.ink.len() >= 512 || self.ink.last() == Some(&sample) {
            return false;
        }
        self.ink.push(sample);
        true
    }
}

struct Notification {
    anchor: RECT,
    notice: Notice,
    until: Instant,
}

#[derive(Default)]
struct State {
    latest: Option<Rc<Frame>>,
    scene: Option<Rc<Scene>>,
    press: Option<Press>,
    hover: Option<Target>,
    tooltip: Option<Instant>,
    notice: Option<Notification>,
    fonts: Option<(Scale, u8, Rc<Fonts>)>,
    resize_requested: Option<((u64, u64), usize)>,
}

struct Core {
    status: status::Status,
    state: RefCell<State>,
    class: RefCell<Option<Class>>,
    hwnd: Cell<HWND>,
    tooltip_hwnd: Cell<HWND>,
    notification_hwnd: Cell<HWND>,
    notification_bounds: Cell<Option<RECT>>,
    refresh_queued: Cell<bool>,
    spelling_refresh_queued: Cell<bool>,
    spelling_refresh_posted: Cell<bool>,
    closed: Cell<bool>,
    #[cfg(test)]
    candidate_draw_count: Cell<usize>,
    _module: ModuleGuard,
}

impl Default for Core {
    fn default() -> Self {
        Self {
            status: status::Status::default(),
            state: RefCell::default(),
            class: RefCell::default(),
            hwnd: Cell::default(),
            tooltip_hwnd: Cell::default(),
            notification_hwnd: Cell::default(),
            notification_bounds: Cell::default(),
            refresh_queued: Cell::default(),
            spelling_refresh_queued: Cell::default(),
            spelling_refresh_posted: Cell::default(),
            closed: Cell::default(),
            #[cfg(test)]
            candidate_draw_count: Cell::default(),
            _module: ModuleGuard::new(),
        }
    }
}

const REFRESH: u32 = WM_APP + 1;
const SPELLING_REFRESH: u32 = WM_APP + 3;
const NOTICE_TIMER: usize = 1;
const TOOLTIP_TIMER: usize = 2;
const PROFILE_TIMER: usize = 3;
const CAPTURE_TIMER: usize = 4;
const NOTICE_MS: u32 = 900;
const TOOLTIP_MS: u32 = 450;

impl Core {
    fn window(self: &Rc<Self>, notice: bool, at: POINT) -> Result<HWND> {
        let slot = if notice {
            &self.notification_hwnd
        } else {
            &self.hwnd
        };
        let styles = if notice { WS_EX_TRANSPARENT } else { WINDOW_EX_STYLE(0) };
        self.popup(slot, styles, at)
    }

    fn popup(self: &Rc<Self>, slot: &Cell<HWND>, styles: WINDOW_EX_STYLE, at: POINT) -> Result<HWND> {
        if !slot.get().is_invalid() {
            return Ok(slot.get());
        }
        if self.class.borrow().is_none() {
            self.class.replace(Some(Class::register()?));
        }
        let class = self.class.borrow();
        let class = class.as_ref().unwrap();
        let _dpi = DpiScope::physical();
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | styles,
                PCWSTR(class.name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                at.x,
                at.y,
                1,
                1,
                None,
                None,
                Some(class.instance),
                Some(Rc::as_ptr(self).cast::<c_void>()),
            )
        }?;
        slot.set(hwnd);
        Ok(hwnd)
    }

    fn show(self: &Rc<Self>, frame: Rc<Frame>) {
        if self.closed.get() {
            return;
        }
        let (pressed, defer) = {
            let mut state = self.state.borrow_mut();
            // Compare with the last submitted view. Paging and selection may
            // change while the on-screen view still has an earlier spelling.
            let defer = state.scene.is_some() && state.latest.as_ref().is_some_and(|latest| {
                frame.tsf.extends_spelling(&latest.tsf)
                    || (self.spelling_refresh_queued.get() && frame.tsf.same_view(&latest.tsf))
            });
            state.latest = Some(frame);
            (state.press.is_some(), defer)
        };
        if !pressed && (!defer || !self.queue_spelling_refresh()) {
            self.refresh(false);
        }
    }

    fn queue_spelling_refresh(&self) -> bool {
        if self.spelling_refresh_queued.get() {
            return true;
        }
        // Keep one pending message for the latest frame. A posted message
        // resumes after the TSF callback without waiting for a timer tick.
        if !self.spelling_refresh_posted.get() {
            let hwnd = self.hwnd.get();
            if hwnd.is_invalid()
                || unsafe { PostMessageW(Some(hwnd), SPELLING_REFRESH, WPARAM(0), LPARAM(0)) }
                    .is_err()
            {
                return false;
            }
            self.spelling_refresh_posted.set(true);
        }
        self.spelling_refresh_queued.set(true);
        self.restart_tooltip();
        true
    }

    fn fonts(&self, scale: Scale, size: u8) -> Option<Rc<Fonts>> {
        let mut state = self.state.borrow_mut();
        if let Some((existing_scale, existing_size, fonts)) = &state.fonts {
            if (*existing_scale, *existing_size) == (scale, size) {
                return Some(fonts.clone());
            }
        }
        let fonts = Rc::new(Fonts::new(scale, size)?);
        state.fonts = Some((scale, size, fonts.clone()));
        Some(fonts)
    }

    fn refresh(self: &Rc<Self>, redraw: bool) {
        self.spelling_refresh_queued.set(false);
        if self.closed.get() {
            return;
        }
        let frame = {
            let state = self.state.borrow();
            if state.press.is_some() {
                return;
            }
            state.latest.clone()
        };
        if let Some(frame) = frame {
            if let Some(notice) = self.state.borrow_mut().notice.as_mut() {
                notice.anchor = frame.tsf.anchor;
            }
            self.refresh_frame(frame, redraw);
        }
        self.draw_notice();
        self.status.sync(self);
    }

    fn refresh_frame(self: &Rc<Self>, frame: Rc<Frame>, redraw: bool) {
        let Some(place) = placement(frame.tsf.anchor, self.hwnd.get()) else {
            self.clear_scene();
            return;
        };
        let previous = self.state.borrow().scene.clone();
        let reusable = previous.as_ref().filter(|scene| {
            scene.scale == place.scale
                && scene.work == place.work
                && scene.layout.fits_height(place.height())
                && scene.frame.tsf.same_view(&frame.tsf)
        });
        let (layout, fonts) = if let Some(scene) = reusable {
            (Rc::clone(&scene.layout), Rc::clone(&scene.fonts))
        } else {
            let Some(fonts) = self.fonts(place.scale, frame.presentation.appearance.font_size) else {
                self.clear_scene();
                return;
            };
            match layout::build(&frame.tsf.view, &frame.presentation, &*fonts, &place) {
                Fit::Draw(layout) => (Rc::new(layout), fonts),
                Fit::Resize(capacity) => {
                    self.clear_scene();
                    let key = (frame.tsf.version(), capacity);
                    let mut state = self.state.borrow_mut();
                    if state.resize_requested == Some(key) {
                        return;
                    }
                    state.resize_requested = Some(key);
                    drop(state);
                    let accepted = frame
                        .presentation
                        .resize_page
                        .as_ref()
                        .is_some_and(|resize| resize(capacity));
                    if !accepted {
                        self.state.borrow_mut().resize_requested = None;
                    }
                    return;
                }
                Fit::Unavailable => {
                    self.clear_scene();
                    return;
                }
            }
        };
        let origin = place.origin(layout.size);
        if self.window(false, origin).is_err() {
            self.clear_scene();
            return;
        }
        let _ = unsafe { SetTimer(Some(self.hwnd.get()), PROFILE_TIMER, 300, None) };
        let mut state = self.state.borrow_mut();
        state.resize_requested = None;
        let scene = Rc::new(Scene {
            frame,
            layout,
            fonts,
            origin,
            scale: place.scale,
            work: place.work,
        });
        let old_first = state
            .scene
            .as_ref()
            .and_then(|previous| previous.layout.rows.first())
            .map(|row| (&row.item.target, &row.item.name));
        let new_first = scene
            .layout
            .rows
            .first()
            .map(|row| (&row.item.target, &row.item.name));
        let page_changed = old_first != new_first;
        let selected = scene.layout.rows.iter().position(|row| row.selected);
        let previous_selection = state
            .scene
            .as_ref()
            .and_then(|previous| previous.layout.rows.iter().position(|row| row.selected));
        let hover = physical_cursor().and_then(|point| {
            scene.layout.hit(POINT {
                x: point.x - origin.x,
                y: point.y - origin.y,
            })
        });
        let tooltip_changed = state.hover != hover
            || state.scene.as_ref().is_none_or(|old| {
                old.frame.tsf.version() != scene.frame.tsf.version()
                    || old.origin != scene.origin
                    || old.layout.size != scene.layout.size
                    || old.scale != scene.scale
                    || old.work != scene.work
                    || old.frame.presentation.appearance != scene.frame.presentation.appearance
                    || hover.is_some_and(|target| {
                        old.layout.tooltip_item(target) != scene.layout.tooltip_item(target)
                    })
            });
        let move_only = reusable.filter(|_| !redraw && state.hover == hover);
        state.hover = hover;
        state.scene = Some(Rc::clone(&scene));
        drop(state);
        if tooltip_changed {
            self.restart_tooltip();
        }
        let moved = move_only.is_some_and(|previous| self.move_frame(previous.origin, origin));
        if moved || self.draw_frame() {
            if tooltip_changed && hover.is_some() {
                track_mouse_leave(self.hwnd.get());
            }
            if page_changed || selected != previous_selection {
                accessibility::announce(self.hwnd.get(), page_changed, selected);
            }
        }
    }

    fn move_frame(&self, previous: POINT, origin: POINT) -> bool {
        let hwnd = self.hwnd.get();
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            return false;
        }
        if previous == origin {
            return true;
        }
        // The native bounds include the shadow inset. Keep it by moving the
        // existing layered window by the logical card's displacement.
        let _dpi = DpiScope::physical();
        let mut bounds = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut bounds).is_ok()
                && SetWindowPos(
                    hwnd,
                    None,
                    bounds.left + origin.x - previous.x,
                    bounds.top + origin.y - previous.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
                )
                .is_ok()
        }
    }

    fn draw_frame(&self) -> bool {
        let (scene, hover, press, ink) = {
            let state = self.state.borrow();
            (
                state.scene.clone(),
                state.hover,
                state.press.as_ref().and_then(|press| press.target),
                state.press.as_ref().map(|press| press.ink.clone()).unwrap_or_default(),
            )
        };
        let Some(scene) = scene else { return false };
        let appearance = &scene.frame.presentation.appearance;
        let palette = Palette::current(appearance.theme, appearance.accent);
        let hwnd = self.hwnd.get();
        let _dpi = DpiScope::physical();
        #[cfg(test)]
        self.candidate_draw_count
            .set(self.candidate_draw_count.get() + 1);
        if paint::present(
            hwnd,
            scene.origin,
            scene.layout.size,
            scene.scale,
            (11, true),
            &scene.fonts,
            &palette,
            |canvas| {
                canvas.candidates(&scene.layout, &palette, hover, press);
                if let (Some(pad), Some(panel)) = (scene.layout.pad, &scene.frame.presentation.panel) {
                    canvas.handwriting(pad, &palette, &panel.strokes, &ink);
                }
            },
        ) {
            if !unsafe { IsWindowVisible(hwnd).as_bool() } {
                show_window(hwnd);
            }
            true
        } else {
            // The old pixels must never be clickable with the new scene's geometry.
            self.clear_scene();
            false
        }
    }

    fn restart_tooltip(&self) {
        let hwnd = self.hwnd.get();
        let mut state = self.state.borrow_mut();
        let item = state
            .hover
            .and_then(|target| state.scene.as_ref()?.layout.tooltip_item(target));
        let pending = !self.spelling_refresh_queued.get() && state.press.is_none() && item.is_some();
        state.tooltip = None;
        if !hwnd.is_invalid() {
            let _ = unsafe { KillTimer(Some(hwnd), TOOLTIP_TIMER) };
            if pending && unsafe { SetTimer(Some(hwnd), TOOLTIP_TIMER, TOOLTIP_MS, None) } != 0 {
                state.tooltip = Some(Instant::now() + Duration::from_millis(u64::from(TOOLTIP_MS)));
            }
        }
        drop(state);
        hide_window(self.tooltip_hwnd.get());
    }

    fn draw_tooltip(self: &Rc<Self>) {
        let (scene, hover) = {
            let state = self.state.borrow();
            (state.scene.clone(), state.hover)
        };
        let Some((scene, target)) = scene.zip(hover) else { return };
        let Some(item) = scene.layout.tooltip_item(target) else { return };
        let card = layout::rect(
            scene.origin.x,
            scene.origin.y,
            scene.layout.size.cx,
            scene.layout.size.cy,
        );
        let Some(tip) = layout::Tooltip::fit(item, &*scene.fonts, scene.scale, card, scene.work)
        else {
            hide_window(self.tooltip_hwnd.get());
            return;
        };
        let _dpi = DpiScope::physical();
        let create = self.tooltip_hwnd.get().is_invalid();
        let Ok(hwnd) = self.popup(&self.tooltip_hwnd, WS_EX_TRANSPARENT, tip.origin) else {
            return;
        };
        if create {
            let _ = unsafe { SetWindowTextW(hwnd, w!("Pinyin.Candidate.Tooltip")) };
        }
        let appearance = &scene.frame.presentation.appearance;
        let palette = Palette::current(appearance.theme, appearance.accent);
        if paint::present(
            hwnd,
            tip.origin,
            tip.size,
            scene.scale,
            (8, false),
            &scene.fonts,
            &palette,
            |canvas| canvas.candidate_tip(&tip, &palette),
        ) {
            show_window(hwnd);
        } else {
            hide_window(hwnd);
        }
    }

    fn notice(self: &Rc<Self>, anchor: RECT, notice: Notice) {
        if self.closed.get() || notice.text.is_empty() {
            return;
        }
        self.state.borrow_mut().notice = Some(Notification {
            anchor,
            notice,
            until: Instant::now() + Duration::from_millis(u64::from(NOTICE_MS)),
        });
        self.draw_notice();
        let hwnd = self.notification_hwnd.get();
        if !hwnd.is_invalid() {
            unsafe {
                SetTimer(Some(hwnd), NOTICE_TIMER, NOTICE_MS, None);
                windows::Win32::UI::Accessibility::NotifyWinEvent(
                    EVENT_SYSTEM_ALERT,
                    hwnd,
                    OBJID_CLIENT.0,
                    0,
                );
            }
        }
    }

    fn draw_notice(self: &Rc<Self>) {
        let state = self.state.borrow();
        let Some(notification) = &state.notice else {
            return;
        };
        if notification.until <= Instant::now() {
            return;
        }
        let anchor = notification.anchor;
        let error = notification.notice.error;
        let appearance = notification.notice.appearance.clone();
        let text = notification.notice.text.clone();
        let scene = state.scene.clone();
        drop(state);
        let Ok(hwnd) = self.window(
            true,
            POINT {
                x: anchor.left,
                y: anchor.bottom,
            },
        ) else {
            return;
        };
        let Some(place) = placement(anchor, hwnd) else {
            hide_window(hwnd);
            return;
        };
        let Some(fonts) = self.fonts(place.scale, appearance.font_size) else {
            hide_window(hwnd);
            return;
        };
        let px = |dip| place.scale.px(dip);
        let text = layout::ellipsis(&*fonts, layout::Font::Notice, &text, place.width() - px(46));
        let size = SIZE {
            cx: (fonts.width(layout::Font::Notice, &text) + px(46)).min(place.width()),
            cy: fonts.height(layout::Font::Notice) + px(14),
        };
        if size.cx <= px(46) || size.cy > place.height() {
            hide_window(hwnd);
            return;
        }
        let mut origin = place.origin(size);
        if let Some(scene) = scene {
            let bottom = scene.origin.y + scene.layout.size.cy;
            let right = scene.origin.x + scene.layout.size.cx;
            if origin.x < right
                && origin.x + size.cx > scene.origin.x
                && origin.y < bottom
                && origin.y + size.cy > scene.origin.y
            {
                let after = bottom + px(6);
                let before = scene.origin.y - px(6) - size.cy;
                if after + size.cy <= place.work.bottom - px(8) {
                    origin.y = after;
                } else if before >= place.work.top + px(8) {
                    origin.y = before;
                }
            }
        }
        let palette = Palette::current(appearance.theme, appearance.accent);
        let _dpi = DpiScope::physical();
        if paint::present(
            hwnd,
            origin,
            size,
            place.scale,
            (8, true),
            &fonts,
            &palette,
            |canvas| canvas.notice(&text, size, error, &palette),
        ) {
            self.notification_bounds.set(Some(layout::rect(origin.x, origin.y, size.cx, size.cy)));
            show_window(hwnd);
        } else {
            hide_window(hwnd);
        }
    }

    fn clear_scene(&self) {
        self.spelling_refresh_queued.set(false);
        let mut state = self.state.borrow_mut();
        state.scene = None;
        state.hover = None;
        let pressed = state.press.take().is_some();
        drop(state);
        self.restart_tooltip();
        let hwnd = self.hwnd.get();
        if !hwnd.is_invalid() {
            hide_window(hwnd);
            if pressed {
                let _ = unsafe { KillTimer(Some(hwnd), CAPTURE_TIMER) };
                release(hwnd);
            }
        }
    }

    fn hide(&self) {
        let mut state = self.state.borrow_mut();
        state.latest = None;
        state.press = None;
        state.notice = None;
        state.resize_requested = None;
        drop(state);
        let hwnd = self.hwnd.get();
        if !hwnd.is_invalid() {
            for timer in [PROFILE_TIMER, CAPTURE_TIMER] {
                let _ = unsafe { KillTimer(Some(hwnd), timer) };
            }
        }
        self.clear_scene();
        release(hwnd);
        let hwnd = self.notification_hwnd.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(hwnd), NOTICE_TIMER);
            }
        }
        hide_window(hwnd);
    }

    fn close(&self) {
        self.closed.set(true);
        self.status.close();
        self.hide();
        for hwnd in [
            self.tooltip_hwnd.get(),
            self.hwnd.get(),
            self.notification_hwnd.get(),
        ] {
            if !hwnd.is_invalid() {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
    }

    fn client_point(&self, point: POINT) -> Option<POINT> {
        let state = self.state.borrow();
        let scene = state.scene.as_ref()?;
        Some(POINT {
            x: point.x - scene.origin.x,
            y: point.y - scene.origin.y,
        })
    }

    fn mouse_down(&self, point: POINT) {
        let Some(point) = self.client_point(point) else {
            return;
        };
        let mut state = self.state.borrow_mut();
        if state.press.is_some() {
            return;
        }
        let Some(scene) = state.scene.clone() else {
            return;
        };
        let target = scene.layout.hit(point);
        let mut press = Press { scene, target, ink: Vec::new() };
        if target.is_none() {
            if !press.scene.layout.pad.is_some_and(|pad| layout::contains(pad, point)) {
                return;
            }
            press.sample(point);
        }
        state.press = Some(press);
        state.hover = None;
        drop(state);
        self.restart_tooltip();
        let hwnd = self.hwnd.get();
        unsafe {
            SetCapture(hwnd);
            if GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0 {
                SetTimer(Some(hwnd), CAPTURE_TIMER, 50, None);
            }
        }
        self.draw_frame();
    }

    fn mouse_up(self: &Rc<Self>, point: POINT) {
        let point = self.client_point(point);
        let (press, latest) = {
            let mut state = self.state.borrow_mut();
            (state.press.take(), state.latest.clone())
        };
        let Some(mut press) = press else { return };
        let _ = unsafe { KillTimer(Some(self.hwnd.get()), CAPTURE_TIMER) };
        release(self.hwnd.get());
        if latest.as_ref().is_some_and(|latest| latest.tsf.version() == press.scene.frame.tsf.version()) {
            if let Some(target) = press.target.filter(|&target| {
                point.and_then(|point| press.scene.layout.hit(point)) == Some(target)
            }) {
                let frame = &press.scene.frame;
                match target {
                    Target::Candidate(index) => {
                        frame.tsf.select(index);
                    }
                    Target::Action(action) => {
                        if let Some(perform) = &frame.presentation.action {
                            perform(action);
                        }
                    }
                }
            } else if !press.ink.is_empty() {
                if let Some(point) = point { press.sample(point); }
                press.scene.frame.tsf.action(ServiceAction::Stroke(press.ink));
            }
        }
        self.refresh(true);
    }

    fn mouse_cancel(self: &Rc<Self>) {
        let pressed = self.state.borrow_mut().press.take().is_some();
        if pressed {
            let _ = unsafe { KillTimer(Some(self.hwnd.get()), CAPTURE_TIMER) };
            self.refresh(true);
        }
    }

    fn mouse_move(&self, point: Option<POINT>) {
        if self.spelling_refresh_queued.get() {
            return;
        }
        let point = point.and_then(|point| self.client_point(point));
        if self.state.borrow().press.as_ref().is_some_and(|p| p.target.is_none()) {
            let changed = point.is_some_and(|point| {
                self.state.borrow_mut().press.as_mut().is_some_and(|p| p.sample(point))
            });
            if changed { self.draw_frame(); }
            return;
        }
        let target = point.and_then(|point| self.state.borrow().scene.as_ref()?.layout.hit(point));
        let mut state = self.state.borrow_mut();
        if state.hover == target {
            return;
        }
        state.hover = target;
        drop(state);
        self.restart_tooltip();
        self.draw_frame();
    }

    fn timer(self: &Rc<Self>, hwnd: HWND, timer: usize) {
        match timer {
            NOTICE_TIMER => {
                let mut state = self.state.borrow_mut();
                let remaining = state
                    .notice
                    .as_ref()
                    .map(|notice| notice.until.saturating_duration_since(Instant::now()));
                if let Some(remaining) = remaining.filter(|time| !time.is_zero()) {
                    unsafe { SetTimer(Some(hwnd), timer, remaining.as_millis() as u32 + 1, None) };
                } else {
                    state.notice = None;
                    drop(state);
                    let _ = unsafe { KillTimer(Some(hwnd), timer) };
                    hide_window(hwnd);
                    self.status.sync(self);
                }
            }
            TOOLTIP_TIMER => {
                let mut state = self.state.borrow_mut();
                let Some(deadline) = state.tooltip else { return };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    unsafe { SetTimer(Some(hwnd), timer, remaining.as_millis() as u32 + 1, None) };
                    return;
                }
                state.tooltip = None;
                let hover = state.hover;
                drop(state);
                let _ = unsafe { KillTimer(Some(hwnd), timer) };
                let _dpi = DpiScope::physical();
                let point = physical_cursor()
                    .filter(|&point| unsafe { WindowFromPhysicalPoint(point) } == hwnd);
                self.mouse_move(point);
                if point.is_some() && self.state.borrow().hover == hover {
                    self.draw_tooltip();
                }
            }
            PROFILE_TIMER => {
                if crate::shell::moving_window() { return; }
                let latest = self.state.borrow().latest.clone();
                if let Some(frame) = latest {
                    frame.tsf.refresh();
                } else {
                    let _ = unsafe { KillTimer(Some(hwnd), timer) };
                }
            }
            CAPTURE_TIMER => {
                // A background window can lose a release outside its thread's
                // windows. Clear the frozen frame when the physical button is up.
                if unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } >= 0 {
                    self.mouse_cancel();
                    release(hwnd);
                }
            }
            _ => {}
        }
    }

    fn message(
        self: &Rc<Self>,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        if self.status.owns(hwnd) {
            return self.status.message(self, hwnd, message, wparam, lparam);
        }
        if hwnd == self.tooltip_hwnd.get() {
            return match message {
                WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
                WM_NCHITTEST => Some(LRESULT(HTTRANSPARENT as isize)),
                WM_NCDESTROY => {
                    self.tooltip_hwnd.set(HWND::default());
                    None
                }
                _ => None,
            };
        }
        let notice = hwnd == self.notification_hwnd.get();
        match message {
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_GETOBJECT if lparam.0 as i32 == OBJID_CLIENT.0 => {
                return accessibility::object(self, hwnd, wparam, notice)
            }
            WM_NCHITTEST => {
                let inside = !notice
                    && self
                        .client_point(message_point(lparam))
                        .is_some_and(|point| {
                            self.state.borrow().scene.as_ref().is_some_and(|scene| {
                                layout::contains(
                                    layout::rect(0, 0, scene.layout.size.cx, scene.layout.size.cy),
                                    point,
                                )
                            })
                        });
                return Some(LRESULT(if inside {
                    HTCLIENT as isize
                } else {
                    HTTRANSPARENT as isize
                }));
            }
            WM_LBUTTONDOWN if !notice => self.mouse_down(screen_point(hwnd, lparam)),
            WM_LBUTTONUP if !notice => self.mouse_up(screen_point(hwnd, lparam)),
            WM_MOUSEMOVE if !notice => {
                track_mouse_leave(hwnd);
                self.mouse_move(Some(screen_point(hwnd, lparam)));
            }
            WM_MOUSELEAVE if !notice => self.mouse_move(None),
            WM_MOUSEWHEEL if !notice => {
                let delta = (wparam.0 >> 16) as i16;
                let latest = self.state.borrow().latest.clone();
                if let Some(frame) = latest.filter(|frame| frame.tsf.panel.is_some()) {
                    frame.tsf.action(if delta > 0 {
                        ServiceAction::PageUp
                    } else {
                        ServiceAction::PageDown
                    });
                }
            }
            WM_CAPTURECHANGED if !notice => self.mouse_cancel(),
            WM_CANCELMODE if !notice => {
                self.mouse_cancel();
                release(hwnd);
            }
            WM_TIMER => self.timer(hwnd, wparam.0),
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_DPICHANGED
            | WM_DISPLAYCHANGE => {
                if !self.refresh_queued.replace(true)
                    && unsafe { PostMessageW(Some(hwnd), REFRESH, WPARAM(0), LPARAM(0)) }.is_err()
                {
                    self.refresh_queued.set(false);
                }
            }
            REFRESH => {
                self.refresh_queued.set(false);
                self.refresh(true);
                if unsafe { IsWindowVisible(self.tooltip_hwnd.get()) }.as_bool() {
                    self.draw_tooltip();
                }
            }
            SPELLING_REFRESH => {
                self.spelling_refresh_posted.set(false);
                if self.spelling_refresh_queued.get() {
                    self.refresh(false);
                }
            }
            WM_NCDESTROY => {
                if notice {
                    self.notification_hwnd.set(HWND::default());
                } else if hwnd == self.hwnd.get() {
                    self.hwnd.set(HWND::default());
                    self.spelling_refresh_posted.set(false);
                    self.clear_scene();
                }
                self.refresh_queued.set(false);
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

struct Class {
    name: Vec<u16>,
    instance: HINSTANCE,
}

impl Class {
    fn register() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut module = HMODULE::default();
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(window_proc as *const () as *const u16),
                &mut module,
            )
        }?;
        let instance = HINSTANCE(module.0);
        let name: Vec<_> = format!(
            "Pinyin.Candidate.{:p}.{}",
            module.0,
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
        .encode_utf16()
        .chain([0])
        .collect();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: PCWSTR(name.as_ptr()),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err(windows::core::Error::from_win32());
        }
        Ok(Self { instance, name })
    }
}

impl Drop for Class {
    fn drop(&mut self) {
        if unsafe { UnregisterClassW(PCWSTR(self.name.as_ptr()), Some(self.instance)) }.is_err() {
            // User32 still owns a callback into this DLL. Refuse COM unloading.
            std::mem::forget(ModuleGuard::new());
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        let core = create.lpCreateParams.cast::<Core>();
        if core.is_null() {
            return LRESULT(0);
        }
        SetLastError(ERROR_SUCCESS);
        // The x86 binding aliases SetWindowLongW and takes an i32.
        if SetWindowLongPtrW(hwnd, GWLP_USERDATA, core as _) == 0
            && GetLastError() != ERROR_SUCCESS
        {
            return LRESULT(0);
        }
        Rc::increment_strong_count(core);
        return LRESULT(1);
    }
    let core = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Core;
    if !core.is_null() {
        Rc::increment_strong_count(core);
        let current = Rc::from_raw(core);
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(core));
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            current.message(hwnd, message, wparam, lparam)
        }));
        return match result {
            Ok(Some(result)) => result,
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        };
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    fn physical() -> Self {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.0.is_null() {
            Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE) })
        } else {
            Self(previous)
        }
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

fn placement(anchor: RECT, hwnd: HWND) -> Option<Placement> {
    let _dpi = DpiScope::physical();
    let monitor = unsafe { MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST) };
    placement_on_monitor(anchor, hwnd, monitor)
}

fn placement_on_monitor(anchor: RECT, hwnd: HWND, monitor: HMONITOR) -> Option<Placement> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let dpi = if !hwnd.is_invalid()
        && unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } == monitor
    {
        unsafe { GetDpiForWindow(hwnd) }
    } else {
        monitor_dpi(info.rcMonitor)?
    };
    Some(Placement {
        anchor,
        work: info.rcWork,
        scale: Scale(if dpi == 0 { 96 } else { dpi }),
    })
}

fn monitor_dpi(monitor: RECT) -> Option<u32> {
    // The host process may be DPI unaware. Query a per-monitor HWND at the
    // destination before positioning the visible popup on the new display.
    let probe = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            PCWSTR::null(),
            WS_POPUP,
            monitor.left + (monitor.right - monitor.left) / 2,
            monitor.top + (monitor.bottom - monitor.top) / 2,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .ok()?;
    let dpi = unsafe { GetDpiForWindow(probe) };
    let _ = unsafe { DestroyWindow(probe) };
    Some(dpi)
}

fn show_window(hwnd: HWND) {
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

fn hide_window(hwnd: HWND) {
    if !hwnd.is_invalid() {
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

fn release(hwnd: HWND) {
    if !hwnd.is_invalid() && unsafe { GetCapture() } == hwnd {
        let _ = unsafe { ReleaseCapture() };
    }
}

fn physical_cursor() -> Option<POINT> {
    // TSF profile refresh can run in the host's DPI context.
    let _dpi = DpiScope::physical();
    let mut point = POINT::default();
    unsafe { GetPhysicalCursorPos(&mut point) }.ok().map(|_| point)
}

fn track_mouse_leave(hwnd: HWND) {
    let mut tracking = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut tracking) };
}

fn message_point(lparam: LPARAM) -> POINT {
    POINT {
        x: i32::from(lparam.0 as i16),
        y: i32::from((lparam.0 >> 16) as i16),
    }
}

fn screen_point(hwnd: HWND, lparam: LPARAM) -> POINT {
    let mut point = message_point(lparam);
    let _ = unsafe { ClientToScreen(hwnd, &mut point) };
    point
}
