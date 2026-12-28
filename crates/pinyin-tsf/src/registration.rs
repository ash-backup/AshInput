//! Machine-wide COM registration and the shared TSF profile.
use std::cell::Cell;
use std::ffi::{c_char, CStr};
use std::panic::catch_unwind;
use windows::core::{w, Error, Result, BOOL, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER,
    ERROR_PATH_NOT_FOUND, ERROR_TIMEOUT, E_UNEXPECTED, HANDLE, HMODULE, RPC_E_CHANGED_MODE, S_OK,
    WAIT_ABANDONED, WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, ITfCategoryMgr,
    ITfInputProcessorProfileMgr, GUID_TFCAT_TIP_KEYBOARD,
};

pub(crate) const CLSID_TIP: GUID = GUID::from_u128(0xf5dfa1b0_b81b_4262_a889_376b19c90620);
const PROFILE: GUID = GUID::from_u128(0x2ecc7d02_69c3_4137_bd1c_86cc66bc2317);
const ZH_CN: u16 = 0x0804;
const MODEL: PCWSTR = w!("ThreadingModel");
const PROFILE_DESCRIPTION: PCWSTR = w!("Description");
pub(crate) const DISPLAY_NAME: &str = "Ash输入法";

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: *const std::ffi::c_void, owner: BOOL, name: PCWSTR) -> HANDLE;
    fn WaitForSingleObject(handle: HANDLE, milliseconds: u32) -> WAIT_EVENT;
    fn ReleaseMutex(handle: HANDLE) -> BOOL;
}

struct RegistrationLock(HANDLE);

impl RegistrationLock {
    fn acquire() -> Result<Self> {
        // The name is shared by x86 and x64 installers in all logon sessions.
        let name = w!("Global\\PinyinTsf-F5DFA1B0-B81B-4262-A889-376B19C90620");
        let handle = unsafe { CreateMutexW(std::ptr::null(), false.into(), name) };
        if handle.is_invalid() {
            return Err(Error::from_win32());
        }
        let error = match unsafe { WaitForSingleObject(handle, 30_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Self(handle)),
            WAIT_TIMEOUT => ERROR_TIMEOUT.into(),
            WAIT_FAILED => Error::from_win32(),
            _ => E_UNEXPECTED.into(),
        };
        let _ = unsafe { CloseHandle(handle) };
        Err(error)
    }
}

impl Drop for RegistrationLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

// Keep the original HRESULT for COM clients. The PowerShell host reads these
// diagnostics on the calling thread immediately after a failed export.
thread_local! {
    static STAGE: Cell<&'static CStr> = const { Cell::new(c"start") };
    static ROLLBACK: Cell<HRESULT> = const { Cell::new(S_OK) };
}

#[no_mangle]
unsafe extern "system" fn PinyinTsfRegistrationStage(rollback: *mut HRESULT) -> *const c_char {
    if !rollback.is_null() {
        rollback.write(ROLLBACK.get());
    }
    STAGE.get().as_ptr()
}

fn undo(result: Result<()>) {
    if let Err(e) = result {
        if ROLLBACK.get() == S_OK {
            ROLLBACK.set(e.code());
        }
    }
}

struct Apartment(bool);
impl Apartment {
    fn enter() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self(false)); // The host already owns a different apartment.
        }
        hr.ok()?;
        Ok(Self(true))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) fn module_path() -> Result<HSTRING> {
    let mut module = HMODULE::default();
    let mut buf = vec![0; 32768];
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(DllRegisterServer as *const u16),
            &mut module,
        )?;
        let len = GetModuleFileNameW(Some(module), &mut buf) as usize;
        if len == 0 {
            return Err(Error::from_win32());
        }
        if len >= buf.len() {
            return Err(ERROR_INSUFFICIENT_BUFFER.into());
        }
        Ok(HSTRING::from_wide(&buf[..len]))
    }
}

fn absent(status: WIN32_ERROR) -> bool {
    matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

fn key_size(key: &HSTRING) -> Result<Option<(u32, u32)>> {
    let mut handle = HKEY::default();
    unsafe {
        let status = RegOpenKeyExW(HKEY_LOCAL_MACHINE, key, None, KEY_READ, &mut handle);
        if absent(status) {
            return Ok(None);
        }
        status.ok()?;
        let (mut subkeys, mut values) = (0, 0);
        let status = RegQueryInfoKeyW(
            handle,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        );
        let closed = RegCloseKey(handle);
        status.ok()?;
        closed.ok()?;
        Ok(Some((subkeys, values)))
    }
}

pub(crate) fn read_string(key: &HSTRING, name: PCWSTR, view: REG_ROUTINE_FLAGS) -> Result<Option<HSTRING>> {
    let mut buf = vec![0u16; 32768];
    let mut bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ | view,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if absent(status) {
        return Ok(None);
    }
    status.ok()?;
    Ok(Some(HSTRING::from_wide(
        &buf[..(bytes as usize / 2).saturating_sub(1)],
    )))
}

fn delete_result(status: WIN32_ERROR) -> Result<()> {
    if absent(status) {
        Ok(())
    } else {
        status.ok()
    }
}

fn delete_empty(key: &HSTRING) -> Result<()> {
    if key_size(key)? == Some((0, 0)) {
        delete_result(unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, key) })?;
    }
    Ok(())
}

