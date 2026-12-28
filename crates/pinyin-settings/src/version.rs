use crate::route::Route;
use serde::Deserialize;
use std::{ffi::OsString, io};

pub(crate) struct Launch {
    pub route: Route,
    running: Option<(String, String)>,
}

#[derive(Deserialize)]
struct Manifest {
    release_version: String,
    source_manifest_sha256: String,
}

fn valid_version(version: &str) -> bool {
    (3..=4).contains(&version.split('.').count())
        && version.split('.').all(|part| {
            part.parse::<u16>().is_ok_and(|n| n.to_string() == part)
        })
}

fn fingerprint(value: &str, len: usize) -> Option<String> {
    (value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value[..12].to_ascii_lowercase())
}

fn release(bytes: &[u8]) -> Option<(String, String)> {
    let manifest: Manifest = serde_json::from_slice(bytes).ok()?;
    if !valid_version(&manifest.release_version) {
        return None;
    }
    Some((manifest.release_version, fingerprint(&manifest.source_manifest_sha256, 64)?))
}

impl Launch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Self> {
        let mut args: Vec<_> = args.into_iter().collect();
        let mut running = None;
        if let Some(value) = args.last().and_then(|s| s.to_str())
            .and_then(|arg| arg.strip_prefix("--ime-release="))
        {
            let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "输入法版本参数无效。");
            let (version, build) = value.split_once('+').ok_or_else(invalid)?;
            if !valid_version(version) {
                return Err(invalid());
            }
            running = Some((version.to_owned(), fingerprint(build, 12).ok_or_else(invalid)?));
            args.pop();
        }
        Ok(Self { route: Route::parse(args)?, running })
    }

    #[cfg(windows)]
    pub fn version_info(&self) -> serde_json::Value {
        let exe = std::env::current_exe().ok();
        let packaged = exe.as_ref().and_then(|path| {
            let manifest = path.parent()?.parent()?.join("build-config.json");
            release(&std::fs::read(manifest).ok()?)
        });
        let mismatch = exe.zip(registered_dll()).is_some_and(|(exe, dll)| {
            let expected = exe.with_file_name("pinyin_tsf.dll");
            !expected.to_string_lossy().eq_ignore_ascii_case(&dll.to_string_lossy())
        });
        let (version, build) = packaged.unzip();
        let (running, running_build) = self.running.as_ref().map(|(v, b)| (v, b)).unzip();
        serde_json::json!({
            "version": version, "build": build,
            "arch": if cfg!(target_pointer_width = "64") { "x64" } else { "x86" },
            "running": running, "runningBuild": running_build,
            "registrationMismatch": mismatch,
        })
    }
}

// Read the merged view for this process, including any per-user override.
#[cfg(windows)]
fn registered_dll() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};

    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            w!("CLSID\\{F5DFA1B0-B81B-4262-A889-376B19C90620}\\InprocServer32"),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }.ok().ok()?;
    let end = buffer.iter().position(|&c| c == 0)?;
    Some(OsString::from_wide(&buffer[..end]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_running_dll_from_release_on_disk() {
        let parse = |args: &[&str]| Launch::parse(args.iter().map(OsString::from));
        assert!(parse(&[]).unwrap().running.is_none());
        let arg = "--ime-release=0.1.4+0123456789ab";
        let launch = parse(&["--page=pending", arg]).unwrap();
        assert_eq!(launch.route, Route::Pending);
        assert_eq!(launch.running, Some(("0.1.4".into(), "0123456789ab".into())));
        let config = serde_json::json!({
            "release_version": "0.1.5.1", "source_manifest_sha256": "a".repeat(64),
        });
        assert_eq!(release(config.to_string().as_bytes()), Some(("0.1.5.1".into(), "a".repeat(12))));
        assert_eq!(release(b"{}"), None);
        assert!(parse(&[arg, arg]).is_err());
        assert!(parse(&["--ime-release=1.2+abcdef"]).is_err());
        assert!(parse(&["--ime-release=1.2.3+badbadbadbad!"]).is_err());
    }
}
