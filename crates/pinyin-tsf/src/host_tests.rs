//! Exercise real MSCTF edit cookies, ranges and composition sinks without a
//! registered TIP or a desktop window. Only the host's UTF-16 store is fake.
use super::*;
use pinyin_profiles::{ProfileStore, UserWord, Word};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{BSTR, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_NOTIMPL, E_OUTOFMEMORY, HWND, POINT, S_FALSE, S_OK};
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW, TranslateMessage, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
};

#[implement(ITfInputScope, Agile = false)]
struct Scope(InputScope);

impl ITfInputScope_Impl for Scope_Impl {
    fn GetInputScopes(&self, scopes: *mut *mut InputScope, count: *mut u32) -> Result<()> {
        unsafe {
            let scope = CoTaskMemAlloc(std::mem::size_of::<InputScope>()).cast::<InputScope>();
            if scope.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            scope.write(self.0);
            *scopes = scope;
            *count = 1;
        }
        Ok(())
    }

    fn GetPhrase(&self, _: *mut *mut BSTR, _: *mut u32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GetRegularExpression(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn GetSRGS(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn GetXML(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
}

#[derive(Default)]
struct Text {
    data: RefCell<Vec<u16>>,
    selection: Cell<TS_SELECTION_ACP>,
    writes: Cell<u32>,
    composition_ends: Cell<u32>,
    rejected_writes: Cell<u32>,
    reject_write: Cell<bool>,
    reject_next_write: Cell<bool>,
    reject_sync_write_lock: Cell<bool>,
    sink: RefCell<Option<ITextStoreACPSink>>,
    defer: Cell<bool>,
    pending: Cell<Option<u32>>,
    readonly: Cell<bool>,
    scope: Cell<Option<InputScope>>,
    omit_scope_attribute: Cell<bool>,
    anchor_offset: Cell<i32>,
    layout_unavailable: Cell<bool>,
    lock_requests: Cell<u32>,
    text_ext_queries: Cell<u32>,
}

impl Text {
    fn value(&self) -> String {
        String::from_utf16_lossy(&self.data.borrow())
    }

    fn grant(&self, flags: u32) -> Result<HRESULT> {
        let sink = self.sink.borrow().clone().ok_or(E_FAIL)?;
        Ok(unsafe {
            (sink.vtable().OnLockGranted)(sink.as_raw(), TEXT_STORE_LOCK_FLAGS(flags))
        })
    }

    fn layout_changed(&self) -> Result<()> {
        let sink = self.sink.borrow().clone().ok_or(E_FAIL)?;
        unsafe { sink.OnLayoutChange(TS_LC_CHANGE, 1) }
    }

    fn host_select(&self, start: i32, end: i32) {
        let mut selection = self.selection.get();
        selection.acpStart = start;
        selection.acpEnd = end;
        self.selection.set(selection);
        let sink = self.sink.borrow().clone().unwrap();
        unsafe { sink.OnSelectionChange().unwrap(); }
    }

    fn host_replace(&self, start: i32, end: i32, replacement: &str) {
        let insertion: Vec<_> = replacement.encode_utf16().collect();
        let caret = start + insertion.len() as i32;
        self.data.borrow_mut().splice(start as usize..end as usize, insertion);
        let mut selection = self.selection.get();
        selection.acpStart = caret;
        selection.acpEnd = caret;
        self.selection.set(selection);
        let change = TS_TEXTCHANGE { acpStart: start, acpOldEnd: end, acpNewEnd: caret };
        let sink = self.sink.borrow().clone().unwrap();
        unsafe {
            sink.OnTextChange(TEXT_STORE_TEXT_CHANGE_FLAGS(0), &change).unwrap();
            sink.OnSelectionChange().unwrap();
        }
    }
}

#[implement(ITextStoreACP, ITfContextOwnerCompositionSink, Agile = false)]
struct Store(Rc<Text>);

impl ITfContextOwnerCompositionSink_Impl for Store_Impl {
    fn OnStartComposition(&self, _: Ref<'_, ITfCompositionView>) -> Result<BOOL> {
        Ok(true.into())
    }
    fn OnUpdateComposition(&self, _: Ref<'_, ITfCompositionView>, _: Ref<'_, ITfRange>) -> Result<()> {
        Ok(())
    }
    fn OnEndComposition(&self, _: Ref<'_, ITfCompositionView>) -> Result<()> {
        self.0.composition_ends.set(self.0.composition_ends.get() + 1);
        Ok(())
    }
}

impl ITextStoreACP_Impl for Store_Impl {
    fn AdviseSink(&self, _: *const GUID, sink: Ref<'_, IUnknown>, _: u32) -> Result<()> {
        self.0.sink.replace(Some(sink.ok()?.cast()?));
        Ok(())
    }

    fn UnadviseSink(&self, _: Ref<'_, IUnknown>) -> Result<()> {
        self.0.sink.take();
        Ok(())
    }

    fn RequestLock(&self, flags: u32) -> Result<HRESULT> {
        self.0.lock_requests.set(self.0.lock_requests.get() + 1);
        let sync_write = TS_LF_SYNC | TS_LF_READWRITE.0;
        if self.0.reject_sync_write_lock.get() && flags & sync_write == sync_write {
            return Ok(TS_E_SYNCHRONOUS);
        }
        if self.0.defer.get() {
            if flags & TS_LF_SYNC != 0 { return Ok(TS_E_SYNCHRONOUS); }
            self.0.pending.set(Some(flags));
            return Ok(TS_S_ASYNC);
        }
        self.0.grant(flags)
    }

    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS {
            dwDynamicFlags: if self.0.readonly.get() { TS_SD_READONLY } else { 0 },
            dwStaticFlags: TS_SS_NOHIDDENTEXT,
        })
    }

    fn QueryInsert(&self, start: i32, end: i32, _: u32, a: *mut i32, b: *mut i32) -> Result<()> {
        unsafe { *a = start; *b = end; }
        Ok(())
    }

    fn GetSelection(&self, _: u32, count: u32, sel: *mut TS_SELECTION_ACP, got: *mut u32) -> Result<()> {
        unsafe {
            *got = count.min(1);
            if count != 0 { *sel = self.0.selection.get(); }
        }
        Ok(())
    }

    fn SetSelection(&self, count: u32, sel: *const TS_SELECTION_ACP) -> Result<()> {
        if count != 1 { return Err(E_FAIL.into()); }
        self.0.selection.set(unsafe { *sel });
        Ok(())
    }

    fn GetText(&self, a: i32, b: i32, buf: PWSTR, capacity: u32, got: *mut u32,
               run: *mut TS_RUNINFO, runs: u32, n: *mut u32, next: *mut i32) -> Result<()> {
        let data = self.0.data.borrow();
        let end = if b < 0 { data.len() } else { b as usize };
        let slice = data.get(a as usize..end).ok_or(TS_E_INVALIDPOS)?;
        let len = if capacity == 0 { slice.len() } else { slice.len().min(capacity as usize) };
        unsafe {
            if capacity != 0 { std::ptr::copy_nonoverlapping(slice.as_ptr(), buf.0, len); }
            if !got.is_null() { *got = if capacity == 0 { 0 } else { len as u32 }; }
            if runs != 0 { *run = TS_RUNINFO { uCount: len as u32, r#type: TS_RT_PLAIN }; }
            if !n.is_null() { *n = runs.min(1); }
            if !next.is_null() { *next = a + len as i32; }
        }
        Ok(())
    }

    fn SetText(&self, _: u32, a: i32, b: i32, text: &PCWSTR, len: u32) -> Result<TS_TEXTCHANGE> {
        if self.0.reject_write.get() || self.0.reject_next_write.replace(false) {
            self.0.rejected_writes.set(self.0.rejected_writes.get() + 1);
            return Err(E_FAIL.into());
        }
        let mut data = self.0.data.borrow_mut();
        if a < 0 || a > b || b as usize > data.len() { return Err(TS_E_INVALIDPOS.into()); }
        let insert = if len == 0 { &[] } else {
            unsafe { std::slice::from_raw_parts(text.0, len as usize) }
        };
        data.splice(a as usize..b as usize, insert.iter().copied());
        self.0.writes.set(self.0.writes.get() + 1);
        Ok(TS_TEXTCHANGE { acpStart: a, acpOldEnd: b, acpNewEnd: a + len as i32 })
    }

    fn InsertTextAtSelection(&self, flags: u32, text: &PCWSTR, len: u32, a: *mut i32,
                             b: *mut i32, delta: *mut TS_TEXTCHANGE) -> Result<()> {
        let sel = self.0.selection.get();
        unsafe {
            if !a.is_null() { *a = sel.acpStart; }
            if !b.is_null() { *b = sel.acpEnd; }
            if flags & TS_IAS_QUERYONLY == 0 {
                let change = self.SetText(0, sel.acpStart, sel.acpEnd, text, len)?;
                if !b.is_null() { *b = change.acpNewEnd; }
                if !delta.is_null() { *delta = change; }
            }
        }
        Ok(())
    }

    fn GetEndACP(&self) -> Result<i32> { Ok(self.0.data.borrow().len() as i32) }
    fn GetActiveView(&self) -> Result<u32> { Ok(1) }
    fn GetTextExt(&self, _: u32, _: i32, end: i32, rect: *mut RECT, clip: *mut BOOL) -> Result<()> {
        self.0.text_ext_queries.set(self.0.text_ext_queries.get() + 1);
        if self.0.layout_unavailable.get() { return Err(TS_E_NOLAYOUT.into()); }
        let x = -800 + 12 * end + self.0.anchor_offset.get();
        unsafe {
            *rect = RECT { left: x, right: x, top: 70, bottom: 92 };
            *clip = false.into();
        }
        Ok(())
    }
    fn GetScreenExt(&self, _: u32) -> Result<RECT> {
        Ok(RECT { left: -900, top: 0, right: 0, bottom: 500 })
    }
    fn GetWnd(&self, _: u32) -> Result<HWND> { Ok(HWND::default()) }
    fn RequestSupportedAttrs(&self, _: u32, _: u32, _: *const GUID) -> Result<()> { Ok(()) }
    fn RequestAttrsAtPosition(&self, _: i32, _: u32, _: *const GUID, _: u32) -> Result<()> { Ok(()) }
    fn RequestAttrsTransitioningAtPosition(&self, _: i32, _: u32, _: *const GUID, _: u32) -> Result<()> { Ok(()) }
    fn RetrieveRequestedAttrs(&self, capacity: u32, attrs: *mut TS_ATTRVAL, got: *mut u32) -> Result<()> {
        unsafe {
            *got = 0;
            if capacity != 0 && !self.0.omit_scope_attribute.get() {
                let value = self.0.scope.get().map(|scope| {
                    let scope: IUnknown = Scope(scope).into();
                    scope.into()
                }).unwrap_or_default();
                attrs.write(TS_ATTRVAL { idAttr: GUID_PROP_INPUTSCOPE, dwOverlapId: 0, varValue: value });
                *got = 1;
            }
        }
        Ok(())
    }
    fn FindNextAttrTransition(&self, _: i32, halt: i32, _: u32, _: *const GUID, _: u32,
                              next: *mut i32, found: *mut BOOL, offset: *mut i32) -> Result<()> {
        unsafe {
            *next = halt;
            *found = false.into();
            if !offset.is_null() { *offset = 0; }
        }
        Ok(())
    }
    fn GetACPFromPoint(&self, _: u32, _: *const POINT, _: u32) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn GetFormattedText(&self, _: i32, _: i32) -> Result<IDataObject> { Err(E_NOTIMPL.into()) }
    fn GetEmbedded(&self, _: i32, _: *const GUID, _: *const GUID) -> Result<IUnknown> { Err(E_NOTIMPL.into()) }
    fn QueryInsertEmbedded(&self, _: *const GUID, _: *const FORMATETC) -> Result<BOOL> { Ok(false.into()) }
    fn InsertEmbedded(&self, _: u32, _: i32, _: i32, _: Ref<'_, IDataObject>) -> Result<TS_TEXTCHANGE> {
        Err(E_NOTIMPL.into())
    }
    fn InsertEmbeddedAtSelection(&self, _: u32, _: Ref<'_, IDataObject>, _: *mut i32,
                                 _: *mut i32, _: *mut TS_TEXTCHANGE) -> Result<()> { Err(E_NOTIMPL.into()) }
}

#[derive(Default)]
struct Window(RefCell<Option<CandidateFrame>>, RefCell<Option<String>>, RefCell<Option<StatusFrame>>);

impl CandidatePresenter for Window {
    fn show(&self, frame: CandidateFrame) { self.0.replace(Some(frame)); }
    fn hide(&self) { self.0.take(); }
    fn show_notice(&self, _: RECT, notice: crate::candidate_window::Notice) { self.1.replace(Some(notice.text)); }
    fn show_status(&self, frame: StatusFrame) -> bool { self.2.replace(Some(frame)); true }
    fn hide_status(&self) { self.2.take(); }
}

fn pump_until(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ready() && Instant::now() < deadline {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if ready() { return true; }
            MsgWaitForMultipleObjectsEx(None, 20, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    ready()
}

unsafe fn document(mgr: &ITfThreadMgr, tid: u32) -> Result<(ITfDocumentMgr, Rc<Text>)> {
    let text = Rc::new(Text::default());
    let store: IUnknown = Store(text.clone()).into();
    let doc = mgr.CreateDocumentMgr()?;
    let mut ctx = None;
    doc.CreateContext(tid, 0, &store, &mut ctx, &mut 0)?;
    doc.Push(ctx.as_ref().ok_or(E_FAIL)?)?;
    Ok((doc, text))
}

struct TestProfileDirectory(PathBuf);

impl TestProfileDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().canonicalize().expect("resolve test temp directory");
        loop {
            let path = base.join(format!("pinyin-tsf-host-test-{}-{}",
                std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test profile directory: {error}"),
            }
        }
    }

    fn open(&self) -> ProfileStore {
        ProfileStore::open(&self.0).expect("open isolated test profile")
    }
}

impl Drop for TestProfileDirectory {
    fn drop(&mut self) {
        if self.0.canonicalize().as_ref().is_ok_and(|resolved| resolved == &self.0) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn in_sta(test: impl FnOnce() -> Result<()>) -> Result<()> {
    // The existing host test checks the DLL's process-wide reference count.
    static HOST_TESTS: Mutex<()> = Mutex::new(());
    let _serial = HOST_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?; }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { CoUninitialize(); } }
    }
    let _apartment = Apartment;
    test()
}

#[test]
fn msctf_store_isolated_writes_and_stale_focus() -> Result<()> {
    in_sta(|| unsafe { exercise() })
}

#[test]
fn msctf_language_shortcut_with_missing_key_callbacks() -> Result<()> {
    with_profile_host(|focus, _, _, _| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let editor = HWND(1usize as _);
        let queued = |message, key: VIRTUAL_KEY, flags| owner.system_key(&MSG {
            hwnd: editor, message, wParam: WPARAM(key.0.into()), lParam: LPARAM(flags),
            ..MSG::default()
        }, editor);
        let shift = WPARAM(VK_SHIFT.0.into());
        let press = 0x2a << 16;
        let release = press | (0xc000_0000u32 as i32 as isize);
        let begin = || {
            direct_keyboard(&[VK_SHIFT, VK_LSHIFT], false);
            assert!(!queued(WM_KEYDOWN, VK_SHIFT, press));
        };
        let english = || focus.session.borrow().as_ref().unwrap().input.modes().0;

        begin();
        direct_keyboard(&[], false);
        assert!(queued(WM_KEYUP, VK_SHIFT, release));
        assert!(english());
        assert!(!keys.OnPreservedKey(&focus.context, &SHIFT_RELEASE).unwrap().as_bool());
        assert!(!keys.OnKeyUp(&focus.context, shift, LPARAM(release)).unwrap().as_bool());
        assert!(english());

        begin();
        assert!(!queued(WM_KEYDOWN, VK_A, 0));
        direct_keyboard(&[], false);
        assert!(!queued(WM_KEYUP, VK_SHIFT, release));
        assert!(english());

        begin();
        direct_keyboard(&[], false);
        assert!(keys.OnKeyUp(&focus.context, shift, LPARAM(release)).unwrap().as_bool());
        assert!(!english());
    })
}

#[test]
fn msctf_language_shortcut_with_read_only_edit_lock() -> Result<()> {
    with_profile_host(|focus, text, _, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let context = &focus.context;
        let shift = WPARAM(usize::from(VK_SHIFT.0));
        let press = LPARAM((0x2a << 16) | 1);
        let release = LPARAM(press.0 | (0xc000_0000u32 as i32 as isize));
        let mut state = [0; 256];
        state[VK_SHIFT.0 as usize] = 0x80;
        state[VK_LSHIFT.0 as usize] = 0x80;
        let english = || focus.session.borrow().as_ref().unwrap().input.modes().0;
        let before = store.snapshot().unwrap();
        text.reject_sync_write_lock.set(true);

        for expected in [true, false] {
            SetKeyboardState(&state).unwrap();
            assert!(!keys.OnTestKeyDown(context, shift, press).unwrap().as_bool());
            SetKeyboardState(&[0; 256]).unwrap();
            for _ in 0..2 {
                assert!(keys.OnTestKeyUp(context, shift, release).unwrap().as_bool());
                assert_ne!(english(), expected);
            }
            assert!(keys.OnKeyUp(context, shift, release).unwrap().as_bool());
            assert_eq!(english(), expected);
            assert!(!keys.OnKeyUp(context, shift, release).unwrap().as_bool());
        }
        assert_eq!(text.writes.get(), 0);
        assert_eq!(store.snapshot().unwrap(), before);

        text.reject_sync_write_lock.set(false);
        assert!(focus.input(InputKey::Engine(KeyEvent::Char('n')), Mode::Key));
        text.reject_write.set(true);
        SetKeyboardState(&state).unwrap();
        assert!(!keys.OnTestKeyDown(context, shift, press).unwrap().as_bool());
        SetKeyboardState(&[0; 256]).unwrap();
        assert!(keys.OnTestKeyUp(context, shift, release).unwrap().as_bool());
        assert!(!keys.OnKeyUp(context, shift, release).unwrap().as_bool());
        assert!(!english());
        assert_eq!(text.rejected_writes.get(), 1);
    })
}

#[test]
fn msctf_language_shortcut_when_host_omits_input_scope() -> Result<()> {
    with_profile_host(|focus, text, _, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let context = &focus.context;
        let shift = WPARAM(usize::from(VK_SHIFT.0));
        let press = LPARAM((0x2a << 16) | 1);
        let release = LPARAM(press.0 | (0xc000_0000u32 as i32 as isize));
        let mut shifted = [0; 256];
        shifted[VK_SHIFT.0 as usize] = 0x80;
        shifted[VK_LSHIFT.0 as usize] = 0x80;
        let tap = |probe| {
            SetKeyboardState(&shifted).unwrap();
            assert!(!keys.OnTestKeyDown(context, shift, press).unwrap().as_bool());
            assert!(!keys.OnKeyDown(context, shift, press).unwrap().as_bool());
            SetKeyboardState(&[0; 256]).unwrap();
            if probe {
                assert!(keys.OnTestKeyUp(context, shift, release).unwrap().as_bool());
            }
            keys.OnKeyUp(context, shift, release).unwrap().as_bool()
        };
        let english = || focus.session.borrow().as_ref().unwrap().input.modes().0;
        let n = WPARAM(usize::from(VK_N.0));
        let before = store.snapshot().unwrap();

        text.omit_scope_attribute.set(true);
        assert!(tap(true));
        assert!(english());
        assert!(!keys.OnTestKeyDown(context, n, LPARAM(0)).unwrap().as_bool());
        assert!(!keys.OnKeyDown(context, n, LPARAM(0)).unwrap().as_bool());
        assert!(tap(false));
        assert!(!english());
        assert_eq!(text.writes.get(), 0);
        assert_eq!(store.snapshot().unwrap(), before);

        text.omit_scope_attribute.set(false);
        text.scope.set(Some(IS_PRIVATE));
        assert!(!tap(false));
        assert!(!keys.OnKeyDown(context, n, LPARAM(0)).unwrap().as_bool());
        assert!(!english());
        assert_eq!(text.writes.get(), 0);

        text.scope.set(None);
        text.omit_scope_attribute.set(true);
        assert!(keys.OnKeyDown(context, n, LPARAM(0)).unwrap().as_bool());
        assert_eq!(text.value(), "n");
    })
}

#[test]
fn msctf_language_shortcut_follows_focus_and_live_profile() -> Result<()> {
    in_sta(|| unsafe {
        let directory = TestProfileDirectory::new();
        let store = directory.open();
        let manager: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let mut tid = 0;
        manager.cast::<ITfThreadMgrEx>()?.ActivateEx(&mut tid, TF_TMAE_NOACTIVATETIP)?;
        let client = manager.cast::<ITfClientId>()?.GetClientId(&crate::registration::CLSID_TIP)?;
        let owner = Activation::new(manager.clone(), client, None);
        assert!(owner.profiles.set(Profiles::new(directory.open())).is_ok());
        let keys = owner.subscribe()?;
        let (original, text) = document(&manager, tid)?;
        let (other, other_text) = document(&manager, tid)?;
        manager.SetFocus(&original)?;
        let first = &original.GetTop()?;
        let second = other.GetTop()?;
        let shift = WPARAM(usize::from(VK_SHIFT.0));
        let s = WPARAM(usize::from(VK_S.0));
        let a = WPARAM(usize::from(VK_A.0));
        let press = LPARAM((0x36 << 16) | 1);
        let release = LPARAM(press.0 | (0xc000_0000u32 as i32 as isize));
        let set_state = |pressed: &[VIRTUAL_KEY]| {
            let mut state = [0; 256];
            for key in pressed { state[key.0 as usize] = 0x80; }
            SetKeyboardState(&state).unwrap();
        };
        let begin_shift = |context| {
            set_state(&[VK_SHIFT, VK_RSHIFT]);
            assert!(!keys.OnTestKeyDown(context, shift, press).unwrap().as_bool());
        };
        let mode = |context| owner.for_context(context).unwrap().session.borrow().as_ref().unwrap().input.modes().0;

        begin_shift(first);
        owner.manager.SetFocus(&other).unwrap();
        set_state(&[]);
        assert!(!keys.OnTestKeyUp(first, shift, release).unwrap().as_bool());
        assert!(!keys.OnKeyUp(&second, shift, release).unwrap().as_bool());

        begin_shift(&second);
        assert!(keys.OnTestKeyDown(&second, a, LPARAM(0)).unwrap().as_bool());
        assert!(owner.for_context(&second).unwrap().view().is_none());
        set_state(&[]);
        assert!(!keys.OnTestKeyUp(&second, shift, release).unwrap().as_bool());
        begin_shift(&second);
        set_state(&[]);
        assert!(!keys.OnTestKeyUp(&second, a, LPARAM(0)).unwrap().as_bool());
        assert!(!keys.OnKeyUp(&second, shift, release).unwrap().as_bool());
        begin_shift(&second);
        let left_release = LPARAM((0x2a << 16) | 1 | (0xc000_0000u32 as i32 as isize));
        assert!(!keys.OnKeyUp(&second, shift, left_release)?.as_bool());

        begin_shift(&second);
        set_state(&[]);
        assert!(keys.OnPreservedKey(&second, &SHIFT_RELEASE)?.as_bool());
        assert!(mode(&second));
        assert!(!keys.OnKeyUp(&second, shift, release).unwrap().as_bool());
        assert!(!keys.OnTestKeyDown(&second, a, LPARAM(0)).unwrap().as_bool());
        assert!(!keys.OnKeyDown(&second, a, LPARAM(0)).unwrap().as_bool());

        let writer = ProfileStore::open(store.directory()).unwrap();
        let account = writer.snapshot().unwrap().current;
        writer.update_profile(account, |data| {
            data.shortcuts.toggle_language = Some("Ctrl + G".into());
            Ok(())
        }).unwrap();
        begin_shift(&second);
        set_state(&[]);
        assert!(!keys.OnPreservedKey(&second, &SHIFT_RELEASE).unwrap().as_bool());
        assert!(mode(&second));
        set_state(&[VK_CONTROL]);
        assert!(!keys.OnTestKeyDown(&second, s, LPARAM(0)).unwrap().as_bool());
        assert!(!keys.OnKeyDown(&second, s, LPARAM(0)).unwrap().as_bool());
        let g = WPARAM(usize::from(VK_G.0));
        assert!(keys.OnTestKeyDown(&second, g, LPARAM(0)).unwrap().as_bool());
        assert!(keys.OnKeyDown(&second, g, LPARAM(0)).unwrap().as_bool());
        assert!(keys.OnKeyDown(&second, g, LPARAM(1 << 30)).unwrap().as_bool());
        assert!(!mode(&second));

        owner.manager.SetFocus(&original).unwrap();
        assert!(keys.OnTestKeyDown(first, g, LPARAM(0)).unwrap().as_bool());
        assert!(keys.OnKeyDown(first, g, LPARAM(0)).unwrap().as_bool());
        assert!(mode(first));
        set_state(&[]);
        assert_eq!((text.writes.get(), other_text.writes.get()), (0, 0));
        owner.stop();
        manager.SetFocus(None)?;
        original.Pop(TF_POPF_ALL)?;
        other.Pop(TF_POPF_ALL)?;
        manager.Deactivate()
    })
}

#[test]
fn msctf_shell_no_focus_settings_and_language_bar_release() -> Result<()> {
    in_sta(|| unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
        let directory = TestProfileDirectory::new();
        let manager: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let mut thread = 0;
        manager.cast::<ITfThreadMgrEx>()?.ActivateEx(&mut thread, TF_TMAE_NOACTIVATETIP)?;
        let owner = Activation::new(manager.clone(), thread, None);
        assert!(owner.profiles.set(Profiles::new(directory.open())).is_ok());
        assert!(!owner.menu_state(None).editable);
        owner.perform_shell(Action::Settings, None, |page| {
            assert_eq!(page, SettingsPage::Settings);
            Ok(())
        })?;
        let error = owner.perform_shell(Action::Pending, None, |page| {
            assert_eq!(page, SettingsPage::Pending);
            Err(Error::new(E_FAIL, "launch failure"))
        }).unwrap_err();
        assert!(error.message().contains("launch failure"));
        assert!(owner.perform_shell(Action::Rare, None, |_| panic!("unexpected launch")).is_err());

        let calls = Rc::new(RefCell::new(Vec::new()));
        let callback = calls.clone();
        let bar = LanguageBar::attach(&manager, false, move |click| {
            callback.borrow_mut().push(matches!(click, Click::Toggle(_)));
            Ok(())
        })?;
        let button = bar.button()?;
        let item: ITfLangBarItem = button.cast()?;
        let mut info = TF_LANGBARITEMINFO::default();
        item.GetInfo(&mut info)?;
        assert_eq!(info.guidItem, GUID_LBI_INPUTMODE);
        assert_eq!(button.GetText()?.to_string(), "中");
        let _ = bar.update(true);
        assert_eq!(button.GetText()?.to_string(), "英");
        DestroyIcon(button.GetIcon()?)?;
        let point = POINT::default();
        button.OnClick(TF_LBI_CLK_LEFT, point, std::ptr::null())?;
        button.OnClick(TF_LBI_CLK_RIGHT, point, std::ptr::null())?;
        button.OnClick(TfLBIClick(0), point, std::ptr::null())?;
        assert_eq!(*calls.borrow(), vec![true, false]);
        drop(bar);
        assert_eq!(item.GetStatus()?, TF_LBI_STATUS_HIDDEN);
        button.OnClick(TF_LBI_CLK_LEFT, point, std::ptr::null())?;
        assert_eq!(calls.borrow().len(), 2);
        drop(item);
        drop(button);
        assert_eq!(Rc::strong_count(&calls), 1);
        manager.Deactivate()?;
        Ok(())
    })
}

