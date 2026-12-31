#![allow(non_snake_case, non_upper_case_globals)]

use super::*;
use std::ptr::null_mut;
use std::rc::Weak;
use windows::core::{
    implement, interface, IUnknown, IUnknownImpl, IUnknown_Vtbl, Interface, BSTR, HRESULT,
};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;

pub(super) const ROOT_ID: i32 = UiaRootObjectId;

// UIA uses successful null interface results for absent patterns, siblings and focus.
// Keep the output parameters explicit so these cases write a null pointer.
#[interface("d6dd68d1-86fd-4332-8666-9abedea2d24c")]
unsafe trait RawSimple: IUnknown {
    fn ProviderOptions(&self, out: *mut ProviderOptions) -> HRESULT;
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID, out: *mut *mut c_void) -> HRESULT;
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID, out: *mut VARIANT) -> HRESULT;
    fn HostRawElementProvider(&self, out: *mut *mut c_void) -> HRESULT;
}

#[interface("f7063da8-8359-439c-9297-bbc5299a7d87")]
unsafe trait RawFragment: IUnknown {
    fn Navigate(&self, direction: NavigateDirection, out: *mut *mut c_void) -> HRESULT;
    fn GetRuntimeId(&self, out: *mut *mut SAFEARRAY) -> HRESULT;
    fn BoundingRectangle(&self, out: *mut UiaRect) -> HRESULT;
    fn GetEmbeddedFragmentRoots(&self, out: *mut *mut SAFEARRAY) -> HRESULT;
    fn SetFocus(&self) -> HRESULT;
    fn FragmentRoot(&self, out: *mut *mut c_void) -> HRESULT;
}

#[interface("620ce2a5-ab8f-40a9-86cb-de3c75599b58")]
unsafe trait RawRoot: IUnknown {
    fn ElementProviderFromPoint(&self, x: f64, y: f64, out: *mut *mut c_void) -> HRESULT;
    fn GetFocus(&self, out: *mut *mut c_void) -> HRESULT;
}

unsafe fn output<T>(out: *mut T, result: Result<T>) -> HRESULT {
    match result {
        Ok(value) => {
            out.write(value);
            S_OK
        }
        Err(error) => error.code(),
    }
}

pub(super) fn modes_changed(core: &Rc<Core>, previous: &ModeSnapshot) {
    if !unsafe { UiaClientsAreListening().as_bool() } {
        return;
    }
    let Some(frame) = core.status.state.borrow().frame.clone() else {
        return;
    };
    for button in Button::ALL {
        let old = button.name(previous);
        let current = button.name(&frame.modes);
        if old == current {
            continue;
        }
        let provider = Provider::new(core, Some(button));
        let provider: RawSimple = provider.into();
        if let Ok(provider) = provider.cast::<IRawElementProviderSimple>() {
            let old = VARIANT::from(BSTR::from(old));
            let current = VARIANT::from(BSTR::from(current));
            let _ = unsafe {
                UiaRaiseAutomationPropertyChangedEvent(&provider, UIA_NamePropertyId, &old, &current)
            };
        }
    }
}

pub(super) fn object(core: &Rc<Core>, hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let provider = Provider::new(core, None);
    provider.live().ok()?;
    let provider: RawSimple = provider.into();
    let provider: IRawElementProviderSimple = provider.cast().ok()?;
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &provider) })
}

pub(super) fn destroy(hwnd: HWND) {
    // TSF may release the last processor during process detach. UIA can
    // activate COM objects here, after the host has already shut COM down.
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlDllShutdownInProgress() -> u8;
    }
    if unsafe { RtlDllShutdownInProgress() } != 0 {
        return;
    }
    unsafe {
        UiaReturnRawElementProvider(
            hwnd,
            WPARAM(0),
            LPARAM(0),
            None::<&IRawElementProviderSimple>,
        )
    };
}

#[implement(RawSimple, RawFragment, RawRoot, IInvokeProvider, Agile = false)]
struct Provider {
    core: Weak<Core>,
    epoch: u64,
    button: Option<Button>,
    _module: ModuleGuard,
}