fn ensure_key(key: &HSTRING) -> Result<()> {
    let mut handle = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            key,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut handle,
            None,
        )
        .ok()?;
        RegCloseKey(handle).ok()
    }
}

fn write_string(key: &HSTRING, name: PCWSTR, value: Option<&HSTRING>) -> Result<()> {
    unsafe {
        match value {
            Some(s) => RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                key,
                name,
                REG_SZ.0,
                Some(s.as_ptr().cast()),
                ((s.len() + 1) * 2) as u32,
            )
            .ok(),
            None => delete_result(RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key, name)),
        }
    }
}

/// Snapshot just the two values we own. Never delete a foreign DLL's class
/// when a stale installer runs from a different directory.
struct ClassRegistration {
    root: HSTRING,
    server: HSTRING,
    had_root: bool,
    had_server: bool,
    dll: Option<HSTRING>,
    model: Option<HSTRING>,
}

impl ClassRegistration {
    fn load() -> Result<Self> {
        let root = format!(r"SOFTWARE\Classes\CLSID\{{{CLSID_TIP:?}}}");
        let server = HSTRING::from(format!(r"{root}\InprocServer32"));
        let root = HSTRING::from(root);
        let dll = read_string(&server, PCWSTR::null(), REG_ROUTINE_FLAGS::default())?;
        Ok(Self {
            had_root: key_size(&root)?.is_some(),
            had_server: key_size(&server)?.is_some(),
            model: read_string(&server, MODEL, REG_ROUTINE_FLAGS::default())?,
            root,
            server,
            dll,
        })
    }

    fn verify_owner(&self, path: &HSTRING) -> Result<()> {
        if let Some(old) = &self.dll {
            if !old.is_empty()
                && old != path
                && !old
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            {
                STAGE.set(c"InprocServer32 owned by another DLL path");
                return Err(ERROR_ALREADY_EXISTS.into());
            }
        }
        Ok(())
    }

    fn other_server_exists(&self) -> Result<bool> {
        let view = if cfg!(target_pointer_width = "64") {
            RRF_SUBKEY_WOW6432KEY
        } else {
            RRF_SUBKEY_WOW6464KEY
        };
        let other = read_string(&self.server, PCWSTR::null(), view)?;
        // On 32-bit Windows WOW64 flags are ignored and the lookup sees our own value.
        Ok(other.as_ref().is_some_and(|path| !path.is_empty()) && other != self.dll)
    }

    fn install(&self, path: &HSTRING) -> Result<()> {
        STAGE.set(c"InprocServer32");
        write_string(&self.server, PCWSTR::null(), Some(path))?;
        STAGE.set(c"ThreadingModel");
        write_string(&self.server, MODEL, Some(&HSTRING::from("Apartment")))
    }

    fn remove(&self) -> Result<()> {
        STAGE.set(c"remove InprocServer32");
        write_string(&self.server, PCWSTR::null(), None)?;
        write_string(&self.server, MODEL, None)?;
        delete_empty(&self.server)?;
        STAGE.set(c"remove CLSID");
        delete_empty(&self.root)
    }