unsafe fn exercise() -> Result<()> {
    let profile_directory = TestProfileDirectory::new();
    let store = profile_directory.open();
    let account = store.snapshot().expect("read test profile").current;
    store.update_profile(account, |data| {
        data.user_words.push(UserWord { manual_weight: false, word: Word::new("你", "你", "ni")?, weight: 100 });
        Ok(())
    }).expect("seed a candidate with an association");
    let mgr: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
    let mut tid = 0;
    mgr.cast::<ITfThreadMgrEx>()?.ActivateEx(&mut tid, TF_TMAE_NOACTIVATETIP)?;
    let client = mgr.cast::<ITfClientId>()?.GetClientId(&crate::registration::CLSID_TIP)?;
    let (doc, text) = document(&mgr, tid).expect("create first document");
    let (second, other) = document(&mgr, tid).expect("create second document");
    let window = Rc::new(Window::default());
    let tip = create_processor_with_presenter(Some(window.clone()))?;
    tip.cast::<ITfTextInputProcessor>()?;
    tip.ActivateEx(&mgr, client, TF_TMF_SECUREMODE)?;
    let processor = tip.cast_object_ref::<Processor>()?;
    assert!(processor.active.borrow().is_none());
    // Only a registered, activated TIP can advise the foreground key sink.
    // This headless STA supplies its notifications to the same sink directly.
    let owner = Activation::new(mgr.clone(), client, Some(window.clone()));
    assert!(owner.profiles.set(Profiles::new(store)).is_ok());
    processor.active.replace(Some(owner.clone()));
    let keys = owner.subscribe()?;
    let documents = keys.cast::<ITfThreadMgrEventSink>()?;
    keys.OnSetFocus(true)?;
    keys.cast::<ITfThreadFocusSink>()?.OnSetThreadFocus()?;
    mgr.SetFocus(&doc).expect("initial focus");
    // This STA has no real window focus. Send the document notification directly.
    documents.OnSetFocus(&doc, None)?;
    let ctx = doc.GetTop()?;
    let focus = owner.for_context(&ctx).expect("document focus sink");
    let key = |ch| InputKey::Engine(KeyEvent::Char(ch));
    let n = WPARAM(usize::from(VK_N.0));
    assert!(keys.OnTestKeyDown(&ctx, n, LPARAM(0))?.as_bool());
    assert!(keys.OnTestKeyDown(&ctx, n, LPARAM(0))?.as_bool());
    assert_eq!(text.writes.get(), 0);
    assert!(keys.OnKeyDown(&ctx, n, LPARAM(0))?.as_bool());
    assert_eq!(text.value(), "n");
    assert!(!keys.OnKeyDown(&ctx, WPARAM(usize::from(VK_F6.0)), LPARAM(0))?.as_bool());
    assert!(!keys.OnKeyDown(&ctx, n, LPARAM(1 << 29))?.as_bool());
    assert_eq!(text.writes.get(), 1);
    let stale = window.0.take().expect("candidate snapshot");
    assert!(focus.input(key('i'), Mode::Key));
    assert_eq!(text.value(), "ni");
    assert!(!stale.select(0));
    assert_eq!(window.0.take().unwrap().anchor.left, -776);
    text.layout_unavailable.set(true);
    text.layout_changed()?;
    assert!(pump_until(|| window.0.borrow().is_some()), "missing same-context layout fallback");
    assert_eq!(window.0.take().unwrap().anchor.left, -776);
    text.layout_unavailable.set(false);
    text.anchor_offset.set(-120);
    text.layout_changed()?;
    assert!(pump_until(|| window.0.borrow().is_some()), "layout change did not refresh anchor");
    let frame = window.0.take().unwrap();
    assert_eq!(frame.anchor.left, -896);
    let selected = frame.view.preedit.candidates[0].text.clone();
    assert_eq!(selected, "你");
    let writes = text.writes.get();
    assert!(frame.select(0));
    assert!(!frame.select(0));
    assert!(pump_until(|| text.writes.get() > writes), "candidate edit session did not run");
    assert_eq!(text.value(), selected);
    assert_eq!(text.writes.get(), writes + 1);

    let enter = WPARAM(usize::from(VK_RETURN.0));
    let suggestion = focus.view().expect("association after selection");
    assert_eq!(suggestion.preedit.candidates[0].kind, pinyin_engine::CandidateKind::Association);
    assert!(keys.OnTestKeyDown(&ctx, enter, LPARAM(0))?.as_bool());
    assert_eq!(focus.view(), Some(suggestion));
    assert!(!keys.OnKeyDown(&ctx, enter, LPARAM(0))?.as_bool());
    assert!(focus.view().is_none());
    assert!(window.0.borrow().is_none());
    assert_eq!(text.writes.get(), writes + 1);

    assert!(focus.input(key('a'), Mode::Key));
    assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
    assert_eq!(text.value(), selected);
    assert!(focus.input(key('n'), Mode::Key));
    let old = window.0.take().unwrap();
    text.defer.set(true);
    assert!(!focus.input(key('i'), Mode::Key));
    assert!(old.select(0));
    assert!(pump_until(|| text.pending.get().is_some()), "host did not receive a deferred lock");
    let before = text.value();
    documents.OnSetFocus(&second, &doc)?;
    assert!(!old.select(0));
    assert!(!focus.input(key('a'), Mode::Key));
    assert!(window.0.borrow().is_none());
    mgr.SetFocus(&second)?;
    text.defer.set(false);
    let flags = text.pending.take().expect("queued asynchronous lock");
    text.grant(flags)?.ok()?;
    assert_eq!(text.value(), before);
    assert_eq!(other.value(), "");
    assert!(!keys.OnKeyDown(&ctx, WPARAM(0x41), LPARAM(0))?.as_bool());
    let next_context = second.GetTop()?;
    let next = owner.for_context(&next_context).unwrap();
    other.scope.set(Some(IS_PASSWORD));
    assert!(!keys.OnTestKeyDown(&next_context, n, LPARAM(0))?.as_bool());
    assert!(!keys.OnKeyDown(&next_context, n, LPARAM(0))?.as_bool());
    assert!(next.session.borrow().is_none());
    assert_eq!(other.writes.get(), 0);
    assert!(window.0.borrow().is_none());
    other.scope.set(Some(IS_DEFAULT));
    assert!(next.input(key('b'), Mode::Key));
    assert_eq!(other.value(), "b");
    let frame = window.0.take().unwrap();
    next_context.cast::<ITfContextOwnerCompositionServices>()?.TerminateComposition(None)?;
    assert!(!frame.select(0));
    assert!(next.composition.borrow().is_none());
    assert!(next.view().is_none());
    assert_eq!(other.value(), "b");
    assert_eq!(other.writes.get(), 1);
    other.defer.set(true);
    let ran = Rc::new(Cell::new(false));
    let completed = ran.clone();
    assert_eq!(edit::request(&next_context, client, TF_ES_ASYNC | TF_ES_READ, move |_| {
        completed.set(true);
        Ok(())
    })?, TF_S_ASYNC);
    assert!(pump_until(|| other.pending.get().is_some()), "missing pending read lock");
    tip.Deactivate()?;
    assert!(window.0.borrow().is_none());
    assert!(!next.input(key('c'), Mode::Key));
    drop((keys, documents, tip));
    assert_eq!(crate::factory::DllCanUnloadNow(), S_FALSE);
    assert!(!ran.get());
    other.defer.set(false);
    other.grant(other.pending.take().unwrap())?.ok()?;
    assert!(ran.get());
    assert_eq!(crate::factory::DllCanUnloadNow(), S_OK);
    mgr.SetFocus(None)?;
    doc.Pop(TF_POPF_ALL)?;
    second.Pop(TF_POPF_ALL)?;
    mgr.Deactivate()?;
    Ok(())
}