fn unavailable() -> windows::core::Error {
    HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32).into()
}

impl Provider {
    fn new(core: &Rc<Core>, button: Option<Button>) -> Self {
        Self {
            core: Rc::downgrade(core),
            epoch: core.status.epoch.get(),
            button,
            _module: ModuleGuard::new(),
        }
    }

    fn live(&self) -> Result<(Rc<Core>, StatusFrame, Geometry)> {
        let core = self.core.upgrade().ok_or_else(unavailable)?;
        let (frame, geometry) = {
            let state = core.status.state.borrow();
            state
                .frame
                .clone()
                .zip(state.geometry)
                .ok_or_else(unavailable)?
        };
        if core.status.epoch.get() != self.epoch
            || visible_bounds(core.status.hwnd.get()).is_none()
            || panel_host(frame.host).is_none()
        {
            return Err(unavailable());
        }
        Ok((core, frame, geometry))
    }
}

impl RawSimple_Impl for Provider_Impl {
    unsafe fn ProviderOptions(&self, out: *mut ProviderOptions) -> HRESULT {
        output(
            out,
            Ok(ProviderOptions_ServerSideProvider
                | ProviderOptions_UseComThreading
                | ProviderOptions_ProviderOwnsSetFocus),
        )
    }

    unsafe fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID, out: *mut *mut c_void) -> HRESULT {
        output(
            out,
            self.live().map(|_| {
                if self.button.is_some() && pattern == UIA_InvokePatternId {
                    self.to_interface::<IInvokeProvider>().into_raw()
                } else {
                    null_mut()
                }
            }),
        )
    }

    unsafe fn GetPropertyValue(&self, property: UIA_PROPERTY_ID, out: *mut VARIANT) -> HRESULT {
        output(out, self.property(property))
    }

    unsafe fn HostRawElementProvider(&self, out: *mut *mut c_void) -> HRESULT {
        output(
            out,
            self.live().and_then(|(core, _, _)| {
                if self.button.is_none() {
                    UiaHostProviderFromHwnd(core.status.hwnd.get()).map(Interface::into_raw)
                } else {
                    Ok(null_mut())
                }
            }),
        )
    }
}

impl Provider_Impl {
    fn property(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let (_, frame, _) = self.live()?;
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(
                self.button
                    .map_or("输入状态浮窗", |button| button.name(&frame.modes)),
            )),
            UIA_ControlTypePropertyId => VARIANT::from(if self.button.is_some() {
                UIA_ButtonControlTypeId.0
            } else {
                UIA_ToolBarControlTypeId.0
            }),
            UIA_IsControlElementPropertyId
            | UIA_IsContentElementPropertyId
            | UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_HasKeyboardFocusPropertyId
            | UIA_IsKeyboardFocusablePropertyId
            | UIA_IsOffscreenPropertyId => VARIANT::from(false),
            UIA_AcceleratorKeyPropertyId if self.button.is_some() => VARIANT::from(BSTR::from(
                self.button.and_then(|button| button.shortcut(&frame.modes)).unwrap_or(""),
            )),
            _ => VARIANT::default(),
        })
    }

    fn navigate(&self, direction: NavigateDirection) -> Result<*mut c_void> {
        let (core, _, _) = self.live()?;
        let next = match (self.button, direction) {
            (None, NavigateDirection_FirstChild) => Button::ALL.first().copied().map(Some),
            (None, NavigateDirection_LastChild) => Button::ALL.last().copied().map(Some),
            (Some(button), NavigateDirection_PreviousSibling) => button.index().checked_sub(1)
                .and_then(|index| Button::ALL.get(index).copied()).map(Some),
            (Some(button), NavigateDirection_NextSibling) => Button::ALL.get(button.index() + 1)
                .copied().map(Some),
            (Some(_), NavigateDirection_Parent) => Some(None),
            _ => None,
        };
        let Some(next) = next else {
            return Ok(null_mut());
        };
        let provider: RawFragment = Provider::new(&core, next).into();
        Ok(provider.into_raw())
    }

    fn runtime_id(&self) -> Result<*mut SAFEARRAY> {
        self.live()?;
        let Some(button) = self.button else {
            return Ok(null_mut());
        };
        let id = [
            UiaAppendRuntimeId as i32,
            button.index() as i32 + 1,
        ];
        let array = unsafe { SafeArrayCreateVector(VT_I4, 0, id.len() as u32) };
        if array.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        for (index, value) in id.iter().enumerate() {
            if let Err(error) =
                unsafe { SafeArrayPutElement(array, &(index as i32), std::ptr::from_ref(value).cast()) }
            {
                let _ = unsafe { SafeArrayDestroy(array) };
                return Err(error);
            }
        }
        Ok(array)
    }

    fn bounds(&self) -> Result<UiaRect> {
        let (_, _, geometry) = self.live()?;
        let bounds = self
            .button
            .map_or(geometry.bounds, |button| geometry.button_bounds(button));
        Ok(UiaRect {
            left: f64::from(bounds.left),
            top: f64::from(bounds.top),
            width: f64::from(bounds.right - bounds.left),
            height: f64::from(bounds.bottom - bounds.top),
        })
    }
}