    fn restore(&self) {
        if self.had_server {
            undo(ensure_key(&self.server));
            undo(write_string(
                &self.server,
                PCWSTR::null(),
                self.dll.as_ref(),
            ));
            undo(write_string(&self.server, MODEL, self.model.as_ref()));
        } else {
            undo(write_string(&self.server, PCWSTR::null(), None));
            undo(write_string(&self.server, MODEL, None));
            undo(delete_empty(&self.server));
        }
        if self.had_root && !self.had_server {
            undo(ensure_key(&self.root));
        } else if !self.had_root {
            undo(delete_empty(&self.root));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Class,
    Keyboard,
    Profile,
}

struct State {
    class: bool,
    keyboard: bool,
    profile: bool,
}

// Roll back the failed step too. A registry write or TSF call can fail after
// modifying the store.
fn transition(
    install: bool,
    before: State,
    mut apply: impl FnMut(Part, bool) -> Result<()>,
    restore_class: impl Fn(),
) -> Result<()> {
    use Part::*;
    let mut steps = [
        (Class, before.class),
        (Profile, before.profile),
        (Keyboard, before.keyboard),
    ];
    if !install {
        steps.reverse();
    }
    for (i, (part, present)) in steps.iter().copied().enumerate() {
        if present == install {
            continue;
        }
        if let Err(e) = apply(part, install) {
            let failed_stage = STAGE.get();
            for &(done, was_present) in steps[..=i].iter().rev() {
                if was_present != install {
                    if done == Class {
                        restore_class();
                    } else {
                        undo(apply(done, was_present));
                    }
                }
            }
            STAGE.set(failed_stage);
            return Err(e);
        }
    }
    Ok(())
}

struct Managers {
    profiles: ITfInputProcessorProfileMgr,
    categories: ITfCategoryMgr,
}

struct TsfKeys {
    profile: HSTRING,
    category: HSTRING,
    item: HSTRING,
}

impl TsfKeys {
    fn new() -> Self {
        let tip = format!(r"SOFTWARE\Microsoft\CTF\TIP\{{{CLSID_TIP:?}}}");
        Self {
            profile: HSTRING::from(format!(
                r"{tip}\LanguageProfile\0x{ZH_CN:08X}\{{{PROFILE:?}}}"
            )),
            category: HSTRING::from(format!(
                r"{tip}\Category\Category\{{{GUID_TFCAT_TIP_KEYBOARD:?}}}\{{{CLSID_TIP:?}}}"
            )),
            item: HSTRING::from(format!(
                r"{tip}\Category\Item\{{{CLSID_TIP:?}}}\{{{GUID_TFCAT_TIP_KEYBOARD:?}}}"
            )),
        }
    }

    fn present(&self, part: Part, require_complete: bool) -> Result<bool> {
        match part {
            Part::Keyboard => {
                STAGE.set(c"read TSF keyboard category");
                let category = key_size(&self.category)?.is_some();
                let item = key_size(&self.item)?.is_some();
                Ok(if require_complete {
                    category && item
                } else {
                    category || item
                })
            }
            Part::Profile => {
                STAGE.set(c"read TSF profile (zh-CN)");
                Ok(key_size(&self.profile)?.is_some())
            }
            Part::Class => unreachable!(),
        }
    }
}

impl Managers {
    fn open() -> Result<Self> {
        STAGE.set(c"ITfInputProcessorProfileMgr");
        let profiles = unsafe {
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?
        };
        STAGE.set(c"ITfCategoryMgr");
        let categories =
            unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)? };
        Ok(Self {
            profiles,
            categories,
        })
    }

    fn keyboard(&self, install: bool) -> Result<()> {
        unsafe {
            if install {
                STAGE.set(c"RegisterCategory(keyboard)");
                self.categories
                    .RegisterCategory(&CLSID_TIP, &GUID_TFCAT_TIP_KEYBOARD, &CLSID_TIP)
            } else {
                STAGE.set(c"UnregisterCategory(keyboard)");
                self.categories
                    .UnregisterCategory(&CLSID_TIP, &GUID_TFCAT_TIP_KEYBOARD, &CLSID_TIP)
            }
        }
    }

    fn profile(&self, install: bool) -> Result<()> {
        unsafe {
            if install {
                STAGE.set(c"RegisterProfile(zh-CN)");
                let name = HSTRING::from(DISPLAY_NAME);
                // This profile is shared by all registered DLL architectures.
                let icon = w!("");
                let no_icon = icon.as_wide();
                self.profiles.RegisterProfile(
                    &CLSID_TIP,
                    ZH_CN,
                    &PROFILE,
                    &name,
                    no_icon,
                    0,
                    Default::default(),
                    0,
                    true,
                    0,
                )
            } else {
                STAGE.set(c"UnregisterProfile(zh-CN)");
                self.profiles
                    .UnregisterProfile(&CLSID_TIP, ZH_CN, &PROFILE, 0)
            }
        }
    }
}