fn with_profile_host(test: impl FnOnce(&Rc<Focus>, &Text, &Window, &ProfileStore)) -> Result<()> {
    with_profile_host_in_thread(|focus, text, window, store, _| test(focus, text, window, store))
}

fn with_profile_host_in_thread(test: impl FnOnce(&Rc<Focus>, &Text, &Window, &ProfileStore, u32)) -> Result<()> {
    in_sta(|| unsafe {
        let directory = TestProfileDirectory::new();
        let store = directory.open();
        let mgr: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let mut tid = 0;
        mgr.cast::<ITfThreadMgrEx>()?.ActivateEx(&mut tid, TF_TMAE_NOACTIVATETIP)?;
        let client = mgr.cast::<ITfClientId>()?.GetClientId(&crate::registration::CLSID_TIP)?;
        let (doc, text) = document(&mgr, tid)?;
        let window = Rc::new(Window::default());
        let owner = Activation::new(mgr.clone(), client, Some(window.clone()));
        assert!(owner.profiles.set(Profiles::new(directory.open())).is_ok());
        mgr.SetFocus(&doc)?;
        let ctx = doc.GetTop()?;
        owner.set_context(Some(ctx.clone()));
        test(&owner.for_context(&ctx).unwrap(), &text, &window, &store, tid);
        owner.stop();
        mgr.SetFocus(None)?;
        doc.Pop(TF_POPF_ALL)?;
        mgr.Deactivate()
    })
}

#[test]
fn msctf_idle_layout_burst_uses_latest_anchor() -> Result<()> {
    with_profile_host(|focus, text, window, _| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        focus.layout(true);
        let anchor = || window.2.borrow().as_ref().and_then(|frame| frame.anchor).map(|r| r.left);
        assert!(pump_until(|| anchor() == Some(-800)));
        // MSCTF may lock the store to deliver OnLayoutChange itself. Measure
        // that cost with service layout disabled, separately from our reads.
        focus.busy.set(true);
        text.lock_requests.set(0);
        for _ in 0..120 { text.layout_changed().unwrap(); }
        let host_locks = text.lock_requests.get();
        focus.busy.set(false);
        text.lock_requests.set(0);
        text.text_ext_queries.set(0);
        let start = Instant::now();
        for offset in 1..=120 {
            text.anchor_offset.set(offset);
            text.layout_changed().unwrap();
        }
        let elapsed = start.elapsed();
        let immediate = (text.lock_requests.get(), text.text_ext_queries.get());
        assert!(pump_until(|| anchor() == Some(-680)));
        println!("120 layout changes: dispatch {elapsed:?}, host-only locks {host_locks}, immediate (locks, extents) {immediate:?}, final ({}, {})",
            text.lock_requests.get(), text.text_ext_queries.get());
        assert_eq!(immediate, (host_locks, 0));
        assert_eq!(text.text_ext_queries.get(), 1);
        assert!(text.lock_requests.get() <= host_locks + 1);
        assert!(focus.session.borrow().is_none());
        assert_eq!(text.writes.get(), 0);
        // Measure MSCTF's own lock traffic even with all our sinks detached.
        drop(focus.sinks.take());
        text.lock_requests.set(0);
        for _ in 0..120 { text.layout_changed().unwrap(); }
        println!("120 layout changes without context sinks: {} locks", text.lock_requests.get());
    })
}

#[test]
fn idle_profile_read_error_invalidates_cached_controls() {
    let directory = TestProfileDirectory::new();
    let profiles = Profiles::new(directory.open());
    let account = profiles.idle_profile(true).unwrap().account;
    let slot = directory.0.join("profiles-a.json");
    let original = std::fs::read(&slot).unwrap();
    std::fs::write(&slot, b"truncated").unwrap();
    assert!(profiles.idle_profile(true).is_err());
    assert!(profiles.idle_profile(false).is_err());
    std::fs::write(&slot, original).unwrap();
    assert_eq!(profiles.idle_profile(true).unwrap().account, account);
}

#[test]
fn msctf_active_layout_shares_one_anchor_and_defers_drag_geometry() -> Result<()> {
    with_profile_host(|focus, text, window, _| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        type_pinyin(focus, "ni");
        let candidates = || window.0.borrow().as_ref().map(|f| f.anchor.left);
        let status = || window.2.borrow().as_ref().and_then(|f| f.anchor).map(|r| r.left);
        assert_eq!(candidates(), Some(-776));
        assert_eq!(status(), candidates());
        text.text_ext_queries.set(0);
        shell::TEST_MOVING.set(true);
        for offset in 1..=120 {
            text.anchor_offset.set(offset);
            text.layout_changed().unwrap();
        }
        shell::TEST_MOVING.set(false);
        assert_eq!(text.text_ext_queries.get(), 0);
        assert_eq!(candidates(), Some(-776));
        assert!(pump_until(|| candidates() == Some(-656) && status() == candidates()));
        assert_eq!(text.text_ext_queries.get(), 1);
        text.layout_unavailable.set(true);
        text.layout_changed().unwrap();
        assert_eq!(candidates(), Some(-656));
        assert_eq!(status(), None);
        assert_eq!(text.text_ext_queries.get(), 2);
    })
}

#[test]
fn msctf_active_layout_keeps_transient_private_scope_changes() -> Result<()> {
    with_profile_host(|focus, text, window, _| {
        type_pinyin(focus, "ni");
        let before = window.0.borrow().clone().unwrap();
        shell::TEST_MOVING.set(true);
        text.scope.set(Some(IS_PRIVATE));
        text.layout_changed().unwrap();
        text.scope.set(Some(IS_DEFAULT));
        text.layout_changed().unwrap();
        shell::TEST_MOVING.set(false);
        assert!(window.0.borrow().is_none());
        assert!(focus.view().is_none());
        assert!(!before.select(0));
    })
}

#[test]
fn msctf_idle_layout_reuses_defaults_but_actions_and_polls_recheck_them() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let frame = window.2.borrow().clone().unwrap();
        let other = store.create_account("布局测试").unwrap();
        store.update_profile(other, |data| { data.input.english = true; Ok(()) }).unwrap();
        store.switch_account(other).unwrap();

        // A geometry-only refresh must not enter the profile store.
        text.anchor_offset.set(20);
        focus.layout(false);
        assert!(pump_until(|| window.2.borrow().as_ref().and_then(|f| f.anchor).is_some_and(|r| r.left == -780)));
        assert_eq!(window.2.borrow().as_ref().unwrap().modes.account, frame.modes.account);
        assert!(!frame.action(UiAction::ToggleLanguage));
        assert!(pump_until(|| window.2.borrow().as_ref().is_some_and(|f| f.modes.account == other && f.modes.english)));
        store.update_profile(other, |data| { data.input.show_status_window = false; Ok(()) }).unwrap();
        assert!(pump_until(|| window.2.borrow().is_none()));
        assert!(focus.session.borrow().is_none());
        assert_eq!(text.writes.get(), 0);
    })
}

#[test]
fn msctf_status_window_syncs_click_shortcut_and_language_bar() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let owner = focus.owner.upgrade().unwrap();
        let host = HWND(1_usize as _);
        owner.status_test_host.set(Some(host));
        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.shortcuts.toggle_language = Some("Ctrl + G".into());
            data.shortcuts.toggle_width = Some("Ctrl + W".into());
            Ok(())
        }).unwrap();
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let frame = || window.2.borrow().as_ref().unwrap().clone();
        let weak = Rc::downgrade(&owner);
        let bar = LanguageBar::attach(&owner.manager, false, move |click| {
            weak.upgrade().unwrap().shell_click(click, Anchor::at_pointer())
        }).unwrap();
        let button = bar.button().unwrap();
        let bar_text = || unsafe { button.GetText().unwrap().to_string() };
        owner.language_bar.replace(Some(bar));
        let idle = frame();
        assert_eq!(idle.host, host);
        assert!(idle.anchor.is_some());
        assert!(!idle.modes.english);
        assert_eq!(bar_text(), "中");
        assert_eq!(text.writes.get(), 0);
        assert!(focus.session.borrow().is_none(), "idle status must not load the lexicon");

        type_pinyin(focus, "ni'hao");
        assert!(focus.input(InputKey::Engine(KeyEvent::ToggleSyllable), Mode::Key));
        let before = frame();
        // Typing and changing candidate views leave the mode button valid.
        assert_eq!(before.version(), idle.version());
        let writes = text.writes.get();
        assert!(before.action(UiAction::ToggleLanguage));
        assert!(pump_until(|| frame().modes.english));
        assert_eq!(text.value(), "ni'hao");
        assert_eq!(text.writes.get(), writes + 1);
        assert!(window.0.borrow().is_none());
        assert!(window.1.borrow().is_none());
        assert!(!before.action(UiAction::ToggleLanguage));
        assert_eq!(bar_text(), "英");

        let mut keyboard = [0; 256];
        keyboard[VK_CONTROL.0 as usize] = 0x80;
        assert!(focus.input(KeyDispatch::key_down(VK_G, 0, &keyboard, false, false).unwrap(), Mode::Key));
        assert!(!frame().modes.english);
        assert_eq!(bar_text(), "中");
        unsafe { button.OnClick(TF_LBI_CLK_LEFT, POINT::default(), std::ptr::null()).unwrap(); }
        assert!(pump_until(|| frame().modes.english));
        assert_eq!(bar_text(), "英");
        assert!(!focus.input(InputKey::Engine(KeyEvent::Char('a')), Mode::Key));
        assert_eq!(text.value(), "ni'hao");

        assert!(frame().modes.western_punctuation);
        assert!(frame().action(UiAction::TogglePunctuation));
        assert!(pump_until(|| !frame().modes.western_punctuation));
        assert!(frame().action(UiAction::TogglePunctuation));
        assert!(pump_until(|| frame().modes.western_punctuation));
        assert!(frame().action(UiAction::ToggleScript));
        assert!(pump_until(|| frame().modes.traditional));
        assert!(frame().action(UiAction::ToggleWidth));
        assert!(pump_until(|| frame().modes.full_width));
        assert!(focus.input(InputKey::Engine(KeyEvent::Char('a')), Mode::Key));
        assert!(focus.input(InputKey::Digit(1), Mode::Key));
        assert!(focus.input(KeyDispatch::key_down(VK_NUMPAD0, 0, &[0; 256], false, false).unwrap(), Mode::Key));
        assert!(focus.input(InputKey::Engine(KeyEvent::Space), Mode::Key));
        assert!(focus.input(InputKey::Engine(KeyEvent::Char('.')), Mode::Key));
        assert_eq!(text.value(), "ni'haoａ１０　．");
        assert!(focus.input(KeyDispatch::key_down(VK_W, 0, &keyboard, false, false).unwrap(), Mode::Key));
        assert!(!frame().modes.full_width);

        store.update_profile(account, |data| {
            data.input.punctuation_follows_language = false;
            data.input.show_status_window = false;
            Ok(())
        }).unwrap();
        let hidden = frame();
        hidden.refresh();
        assert!(pump_until(|| window.2.borrow().is_none()));
        assert!(!hidden.action(UiAction::ToggleLanguage));
        owner.shell_click(Click::Toggle(POINT::default()), Anchor::at_pointer()).unwrap();
        assert!(pump_until(|| window.1.borrow().as_ref().is_some_and(|notice| notice.starts_with("中文"))));
        assert!(focus.session.borrow().as_ref().unwrap().input.modes().1);
        window.1.take();
        text.layout_unavailable.set(true);
        owner.shell_click(Click::Toggle(POINT::default()), Anchor::at_pointer()).unwrap();
        assert!(pump_until(|| focus.session.borrow().as_ref().unwrap().input.modes().0));
        assert!(window.1.borrow().is_none());
    })
}

#[test]
fn msctf_handwriting_refreshes_without_writes_then_commits_once() -> Result<()> {
    with_profile_host(|focus, text, window, _| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let status = window.2.borrow().as_ref().unwrap().clone();
        assert!(status.action(UiAction::Handwriting));
        let frame = || window.0.borrow().as_ref().unwrap().clone();
        let wait = |n, first: Option<&str>| {
            assert!(pump_until(|| window
                .0
                .borrow()
                .as_ref()
                .and_then(|f| f.panel.as_ref())
                .is_some_and(|p| p.kind == PanelKind::Handwriting
                    && p.strokes.len() == n
                    && p.rows.first().map(|r| r.0.as_str()) == first)));
        };
        wait(0, None);
        crate::candidate_window::tests::draw_horizontal_stroke(frame());
        wait(1, Some("一"));
        let one = frame();
        assert!(one.action(UiAction::Stroke(vec![(128, 20), (128, 230)])));
        wait(2, Some("十"));
        assert!(!one.select(0));
        assert!(focus.input(InputKey::Engine(KeyEvent::Backspace), Mode::Key));
        wait(1, Some("一"));
        assert!(frame().action(UiAction::ClearStrokes));
        wait(0, None);
        assert_eq!(text.writes.get(), 0);
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        assert!(focus.panel.borrow().is_none());

        assert!(focus.input(KeyDispatch::ui(UiAction::Handwriting), Mode::Key));
        wait(0, None);
        assert!(frame().action(UiAction::Stroke(vec![(10, 100), (185, 100)])));
        wait(1, Some("一"));
        let native = crate::candidate_window::CandidateWindow::new();
        native.show(frame());
        assert!(native.native_click(UiAction::Select(0)));
        assert!(pump_until(|| text.value() == "一"));
        assert_eq!(text.writes.get(), 1);
        assert!(focus.panel.borrow().is_none());
    })
}

#[test]
fn msctf_status_window_opens_rare_mode_and_inserts_symbols() -> Result<()> {
    with_profile_host(|focus, text, window, _| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let frame = || window.2.borrow().as_ref().unwrap().clone();

        let idle = frame();
        assert!(!idle.modes.rare);
        assert!(idle.action(UiAction::ToggleRareCharacter));
        assert!(pump_until(|| frame().modes.rare));
        assert!(!idle.action(UiAction::ToggleRareCharacter));
        assert!(frame().action(UiAction::ToggleRareCharacter));
        assert!(pump_until(|| !frame().modes.rare));
        assert_eq!(text.writes.get(), 0);

        assert!(frame().action(UiAction::Symbols));
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|frame|
            frame.panel.as_ref().is_some_and(|panel| panel.kind == PanelKind::Symbols(SymbolCategory::Common)))));
        let symbols = window.0.borrow().as_ref().unwrap().clone();
        assert!(symbols.select(0));
        assert!(pump_until(|| text.value() == "。"));
        assert!(focus.panel.borrow().is_none());
    })
}

#[test]
fn msctf_modes_follow_focus_before_first_keystroke() -> Result<()> {
    with_profile_host_in_thread(|focus, _, window, store, tid| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        let original = owner.manager.GetFocus().unwrap();
        let (other, _text) = document(&owner.manager, tid).unwrap();
        let documents: ITfThreadMgrEventSink = owner.subscribe().unwrap().cast().unwrap();
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let frame = || window.2.borrow().as_ref().unwrap().clone();
        assert!(frame().action(UiAction::ToggleScript));
        assert!(pump_until(|| frame().modes.traditional));

        owner.manager.SetFocus(&other).unwrap();
        documents.OnSetFocus(&other, &original).unwrap();
        let search = owner.for_context(&other.GetTop().unwrap()).unwrap();
        assert!(pump_until(|| window.2.borrow().as_ref().is_some_and(|f| f.modes.traditional)));
        assert!(search.session.borrow().is_none());
        type_pinyin(&search, "zhongguo");
        assert!(candidate_index(&search, "中國").is_some());
        assert!(search.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        for event in [KeyEvent::ToggleLanguage, KeyEvent::ToggleWidth, KeyEvent::TogglePunctuation] {
            assert!(search.input(InputKey::Engine(event), Mode::Key));
        }
        owner.manager.SetFocus(&original).unwrap();
        documents.OnSetFocus(&original, &other).unwrap();
        assert!(pump_until(|| window.2.borrow().as_ref().is_some_and(|f| {
            f.modes.english && !f.modes.western_punctuation && f.modes.full_width && f.modes.traditional
        })));
        let reopened = Profiles::new(ProfileStore::open(store.directory()).unwrap());
        let mut session = None;
        reopened.refresh(&mut session).unwrap();
        let input = session.unwrap().input;
        assert_eq!(input.modes(), (true, false, true));
        assert!(input.full_width());
        other.Pop(TF_POPF_ALL).unwrap();
    })
}

#[test]
fn msctf_status_window_preserves_language_after_rejected_commit() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        type_pinyin(focus, "ni'hao");
        let active = window.2.borrow().as_ref().unwrap().clone();
        let rejected = text.rejected_writes.get();
        text.reject_next_write.set(true);
        let _ = active.action(UiAction::ToggleLanguage);
        assert!(pump_until(|| text.rejected_writes.get() > rejected));
        assert!(!focus.session.borrow().as_ref().unwrap().input.modes().0);
        assert!(window.2.borrow().as_ref().is_some_and(|frame| !frame.modes.english));
        assert!(window.1.borrow().as_ref().is_some_and(|text| text.contains("切换语言失败")));
        assert!(!active.action(UiAction::ToggleLanguage));
        let snapshot = store.snapshot().unwrap();
        assert!(!snapshot.account(snapshot.current).unwrap().data.input.english);
    })
}