impl RawFragment_Impl for Provider_Impl {
    unsafe fn Navigate(&self, direction: NavigateDirection, out: *mut *mut c_void) -> HRESULT {
        output(out, self.navigate(direction))
    }

    unsafe fn GetRuntimeId(&self, out: *mut *mut SAFEARRAY) -> HRESULT {
        output(out, self.runtime_id())
    }

    unsafe fn BoundingRectangle(&self, out: *mut UiaRect) -> HRESULT {
        output(out, self.bounds())
    }

    unsafe fn GetEmbeddedFragmentRoots(&self, out: *mut *mut SAFEARRAY) -> HRESULT {
        output(out, Ok(null_mut()))
    }

    unsafe fn SetFocus(&self) -> HRESULT {
        // The state window deliberately has no keyboard focus targets.
        HRESULT(UIA_E_NOTSUPPORTED as i32)
    }

    unsafe fn FragmentRoot(&self, out: *mut *mut c_void) -> HRESULT {
        output(
            out,
            self.live().map(|(core, _, _)| {
                let provider: RawRoot = Provider::new(&core, None).into();
                provider.into_raw()
            }),
        )
    }
}

impl RawRoot_Impl for Provider_Impl {
    unsafe fn ElementProviderFromPoint(&self, x: f64, y: f64, out: *mut *mut c_void) -> HRESULT {
        output(
            out,
            self.live().map(|(core, _, geometry)| {
                let point = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                if !x.is_finite() || !y.is_finite() || !layout::contains(geometry.bounds, point) {
                    return null_mut();
                }
                let provider: RawFragment = Provider::new(&core, geometry.hit(point)).into();
                provider.into_raw()
            }),
        )
    }

    unsafe fn GetFocus(&self, out: *mut *mut c_void) -> HRESULT {
        output(out, self.live().map(|_| null_mut()))
    }
}

impl IInvokeProvider_Impl for Provider_Impl {
    fn Invoke(&self) -> Result<()> {
        let (core, frame, _) = self.live()?;
        let button = self
            .button
            .ok_or_else(|| HRESULT(UIA_E_NOTSUPPORTED as i32))?;
        let status = &core.status;
        // Invoke returns before TSF requests its edit lock or launches Settings.
        let mut state = status.state.borrow_mut();
        if state.pending_invoke.is_none() {
            unsafe { PostMessageW(Some(status.hwnd.get()), INVOKE, WPARAM(0), LPARAM(0)) }?;
            state.pending_invoke = Some(Interaction::new(button, &frame));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn test_root(core: &Rc<Core>) -> IRawElementProviderFragment {
    let root: RawFragment = Provider::new(core, None).into();
    root.cast().unwrap()
}
