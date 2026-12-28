//! TSF callbacks are apartment-bound. Never keep an edit cookie beyond its callback.
use crate::factory::ModuleGuard;
use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::core::{implement, Interface, Ref, Result, BOOL, HRESULT, IUnknown};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, E_NOTIMPL, HWND, RECT, S_FALSE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowLongW, ES_PASSWORD, GWL_STYLE};

type Callback = Box<dyn FnOnce(u32) -> Result<()>>;
type CompositionEnded = Box<dyn FnOnce(&ITfComposition)>;

#[implement(ITfEditSession, Agile = false)]
struct Request {
    callback: RefCell<Option<Callback>>,
    _module: ModuleGuard,
}

fn edit_session(callback: impl FnOnce(u32) -> Result<()> + 'static) -> ITfEditSession {
    Request {
        callback: RefCell::new(Some(Box::new(callback))),
        _module: ModuleGuard::new(),
    }.into()
}

impl ITfEditSession_Impl for Request_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let callback = self.callback.take();
        match callback {
            Some(run) => run(ec),
            None => Ok(()), // Reentrant or duplicate invocation must never replay a write.
        }
    }
}

pub(crate) fn request(
    context: &ITfContext,
    client: u32,
    flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    callback: impl FnOnce(u32) -> Result<()> + 'static,
) -> Result<HRESULT> {
    let session = edit_session(callback);
    // Both HRESULTs matter. TF_S_ASYNC means accepted, not completed.
    let status = unsafe { context.RequestEditSession(client, &session, flags) }?;
    status.ok()?;
    Ok(status)
}

#[implement(ITfCompositionSink, Agile = false)]
struct Termination {
    ended: Rc<Cell<bool>>,
    notify: RefCell<Option<CompositionEnded>>,
    _module: ModuleGuard,
}

