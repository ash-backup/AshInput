use crate::registration::module_path;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_FAIL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    Settings,
    AccountPicker,
    Pending,
}

impl SettingsPage {
    pub fn launch(self) -> Result<()> {
        let dll = module_path()?;
        self.launch_from(&PathBuf::from(OsString::from_wide(&dll)))
    }

    fn executable(dll: &Path) -> Result<PathBuf> {
        if !dll.is_absolute() || dll.file_name().is_none() {
            return Err(Error::new(E_FAIL, "无法定位输入法 DLL 所在目录。"));
        }
        Ok(dll.with_file_name("pinyin-settings.exe"))
    }

    fn argument(self) -> Option<&'static str> {
        match self {
            Self::Settings => None,
            Self::AccountPicker => Some("--account-picker"),
            Self::Pending => Some("--page=pending"),
        }
    }

    fn launch_from(self, dll: &Path) -> Result<()> {
        let executable = Self::executable(dll)?;
        Command::new(&executable)
            .args(self.argument())
            // The DLL in this host may predate the files now in its directory.
            .args(option_env!("PINYIN_RELEASE").map(|id| format!("--ime-release={id}")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| {
                let code = error.raw_os_error().map_or(E_FAIL, |code| {
                    windows::core::HRESULT::from_win32(code as u32)
                });
                Error::new(
                    code,
                    format!("无法启动设置中心。\n{}\n{error}", executable.display()),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_routes_resolve_beside_the_dll_and_report_a_missing_executable() {
        let dll = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("no-such-shell-installation")
            .join("pinyin_tsf.dll");
        let expected = dll.with_file_name("pinyin-settings.exe");
        assert_eq!(SettingsPage::executable(&dll).unwrap(), expected);
        assert_eq!(SettingsPage::Settings.argument(), None);
        assert_eq!(
            SettingsPage::AccountPicker.argument(),
            Some("--account-picker")
        );
        assert_eq!(SettingsPage::Pending.argument(), Some("--page=pending"));
        assert!(SettingsPage::executable(Path::new("pinyin_tsf.dll")).is_err());
        let error = SettingsPage::Pending.launch_from(&dll).unwrap_err();
        assert!(
            error.message().contains(&*expected.to_string_lossy()),
            "{error}"
        );
        assert!(
            matches!(error.code().0 as u32, 0x80070002 | 0x80070003),
            "{error}"
        );
    }
}