#[test]
fn msctf_native_status_window_mouse_and_uia() -> Result<()> {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::*;

    struct Host(HWND);
    impl Drop for Host {
        fn drop(&mut self) {
            crate::candidate_window::TEST_FOREGROUND_HOST.with(|host| host.set(None));
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    with_profile_host(|focus, text, recording, _| unsafe {
        let host = Host(CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("EDIT"), w!("Pinyin TSF status test host"),
            WS_POPUP, 40, 40, 480, 280, None, None, None, None,
        ).unwrap());
        let _ = ShowWindow(host.0, SW_SHOWNOACTIVATE);
        let _ = SetFocus(Some(host.0));
        crate::candidate_window::TEST_FOREGROUND_HOST.with(|foreground| foreground.set(Some(host.0)));
        assert_eq!(GetFocus(), host.0);
        let owner = focus.owner.upgrade().unwrap();
        // The native focus change can replace the thread manager's test document.
        owner.manager.SetFocus(&focus.context.GetDocumentMgr().unwrap()).unwrap();
        assert!(focus.current(focus.generation.get()));
        owner.status_test_host.set(Some(host.0));
        focus.layout(true);
        assert!(pump_until(|| recording.2.borrow().is_some()));
        crate::candidate_window::exercise_status_window(
            || recording.2.borrow().as_ref().unwrap().clone(),
            |english| assert!(pump_until(|| recording.2.borrow().as_ref()
                .is_some_and(|frame| frame.modes.english == english))),
            |native| {
                assert!(pump_until(|| recording.0.borrow().as_ref().is_some_and(|frame|
                    frame.panel.as_ref().is_some_and(|panel| matches!(panel.kind, PanelKind::Symbols(_))))));
                native.show(recording.0.borrow().as_ref().unwrap().clone());
                assert!(native.has_native_scene());
                assert_eq!(GetFocus(), host.0);
                assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
                native.hide();
            },
        );
        text.layout_unavailable.set(true);
        focus.layout(false);
        assert!(pump_until(|| recording.2.borrow().as_ref().is_some_and(|frame| frame.anchor.is_none())));
        let frame = recording.2.borrow().as_ref().unwrap().clone();
        assert!(!frame.open_settings(focus, || Err(Error::new(E_FAIL, "测试启动失败"))));
        assert!(pump_until(|| recording.1.borrow().as_deref()
            .is_some_and(|notice| notice.contains("测试启动失败"))));
        assert_eq!(GetFocus(), host.0);
    })
}

#[test]
fn msctf_status_window_invalidates_focus_permissions_and_account_frames() -> Result<()> {
    with_profile_host_in_thread(|focus, text, window, store, tid| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        owner.status_test_host.set(Some(HWND(1_usize as _)));
        let account = store.snapshot().unwrap().current;
        let other = store.create_account("另一个账号").unwrap();
        store.update_profile(other, |data| {
            data.input.english = true;
            data.appearance.theme = pinyin_profiles::Theme::Dark;
            Ok(())
        }).unwrap();
        text.layout_unavailable.set(true);
        focus.layout(true);
        assert!(pump_until(|| window.2.borrow().is_some()));
        let frame = || window.2.borrow().as_ref().unwrap().clone();
        let initial = frame();
        assert!(initial.anchor.is_none());
        for scope in [IS_PASSWORD, IS_PRIVATE] {
            let before = frame();
            text.scope.set(Some(scope));
            text.layout_changed().unwrap();
            assert!(pump_until(|| window.2.borrow().is_none()));
            assert!(!before.action(UiAction::ToggleLanguage));
            text.scope.set(Some(IS_DEFAULT));
            text.layout_changed().unwrap();
            assert!(pump_until(|| window.2.borrow().is_some()));
            assert_ne!(frame().version(), before.version());
        }
        let before = frame();
        text.readonly.set(true);
        text.layout_changed().unwrap();
        assert!(pump_until(|| window.2.borrow().is_none()));
        assert!(!before.action(UiAction::Settings));
        text.readonly.set(false);
        text.layout_changed().unwrap();
        assert!(pump_until(|| window.2.borrow().is_some()));

        let before = frame();
        assert!(focus.input(KeyDispatch::ui(UiAction::SwitchAccount(other)), Mode::Key));
        assert_eq!(frame().modes.account, other);
        assert!(frame().modes.english);
        assert_eq!(frame().appearance.theme, pinyin_profiles::Theme::Dark);
        assert!(!before.action(UiAction::ToggleLanguage));

        let (next_doc, _) = document(&owner.manager, tid).unwrap();
        let previous = frame();
        owner.manager.SetFocus(&next_doc).unwrap();
        owner.refresh();
        assert!(pump_until(|| window.2.borrow().as_ref().is_some_and(|frame| frame.version() != previous.version())));
        assert!(!previous.action(UiAction::ToggleLanguage));
        let last = frame();
        owner.stop();
        assert!(window.2.borrow().is_none());
        last.refresh();
        assert!(!last.action(UiAction::Settings));
        assert!(owner.status_poll.borrow().is_none());
        assert!(!store.snapshot().unwrap().account(account).unwrap().data.input.english);
        assert_eq!(text.writes.get(), 0);
        next_doc.Pop(TF_POPF_ALL).unwrap();
    })
}

fn type_pinyin(focus: &Rc<Focus>, spelling: &str) {
    for ch in spelling.chars() {
        assert!(focus.input(InputKey::Engine(KeyEvent::Char(ch)), Mode::Key), "{ch}");
    }
}

fn candidate_index(focus: &Focus, word: &str) -> Option<usize> {
    focus.view()?.preedit.candidates.iter().position(|candidate| candidate.text == word)
}

fn direct_key(keys: &ITfKeyEventSink, context: &ITfContext, vk: VIRTUAL_KEY,
    probe: bool, eaten: bool) {
    let key = WPARAM(vk.0.into());
    unsafe {
        for _ in 0..2 {
            assert_eq!(keys.OnTestKeyDown(context, key, LPARAM(0)).unwrap().as_bool(), probe, "{vk:?}");
        }
        assert_eq!(keys.OnKeyDown(context, key, LPARAM(0)).unwrap().as_bool(), eaten, "{vk:?}");
    }
}

fn direct_keyboard(pressed: &[VIRTUAL_KEY], caps: bool) {
    let mut state = [0; 256];
    for key in pressed { state[key.0 as usize] = 0x80; }
    state[VK_CAPITAL.0 as usize] = u8::from(caps);
    unsafe { SetKeyboardState(&state).unwrap(); }
}

struct TestKeyboardLayout {
    original: HKL,
    loaded_here: Option<HKL>,
}

impl TestKeyboardLayout {
    fn activate(name: PCWSTR) -> Self {
        unsafe {
            let original = GetKeyboardLayout(0);
            let mut loaded = vec![HKL::default(); GetKeyboardLayoutList(None) as usize];
            let count = GetKeyboardLayoutList(Some(&mut loaded));
            assert!(count > 0);
            let layout = LoadKeyboardLayoutW(name, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)).unwrap();
            let guard = Self {
                original,
                loaded_here: (!loaded[..count as usize].contains(&layout)).then_some(layout),
            };
            ActivateKeyboardLayout(layout, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)).unwrap();
            assert_eq!(GetKeyboardLayout(0), layout);
            guard
        }
    }
}

impl Drop for TestKeyboardLayout {
    fn drop(&mut self) {
        unsafe {
            let _ = ActivateKeyboardLayout(self.original, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0));
            if let Some(layout) = self.loaded_here { let _ = UnloadKeyboardLayout(layout); }
        }
    }
}

struct PagingHost<'a> {
    keys: ITfKeyEventSink,
    focus: &'a Focus,
    text: &'a Text,
}

impl<'a> PagingHost<'a> {
    fn new(focus: &'a Focus, text: &'a Text) -> Self {
        let keys = focus.owner.upgrade().unwrap().subscribe().unwrap();
        Self { keys, focus, text }
    }

    fn down(&self, vk: VIRTUAL_KEY, repeat: bool, expected: bool) {
        let context = &self.focus.context;
        let w = WPARAM(usize::from(vk.0));
        let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) };
        let l = LPARAM(1 | ((scan as isize & 0xff) << 16) | if repeat { 1 << 30 } else { 0 });
        let before = (self.focus.view(), self.text.writes.get());
        unsafe {
            for _ in 0..2 {
                assert_eq!(self.keys.OnTestKeyDown(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
                assert_eq!((self.focus.view(), self.text.writes.get()), before, "probe for {vk:?}");
            }
            assert_eq!(self.keys.OnKeyDown(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
        }
    }

    fn up(&self, vk: VIRTUAL_KEY, expected: bool) {
        let context = &self.focus.context;
        let w = WPARAM(usize::from(vk.0));
        let l = LPARAM(0xc000_0001u32 as i32 as isize);
        unsafe {
            for _ in 0..2 {
                assert_eq!(self.keys.OnTestKeyUp(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
            }
            assert_eq!(self.keys.OnKeyUp(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
            assert!(!self.keys.OnKeyUp(context, w, l).unwrap().as_bool(), "{vk:?}");
        }
    }

    fn press(&self, vk: VIRTUAL_KEY, down: bool, up: bool) {
        self.down(vk, false, down);
        self.up(vk, up);
    }

    fn at(&self, start: usize, highlight: usize) {
        let view = self.focus.view().unwrap();
        assert_eq!((view.page_start, view.highlight), (start, Some(highlight)));
    }
}

const PAGING_PRESETS: [(&str, &str, VIRTUAL_KEY, VIRTUAL_KEY); 3] = [
    ("-", "=", VK_OEM_MINUS, VK_OEM_PLUS),
    (",", ".", VK_OEM_COMMA, VK_OEM_PERIOD),
    ("ArrowLeft", "ArrowRight", VK_LEFT, VK_RIGHT),
];

fn save_paging(store: &ProfileStore, up: Option<&str>, down: Option<&str>) {
    let account = store.snapshot().unwrap().current;
    store.update_profile(account, |data| {
        data.shortcuts.candidate_page_up = up.map(str::to_owned);
        data.shortcuts.candidate_page_down = down.map(str::to_owned);
        Ok(())
    }).unwrap();
    let saved = store.snapshot().unwrap();
    let keys = &saved.account(account).unwrap().data.shortcuts;
    assert_eq!((keys.candidate_page_up.as_deref(), keys.candidate_page_down.as_deref()), (up, down));
}

fn set_visible_page_capacity(window: &Window, capacity: usize) {
    let frame = window.0.borrow().as_ref().unwrap().clone();
    if frame.view.page_size != capacity {
        assert!(frame.available_capacity(capacity));
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.view.page_size == capacity)));
    }
}

#[test]
fn msctf_candidate_paging_presets_route_to_page_heads() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let _layout = TestKeyboardLayout::activate(windows::core::w!("00000409"));
        let host = PagingHost::new(focus, text);
        direct_keyboard(&[], false);

        for (binding_up, binding_down, up, down) in PAGING_PRESETS {
            save_paging(store, Some(binding_up), Some(binding_down));

            let page_both_ways = || {
                set_visible_page_capacity(window, 2);
                let frame = window.0.borrow().as_ref().unwrap().clone();
                assert_eq!(frame.modes.shortcuts.candidate_page_up.as_deref(), Some(binding_up));
                assert_eq!(frame.modes.shortcuts.candidate_page_down.as_deref(), Some(binding_down));
                assert!(frame.view.labels.len() > 2);
                let writes = text.writes.get();
                host.press(VK_PRIOR, false, false);
                host.press(VK_NEXT, false, false);
                host.press(VK_DOWN, true, false);
                host.at(0, 1);
                host.down(down, false, true);
                host.at(2, 2);
                host.down(down, true, true);
                host.at(2, 2);
                host.up(down, true);
                host.press(VK_DOWN, true, false);
                host.press(up, true, true);
                host.at(0, 0);
                assert_eq!(text.writes.get(), writes);
            };

            type_pinyin(focus, "geng");
            page_both_ways();
            host.press(VK_ESCAPE, true, false);

            type_pinyin(focus, "geng'hao");
            direct_keyboard(&[VK_SHIFT], false);
            host.press(VK_DOWN, true, true);
            direct_keyboard(&[], false);
            assert!(focus.view().unwrap().preedit.syllable.is_some());
            page_both_ways();
            host.press(VK_ESCAPE, true, false);
            host.press(VK_ESCAPE, true, false);

            assert!(focus.input(KeyDispatch::ui(UiAction::ToggleRareCharacter), Mode::Key));
            type_pinyin(focus, "jinjin");
            assert_eq!(focus.view().unwrap().preedit.candidates[0].kind, CandidateKind::RareCharacter);
            page_both_ways();
            host.press(VK_ESCAPE, true, false);

            type_pinyin(focus, "ni");
            let first = candidate_index(focus, "你").unwrap();
            assert!(focus.input(InputKey::Engine(KeyEvent::Select(first)), Mode::Key));
            assert_eq!(focus.view().unwrap().preedit.candidates[0].kind, CandidateKind::Association);
            page_both_ways();
            host.press(VK_ESCAPE, true, false);
        }
    })
}

#[test]
fn msctf_candidate_paging_presets_consume_edges_and_fall_back_in_hidden_views() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let _layout = TestKeyboardLayout::activate(windows::core::w!("00000409"));
        let host = PagingHost::new(focus, text);
        let account = store.snapshot().unwrap().current;
        direct_keyboard(&[], false);

        for (binding_up, binding_down, up, down) in PAGING_PRESETS {
            save_paging(store, Some(binding_up), Some(binding_down));
            for (binding, vk, previous) in [(binding_up, up, true), (binding_down, down, false)] {
                let punctuation = match binding {
                    "," => Some("，"),
                    "." => Some("。"),
                    "-" | "=" => Some(binding),
                    _ => None,
                };
                type_pinyin(focus, "geng");
                set_visible_page_capacity(window, 2);
                let view = focus.view().unwrap();
                let last = (view.labels.len() - 1) / 2 * 2;
                let edge = if previous { 0 } else { last };
                for start in (2..=edge).step_by(2) {
                    host.press(down, true, true);
                    host.at(start, start);
                }
                // Holding a key that reached the last page must never leak its fallback.
                if !previous {
                    host.press(up, true, true);
                    host.down(down, false, true);
                    let before = text.value();
                    host.down(down, true, true);
                    host.at(last, last);
                    assert_eq!(text.value(), before);
                    host.up(down, true);
                }
                let before = (focus.view(), text.value(), text.writes.get());
                host.down(vk, false, true);
                host.down(vk, true, true);
                host.up(vk, true);
                assert_eq!((focus.view(), text.value(), text.writes.get()), before);
                host.press(if previous { down } else { up }, true, true);
                let adjacent = if previous { 2 } else { last - 2 };
                host.at(adjacent, adjacent);
                host.press(VK_ESCAPE, true, false);

                // Compare idle, empty-result, and explicitly hidden-while-composing inputs.
                for spelling in ["", "vvvv", "geng"] {
                    let before = text.value();
                    if !spelling.is_empty() {
                        type_pinyin(focus, spelling);
                        let view = focus.view().unwrap();
                        if spelling == "vvvv" { assert!(view.labels.is_empty()); }
                        else { assert!(view.labels.len() > view.page_size); focus.hide(); }
                    }
                    host.press(vk, punctuation.is_some(), false);
                    if let Some(punctuation) = punctuation {
                        assert!(focus.view().is_none());
                        let suffix = if spelling == "geng" { view.labels[0].as_str() } else { spelling };
                        assert_eq!(text.value(), format!("{before}{suffix}{punctuation}"));
                    } else if !spelling.is_empty() {
                        assert_eq!(focus.view().unwrap().preedit.raw, spelling);
                        assert_eq!(text.value(), format!("{before}{spelling}"));
                        host.press(VK_ESCAPE, true, false);
                    } else {
                        assert_eq!(text.value(), before);
                    }
                }

                for western in [false, true] {
                    store.update_profile(account, |data| {
                        data.input.english = true;
                        data.input.western_punctuation = western;
                        Ok(())
                    }).unwrap();
                    let before = text.value();
                    host.press(vk, punctuation.is_some(), false);
                    assert!(focus.session.borrow().as_ref().unwrap().input.modes().0);
                    let expected = if western { punctuation.map(|_| binding) } else { punctuation };
                    assert_eq!(text.value(), format!("{before}{}", expected.unwrap_or("")));
                }
                store.update_profile(account, |data| {
                    data.input.english = false;
                    data.input.western_punctuation = false;
                    Ok(())
                }).unwrap();
            }
        }

        save_paging(store, None, None);
        type_pinyin(focus, "geng");
        host.press(VK_NEXT, false, false);
        host.press(VK_RIGHT, true, false);
        host.at(0, 1);
        host.press(VK_LEFT, true, false);
        host.at(0, 0);
    })
}

#[test]
fn msctf_candidate_paging_presets_respect_tools_and_ordinary_punctuation() -> Result<()> {
    with_profile_host(|focus, text, _, store| {
        let _layout = TestKeyboardLayout::activate(windows::core::w!("00000409"));
        let host = PagingHost::new(focus, text);
        for (binding_up, binding_down, up, down) in PAGING_PRESETS {
            save_paging(store, Some(binding_up), Some(binding_down));
            direct_keyboard(&[], false);
            assert!(focus.input(KeyDispatch::ui(UiAction::Symbols), Mode::Key));
            let panel = || {
                let panel = focus.panel.borrow();
                let panel = panel.as_ref().unwrap();
                assert!(matches!(panel.kind, PanelKind::Symbols(_)));
                (panel.range().start, panel.selection)
            };
            host.press(VK_NEXT, false, false);
            host.press(down, true, true);
            let second = panel();
            assert!(second.0 > 0);
            assert_eq!(second.1, second.0);
            host.press(VK_PRIOR, false, false);
            assert_eq!(panel(), second);
            host.press(down, true, true);
            assert_eq!(panel(), second);
            host.press(up, true, true);
            assert_eq!(panel(), (0, 0));
            host.press(up, true, true);
            assert_eq!(panel(), (0, 0));
            host.press(VK_ESCAPE, true, false);

            if up == VK_LEFT { continue; }
            type_pinyin(focus, "ni");
            assert!(focus.input(InputKey::Engine(KeyEvent::Select(candidate_index(focus, "你").unwrap())), Mode::Key));
            let association = focus.view().unwrap();
            assert_eq!(association.preedit.candidates[0].kind, CandidateKind::Association);
            let last = (association.labels.len() - 1) / association.page_size * association.page_size;
            for start in (association.page_size..=last).step_by(association.page_size) {
                host.press(down, true, true);
                host.at(start, start);
            }
            let before = text.value();
            host.press(down, true, true);
            host.at(last, last);
            assert_eq!(text.value(), before);
            host.press(VK_ESCAPE, true, false);

            for (vk, punctuation) in if up == VK_OEM_MINUS { [(up, "——"), (down, "+")] }
                else { [(up, "《"), (down, "》")] }
            {
                type_pinyin(focus, "geng");
                let first = focus.view().unwrap().labels[0].clone();
                let before = text.value().strip_suffix("geng").unwrap().to_owned();
                direct_keyboard(&[VK_SHIFT], false);
                host.press(vk, true, false);
                assert!(focus.view().is_none());
                assert_eq!(text.value(), format!("{before}{first}{punctuation}"));
                direct_keyboard(&[], false);
            }
            type_pinyin(focus, "geng");
            let before = focus.view();
            for vk in [VK_SUBTRACT, VK_ADD, VK_DECIMAL] { host.press(vk, false, false); }
            assert_eq!(focus.view(), before);
            host.press(VK_ESCAPE, true, false);
        }
    })
}

