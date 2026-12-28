//! In-process COM class factory and DLL lifetime accounting.
use std::ffi::c_void;
use std::panic::catch_unwind;
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard};

use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

use crate::registration::CLSID_TIP;

struct Counts {
    objects: usize,
    locks: usize,
}

// Read both counters together. LockServer can outlive the factory that acquired it.
fn counts() -> MutexGuard<'static, Counts> {
    static COUNTS: Mutex<Counts> = Mutex::new(Counts {
        objects: 0,
        locks: 0,
    });
    COUNTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keep as the last field of each factory, service and deferred edit session.
/// TSF can hold the edit session beyond the lifetime of its processor.
#[must_use]
#[derive(Debug)]
pub(crate) struct ModuleGuard(());

impl ModuleGuard {
    pub(crate) fn new() -> Self {
        counts().objects += 1;
        Self(())
    }
}

impl Drop for ModuleGuard {
    fn drop(&mut self) {
        counts().objects -= 1;
    }
}

#[implement(IClassFactory, Agile = false)]
struct Factory {
    _module: ModuleGuard,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<'_, IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { out.write(null_mut()) };
        if iid.is_null() {
            return Err(E_POINTER.into());
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        catch_unwind(|| {
            let processor = crate::service::create_processor()?;
            unsafe { processor.query(iid, out).ok() }
        })
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        // A mismatched unlock must never decrement a live object's count.
        let mut state = counts();
        state.locks = if lock.as_bool() {
            state.locks.checked_add(1)
        } else {
            state.locks.checked_sub(1)
        }
        .ok_or(E_UNEXPECTED)?;
        Ok(())
    }
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    let state = counts();
    if state.locks == 0 && state.objects == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// # Safety
/// COM supplies readable GUIDs and space for one returned interface pointer.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    out.write(null_mut());
    if clsid.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if *clsid != CLSID_TIP {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    catch_unwind(|| {
        let factory: IClassFactory = Factory {
            _module: ModuleGuard::new(),
        }
        .into();
        factory.query(iid, out)
    })
    .unwrap_or(E_UNEXPECTED)
}