impl ITfCompositionSink_Impl for Termination_Impl {
    fn OnCompositionTerminated(&self, _: u32, composition: Ref<'_, ITfComposition>) -> Result<()> {
        if !self.ended.replace(true) {
            let notify = self.notify.take();
            if let (Some(notify), Some(composition)) = (notify, composition.as_ref()) {
                notify(composition);
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Composition {
    handle: ITfComposition,
    ended: Rc<Cell<bool>>,
}

impl Composition {
    pub fn begin(
        context: &ITfContext,
        ec: u32,
        selection: &ITfRange,
        notify: impl FnOnce(&ITfComposition) + 'static,
    ) -> Result<Self> {
        let ended = Rc::new(Cell::new(false));
        let sink: ITfCompositionSink = Termination {
            ended: ended.clone(),
            notify: RefCell::new(Some(Box::new(notify))),
            _module: ModuleGuard::new(),
        }.into();
        let manager: ITfContextComposition = context.cast()?;
        let handle = unsafe { manager.StartComposition(ec, selection, &sink) }?;
        if ended.get() {
            return Err(TF_E_COMPOSITION_REJECTED.into());
        }
        Ok(Self { handle, ended })
    }

    pub fn matches(&self, composition: &ITfComposition) -> bool {
        self.handle == *composition
    }

    pub fn range(&self) -> Result<ITfRange> {
        if self.ended.get() {
            return Err(TF_E_DISCONNECTED.into());
        }
        unsafe { self.handle.GetRange() }
    }

    pub fn end(&self, ec: u32) -> Result<()> {
        if !self.ended.replace(true) {
            // Suppress our own termination callback. Once SetText succeeded no
            // error here may cause a second insertion or a replay by the host.
            if let Err(err) = unsafe { self.handle.EndComposition(ec) } {
                self.ended.set(false);
                return Err(err);
            }
        }
        Ok(())
    }
}

fn native_password(hwnd: HWND) -> bool {
    if hwnd.is_invalid() || unsafe { GetWindowLongW(hwnd, GWL_STYLE) } & ES_PASSWORD == 0 {
        return false;
    }
    // ES_PASSWORD overlaps unrelated window styles outside the edit family.
    let mut name = [0; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut name) };
    let class = String::from_utf16_lossy(&name[..len as usize]).to_ascii_lowercase();
    class == "edit" || class.starts_with("richedit") || class.starts_with("windowsforms10.edit.")
}

fn sensitive(scope: InputScope) -> bool {
    matches!(scope, IS_PASSWORD | IS_PRIVATE | IS_NUMERIC_PASSWORD | IS_NUMERIC_PIN
        | IS_ALPHANUMERIC_PIN | IS_ALPHANUMERIC_PIN_SET | IS_LOGINNAME)
}

fn private_scope(context: &ITfContext, ec: u32, selection: &ITfRange) -> Result<bool> {
    // The projected method turns S_FALSE + null into an error, losing the
    // distinction between an unsupported property and a failed security check.
    let mut ptr = std::ptr::null_mut();
    let hr = unsafe {
        (context.vtable().GetAppProperty)(context.as_raw(), &GUID_PROP_INPUTSCOPE, &mut ptr)
    };
    if hr == S_FALSE || hr == E_NOTIMPL {
        return Ok(false);
    }
    hr.ok()?;
    if ptr.is_null() {
        return Err(E_ACCESSDENIED.into());
    }
    let property = unsafe { ITfReadOnlyProperty::from_raw(ptr) };
    let value = match unsafe { property.GetValue(ec, selection) } {
        Ok(value) => value,
        // MSCTF can create the property even when the text store returns no
        // InputScope attribute, then report E_FAIL when reading its value.
        Err(error) if error.code() == E_FAIL => return Ok(false),
        Err(error) => return Err(error),
    };
    if value.is_empty() {
        return Ok(false); // No InputScope set by this host.
    }
    let scope: ITfInputScope = IUnknown::try_from(&value)?.cast()?;
    let mut data = std::ptr::null_mut();
    let mut count = 0;
    unsafe { scope.GetInputScopes(&mut data, &mut count)? };
    if data.is_null() {
        return Ok(count != 0);
    }
    // GetInputScopes allocates an array of count elements with CoTaskMemAlloc.
    let protected = unsafe { std::slice::from_raw_parts(data, count as usize) }
        .iter().copied().any(sensitive);
    unsafe { CoTaskMemFree(Some(data.cast())) };
    Ok(protected)
}

pub(crate) fn editable(context: &ITfContext) -> Result<bool> {
    let flags = unsafe { context.GetStatus() }?.dwDynamicFlags;
    if flags & (TS_SD_READONLY | TS_SD_LOADING) != 0 || native_password(unsafe { GetFocus() }) {
        return Ok(false);
    }
    if let Ok(hwnd) = unsafe { context.GetActiveView().and_then(|view| view.GetWnd()) } {
        if native_password(hwnd) {
            return Ok(false);
        }
    }
    let compartments: ITfCompartmentMgr = context.cast()?;
    for id in [GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_COMPARTMENT_EMPTYCONTEXT] {
        let value = unsafe { compartments.GetCompartment(&id)?.GetValue()? };
        if !value.is_empty() && i32::try_from(&value)? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Read a selection only under its original lock, and release the interface
/// stored in the bindings' ManuallyDrop even when the host rejects the call.
pub(crate) fn selection(context: &ITfContext, ec: u32) -> Result<ITfRange> {
    if !editable(context)? {
        return Err(E_ACCESSDENIED.into());
    }
    let mut item = [TF_SELECTION::default()];
    let mut fetched = 0;
    let result = unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut item, &mut fetched) };
    let range = unsafe { ManuallyDrop::take(&mut item[0].range) };
    result?;
    let range = range.filter(|_| fetched == 1 && !item[0].style.fInterimChar.as_bool())
        .ok_or(TF_E_NOSELECTION)?;
    if private_scope(context, ec, &range)? {
        return Err(E_ACCESSDENIED.into());
    }
    Ok(range)
}

pub(crate) fn set_caret(context: &ITfContext, ec: u32, range: &ITfRange, back: i32) -> Result<ITfRange> {
    let caret = unsafe { range.Clone()? };
    unsafe { caret.Collapse(ec, TF_ANCHOR_END)? };
    if back > 0 {
        let mut shifted = 0;
        unsafe {
            caret.ShiftStart(ec, -back, &mut shifted, std::ptr::null())?;
            caret.Collapse(ec, TF_ANCHOR_START)?;
        }
    }
    let mut item = [TF_SELECTION {
        range: ManuallyDrop::new(Some(caret.clone())),
        style: TF_SELECTIONSTYLE { ase: TF_AE_NONE, fInterimChar: BOOL(0) },
    }];
    let result = unsafe { context.SetSelection(ec, &item) };
    unsafe { ManuallyDrop::drop(&mut item[0].range) };
    result.map(|()| caret)
}

/// Physical screen coordinates from TSF. Negative positions are valid on
/// monitors to the left or above the primary display. Only the UI scales DIPs.
pub(crate) fn anchor(context: &ITfContext, ec: u32, selection: &ITfRange) -> Result<Option<RECT>> {
    let caret = unsafe { selection.Clone()? };
    unsafe { caret.Collapse(ec, TF_ANCHOR_END)? };
    let view = unsafe { context.GetActiveView()? };
    let mut rect = RECT::default();
    let mut clipped = BOOL(0);
    unsafe { view.GetTextExt(ec, &caret, &mut rect, &mut clipped)? };
    Ok((!clipped.as_bool() && rect.right >= rect.left && rect.bottom > rect.top).then_some(rect))
}