#[test]
fn msctf_candidate_paging_uses_current_layout_and_excludes_altgr() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let _us = TestKeyboardLayout::activate(windows::core::w!("00000409"));
        let host = PagingHost::new(focus, text);
        save_paging(store, Some("."), Some("-"));
        direct_keyboard(&[], false);
        type_pinyin(focus, "geng");
        set_visible_page_capacity(window, 2);
        host.press(VK_OEM_MINUS, true, true);
        host.at(2, 2);
        host.press(VK_OEM_PERIOD, true, true);
        host.at(0, 0);
        {
            let _fr = TestKeyboardLayout::activate(windows::core::w!("0000040c"));
            host.press(VK_OEM_MINUS, false, false);
            host.press(VK_OEM_6, false, false); // French dead circumflex.
            host.at(0, 0);
            host.press(VK_6, true, true); // The unshifted French digit row produces '-'.
            host.at(2, 2);
            direct_keyboard(&[VK_CONTROL, VK_MENU, VK_RMENU], false);
            host.press(VK_6, false, false);
            host.at(2, 2);
            direct_keyboard(&[], false);
            let before = text.value().strip_suffix("geng").unwrap().to_owned();
            let first = focus.view().unwrap().labels[0].clone();
            host.press(VK_OEM_PERIOD, true, false); // French ';' follows the punctuation path.
            assert_eq!(text.value(), format!("{before}{first}；"));
            assert!(focus.view().is_none());
        }
        type_pinyin(focus, "geng");
        set_visible_page_capacity(window, 2);
        host.press(VK_OEM_MINUS, true, true);
        host.at(2, 2);
        host.press(VK_OEM_PERIOD, true, true);
        host.at(0, 0);
    })
}

#[test]
fn msctf_bundled_english_candidates_commit_without_learning() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let ctx = &focus.context;
        let before = store.snapshot().unwrap();
        direct_keyboard(&[], false);

        for (letters, exact, expected) in [
            (&[VK_N, VK_E, VK_X, VK_T][..], true, "next"),
            (&[VK_N, VK_E, VK_X, VK_X, VK_T][..], false, "nextnext"),
        ] {
            for &key in letters {
                direct_key(&keys, ctx, key, true, true);
            }
            let index = {
                let frame = window.0.borrow();
                let candidates = &frame.as_ref().unwrap().view.preedit.candidates;
                candidates.iter().position(|candidate| {
                    candidate.kind == CandidateKind::English && candidate.text == "next"
                }).expect("English candidate for next")
            };
            assert_eq!(index == 0, exact);

            let select = if exact {
                VK_SPACE
            } else {
                loop {
                    let view = focus.view().unwrap();
                    if index < view.page_start + view.page_size {
                        break VIRTUAL_KEY(VK_1.0 + (index - view.page_start) as u16);
                    }
                    assert!(focus.input(InputKey::PageDown, Mode::Key));
                }
            };
            direct_key(&keys, ctx, select, true, true);
            assert_eq!(text.value(), expected);
            assert!(window.0.borrow().is_none());
            assert_eq!(store.snapshot().unwrap(), before);
        }

        for key in [VK_Y, VK_O, VK_U] {
            direct_key(&keys, ctx, key, true, true);
        }
        let view = focus.view().unwrap();
        assert_eq!(view.preedit.candidates[0].text, "有");
        assert_eq!(view.preedit.candidates[2].kind, CandidateKind::English);
        assert_eq!(view.preedit.candidates[2].text, "you");
        direct_key(&keys, ctx, VK_ESCAPE, true, true);
    })
}

#[test]
fn msctf_capital_direct_host_text_and_boundaries() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let ctx = &focus.context;
        let before = store.snapshot().unwrap();
        let shift = WPARAM(VK_SHIFT.0.into());
        let shift_press = LPARAM(0x2a << 16);
        direct_keyboard(&[VK_SHIFT, VK_LSHIFT], false);
        assert!(!keys.OnTestKeyDown(ctx, shift, shift_press).unwrap().as_bool());
        for _ in 0..2 {
            assert!(keys.OnTestKeyDown(ctx, WPARAM(VK_R.0.into()), LPARAM(0)).unwrap().as_bool());
        }
        assert!(focus.direct_word.borrow().is_none());
        assert!(text.value().is_empty());
        direct_key(&keys, ctx, VK_R, true, true);
        direct_keyboard(&[], false);
        assert!(!keys.OnTestKeyUp(ctx, shift, LPARAM(shift_press.0 | (1 << 30))).unwrap().as_bool());
        assert!(!keys.OnKeyUp(ctx, shift, LPARAM(shift_press.0 | (1 << 30))).unwrap().as_bool());
        direct_key(&keys, ctx, VK_U, true, true);
        direct_keyboard(&[VK_SHIFT], false);
        direct_key(&keys, ctx, VK_S, true, true);
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_T, true, true);
        direct_key(&keys, ctx, VK_SPACE, true, true);
        assert!(focus.direct_word.borrow().is_none());
        assert_eq!(text.value(), "RuSt ");
        assert_eq!(text.writes.get(), 5);
        direct_key(&keys, ctx, VK_N, true, true);
        assert_eq!(focus.view().unwrap().preedit.raw, "n");
        direct_key(&keys, ctx, VK_ESCAPE, true, true);
        let writes_after_space = text.writes.get();

        direct_keyboard(&[], true);
        direct_key(&keys, ctx, VK_I, true, true);
        direct_keyboard(&[VK_SHIFT], true);
        direct_key(&keys, ctx, VK_M, true, true);
        direct_keyboard(&[], true);
        direct_key(&keys, ctx, VK_E, true, true);
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_OEM_COMMA, true, true);
        assert_eq!(text.value(), "RuSt ImE,");
        assert_eq!(text.writes.get(), writes_after_space + 4);
        assert!(window.0.borrow().is_none());
        assert!(!focus.session.borrow().as_ref().unwrap().input.modes().0);
        assert_eq!(store.snapshot().unwrap(), before);

        direct_key(&keys, ctx, VK_N, true, true);
        direct_keyboard(&[VK_SHIFT], false);
        direct_key(&keys, ctx, VK_I, true, true);
        assert_eq!(focus.view().unwrap().preedit.raw, "nI");
        assert!(focus.direct_word.borrow().is_none());
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_RETURN, true, true);
        assert_eq!(text.value(), "RuSt ImE,nI");

        text.host_select(1, 1);
        direct_keyboard(&[VK_SHIFT], false);
        direct_key(&keys, ctx, VK_A, true, true);
        assert_eq!(focus.view().unwrap().preedit.raw, "A");
        assert!(focus.direct_word.borrow().is_none());
        direct_keyboard(&[], false);
    })
}

#[test]
fn msctf_capital_direct_dismisses_association_on_actual_key() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let ctx = &focus.context;
        let id = store.snapshot().unwrap().current;
        for (word, pinyin) in [("你", "ni"), ("你好吗", "ni hao ma")] {
            store.add_user_word(id, UserWord { manual_weight: false, word: Word::new(word, word, pinyin).unwrap(), weight: 100 }).unwrap();
        }
        type_pinyin(focus, "ni");
        assert!(focus.input(InputKey::Engine(KeyEvent::Select(candidate_index(focus, "你").unwrap())), Mode::Key));
        let suggestions = focus.view().unwrap();
        let writes = text.writes.get();
        let before = store.snapshot().unwrap();

        direct_keyboard(&[VK_SHIFT], false);
        assert!(keys.OnTestKeyDown(ctx, WPARAM(VK_A.0.into()), LPARAM(0)).unwrap().as_bool());
        assert_eq!(focus.view().unwrap(), suggestions);
        direct_key(&keys, ctx, VK_A, true, true);
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_B, true, true);
        assert_eq!(text.value(), "你Ab");
        assert_eq!(text.writes.get(), writes + 2);
        assert!(focus.view().is_none());
        assert!(window.0.borrow().is_none());
        assert_eq!(store.snapshot().unwrap(), before);
    })
}

#[test]
fn msctf_capital_direct_backspace_caret_and_shortcuts() -> Result<()> {
    with_profile_host(|focus, text, _, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let ctx = &focus.context;
        let shift = WPARAM(VK_SHIFT.0.into());
        let shift_press = LPARAM(0x2a << 16);
        let start = || {
            direct_keyboard(&[VK_SHIFT], false);
            direct_key(&keys, ctx, VK_A, true, true);
            direct_keyboard(&[], false);
        };
        start();
        direct_key(&keys, ctx, VK_B, true, true);
        direct_key(&keys, ctx, VK_BACK, true, true);
        assert_eq!(text.value(), "A");
        direct_key(&keys, ctx, VK_C, true, true);
        assert_eq!(text.value(), "Ac");
        direct_key(&keys, ctx, VK_BACK, true, true);
        direct_key(&keys, ctx, VK_BACK, true, true);
        assert!(text.value().is_empty());
        direct_key(&keys, ctx, VK_N, true, true);
        direct_key(&keys, ctx, VK_ESCAPE, true, true);

        start();
        assert!(!keys.OnTestKeyDown(ctx, WPARAM(VK_HOME.0.into()), LPARAM(0)).unwrap().as_bool());
        assert!(focus.direct_word.borrow().is_none());
        text.host_select(0, 0);
        direct_key(&keys, ctx, VK_N, true, true);
        direct_key(&keys, ctx, VK_ESCAPE, true, true);

        start();
        text.host_select(0, 1);
        direct_key(&keys, ctx, VK_N, true, true);
        direct_key(&keys, ctx, VK_ESCAPE, true, true);
        text.host_replace(0, text.value().len() as i32, "");

        start();
        direct_keyboard(&[VK_CONTROL, VK_SHIFT], false);
        assert!(!keys.OnTestKeyDown(ctx, WPARAM(VK_Z.0.into()), LPARAM(0)).unwrap().as_bool());
        assert!(focus.direct_word.borrow().is_none());
        text.host_replace(0, 1, "");
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_N, true, true);
        assert_eq!(focus.view().unwrap().preedit.raw, "n");
        direct_key(&keys, ctx, VK_ESCAPE, true, true);
        start();
        direct_keyboard(&[VK_SHIFT, VK_LSHIFT], false);
        assert!(!keys.OnTestKeyDown(ctx, shift, shift_press).unwrap().as_bool());
        direct_keyboard(&[], false);
        assert!(keys.OnTestKeyUp(ctx, shift, LPARAM(shift_press.0 | (1 << 30))).unwrap().as_bool());
        assert!(focus.direct_word.borrow().is_some());
        assert!(keys.OnKeyUp(ctx, shift, LPARAM(shift_press.0 | (1 << 30))).unwrap().as_bool());
        assert!(focus.session.borrow().as_ref().unwrap().input.modes().0);
        assert!(focus.direct_word.borrow().is_none());
        direct_key(&keys, ctx, VK_N, false, false);

        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.shortcuts.toggle_language = Some("Ctrl + G".into());
            Ok(())
        }).unwrap();
        direct_keyboard(&[VK_CONTROL], false);
        direct_key(&keys, ctx, VK_G, true, true);
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_N, true, true);
    })
}

#[test]
fn msctf_capital_direct_privacy_scope_focus_and_account() -> Result<()> {
    with_profile_host_in_thread(|focus, text, _, store, tid| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let ctx = &focus.context;
        let (other, other_text) = document(&owner.manager, tid).unwrap();
        let next = other.GetTop().unwrap();
        let original = owner.manager.GetFocus().unwrap();
        let documents: ITfThreadMgrEventSink = keys.cast().unwrap();
        let second = store.create_account("Direct 2").unwrap();

        for scope in [IS_PASSWORD, IS_PRIVATE] {
            text.scope.set(Some(scope));
            direct_keyboard(&[VK_SHIFT], false);
            direct_key(&keys, ctx, VK_A, false, false);
            assert!(focus.direct_word.borrow().is_none());
            assert_eq!(text.writes.get(), 0);
        }
        text.scope.set(Some(IS_DEFAULT));
        direct_key(&keys, ctx, VK_A, true, true);
        text.scope.set(Some(IS_PASSWORD));
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_N, false, false);
        assert!(focus.direct_word.borrow().is_none());
        text.scope.set(Some(IS_DEFAULT));
        direct_key(&keys, ctx, VK_N, true, true);
        direct_key(&keys, ctx, VK_ESCAPE, true, true);

        text.host_replace(0, 1, "");
        direct_keyboard(&[VK_SHIFT], false);
        direct_key(&keys, ctx, VK_A, true, true);
        store.switch_account(second).unwrap();
        direct_keyboard(&[], false);
        direct_key(&keys, ctx, VK_N, true, true);
        assert_eq!(focus.session.borrow().as_ref().unwrap().account, second);
        direct_key(&keys, ctx, VK_ESCAPE, true, true);

        text.host_replace(0, 1, "");
        direct_keyboard(&[], true);
        direct_key(&keys, ctx, VK_A, true, true);
        owner.manager.SetFocus(&other).unwrap();
        documents.OnSetFocus(&other, &original).unwrap();
        assert!(focus.direct_word.borrow().is_none());
        direct_keyboard(&[], false);
        direct_key(&keys, &next, VK_N, true, true);
        assert_eq!(other_text.value(), "n");
        owner.manager.SetFocus(&original).unwrap();
        documents.OnSetFocus(&original, &other).unwrap();
        direct_key(&keys, ctx, VK_N, true, true);
        assert_eq!(text.value(), "An");
        direct_key(&keys, ctx, VK_ESCAPE, true, true);
        other.Pop(TF_POPF_ALL).unwrap();
    })
}

#[test]
fn msctf_account_words_and_commit_stay_bound_until_the_composition_ends() -> Result<()> {
    with_profile_host(|focus, text, _, store| {
        let first = store.snapshot().unwrap().current;
        let second = store.create_account("第二账号").unwrap();
        for (id, word) in [(first, "霓昊"), (second, "妮灏")] {
            store.add_user_word(id, UserWord { manual_weight: false, word: Word::new(word, word, "ni hao").unwrap(), weight: 50 }).unwrap();
            store.update_profile(id, |data| {
                data.frequencies.insert(word.into(), 5_000);
                Ok(())
            }).unwrap();
        }
        type_pinyin(focus, "nihao");
        assert_eq!(candidate_index(focus, "霓昊"), Some(0));
        assert_eq!(candidate_index(focus, "妮灏"), None);

        store.switch_account(second).unwrap();
        let space = InputKey::Engine(KeyEvent::Space);
        for _ in 0..2 {
            assert!(focus.input(space.clone(), Mode::Probe));
        }
        assert_eq!(text.value(), "nihao");
        assert_eq!(store.snapshot().unwrap().account(first).unwrap().data.frequencies["霓昊"], 5_000);
        assert!(focus.input(space, Mode::Key));
        assert_eq!(text.value(), "霓昊");
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.account(first).unwrap().data.frequencies["霓昊"], 5_001);
        assert!(!snapshot.account(second).unwrap().data.frequencies.contains_key("霓昊"));

        let temporary = Word::new("霓皓", "霓皓", "ni hao").unwrap();
        store.observe_temporary_word(second, temporary.clone()).unwrap();
        store.update_profile(second, |data| {
            data.frequencies.insert(temporary.simplified.clone(), 10_000);
            data.appearance.candidate_limit = 3;
            Ok(())
        }).unwrap();
        type_pinyin(focus, "nihao");
        assert_eq!(focus.view().unwrap().page_size, 3);
        assert_eq!(candidate_index(focus, "妮灏"), Some(0));
        assert_eq!(candidate_index(focus, "霓昊"), None);
        assert_eq!(candidate_index(focus, "霓皓"), None);
        store.confirm_temporary_word(second, "霓皓", "ni hao", None, 80).unwrap();
        assert_eq!(candidate_index(focus, "霓皓"), None);
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        type_pinyin(focus, "nihao");
        assert_eq!(candidate_index(focus, "霓皓"), Some(0));
    })
}

