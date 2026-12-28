#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod accounts;
#[cfg(any(windows, test))]
mod host;

#[cfg(any(windows, test))]
mod route;
#[cfg(any(windows, test))]
mod version;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let result = version::Launch::parse(std::env::args_os().skip(1))
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(host::run);
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            host::show_startup_error(&error.to_string());
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("pinyin-settings requires Windows 10 or 11");
    std::process::ExitCode::FAILURE
}