fn change(install: bool) -> Result<()> {
    STAGE.set(c"acquire registration lock");
    let _lock = RegistrationLock::acquire()?;
    STAGE.set(c"module path");
    let path = module_path()?;
    STAGE.set(c"read InprocServer32");
    let class = ClassRegistration::load()?;
    class.verify_owner(&path)?;
    STAGE.set(c"read alternate InprocServer32 view");
    if !install && class.other_server_exists()? {
        return class.remove().inspect_err(|_| class.restore());
    }
    // Repair incomplete registrations on install. Remove even an empty root.
    let present = if install {
        class.dll.as_ref().is_some_and(|dll| !dll.is_empty())
            && class.model.as_ref().is_some_and(|m| m == "Apartment")
    } else {
        class.had_root
    };
    let keys = TsfKeys::new();
    let before = State {
        class: present,
        profile: keys.present(Part::Profile, install)?,
        keyboard: keys.present(Part::Keyboard, install)?,
    };
    STAGE.set(c"CoInitializeEx");
    let _apartment = Apartment::enter()?;
    let managers = Managers::open()?;
    // The installer retains the existing profile and its per-user enablement.
    let mut previous_description = None;
    if install && before.profile {
        STAGE.set(c"update TSF profile description");
        let name = HSTRING::from(DISPLAY_NAME);
        let current = read_string(&keys.profile, PROFILE_DESCRIPTION, REG_ROUTINE_FLAGS(0))?;
        if current.as_ref() != Some(&name) {
            write_string(&keys.profile, PROFILE_DESCRIPTION, Some(&name))?;
            previous_description = Some(current);
        }
    }
    let result = transition(
        install,
        before,
        |part, add| match part {
            Part::Class if add => class.install(&path),
            Part::Class => class.remove(),
            _ if keys.present(part, add)? == add => Ok(()),
            Part::Keyboard => managers.keyboard(add),
            Part::Profile => managers.profile(add),
        },
        || class.restore(),
    );
    if result.is_err() {
        if let Some(previous) = previous_description {
            undo(write_string(&keys.profile, PROFILE_DESCRIPTION, previous.as_ref()));
        }
    }
    result
}

fn run(install: bool) -> HRESULT {
    ROLLBACK.set(S_OK);
    match catch_unwind(|| change(install)) {
        Ok(Ok(())) => S_OK,
        Ok(Err(e)) => e.code(),
        Err(_) => E_UNEXPECTED,
    }
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    run(true)
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    run(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use Part::*;

    #[test]
    fn read_only_tsf_preflight() -> Result<()> {
        let _lock = RegistrationLock::acquire()?;
        let path = module_path()?;
        assert!(!path.is_empty());
        let class = ClassRegistration::load()?;
        class.other_server_exists()?;
        let keys = TsfKeys::new();
        keys.present(Keyboard, true)?;
        keys.present(Profile, true)?;
        let _apartment = Apartment::enter()?;
        let mgr = Managers::open()?;
        unsafe { mgr.profiles.EnumProfiles(ZH_CN)? };
        Ok(())
    }

    #[test]
    fn repeated_install_and_remove_are_noops() {
        for install in [true, false] {
            let state = State {
                class: install,
                keyboard: install,
                profile: install,
            };
            transition(
                install,
                state,
                |_, _| panic!("unexpected write"),
                || panic!(),
            )
            .unwrap();
        }
    }

    #[test]
    fn failed_install_preserves_existing_profile_and_restores_class() {
        for existing in [true, false] {
            let state = State {
                class: false,
                keyboard: false,
                profile: existing,
            };
            let calls = RefCell::new(Vec::new());
            let result = transition(
                true,
                state,
                |part, add| {
                    calls.borrow_mut().push((part, add));
                    if part == Keyboard && add {
                        Err(E_UNEXPECTED.into())
                    } else {
                        Ok(())
                    }
                },
                || calls.borrow_mut().push((Class, false)),
            );
            assert_eq!(result.unwrap_err().code(), E_UNEXPECTED);
            let expected = if existing {
                vec![
                    (Class, true),
                    (Keyboard, true),
                    (Keyboard, false),
                    (Class, false),
                ]
            } else {
                vec![
                    (Class, true),
                    (Profile, true),
                    (Keyboard, true),
                    (Keyboard, false),
                    (Profile, false),
                    (Class, false),
                ]
            };
            assert_eq!(calls.into_inner(), expected);
        }
    }

    #[test]
    fn failed_uninstall_restores_class_profile_then_category() {
        let state = State {
            class: true,
            keyboard: true,
            profile: true,
        };
        let calls = RefCell::new(Vec::new());
        let result = transition(
            false,
            state,
            |part, add| {
                calls.borrow_mut().push((part, add));
                if part == Class {
                    Err(E_UNEXPECTED.into())
                } else {
                    Ok(())
                }
            },
            || calls.borrow_mut().push((Class, true)),
        );
        assert_eq!(result.unwrap_err().code(), E_UNEXPECTED);
        assert_eq!(
            calls.into_inner(),
            [
                (Keyboard, false),
                (Profile, false),
                (Class, false),
                (Class, true),
                (Profile, true),
                (Keyboard, true)
            ]
        );
    }
}