#[test]
fn msctf_syllable_keys_and_versioned_page_clicks_commit_once() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let keys = focus.owner.upgrade().unwrap().subscribe().unwrap();
        let context = &focus.context;
        let frame = || window.0.borrow().as_ref().unwrap().clone();
        let down = |vk: VIRTUAL_KEY, shift, repeat, handled| {
            let mut state = [0; 256];
            if shift { state[VK_SHIFT.0 as usize] = 0x80; }
            SetKeyboardState(&state).unwrap();
            let w = WPARAM(usize::from(vk.0));
            let l = LPARAM(if repeat { 1 << 30 } else { 0 });
            let before = focus.view();
            let writes = text.writes.get();
            for _ in 0..2 {
                assert_eq!(keys.OnTestKeyDown(context, w, l).unwrap().as_bool(), handled, "{vk:?}");
                assert_eq!(focus.view(), before);
                assert_eq!(text.writes.get(), writes);
            }
            assert_eq!(keys.OnKeyDown(context, w, l).unwrap().as_bool(), handled, "{vk:?}");
            SetKeyboardState(&[0; 256]).unwrap();
        };
        let up = |vk: VIRTUAL_KEY| {
            let w = WPARAM(usize::from(vk.0));
            let l = LPARAM(0xc000_0000u32 as i32 as isize);
            assert!(keys.OnTestKeyUp(context, w, l).unwrap().as_bool());
            assert!(keys.OnTestKeyUp(context, w, l).unwrap().as_bool());
            assert!(keys.OnKeyUp(context, w, l).unwrap().as_bool());
            assert!(!keys.OnKeyUp(context, w, l).unwrap().as_bool());
        };
        // Make the selected phrase learnable and able to produce an association.
        down(VK_ESCAPE, false, false, false);
        let engine = pinyin_engine::Engine::from_tsv(
            "ni hao\t你好\t你好\t100\n\
             ni hao ma\t拟好吗\t擬好嗎\t80\n\
             ni\t你\t你\t100\n\
             ni\t尼\t尼\t90\n\
             ni\t拟\t擬\t80\n\
             hao\t好\t好\t100\n\
             hao\t号\t號\t90",
        ).unwrap();
        focus.session.borrow_mut().as_mut().unwrap().input.replace_engine(engine);
        let before = store.snapshot().unwrap();
        type_pinyin(focus, "ni");
        down(VK_DOWN, true, false, false);
        down(VK_ESCAPE, false, false, true);
        type_pinyin(focus, "ni'hao");
        let whole = frame();
        focus.hide();
        down(VK_DOWN, true, false, false);
        focus.layout(false);
        assert!(pump_until(|| window.0.borrow().is_some()));
        down(VK_DOWN, true, false, true);
        let syllable = frame();
        assert!(syllable.view.preedit.syllable.is_some());
        assert!(!whole.action(UiAction::ToggleSyllable));
        down(VK_DOWN, true, true, true);
        assert_eq!(frame().version(), syllable.version());
        up(VK_DOWN);
        assert!(syllable.available_capacity(2));
        assert!(pump_until(|| frame().view.page_size == 2));
        down(VK_NEXT, false, false, true);
        let second_page = frame();
        assert_eq!(second_page.view.highlight, Some(2));
        down(VK_NEXT, false, true, true);
        assert_eq!(frame().version(), second_page.version());
        up(VK_NEXT);

        let first = second_page.view.labels[2].clone();
        assert_eq!(first, "拟");
        let writes = text.writes.get();
        let ends = text.composition_ends.get();
        down(VK_1, false, false, true);
        let next = frame();
        assert_eq!(next.view.preedit.raw, "ni'hao");
        assert_eq!(next.view.preedit.display_text(), format!("{first}hao"));
        assert_eq!(text.value(), next.view.preedit.display_text());
        assert_eq!((next.view.page_start, next.view.highlight), (0, Some(0)));
        assert!(focus.composition.borrow().is_some());
        assert_eq!(text.writes.get(), writes + 1);
        assert_eq!(text.composition_ends.get(), ends);
        assert_eq!(store.snapshot().unwrap(), before);
        assert!(!second_page.select(2));
        assert!(!second_page.action(UiAction::ToggleSyllable));
        down(VK_1, false, true, true);
        up(VK_1);
        assert_eq!(frame().version(), next.version());
        assert_eq!(text.writes.get(), writes + 1);

        down(VK_BACK, false, false, true);
        assert_eq!(text.value(), "ni'hao");
        let first_page = frame();
        assert_eq!(first_page.view.highlight, Some(0));
        assert!(first_page.action(UiAction::PageDown));
        assert!(pump_until(|| frame().view.page_start == 2));
        let mouse_page = frame();
        assert!(mouse_page.select(2));
        assert!(pump_until(|| frame().view.preedit.display_text() == format!("{first}hao")));
        assert!(!mouse_page.select(2));
        assert_eq!(store.snapshot().unwrap(), before);
        let chosen = format!("{first}{}", frame().view.labels[0]);
        let writes = text.writes.get();
        down(VK_SPACE, false, false, true);
        assert_eq!(text.value(), chosen);
        assert!(focus.composition.borrow().is_none());
        assert_eq!(text.composition_ends.get(), ends + 1);
        assert_eq!(text.writes.get(), writes + 1);
        let after = store.snapshot().unwrap();
        let data = &after.account(after.current).unwrap().data;
        assert_eq!(data.frequencies.get(&chosen), Some(&1));
        let temporary = data.temporary_words.iter().find(|item| item.word.simplified == chosen).unwrap();
        assert_eq!(temporary.word.pinyin, "ni hao");
        assert_eq!(temporary.observations, 1);
        let suggestions = focus.view();
        assert!(suggestions.as_ref().is_some_and(|view| view.preedit.candidates.iter()
            .any(|candidate| candidate.kind == CandidateKind::Association)));
        down(VK_SPACE, false, true, true);
        up(VK_SPACE);
        assert_eq!(focus.view(), suggestions);
        assert_eq!(store.snapshot().unwrap(), after);
        assert_eq!(text.writes.get(), writes + 1);
    })
}

#[test]
fn msctf_syllable_raw_cancel_language_and_rejected_host_write() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let keys = focus.owner.upgrade().unwrap().subscribe().unwrap();
        let frame = || window.0.borrow().as_ref().unwrap().clone();
        let key = |event| focus.input(InputKey::Engine(event), Mode::Key);
        let before = store.snapshot().unwrap();
        let draft = || {
            type_pinyin(focus, "Ni'Hao");
            let whole = frame();
            assert!(whole.action(UiAction::ToggleSyllable));
            assert!(pump_until(|| frame().view.preedit.syllable.is_some()));
            let syllable = frame();
            let index = candidate_index(focus, "你").unwrap();
            assert!(syllable.select(index));
            assert!(pump_until(|| text.value().ends_with("你Hao")));
            assert_eq!(frame().view.preedit.raw, "Ni'Hao");
            assert!(!whole.action(UiAction::CommitRaw));
        };
        draft();
        assert!(key(KeyEvent::Escape));
        assert_eq!(text.value(), "Ni'Hao");
        assert!(frame().view.preedit.syllable.is_none());
        assert_eq!(frame().view.page_start, 0);
        assert!(key(KeyEvent::Escape));
        assert_eq!(text.value(), "");
        draft();
        let writes = text.writes.get();
        assert!(key(KeyEvent::Enter));
        assert_eq!(text.value(), "Ni'Hao");
        assert_eq!(text.writes.get(), writes + 1);
        assert!(focus.view().is_none());

        draft();
        let writes = text.writes.get();
        let native = crate::candidate_window::CandidateWindow::new();
        native.show(frame());
        assert!(native.native_click(UiAction::CommitRaw));
        assert!(pump_until(|| text.value() == "Ni'HaoNi'Hao"));
        assert_eq!(text.writes.get(), writes + 1);
        assert!(focus.view().is_none());
        draft();
        assert!(focus.input(KeyDispatch::ui(UiAction::ToggleLanguage), Mode::Key));
        let original = "Ni'HaoNi'HaoNi'Hao";
        assert_eq!(text.value(), original);
        assert!(focus.session.borrow().as_ref().unwrap().input.modes().0);
        SetKeyboardState(&[0; 256]).unwrap();
        for vk in [VK_A, VK_1, VK_SPACE, VK_RETURN, VK_LEFT] {
            let w = WPARAM(usize::from(vk.0));
            assert!(!keys.OnTestKeyDown(&focus.context, w, LPARAM(0)).unwrap().as_bool());
            assert!(!keys.OnKeyDown(&focus.context, w, LPARAM(0)).unwrap().as_bool());
        }
        assert!(focus.input(KeyDispatch::ui(UiAction::ToggleLanguage), Mode::Key));

        draft();
        let rejected = text.rejected_writes.get();
        text.reject_next_write.set(true);
        assert!(!key(KeyEvent::Space));
        assert_eq!(text.rejected_writes.get(), rejected + 1);
        assert!(pump_until(|| text.value() == original), "host retained {:?}", text.value());
        assert!(focus.view().is_none());
        assert!(focus.composition.borrow().is_none());
        assert_eq!(store.snapshot().unwrap(), before);

        draft();
        text.reject_next_write.set(true);
        assert!(!focus.input(KeyDispatch::ui(UiAction::ToggleLanguage), Mode::Key));
        assert!(!focus.session.borrow().as_ref().unwrap().input.modes().0);
        assert!(pump_until(|| text.value() == original));
        type_pinyin(focus, "vvvvvvvv");
        assert!(frame().view.labels.is_empty());
        assert!(frame().action(UiAction::CommitRaw));
        assert!(pump_until(|| text.value() == format!("{original}vvvvvvvv")));
        assert_eq!(store.snapshot().unwrap(), before);
    })
}

#[test]
fn msctf_syllable_focus_change_discards_draft_and_queued_selection() -> Result<()> {
    with_profile_host_in_thread(|focus, text, window, store, thread_client| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let before = store.snapshot().unwrap();
        let (second, other) = document(&owner.manager, thread_client).unwrap();
        type_pinyin(focus, "ni'hao");
        let whole = window.0.borrow().as_ref().unwrap().clone();
        assert!(whole.action(UiAction::ToggleSyllable));
        assert!(pump_until(|| focus.view().unwrap().preedit.syllable.is_some()));
        let keys = owner.subscribe().unwrap();
        SetKeyboardState(&[0; 256]).unwrap();
        let digit = WPARAM(usize::from(VK_1.0));
        assert!(keys.OnKeyDown(&focus.context, digit, LPARAM(0)).unwrap().as_bool());
        assert!(focus.holds_key(VK_1));
        let next = window.0.borrow().as_ref().unwrap().clone();
        assert_ne!(next.view.preedit.raw, next.view.preedit.display_text());
        text.defer.set(true);
        assert!(next.select(0));
        assert!(pump_until(|| text.pending.get().is_some()));
        owner.manager.SetFocus(&second).unwrap();
        owner.set_context(Some(second.GetTop().unwrap()));
        assert!(!focus.holds_key(VK_1));
        assert!(!next.select(0));
        text.defer.set(false);
        text.grant(text.pending.take().unwrap()).unwrap().ok().unwrap();
        assert!(pump_until(|| text.value().is_empty()));
        assert_eq!(other.value(), "");
        assert_eq!(other.writes.get(), 0);
        assert_eq!(store.snapshot().unwrap(), before);
    })
}

#[test]
fn msctf_rejected_commit_does_not_record_learning_or_a_temporary_word() -> Result<()> {
    with_profile_host(|focus, text, _, store| {
        let account = store.snapshot().unwrap().current;
        let next_account = store.create_account("后来切换的账号").unwrap();
        let phrase = "你好中国";
        let spelling = "nihaozhongguo";
        let draft = || {
            type_pinyin(focus, spelling);
            for ch in ["你", "好", "中"] {
                let index = candidate_index(focus, ch).unwrap();
                assert!(focus.input(InputKey::Engine(KeyEvent::Select(index)), Mode::Key));
            }
            InputKey::Engine(KeyEvent::Select(candidate_index(focus, "国").unwrap()))
        };
        let finish = draft();
        let pending = text.value();
        let before = store.snapshot().unwrap();
        assert!(focus.input(finish.clone(), Mode::Probe));
        text.reject_write.set(true);
        assert!(!focus.input(finish.clone(), Mode::Key));
        // The host rejects both the commit and the draft cleanup during reset.
        assert_eq!(text.rejected_writes.get(), 2);
        assert_eq!(text.value(), pending);
        assert_eq!(store.snapshot().unwrap(), before);

        text.reject_write.set(false);
        assert!(!focus.input(finish.clone(), Mode::Key));
        assert_eq!(store.snapshot().unwrap(), before);
        let finish = draft();
        store.switch_account(next_account).unwrap();
        assert!(focus.input(finish, Mode::Key));
        assert!(text.value().ends_with(phrase));
        let after = store.snapshot().unwrap();
        let data = &after.account(account).unwrap().data;
        assert_eq!(data.frequencies[phrase], 1);
        assert_eq!(data.temporary_words.len(), 1);
        assert_eq!(data.temporary_words[0].word.simplified, phrase);
        assert_eq!(data.temporary_words[0].observations, 1);
        let next_data = &after.account(next_account).unwrap().data;
        assert!(next_data.frequencies.is_empty() && next_data.temporary_words.is_empty());
    })
}

#[test]
fn msctf_rare_shortcut_and_candidate_reading_follow_the_account() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.input.english = true;
            Ok(())
        }).unwrap();
        let mut default_keys = [0; 256];
        default_keys[VK_CONTROL.0 as usize] = 0x80;
        let default = |repeat| KeyDispatch::key_down(VK_R, 0, &default_keys, true, repeat).unwrap();
        assert!(focus.input(default(false), Mode::Probe));
        assert!(focus.view().is_none());
        assert_eq!(text.writes.get(), 0);
        assert!(focus.input(default(false), Mode::Key));
        assert!(focus.input(default(true), Mode::Key));
        assert!(focus.view().unwrap().rare_active);
        assert!(focus.view().unwrap().preedit.raw.is_empty());
        for event in [KeyEvent::Backspace, KeyEvent::Enter, KeyEvent::Space, KeyEvent::Escape] {
            assert!(focus.input(InputKey::Engine(event), Mode::Probe));
        }
        type_pinyin(focus, "shui shui shui");
        assert_eq!(focus.view().unwrap().preedit.raw, "shui shui shui");
        let writes = text.writes.get();
        assert!(focus.input(InputKey::Digit(9), Mode::Probe));
        assert!(focus.input(InputKey::Digit(9), Mode::Key));
        assert_eq!(text.writes.get(), writes);
        let frame = window.0.take().unwrap();
        let index = frame.view.preedit.candidates.iter().position(|candidate| candidate.text == "淼").unwrap();
        assert_eq!(frame.view.preedit.candidates[index].kind, CandidateKind::RareCharacter);
        assert_eq!(frame.view.labels[index], "淼 [miao]");
        let before = store.snapshot().unwrap();
        let writes = text.writes.get();
        assert!(frame.select(index));
        assert!(!frame.select(index));
        assert!(pump_until(|| text.writes.get() > writes));
        assert_eq!(text.value(), "淼");
        assert_eq!(text.writes.get(), writes + 1);
        assert!(focus.view().is_none());
        assert_eq!(store.snapshot().unwrap(), before);
        assert!(!focus.input(InputKey::Engine(KeyEvent::Char('a')), Mode::Probe));

        store.update_profile(account, |data| {
            data.shortcuts.rare_character = Some("Alt + Shift + 7".into());
            Ok(())
        }).unwrap();
        let mut rebound_keys = [0; 256];
        rebound_keys[VK_SHIFT.0 as usize] = 0x80;
        let rebound = || KeyDispatch::key_down(VK_7, 0, &rebound_keys, true, false).unwrap();
        assert!(!focus.input(default(false), Mode::Probe));
        assert!(!focus.input(default(false), Mode::Key));
        assert!(focus.input(rebound(), Mode::Probe));
        assert!(focus.input(rebound(), Mode::Key));
        assert!(focus.view().unwrap().rare_active);
        store.update_profile(account, |data| {
            data.shortcuts.rare_character = None;
            Ok(())
        }).unwrap();
        assert!(focus.input(rebound(), Mode::Key));
        assert!(focus.view().is_none());
        assert!(!focus.input(rebound(), Mode::Probe));
        assert!(!focus.input(rebound(), Mode::Key));
        assert!(!focus.input(default(false), Mode::Key));
    })
}

#[test]
fn msctf_frame_page_limits_keep_clicks_and_digits_in_sync() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let id = store.snapshot().unwrap().current;
        for word in ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬"] {
            store.add_user_word(id, UserWord { manual_weight: false, word: Word::new(word, word, "zz").unwrap(), weight: 50 }).unwrap();
        }
        type_pinyin(focus, "zz");
        let original = window.0.take().unwrap();
        assert!(original.view.labels.len() > 9);
        assert!(original.available_capacity(3));
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.view.page_size == 3)));
        assert!(!original.action(UiAction::Select(0)));
        let first_page = window.0.take().unwrap();
        assert_eq!(first_page.view.labels, original.view.labels);
        assert!(first_page.action(UiAction::PageDown));
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.view.page_start == 3)));
        let frame = window.0.take().unwrap();
        let expected = frame.view.labels[3].clone();
        assert!(focus.input(InputKey::Digit(1), Mode::Key));
        assert_eq!(text.value(), expected);
        assert!(!frame.action(UiAction::Select(3)));
        type_pinyin(focus, "zz");
        assert!(focus.input(InputKey::PageDown, Mode::Key));
        let frame = window.0.take().unwrap();
        let second = frame.view.labels[frame.view.page_start + 1].clone();
        let writes = text.writes.get();
        assert!(frame.action(UiAction::Select(frame.view.page_start + 1)));
        assert!(pump_until(|| text.writes.get() > writes));
        assert_eq!(text.value(), expected + &second);
        assert_eq!(text.writes.get(), writes + 1);
    })
}

#[test]
fn msctf_candidate_frame_labels_only_corrected_spelling() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.input.correction = true;
            Ok(())
        }).unwrap();

        type_pinyin(focus, "nihoa");
        let index = candidate_index(focus, "你好").unwrap();
        let frame = window.0.take().unwrap();
        assert_eq!(frame.corrections[index].as_deref(), Some("ni hao"));
        assert_eq!(text.value(), "nihoa");
        assert!(focus.input(InputKey::Engine(KeyEvent::Enter), Mode::Key));
        assert_eq!(text.value(), "nihoa");
        assert!(!frame.select(index));

        type_pinyin(focus, "nihao");
        let index = candidate_index(focus, "你好").unwrap();
        let frame = window.0.take().unwrap();
        assert_eq!(frame.corrections[index], None);
        assert!(frame.select(index));
        assert!(pump_until(|| text.value() == "nihoa你好"));
    })
}

#[test]
fn msctf_appearance_refresh_and_google_import_use_the_current_account() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let id = store.snapshot().unwrap().current;
        let other = store.create_account("另一个账号").unwrap();
        let word = "妮昊霓";
        store.update_profile(id, |data| {
            data.frequencies.insert(word.into(), 5000);
            Ok(())
        }).unwrap();
        type_pinyin(focus, "nihao");
        assert!(focus.input(InputKey::Right, Mode::Key));
        let before = focus.view().unwrap();
        let import = store.preview_google_pinyin_import(id, format!("{word}\t800\tni hao\n").as_bytes()).unwrap();
        assert_eq!(store.confirm_google_pinyin_import(&import).unwrap().added, 1);
        store.update_profile(id, |data| {
            data.appearance.theme = pinyin_profiles::Theme::Dark;
            data.input.traditional = true;
            Ok(())
        }).unwrap();
        let frame = window.0.borrow().as_ref().unwrap().clone();
        frame.refresh();
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.appearance.theme == pinyin_profiles::Theme::Dark)));
        assert_eq!(focus.view().unwrap(), before);
        assert!(!window.0.borrow().as_ref().unwrap().modes.traditional);
        assert_eq!(text.value(), "nihao");
        assert!(candidate_index(focus, word).is_none());
        assert!(store.snapshot().unwrap().account(other).unwrap().data.user_words.is_empty());
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        type_pinyin(focus, "nihao");
        assert!(window.0.borrow().as_ref().unwrap().modes.traditional);
        assert_eq!(candidate_index(focus, word), Some(0));
    })
}

#[test]
fn msctf_association_stays_selectable_until_the_next_composition() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let id = store.snapshot().unwrap().current;
        for (word, pinyin) in [("你", "ni"), ("你好吗", "ni hao ma")] {
            store.add_user_word(id, UserWord { manual_weight: false, word: Word::new(word, word, pinyin).unwrap(), weight: 100 }).unwrap();
        }
        type_pinyin(focus, "ni");
        let index = candidate_index(focus, "你").unwrap();
        assert!(focus.input(InputKey::Engine(KeyEvent::Select(index)), Mode::Key));
        assert_eq!(text.value(), "你");
        let frame = window.0.borrow().as_ref().unwrap().clone();
        let index = candidate_index(focus, "好").unwrap();
        assert_eq!(frame.view.preedit.candidates[index].kind, CandidateKind::Association);

        let word = "妮昊霓";
        let import = store.preview_google_pinyin_import(id, format!("{word}\t800\tni hao\n").as_bytes()).unwrap();
        assert_eq!(store.confirm_google_pinyin_import(&import).unwrap().added, 1);
        store.update_profile(id, |data| {
            data.input.traditional = true;
            data.frequencies.insert(word.into(), 5_000);
            Ok(())
        }).unwrap();

        assert!(focus.input(InputKey::Engine(KeyEvent::Char('n')), Mode::Probe));
        assert_eq!(focus.view().unwrap(), frame.view);
        let writes = text.writes.get();
        assert!(frame.select(index));
        assert!(pump_until(|| text.value() == "你好"));
        assert_eq!(text.writes.get(), writes + 1);
        assert!(!frame.select(index));
        assert!(focus.session.borrow().as_ref().unwrap().input.associating());

        type_pinyin(focus, "nihao");
        assert!(window.0.borrow().as_ref().unwrap().modes.traditional);
        assert_eq!(candidate_index(focus, word), Some(0));
    })
}

#[test]
fn msctf_candidate_window_hwnd_freezes_and_rejects_an_expired_click() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        save_paging(store, Some("ArrowRight"), Some("ArrowLeft"));
        assert!(focus.input(KeyDispatch::ui(UiAction::ToggleRareCharacter), Mode::Key));
        type_pinyin(focus, "shui shui shui");
        let frame = window.0.take().unwrap();
        let mut writes_after_edit = 0;
        crate::candidate_window::tests::exercise_hwnd(frame, || {
            assert!(focus.input(InputKey::Engine(KeyEvent::Backspace), Mode::Key));
            writes_after_edit = text.writes.get();
            window.0.take().unwrap()
        });
        assert_eq!(text.writes.get(), writes_after_edit);
        assert_eq!(text.value(), "shui shui shu");
    })
}

#[test]
fn msctf_candidate_window_pages_through_the_builtin_lexicon() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.appearance.candidate_limit = 9;
            data.input.learning = false;
            data.input.associations = false;
            Ok(())
        }).unwrap();
        let native = crate::candidate_window::CandidateWindow::new();
        let key = |vk| focus.input(KeyDispatch::key_down(vk, 0, &[0; 256], false, false).unwrap(), Mode::Key);
        let frame_at = |start| {
            assert!(
                pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.view.page_start == start)),
                "expected page start {start}, got {:?}",
                window.0.borrow().as_ref().map(|f| (&f.view.preedit.raw, f.view.page_start, f.view.page_size)),
            );
            let frame = window.0.borrow().as_ref().unwrap().clone();
            assert_eq!(frame.view.page_size, 9);
            assert_eq!(frame.view.highlight, Some(start));
            native.show(frame.clone());
            assert!(native.has_native_scene());
            frame
        };

        type_pinyin(focus, "geng");
        let first = frame_at(0);
        let labels = first.view.labels;
        assert_eq!(labels.iter().collect::<std::collections::HashSet<_>>().len(), labels.len());
        let exact_count = first.view.preedit.candidates.iter()
            .filter(|candidate| candidate.entry.pinyin == "geng").count();
        assert_eq!(exact_count, 20);
        assert!(first.view.preedit.candidates.iter().take(exact_count)
            .all(|candidate| candidate.entry.pinyin == "geng"));
        let last_page = (labels.len() - 1) / 9 * 9;
        assert!(key(VK_PRIOR));
        assert!(!native.native_click(UiAction::PageUp));

        assert!(key(VK_NEXT));
        assert_eq!(frame_at(9).view.labels, labels);
        assert!(native.native_click(UiAction::PageDown));
        assert_eq!(frame_at(18).view.labels, labels);
        for start in (27..=last_page).step_by(9) {
            assert!(key(VK_NEXT));
            assert_eq!(frame_at(start).view.labels, labels);
        }
        assert!(key(VK_NEXT));
        if labels.len() - last_page < 9 {
            assert!(!key(VK_9));
        }
        frame_at(last_page);
        assert!(!native.native_click(UiAction::PageDown));
        assert!(!native.native_click(UiAction::Select(9)));
        assert!(!native.native_click(UiAction::Select(labels.len())));

        assert!(native.native_click(UiAction::PageUp));
        frame_at(last_page - 9);
        for start in (0..last_page - 9).step_by(9).rev() {
            assert!(key(VK_PRIOR));
            frame_at(start);
        }
        assert!(key(VK_NEXT));
        assert!(key(VK_NEXT));
        frame_at(18);
        assert!(key(VK_BACK));
        assert_eq!(frame_at(0).view.preedit.raw, "gen");
        type_pinyin(focus, "g");
        assert_eq!(frame_at(0).view.labels, labels);

        assert!(key(VK_NEXT));
        assert!(key(VK_NEXT));
        frame_at(18);
        let writes = text.writes.get();
        assert!(key(VK_2));
        assert_eq!(text.value(), labels[19]);
        assert_eq!(text.writes.get(), writes + 1);

        type_pinyin(focus, "geng");
        frame_at(0);
        assert!(key(VK_NEXT));
        assert!(key(VK_NEXT));
        frame_at(18);
        let writes = text.writes.get();
        assert!(native.native_click(UiAction::Select(18)));
        assert!(pump_until(|| text.writes.get() > writes));
        let committed = format!("{}{}", labels[19], labels[18]);
        assert_eq!(text.value(), committed);
        assert_eq!(text.writes.get(), writes + 1);

        type_pinyin(focus, "zhei");
        let single = frame_at(0);
        assert!(single.view.labels.len() < single.view.page_size);
        assert_eq!(single.view.labels[0], "这");
        assert!(key(VK_PRIOR));
        assert!(key(VK_NEXT));
        assert!(!native.native_click(UiAction::PageUp));
        assert!(!native.native_click(UiAction::PageDown));
        assert!(key(VK_1));
        assert_eq!(text.value(), committed + "这");
    })
}

#[test]
fn msctf_candidate_shortcuts_page_bindings_follow_the_active_view() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let keys = focus.owner.upgrade().unwrap().subscribe().unwrap();
        let context = &focus.context;
        let account = store.snapshot().unwrap().current;
        let key = |vk: VIRTUAL_KEY, ctrl, alt, expected| {
            let mut state = [0; 256];
            state[VK_CONTROL.0 as usize] = if ctrl { 0x80 } else { 0 };
            SetKeyboardState(&state).unwrap();
            let w = WPARAM(usize::from(vk.0));
            let l = LPARAM(if alt { 1 << 29 } else { 0 });
            let before = focus.view();
            assert_eq!(keys.OnTestKeyDown(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
            assert_eq!(focus.view(), before);
            assert_eq!(keys.OnKeyDown(context, w, l).unwrap().as_bool(), expected, "{vk:?}");
            SetKeyboardState(&[0; 256]).unwrap();
        };
        let plain = |vk, expected| key(vk, false, false, expected);
        let frame = || window.0.borrow().as_ref().unwrap().clone();
        let on_page = |start| {
            assert!(pump_until(|| frame().view.page_start == start),
                "expected page {start}, got page {} with capacity {}, {:?}, {:?}",
                frame().view.page_start, frame().view.page_size,
                frame().view.preedit.candidates.first().map(|candidate| candidate.kind),
                frame().modes.shortcuts.candidate_page_down);
            let view = frame().view;
            assert_eq!(view.highlight, Some(start));
            view
        };
        plain(VK_NEXT, false);
        type_pinyin(focus, "geng");
        focus.hide();
        assert!(focus.view().unwrap().labels.len() > 5);
        assert!(window.0.borrow().is_none());
        plain(VK_NEXT, false);
        plain(VK_ESCAPE, true);

        for (up, down) in [
            (Some("PageUp"), Some("PageDown")),
            (Some("PageDown"), Some("Ctrl + J")),
            (None, None),
        ] {
            store.update_profile(account, |data| {
                data.shortcuts.candidate_page_up = up.map(str::to_owned);
                data.shortcuts.candidate_page_down = down.map(str::to_owned);
                Ok(())
            }).unwrap();
            for kind in [CandidateKind::Pinyin, CandidateKind::RareCharacter, CandidateKind::Association] {
                match kind {
                    CandidateKind::Pinyin => type_pinyin(focus, "geng"),
                    CandidateKind::RareCharacter => {
                        key(VK_R, true, true, true);
                        type_pinyin(focus, "jinjin");
                    }
                    CandidateKind::Association => {
                        type_pinyin(focus, "ni");
                        if frame().view.page_size != 5 {
                            assert!(frame().available_capacity(5));
                            assert!(pump_until(|| frame().view.page_size == 5));
                        }
                        let index = candidate_index(focus, "你").unwrap();
                        assert!(frame().select(index));
                        assert!(pump_until(|| focus.view().is_some_and(|view| view.preedit.raw.is_empty())));
                    }
                    CandidateKind::English => unreachable!("English is outside these paging fixtures"),
                }
                let first = frame();
                assert_eq!(first.view.preedit.candidates[0].kind, kind);
                assert_eq!(first.modes.shortcuts.candidate_page_up.as_deref(), up);
                assert_eq!(first.modes.shortcuts.candidate_page_down.as_deref(), down);
                assert!(first.view.labels.len() > 2, "{kind:?}");
                if first.view.page_size != 2 {
                    assert!(first.available_capacity(2));
                    assert!(pump_until(|| frame().view.page_size == 2));
                }
                let writes = text.writes.get();
                plain(VK_PRIOR, up == Some("PageUp"));
                match down {
                    Some("PageDown") => {
                        plain(VK_NEXT, true);
                        assert_eq!(on_page(2).labels, first.view.labels);
                        plain(VK_PRIOR, true);
                    }
                    Some(_) => {
                        plain(VK_NEXT, true);
                        key(VK_J, true, false, true);
                        assert_eq!(on_page(2).labels, first.view.labels);
                        plain(VK_PRIOR, false);
                        plain(VK_NEXT, true);
                    }
                    None => {
                        plain(VK_NEXT, false);
                        key(VK_J, true, false, false);
                    }
                }
                on_page(0);
                assert!(frame().action(UiAction::PageDown));
                assert_eq!(on_page(2).labels, first.view.labels);
                assert!(frame().action(UiAction::PageUp));
                on_page(0);
                if let Some(down) = down {
                    let (vk, ctrl) = if down == "PageDown" { (VK_NEXT, false) } else { (VK_J, true) };
                    let last = (first.view.labels.len() - 1) / 2 * 2;
                    for start in (2..=last).step_by(2) {
                        key(vk, ctrl, false, true);
                        on_page(start);
                    }
                    key(vk, ctrl, false, true);
                    on_page(last);
                }
                assert_eq!(text.writes.get(), writes);
                plain(VK_ESCAPE, true);
                assert!(focus.view().is_none());
                plain(VK_NEXT, false);
                key(VK_J, true, false, false);
            }
        }

        store.update_profile(account, |data| {
            data.shortcuts.candidate_page_up = Some("ArrowLeft".into());
            data.shortcuts.candidate_page_down = Some("Ctrl + J".into());
            Ok(())
        }).unwrap();
        key(VK_S, true, true, true);
        let symbol_start = || frame().panel.unwrap().range().start;
        assert_eq!(symbol_start(), 0);
        plain(VK_PRIOR, false);
        plain(VK_NEXT, false);
        key(VK_J, true, false, true);
        assert_eq!(symbol_start(), 5);
        plain(VK_PRIOR, false);
        plain(VK_LEFT, true);
        assert_eq!(symbol_start(), 0);
        assert!(frame().action(UiAction::PageDown));
        assert!(pump_until(|| symbol_start() == 5));
        plain(VK_ESCAPE, true);
    })
}

#[test]
fn msctf_notepad_system_chord_pages_and_leaves_unbound_keys_to_the_host() -> Result<()> {
    with_profile_host(|focus, _, window, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let context = &focus.context;
        let account = store.snapshot().unwrap().current;
        let editor = HWND(1usize as *mut _);
        let other = HWND(2usize as *mut _);
        let page = || window.0.borrow().as_ref().unwrap().view.page_start;
        let tsf = |key: VIRTUAL_KEY| {
            let wparam = WPARAM(usize::from(key.0));
            assert!(keys.OnTestKeyDown(context, wparam, LPARAM(0)).unwrap().as_bool());
            assert!(keys.OnKeyDown(context, wparam, LPARAM(0)).unwrap().as_bool());
        };
        let queued = |message, key: VIRTUAL_KEY, flags, focused| owner.system_key(&MSG {
            hwnd: editor, message, wParam: WPARAM(usize::from(key.0)), lParam: LPARAM(flags),
            ..MSG::default()
        }, focused);
        let alt_release = || queued(WM_SYSKEYUP, VK_MENU, 0, editor);
        let ctrl_alt = |key| queued(WM_KEYDOWN, key, 1 << 29, editor);

        SetKeyboardState(&[0; 256]).unwrap();
        type_pinyin(focus, "geng");
        tsf(VK_NEXT);
        assert_eq!(page(), 5);
        tsf(VK_PRIOR);
        assert_eq!(page(), 0);
        tsf(VK_ESCAPE);

        store.update_profile(account, |data| {
            data.shortcuts.candidate_page_up = Some("Ctrl + Alt + J".into());
            data.shortcuts.candidate_page_down = Some("Ctrl + Alt + K".into());
            Ok(())
        }).unwrap();
        type_pinyin(focus, "geng");
        let mut state = [0; 256];
        state[VK_CONTROL.0 as usize] = 0x80;
        SetKeyboardState(&state).unwrap();
        assert!(!queued(WM_KEYDOWN, VK_K, 1 << 29, other));
        assert!(ctrl_alt(VK_J));
        assert!(queued(WM_SYSKEYUP, VK_J, 1 << 29, editor));
        assert!(alt_release());
        assert_eq!(page(), 0);
        state[VK_RMENU.0 as usize] = 0x80;
        SetKeyboardState(&state).unwrap();
        assert!(!ctrl_alt(VK_K));
        state[VK_RMENU.0 as usize] = 0;
        SetKeyboardState(&state).unwrap();
        assert!(ctrl_alt(VK_K));
        assert!(queued(WM_SYSKEYDOWN, VK_K, (1 << 29) | (1 << 30), editor));
        assert_eq!(page(), 5);
        assert!(queued(WM_SYSKEYUP, VK_K, 1 << 29, editor));
        assert!(!queued(WM_SYSKEYUP, VK_K, 1 << 29, editor));
        assert!(alt_release());
        assert!(!alt_release());
        assert_eq!(page(), 5);
        assert!(queued(WM_SYSKEYDOWN, VK_J, 1 << 29, editor));
        assert_eq!(page(), 0);
        assert!(!ctrl_alt(VK_X));
        assert!(!alt_release());
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        assert!(!ctrl_alt(VK_K));
        assert!(!alt_release());

        store.update_profile(account, |data| {
            data.shortcuts.candidate_page_up = Some("Ctrl + Shift + J".into());
            data.shortcuts.candidate_page_down = Some("Ctrl + Shift + K".into());
            Ok(())
        }).unwrap();
        type_pinyin(focus, "geng");
        state[VK_SHIFT.0 as usize] = 0x80;
        SetKeyboardState(&state).unwrap();
        assert!(!queued(WM_KEYDOWN, VK_K, 0, editor));
        tsf(VK_K);
        assert_eq!(page(), 5);
        tsf(VK_J);
        assert_eq!(page(), 0);
        SetKeyboardState(&[0; 256]).unwrap();
    })
}

#[test]
fn msctf_system_symbols_and_handwriting_shortcuts_use_the_active_binding() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let owner = focus.owner.upgrade().unwrap();
        let editor = HWND(1usize as _);
        let key = |message, vk: VIRTUAL_KEY| owner.system_key(&MSG {
            hwnd: editor, message, wParam: WPARAM(vk.0.into()), lParam: LPARAM(1 << 29),
            ..MSG::default()
        }, editor);
        direct_keyboard(&[VK_CONTROL, VK_MENU], false);
        let open = |vk| {
            assert!(key(WM_SYSKEYDOWN, vk));
            assert!(window.0.borrow().as_ref().is_some_and(|frame| frame.panel.as_ref()
                .is_some_and(|panel| matches!(panel.kind, PanelKind::Symbols(_)))));
            assert!(key(WM_SYSKEYUP, vk));
            assert!(key(WM_SYSKEYUP, VK_MENU));
            assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        };
        open(VK_S);
        store.update_profile(store.snapshot().unwrap().current, |data| {
            data.shortcuts.symbols = Some("Ctrl + Alt + J".into());
            data.shortcuts.handwriting = Some("Ctrl + Alt + H".into());
            Ok(())
        }).unwrap();
        assert!(!key(WM_SYSKEYDOWN, VK_S));
        open(VK_J);
        assert!(key(WM_SYSKEYDOWN, VK_H));
        assert!(focus.panel.borrow().as_ref().is_some_and(|p| p.kind == PanelKind::Handwriting));
        assert!(key(WM_SYSKEYUP, VK_H));
        assert!(key(WM_SYSKEYUP, VK_MENU));
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        assert_eq!(text.writes.get(), 0);
        direct_keyboard(&[], false);
    })
}

#[test]
fn msctf_system_rare_shortcut_uses_the_active_binding() -> Result<()> {
    with_profile_host(|focus, text, _, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let editor = HWND(1usize as *mut _);
        let key = |message, vk: VIRTUAL_KEY, flags| owner.system_key(&MSG {
            hwnd: editor, message, wParam: WPARAM(usize::from(vk.0)), lParam: LPARAM(flags),
            ..MSG::default()
        }, editor);
        let press = |vk| key(WM_KEYDOWN, vk, 1 << 29);
        let release = |vk| key(WM_KEYUP, vk, 1 << 29);
        let rare = || focus.view().is_some_and(|view| view.rare_active);
        let mut state = [0; 256];
        state[VK_CONTROL.0 as usize] = 0x80;
        SetKeyboardState(&state).unwrap();

        assert!(!press(VK_Q));
        assert!(focus.session.borrow().is_none());
        assert!(press(VK_R));
        assert!(rare());
        assert!(key(WM_KEYDOWN, VK_R, (1 << 29) | (1 << 30)));
        assert!(rare());
        assert!(release(VK_R));
        assert!(release(VK_MENU));
        assert!(press(VK_R));
        assert!(!rare());
        assert!(release(VK_R));
        assert!(release(VK_MENU));
        assert_eq!(text.writes.get(), 0);

        let account = store.snapshot().unwrap().current;
        store.update_profile(account, |data| {
            data.shortcuts.rare_character = Some("Ctrl + Alt + T".into());
            Ok(())
        }).unwrap();
        assert!(!press(VK_R));
        state[VK_RMENU.0 as usize] = 0x80;
        SetKeyboardState(&state).unwrap();
        assert!(!press(VK_T));
        state[VK_RMENU.0 as usize] = 0;
        SetKeyboardState(&state).unwrap();
        assert!(press(VK_T));
        assert!(rare());
        assert!(release(VK_T));
        assert!(release(VK_MENU));
        assert!(press(VK_T));
        assert!(!rare());
        assert!(release(VK_T));
        assert!(release(VK_MENU));

        store.update_profile(account, |data| {
            data.shortcuts.rare_character = None;
            Ok(())
        }).unwrap();
        assert!(!press(VK_T));
        assert!(!release(VK_MENU));
        SetKeyboardState(&[0; 256]).unwrap();
    })
}

#[test]
fn msctf_candidate_shortcuts_space_press_and_association_dismissal() -> Result<()> {
    with_profile_host(|focus, text, window, store| unsafe {
        let owner = focus.owner.upgrade().unwrap();
        let keys = owner.subscribe().unwrap();
        let context = &focus.context;
        let account = store.snapshot().unwrap().current;
        let space = WPARAM(usize::from(VK_SPACE.0));
        let esc = WPARAM(usize::from(VK_ESCAPE.0));
        let press = LPARAM(1);
        let repeat = LPARAM(press.0 | (1 << 30));
        let release = LPARAM(press.0 | (0xc000_0000u32 as i32 as isize));
        let down = |w, l, probe, handled| {
            let before = focus.view();
            for _ in 0..2 {
                assert_eq!(keys.OnTestKeyDown(context, w, l).unwrap().as_bool(), probe);
                assert_eq!(focus.view(), before);
            }
            assert_eq!(keys.OnKeyDown(context, w, l).unwrap().as_bool(), handled);
        };
        let up = |handled| {
            for _ in 0..2 {
                assert_eq!(keys.OnTestKeyUp(context, space, release).unwrap().as_bool(), handled);
            }
            assert_eq!(keys.OnKeyUp(context, space, release).unwrap().as_bool(), handled);
            assert!(!keys.OnKeyUp(context, space, release).unwrap().as_bool());
        };
        let associating = || window.0.borrow().as_ref().is_some_and(|frame| {
            frame.view.preedit.candidates.first().is_some_and(|c| c.kind == CandidateKind::Association)
        });
        let make_association = || {
            type_pinyin(focus, "ni");
            let index = candidate_index(focus, "你").unwrap();
            assert!(focus.input(InputKey::Engine(KeyEvent::Select(index)), Mode::Key));
            assert!(associating());
        };
        SetKeyboardState(&[0; 256]).unwrap();
        down(space, press, false, false);
        up(false);
        type_pinyin(focus, "vvvv");
        assert!(focus.view().unwrap().labels.is_empty());
        down(space, press, true, true);
        up(true);
        assert_eq!(text.value(), "vvvv");

        type_pinyin(focus, "ni");
        assert!(focus.input(InputKey::Down, Mode::Key));
        let view = focus.view().unwrap();
        let selected = &view.labels[view.highlight.unwrap()];
        down(space, press, true, true);
        assert_eq!(text.value(), format!("vvvv{selected}"));
        up(true);
        if associating() { down(esc, press, true, true); }

        type_pinyin(focus, "ni");
        let index = candidate_index(focus, "你").unwrap();
        for _ in 0..index { assert!(focus.input(InputKey::Down, Mode::Key)); }
        down(space, press, true, true);
        assert!(associating());
        let committed = text.value();
        let writes = text.writes.get();
        let learned = store.snapshot().unwrap();
        let suggestions = focus.view();
        down(space, repeat, true, true);
        assert_eq!(focus.view(), suggestions);
        up(true);
        owner.shell_open.set(true);
        down(space, press, false, false);
        assert_eq!(focus.view(), suggestions);
        owner.shell_open.set(false);
        text.reject_sync_write_lock.set(true);
        down(space, press, true, true);
        assert!(!associating());
        down(space, repeat, true, true);
        up(true);
        text.reject_sync_write_lock.set(false);
        down(space, press, false, false);
        up(false);
        assert_eq!(text.value(), committed);
        assert_eq!(text.writes.get(), writes);
        assert_eq!(store.snapshot().unwrap(), learned);

        make_association();
        let writes = text.writes.get();
        let learned = store.snapshot().unwrap();
        focus.hide();
        assert!(focus.session.borrow().as_ref().unwrap().input.associating());
        down(space, press, true, false);
        assert!(focus.view().is_none());
        up(false);
        assert_eq!(text.writes.get(), writes);
        assert_eq!(store.snapshot().unwrap(), learned);

        for binding in [Some("Ctrl + J"), None] {
            store.update_profile(account, |data| {
                data.shortcuts.dismiss_association = binding.map(str::to_owned);
                Ok(())
            }).unwrap();
            make_association();
            let committed = text.value();
            let writes = text.writes.get();
            let learned = store.snapshot().unwrap();
            down(space, press, true, false);
            assert!(!associating());
            down(space, repeat, false, false);
            up(false);
            assert_eq!(text.value(), committed);
            assert_eq!(text.writes.get(), writes);
            assert_eq!(store.snapshot().unwrap(), learned);

            make_association();
            let writes = text.writes.get();
            let learned = store.snapshot().unwrap();
            let mut ctrl = [0; 256];
            ctrl[VK_CONTROL.0 as usize] = 0x80;
            SetKeyboardState(&ctrl).unwrap();
            down(WPARAM(usize::from(VK_J.0)), press, binding.is_some(), binding.is_some());
            SetKeyboardState(&[0; 256]).unwrap();
            if binding.is_none() {
                assert!(associating());
                down(esc, press, true, true);
            }
            assert!(!associating());
            assert_eq!(text.writes.get(), writes);
            assert_eq!(store.snapshot().unwrap(), learned);
        }

        make_association();
        text.scope.set(Some(IS_PASSWORD));
        let writes = text.writes.get();
        assert!(!keys.OnTestKeyDown(context, space, press).unwrap().as_bool());
        assert!(!keys.OnKeyDown(context, space, press).unwrap().as_bool());
        assert_eq!(text.writes.get(), writes);
        text.scope.set(None);
        store.update_profile(account, |data| {
            data.input.associations = false;
            data.shortcuts.dismiss_association = Some("Space".into());
            Ok(())
        }).unwrap();
        type_pinyin(focus, "ni");
        down(space, press, true, true);
        assert!(focus.view().is_none());
        up(true);
        down(space, press, false, false);
        up(false);
        store.update_profile(account, |data| { data.input.english = true; Ok(()) }).unwrap();
        down(space, press, false, false);
        up(false);
    })
}

#[test]
fn msctf_production_com_factory_renders_a_native_candidate_scene() -> Result<()> {
    in_sta(|| unsafe {
        let mut raw = std::ptr::null_mut();
        crate::factory::DllGetClassObject(&crate::registration::CLSID_TIP, &IClassFactory::IID, &mut raw).ok()?;
        let factory = IClassFactory::from_raw(raw);
        let tip: ITfTextInputProcessorEx = factory.CreateInstance(None::<&IUnknown>)?;
        let processor = tip.cast_object_ref::<Processor>()?;
        let presenter = processor.presenter.clone().expect("production factory has no presenter");
        assert!(!presenter.has_native_scene());

        let directory = TestProfileDirectory::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        for word in ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬"] {
            store.add_user_word(id, UserWord { manual_weight: false, word: Word::new(word, word, "zz").unwrap(), weight: 50 }).unwrap();
        }
        let manager: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let mut tid = 0;
        manager.cast::<ITfThreadMgrEx>()?.ActivateEx(&mut tid, TF_TMAE_NOACTIVATETIP)?;
        let client = manager.cast::<ITfClientId>()?.GetClientId(&crate::registration::CLSID_TIP)?;
        let (document, text) = document(&manager, tid)?;
        let owner = Activation::new(manager.clone(), client, Some(presenter.clone()));
        assert!(owner.profiles.set(Profiles::new(store)).is_ok());
        processor.active.replace(Some(owner.clone()));
        manager.SetFocus(&document)?;
        let context = document.GetTop()?;
        owner.set_context(Some(context.clone()));
        let focus = owner.for_context(&context).unwrap();
        let keyboard_focus = GetFocus();
        let mut elapsed = Vec::new();
        for ch in "nihao".chars() {
            let key = InputKey::Engine(KeyEvent::Char(ch));
            let start = Instant::now();
            assert!(focus.input(key.clone(), Mode::Probe));
            assert!(focus.input(key, Mode::Key));
            let revision = focus.session.borrow().as_ref().unwrap().input.revision();
            assert!(pump_until(|| presenter.native_revision() == Some(revision)));
            elapsed.push(start.elapsed());
        }
        println!("native nihao, probe to matching candidate scene (first includes cold load): {elapsed:?}");
        assert!(pump_until(|| presenter.has_native_scene()));
        assert_eq!(GetFocus(), keyboard_focus);
        assert_eq!(text.value(), "nihao");
        assert!(focus.input(InputKey::Engine(KeyEvent::Escape), Mode::Key));
        type_pinyin(&focus, "zz");
        assert!(focus.input(InputKey::PageDown, Mode::Key));
        let view = focus.view().unwrap();
        assert!(view.page_start > 0);
        let clicked = view.labels[view.page_start].clone();
        let writes = text.writes.get();
        assert!(presenter.native_click(UiAction::Select(view.page_start)));
        assert!(pump_until(|| text.writes.get() > writes));
        assert_eq!(text.value(), clicked);
        assert_eq!(text.writes.get(), writes + 1);
        assert!(focus.input(KeyDispatch::ui(UiAction::ToggleRareCharacter), Mode::Key));
        type_pinyin(&focus, "shui shui shui");
        assert!(pump_until(|| presenter.has_native_scene()));
        let index = candidate_index(&focus, "淼").unwrap();
        let writes = text.writes.get();
        assert!(presenter.native_click(UiAction::Select(index)));
        assert!(pump_until(|| text.writes.get() > writes));
        assert_eq!(text.value(), clicked + "淼");
        assert_eq!(text.writes.get(), writes + 1);
        tip.Deactivate()?;
        assert!(!presenter.has_native_scene());
        manager.SetFocus(None)?;
        document.Pop(TF_POPF_ALL)?;
        manager.Deactivate()
    })
}

#[test]
fn msctf_account_shortcuts_and_symbol_panel_use_one_edit() -> Result<()> {
    with_profile_host(|focus, text, window, store| {
        let initial = store.snapshot().unwrap().current;
        store.update_profile(initial, |data| {
            data.input.mode_indicator = false;
            Ok(())
        }).unwrap();
        let target = store.create_account("工作").unwrap();
        store.update_profile(target, |data| {
            data.input.traditional = true;
            data.input.western_punctuation = true;
            Ok(())
        }).unwrap();
        let chord = |key, alt, shift| {
            let mut state = [0; 256];
            state[VK_CONTROL.0 as usize] = 0x80;
            state[VK_SHIFT.0 as usize] = if shift { 0x80 } else { 0 };
            KeyDispatch::key_down(key, 0, &state, alt, false).unwrap()
        };
        assert!(focus.input(chord(VK_OEM_PERIOD, false, false), Mode::Key));
        assert!(focus.input(chord(VK_F, false, true), Mode::Key));
        assert_eq!(focus.session.borrow().as_ref().unwrap().input.modes(), (false, true, true));
        assert!(window.1.borrow().is_none());
        let shift = || KeyDispatch { fallback: None, chord: Some(Shortcut::SHIFT_TAP), physical_key: None,
            repeat: false, ui: None, frame: None, status: None };
        assert!(focus.input(shift(), Mode::Key));
        assert!(!focus.input(InputKey::Engine(KeyEvent::Char('a')), Mode::Probe));
        assert!(focus.input(shift(), Mode::Key));

        type_pinyin(focus, "nihao");
        let before = focus.view().unwrap();
        assert!(focus.input(chord(VK_Q, true, false), Mode::Key));
        assert!(window.1.borrow().as_ref().unwrap().starts_with("请先选词"));
        assert_eq!(focus.view().unwrap(), before);
        assert!(focus.input(chord(VK_R, true, false), Mode::Key));
        assert_eq!(focus.view().unwrap(), before);
        assert!(focus.input(chord(VK_S, true, false), Mode::Key));
        let panel = window.0.take().unwrap();
        assert!(panel.action(UiAction::SymbolCategory(SymbolCategory::Punctuation)));
        assert!(pump_until(|| window.0.borrow().as_ref().is_some_and(|f| f.panel.as_ref()
            .is_some_and(|p| p.kind == PanelKind::Symbols(SymbolCategory::Punctuation)))));
        let updated = window.0.borrow().as_ref().unwrap().clone();
        assert_eq!(panel.view.revision, updated.view.revision);
        assert_ne!(panel.version(), updated.version());
        assert!(!panel.available_capacity(3));
        assert!(!panel.select(0));
        assert!(focus.input(InputKey::PageDown, Mode::Key));
        let writes = text.writes.get();
        let frame = window.0.take().unwrap();
        assert_eq!(frame.panel.as_ref().unwrap().rows[7].0, "“”");
        assert!(frame.select(7));
        assert!(pump_until(|| text.writes.get() > writes));
        assert_eq!(text.value(), "你好“”");
        assert_eq!(text.writes.get(), writes + 1);
        assert_eq!(text.selection.get().acpStart, 3);
        assert!(focus.input(chord(VK_Q, true, false), Mode::Key));
        let picker = window.0.take().unwrap();
        let rows = &picker.panel.as_ref().unwrap().rows;
        let index = rows.iter().position(|(_, action)| *action == UiAction::SwitchAccount(target)).unwrap();
        assert!(picker.select(index));
        assert!(pump_until(|| store.snapshot().unwrap().current == target));
        assert!(!picker.select(index));
        assert_eq!(focus.session.borrow().as_ref().unwrap().account, target);
        assert_eq!(focus.session.borrow().as_ref().unwrap().input.modes(), (false, true, true));
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.account(initial).unwrap().data.frequencies["你好"], 1);
        assert!(snapshot.account(target).unwrap().data.frequencies.is_empty());
    })
}
