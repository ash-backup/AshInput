use pinyin_profiles::ProfileStore;
use pinyin_settings::dictionary;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io, path::PathBuf, sync::mpsc, thread};

use crate::accounts::{open_file, select_export, Accounts, FileDialogs, ReplyValue};

#[derive(Deserialize)]
struct Request {
    id: Value,
    cmd: String,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Serialize)]
struct Reply {
    id: Value,
    ok: bool,
    value: Value,
    error: Option<String>,
}

impl Reply {
    fn from_result(id: Value, result: ReplyValue) -> Self {
        match result {
            Ok(value) => Self {
                id,
                ok: true,
                value,
                error: None,
            },
            Err(error) => Self {
                id,
                ok: false,
                value: Value::Null,
                error: Some(error),
            },
        }
    }
}

struct Work {
    request: Request,
    save_path: Option<PathBuf>,
}

#[cfg(windows)]
fn writes_file_or_imports(cmd: &str) -> bool {
    matches!(cmd, "words.google.confirm" | "config.import" | "config.export")
}

enum WorkerEvent {
    Analysing(Value),
    Reply { cmd: String, reply: Reply },
}

fn prepare(files: &dyn FileDialogs, request: Request) -> Result<Work, Reply> {
    let save_path = match request.cmd.as_str() {
        "file.open" => return Err(Reply::from_result(request.id, open_file(files, request.args))),
        "config.export" => match select_export(files, &request.args) {
            Ok(Some(path)) => Some(path),
            result => return Err(Reply::from_result(request.id, result.map(|_| Value::Null))),
        },
        _ => None,
    };
    Ok(Work { request, save_path })
}

fn spawn_worker(
    store: ProfileStore,
    emit: impl Fn(WorkerEvent) + Send + 'static,
) -> io::Result<mpsc::Sender<Work>> {
    let (jobs, queued) = mpsc::channel::<Work>();
    thread::Builder::new().name("settings-profile-io".into()).spawn(move || {
        let mut accounts = Accounts::default();
        let mut imports = dictionary::Imports::default();
        for Work { request, save_path } in queued {
            let Request { id, cmd, args } = request;
            let result = if cmd.starts_with("words.google.") {
                imports.handle(&store, &cmd, args, || emit(WorkerEvent::Analysing(id.clone())))
            } else if cmd.starts_with("words.") {
                dictionary::handle(&store, &cmd, args)
            } else {
                accounts.handle(&store, &cmd, args, save_path.as_deref())
            };
            emit(WorkerEvent::Reply { cmd, reply: Reply::from_result(id, result) });
        }
    })?;
    Ok(jobs)
}

#[cfg(windows)]
pub(crate) use native::{run, show_startup_error};

#[cfg(windows)]
mod native {
    use crate::version::Launch;
    use std::borrow::Cow;
    use std::error::Error;
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use tao::dpi::{LogicalSize, PhysicalPosition};
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::platform::windows::WindowExtWindows;
    use tao::window::{Window, WindowBuilder};
    use windows::core::{w, Interface, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        Common::COMDLG_FILTERSPEC, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
        IFileSaveDialog, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, MessageBoxW, MB_ICONERROR, MB_OK};
    use wry::http::{self, Method, StatusCode};
    use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

    use super::{prepare, spawn_worker, writes_file_or_imports, FileDialogs, ProfileStore, Reply, Request, Value, WorkerEvent};
    use crate::accounts::FileKind;

    const SCHEME: &str = "pinyin-settings";
    const DOMAIN: &str = "pinyin-settings.localhost";
    const PAGE: &str = "pinyin-settings://localhost/index.html";
    const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

    enum HostEvent {
        Request(String),
        Worker(WorkerEvent),
        ClosePicker,
    }

    pub(crate) fn run(launch: Launch) -> Result<(), Box<dyn Error>> {
        let store = ProfileStore::open_local()?;
        let initial = store.snapshot()?;
        let (mode, page) = launch.route.ui(initial.needs_setup);
        let version = serde_json::to_string(&launch.version_info())?;
        let picker = mode == "account-picker";
        let mut event_loop = EventLoopBuilder::<HostEvent>::with_user_event().build();
        let _com = ComApartment::new()?;
        let (work, pointer) = work_area()?;
        let window = WindowBuilder::new()
            .with_title(if picker {
                "切换账号"
            } else {
                "Ash输入法设置"
            })
            .with_position(PhysicalPosition::new(work.left, work.top))
            .with_visible(false)
            .with_resizable(!picker)
            .with_maximizable(!picker)
            .with_minimizable(!picker)
            .build(&event_loop)?;
        let rows = initial.accounts.len().clamp(1, 6);
        place_window(&window, work, pointer, picker, rows);
        let files = NativeDialogs(HWND(window.hwnd() as *mut c_void));

        let cache = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unset")?)
            .join("PinyinInput")
            .join("settings-webview");
        let mut context = WebContext::new(Some(cache));
        let proxy = event_loop.create_proxy();
        let worker_proxy = proxy.clone();
        let jobs = spawn_worker(store, move |event| {
            let _ = worker_proxy.send_event(HostEvent::Worker(event));
        })?;
        let ipc_proxy = proxy.clone();
        let webview = WebViewBuilder::new_with_web_context(&mut context)
            .with_https_scheme(true)
            .with_custom_protocol(SCHEME.into(), |_, request| asset(request))
            .with_initialization_script_for_main_only(
                format!("window.settingsMode = '{mode}'; window.settingsPage = '{page}'; window.settingsVersion = {version};"),
                true,
            )
            .with_ipc_handler(move |request| {
                if local_page(request.uri()) {
                    let _ = ipc_proxy.send_event(HostEvent::Request(request.into_body()));
                }
            })
            .with_navigation_handler(|url| url.parse().is_ok_and(|uri| local_page(&uri)))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_default_context_menus(false)
            .with_browser_accelerator_keys(false)
            .with_devtools(false)
            .with_url(PAGE)
            .build(&window)
            .map_err(|error| {
                format!(
                    "无法初始化 WebView2，请确认已安装 Microsoft Edge WebView2 Runtime。\n{error}"
                )
            })?;
        window.set_visible(true);

        let mut picker_closing = false;
        let mut pending_file_writes = 0;
        event_loop.run_return(|event, _, flow| {
            *flow = ControlFlow::Wait;
            let (reply, close_after_reply) = match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } if pending_file_writes == 0 => {
                    *flow = ControlFlow::Exit;
                    return;
                }
                Event::UserEvent(HostEvent::ClosePicker) => {
                    *flow = ControlFlow::Exit;
                    return;
                }
                Event::UserEvent(HostEvent::Worker(WorkerEvent::Analysing(id))) => {
                    let _ = webview.evaluate_script(&format!("window.settingsAnalysing?.({id});"));
                    return;
                }
                Event::UserEvent(HostEvent::Worker(WorkerEvent::Reply { cmd, reply })) => {
                    if writes_file_or_imports(&cmd) {
                        pending_file_writes -= 1;
                    }
                    let close = picker && cmd == "account.switch" && reply.ok;
                    (reply, close)
                }
                Event::UserEvent(HostEvent::Request(body)) if !picker_closing => {
                    match serde_json::from_str::<Request>(&body) {
                        Ok(request) if picker && request.cmd == "picker.close" =>
                            (Reply::from_result(request.id, Ok(Value::Null)), true),
                        Ok(request) => match prepare(&files, request) {
                            Err(reply) => (reply, false),
                            Ok(work) => {
                                let writing = writes_file_or_imports(&work.request.cmd);
                                match jobs.send(work) {
                                    Ok(()) => {
                                        pending_file_writes += usize::from(writing);
                                        return;
                                    }
                                    Err(error) => (Reply::from_result(error.0.request.id, Err("设置后台已停止。".into())), false),
                                }
                            }
                        },
                        Err(error) => (Reply::from_result(
                            serde_json::from_str::<Value>(&body)
                                .ok()
                                .and_then(|value| value.get("id").cloned())
                                .unwrap_or(Value::Null),
                            Err(format!("命令消息无效：{error}")),
                        ), false),
                    }
                }
                _ => return,
            };
            let json = serde_json::to_string(&reply).expect("serialize reply");
            let payload = serde_json::to_string(&json).expect("serialize JSON string");
            let script = format!("window.settingsReply?.(JSON.parse({payload}));");
            if close_after_reply {
                picker_closing = true;
                let close = proxy.clone();
                if webview.evaluate_script_with_callback(&script, move |_| {
                    let _ = close.send_event(HostEvent::ClosePicker);
                }).is_err() {
                    *flow = ControlFlow::Exit;
                }
            } else {
                let _ = webview.evaluate_script(&script);
            }
        });
        Ok(())
    }

    fn local_origin(uri: &http::Uri) -> bool {
        uri.scheme_str() == Some("https")
            && uri
                .authority()
                .is_some_and(|value| value.as_str() == DOMAIN)
    }

    fn local_page(uri: &http::Uri) -> bool {
        local_origin(uri) && uri.path() == "/index.html"
    }

    fn asset(request: http::Request<Vec<u8>>) -> http::Response<Cow<'static, [u8]>> {
        let uri = request.uri();
        // Wry translates the WebView2 origin back to the registered scheme for asset requests.
        let embedded = uri.scheme_str() == Some(SCHEME)
            && uri
                .authority()
                .is_some_and(|value| value.as_str() == "localhost");
        let resource: Option<(&str, &'static [u8])> = if embedded && request.method() == Method::GET
        {
            match request.uri().path() {
                "/index.html" => Some((
                    "text/html; charset=utf-8",
                    include_bytes!("../ui/index.html"),
                )),
                "/styles.css" => Some((
                    "text/css; charset=utf-8",
                    include_bytes!("../ui/styles.css"),
                )),
                "/app.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("../ui/app.js"),
                )),
                "/dictionary.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("../ui/dictionary.js"),
                )),
                _ => None,
            }
        } else {
            None
        };
        let response = http::Response::builder()
            .header("Content-Security-Policy", CSP)
            .header("X-Content-Type-Options", "nosniff");
        match resource {
            Some((content_type, bytes)) => response
                .header("Content-Type", content_type)
                .body(bytes.into()),
            None => response
                .status(StatusCode::NOT_FOUND)
                .body(Cow::Borrowed(&b""[..])),
        }
        .expect("static asset response headers")
    }

    fn work_area() -> windows::core::Result<(RECT, POINT)> {
        let mut pointer = POINT::default();
        unsafe { GetCursorPos(&mut pointer)? };
        let monitor = unsafe { MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
        Ok((info.rcWork, pointer))
    }

    fn place_window(window: &Window, work: RECT, pointer: POINT, picker: bool, rows: usize) {
        let scale = window.scale_factor();
        let outer = window.outer_size();
        let inner = window.inner_size();
        let border_width = outer.width.saturating_sub(inner.width);
        let border_height = outer.height.saturating_sub(inner.height);
        let (desired_width, desired_height): (f64, f64) = if picker {
            // The embedded 260 DIP picker has 8 DIP of padding on each side.
            (276.0, 126.0 + 44.0 * rows as f64)
        } else {
            (1120.0, 820.0)
        };
        let width = desired_width
            .min(((f64::from(work.right - work.left) - f64::from(border_width)) / scale).max(1.0));
        let height = desired_height
            .min(((f64::from(work.bottom - work.top) - f64::from(border_height)) / scale).max(1.0));
        window.set_inner_size(LogicalSize::new(width, height));
        let horizontal_space = (work.right - work.left - window.outer_size().width as i32).max(0);
        let vertical_space = (work.bottom - work.top - window.outer_size().height as i32).max(0);
        let (x, y) = if picker {
            (
                pointer.x.clamp(work.left, work.left + horizontal_space),
                pointer.y.clamp(work.top, work.top + vertical_space),
            )
        } else {
            (
                work.left + horizontal_space / 2,
                work.top + vertical_space / 2,
            )
        };
        window.set_outer_position(PhysicalPosition::new(x, y));
    }

    struct ComApartment;

    impl ComApartment {
        fn new() -> windows::core::Result<Self> {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
            Ok(Self)
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }

    struct NativeDialogs(HWND);

    impl FileDialogs for NativeDialogs {
        fn open(&self, kind: FileKind) -> Result<Option<PathBuf>, String> {
            self.select(kind, false)
                .map_err(|error| format!("无法打开文件选择器：{error}"))
        }

        fn save_config(&self) -> Result<Option<PathBuf>, String> {
            self.select(FileKind::Config, true)
                .map_err(|error| format!("无法打开保存对话框：{error}"))
        }
    }

    impl NativeDialogs {
        fn select(&self, kind: FileKind, save: bool) -> windows::core::Result<Option<PathBuf>> {
            let (title, pattern) = match kind {
                FileKind::Config => (w!("输入法配置 (*.json)"), w!("*.json")),
                FileKind::Google => (w!("Google 拼音词库 (*.txt; *.dic)"), w!("*.txt;*.dic")),
            };
            unsafe {
                let dialog: IFileDialog = if save {
                    CoCreateInstance::<_, IFileSaveDialog>(
                        &FileSaveDialog,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )?
                    .cast()?
                } else {
                    CoCreateInstance::<_, IFileOpenDialog>(
                        &FileOpenDialog,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )?
                    .cast()?
                };
                dialog
                    .SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT)?;
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: title,
                    pszSpec: pattern,
                }])?;
                if save {
                    dialog.SetFileName(w!("Ash输入法配置.json"))?;
                    dialog.SetDefaultExtension(w!("json"))?;
                }
                match dialog.Show(Some(self.0)) {
                    Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                        return Ok(None)
                    }
                    result => result?,
                }
                let display_name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(OsString::from_wide(display_name.as_wide()));
                CoTaskMemFree(Some(display_name.0.cast()));
                Ok(Some(path))
            }
        }
    }

    pub(crate) fn show_startup_error(error: &str) {
        let message = HSTRING::from(format!("无法启动 Ash输入法设置。\n\n{error}"));
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                w!("Ash输入法设置"),
                MB_OK | MB_ICONERROR,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::path::PathBuf;

    use pinyin_profiles::{ExportSections, Shortcuts, UserWord, Word};
    use serde_json::json;

    use super::*;
    use crate::accounts::FileKind;

    #[derive(Default)]
    struct Dialogs {
        opened: Option<PathBuf>,
        saved: Option<PathBuf>,
        last_open_kind: Cell<Option<FileKind>>,
    }

    impl FileDialogs for Dialogs {
        fn open(&self, kind: FileKind) -> Result<Option<PathBuf>, String> {
            self.last_open_kind.set(Some(kind));
            Ok(self.opened.clone())
        }

        fn save_config(&self) -> Result<Option<PathBuf>, String> {
            Ok(self.saved.clone())
        }
    }

    struct Fixture {
        directory: tempfile::TempDir,
        store: ProfileStore,
        jobs: mpsc::Sender<Work>,
        events: mpsc::Receiver<WorkerEvent>,
        analysing: Vec<Value>,
        dialogs: Dialogs,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let store = ProfileStore::open(directory.path()).unwrap();
            let (jobs, events) = Self::dispatcher(&store);
            Self {
                directory,
                store,
                jobs,
                events,
                analysing: Vec::new(),
                dialogs: Dialogs::default(),
            }
        }

        fn dispatcher(store: &ProfileStore) -> (mpsc::Sender<Work>, mpsc::Receiver<WorkerEvent>) {
            let (events_tx, events) = mpsc::channel();
            let jobs = spawn_worker(store.clone(), move |event| {
                let _ = events_tx.send(event);
            }).unwrap();
            (jobs, events)
        }

        fn call(&mut self, cmd: &str, args: Value) -> Reply {
            let request =
                serde_json::from_value(json!({ "id": 23, "cmd": cmd, "args": args })).unwrap();
            let reply = match prepare(&self.dialogs, request) {
                Err(reply) => reply,
                Ok(work) => {
                    assert!(self.jobs.send(work).is_ok());
                    loop {
                        match self.events.recv_timeout(std::time::Duration::from_secs(60)).unwrap() {
                            WorkerEvent::Analysing(id) => self.analysing.push(id),
                            WorkerEvent::Reply { cmd: completed, reply } => {
                                assert_eq!(completed, cmd);
                                break reply;
                            }
                        }
                    }
                }
            };
            assert_eq!(reply.id, 23);
            assert_eq!(reply.ok, reply.error.is_none());
            reply
        }

        fn ok(&mut self, cmd: &str, args: Value) -> Value {
            let reply = self.call(cmd, args);
            assert!(reply.ok, "{cmd}: {:?}", reply.error);
            reply.value
        }

        fn reopen(&self) -> ProfileStore {
            ProfileStore::open(self.directory.path()).unwrap()
        }

        fn slots(&self) -> [Option<Vec<u8>>; 2] {
            ["profiles-a.json", "profiles-b.json"]
                .map(|slot| fs::read(self.directory.path().join(slot)).ok())
        }
    }

    #[test]
    fn wizard_cancel_reopen_finish_and_rerun_merge_the_latest_profile() {
        let mut fixture = Fixture::new();
        let state = fixture.ok("state", json!({}));
        let original_slots = fixture.slots();
        assert_eq!(state["needs_setup"], true);
        assert_eq!(state["accounts"][0]["name"], "默认账号");
        // Closing the UI discards the draft. A separate store open sees the same snapshot.
        (fixture.jobs, fixture.events) = Fixture::dispatcher(&fixture.reopen());
        assert!(fixture.reopen().snapshot().unwrap().needs_setup);
        assert_eq!(fixture.slots(), original_slots);

        let current = fixture.store.snapshot().unwrap().current;
        let word = UserWord {
            manual_weight: false,
            word: Word::new("青竹", "青竹", "qing zhu").unwrap(),
            weight: 62,
        };
        fixture
            .reopen()
            .add_user_word(current, word.clone())
            .unwrap();
        let completed = fixture.ok(
            "wizard.finish",
            json!({
                "account_id": current, "name": " 书房 ",
                "input": {"traditional": true, "collect_temporary_words": false},
                "appearance": {"theme": "dark"}
            }),
        );
        assert_eq!(completed["needs_setup"], false);
        assert_eq!(completed["accounts"][0]["name"], "书房");
        assert_eq!(
            completed["accounts"][0]["data"]["input"]["traditional"],
            true
        );
        assert_eq!(
            completed["accounts"][0]["data"]["appearance"]["theme"],
            "dark"
        );
        assert_eq!(
            fixture.reopen().user_words(current).unwrap(),
            [word.clone()]
        );

        fixture.ok("wizard.finish", json!({
            "account_id": current, "name": "书房", "input": {}, "appearance": {"accent": "lake_blue"}
        }));
        let reopened = fixture.reopen().snapshot().unwrap();
        let data = &reopened.account(current).unwrap().data;
        assert!(!reopened.needs_setup);
        assert!(data.input.traditional);
        assert_eq!(data.appearance.theme, pinyin_profiles::Theme::Dark);
        assert_eq!(data.user_words, [word]);
    }

    #[test]
    fn wizard_skip_and_failed_completion_leave_consistent_snapshots() {
        let mut fixture = Fixture::new();
        let current = fixture.store.snapshot().unwrap().current;
        let pending = fixture.directory.path().join("profiles.pending");
        fs::create_dir(&pending).unwrap();
        let before = fixture.slots();
        assert!(!fixture.call("wizard.finish", json!({
            "account_id": current, "name": "失败不写入", "input": {"english": true}, "appearance": {"font_size": 24}
        })).ok);
        assert_eq!(fixture.slots(), before);
        let reopened = fixture.reopen().snapshot().unwrap();
        assert!(reopened.needs_setup);
        assert!(!reopened.account(current).unwrap().data.input.english);

        fs::remove_dir(&pending).unwrap();
        fixture.ok("wizard.skip", json!({"account_id": current}));
        let reopened = fixture.reopen().snapshot().unwrap();
        assert!(!reopened.needs_setup);
        let profile = reopened.account(current).unwrap();
        assert_eq!(profile.name, "默认账号");
        assert!(!profile.data.input.collect_temporary_words);
        let before = fixture.slots();
        fixture.ok("wizard.skip", json!({"account_id": current}));
        assert_eq!(fixture.slots(), before);
    }

    #[test]
    fn candidate_shortcut_patches_validate_and_restore_one_account_atomically() {
        let mut fixture = Fixture::new();
        let original = fixture.store.snapshot().unwrap().current;
        let work = fixture.store.create_account("工作").unwrap();
        let defaults = serde_json::to_value(Shortcuts::default()).unwrap();
        let request = |id, patch| json!({"account_id": id, "patch": patch});

        let modified = json!({
            "toggle_language": null, "toggle_punctuation": "Alt + X",
            "toggle_script": "Ctrl + 2", "toggle_width": "Alt + W", "switch_account": "Ctrl + Shift + .",
            "rare_character": "Alt + Shift + 7", "symbols": "Ctrl + Alt + J", "handwriting": "Ctrl + Alt + H",
            "candidate_page_up": "PageDown", "candidate_page_down": "PageUp",
            "dismiss_association": null,
        });
        let reply = fixture.ok("settings.shortcuts", request(work, modified.clone()));
        assert_eq!(reply["current"], json!(original));
        assert_eq!(reply["accounts"][1]["data"]["shortcuts"], modified);
        fixture.ok("settings.shortcuts", request(original, json!({"symbols": "Ctrl + Alt + J"})));
        fixture.ok("settings.shortcuts", request(work, json!({"dismiss_association": "Alt + Shift + ."})));
        let reply = fixture.ok("settings.shortcuts", request(work, json!({"dismiss_association": null})));
        assert_eq!(reply["accounts"][1]["data"]["shortcuts"], modified);

        let before = fixture.reopen().snapshot().unwrap();
        assert_eq!(serde_json::to_value(&before.account(work).unwrap().data.shortcuts).unwrap(), modified);
        let slots_before = fixture.slots();
        for (patch, names) in [
            (json!({"handwriting": "Ctrl + Alt + J"}), &["手写匹配", "符号面板"][..]),
            (json!({"candidate_page_up": "PageUp"}), &["上一页", "下一页"][..]),
            (json!({"dismiss_association": "Ctrl + Alt + J"}), &["拒绝联想", "符号面板"][..]),
            (json!({"candidate_page_up": "Space"}), &["上一页", "Space"][..]),
            (json!({"candidate_page_down": "Ctrl + PageDown"}), &["下一页", "Ctrl + PageDown"][..]),
            (json!({"dismiss_association": "PageUp"}), &["拒绝联想", "PageUp"][..]),
            (json!({"dismiss_association": "Shift"}), &["拒绝联想", "Shift"][..]),
            (json!({"dismiss_association": "Alt + Tab"}), &["拒绝联想", "Alt + Tab"][..]),
            (json!({"candidate_page_up": "pageup"}), &["上一页", "pageup"][..]),
            (json!({"toggle_width": "Ctrl + 2"}), &["切换半角／全角", "切换简繁体"][..]),
            (json!({"toggle_language": "PageDown"}), &["切换中英文", "PageDown"][..]),
        ] {
            let error = fixture.call("settings.shortcuts", request(work, patch)).error.unwrap();
            assert!(names.iter().all(|name| error.contains(*name)), "{error}");
        }
        assert_eq!(fixture.slots(), slots_before);

        let staging = fixture.directory.path().join("profiles.pending");
        fs::create_dir(&staging).unwrap();
        let failed = fixture.call("settings.shortcuts", request(work, defaults.clone()));
        assert!(failed.error.unwrap().contains("profile I/O"));
        assert_eq!(fixture.slots(), slots_before);
        assert_eq!(fixture.reopen().snapshot().unwrap(), before);
        fs::remove_dir(staging).unwrap();

        let reply = fixture.ok("settings.shortcuts", request(work, defaults.clone()));
        assert_eq!(reply["accounts"][1]["data"]["shortcuts"], defaults);
        let slots_after = fixture.slots();
        let generations = |slots: &[Option<Vec<u8>>; 2]| {
            slots.each_ref().map(|slot| {
                serde_json::from_slice::<Value>(slot.as_ref().unwrap()).unwrap()["generation"]
                    .as_u64().unwrap()
            })
        };
        assert_eq!(slots_before.iter().zip(&slots_after).filter(|(a, b)| a != b).count(), 1);
        assert_eq!(generations(&slots_after).into_iter().max().unwrap(),
                   generations(&slots_before).into_iter().max().unwrap() + 1);
        let restored = fixture.reopen().snapshot().unwrap();
        assert_eq!(restored.account(work).unwrap().data.shortcuts, Shortcuts::default());
        assert_eq!(restored.account(original), before.account(original));
    }

    #[test]
    fn account_selection_patches_and_shortcut_rejections_survive_reopen() {
        let mut fixture = Fixture::new();
        let original = fixture.store.snapshot().unwrap().current;
        let created = fixture.ok("account.create", json!({"name": "工作"}));
        let work = created["accounts"][1]["id"].clone();
        assert_eq!(created["current"], json!(original));
        fixture.ok(
            "account.rename",
            json!({"account_id": work, "name": "Work"}),
        );
        assert!(
            !fixture
                .call(
                    "account.rename",
                    json!({"account_id": original, "name": " work "})
                )
                .ok
        );
        fixture.ok("account.default", json!({"account_id": work}));
        fixture.ok("account.switch", json!({"account_id": work}));
        let word = UserWord {
            manual_weight: false,
            word: Word::new("青竹", "青竹", "qing zhu").unwrap(),
            weight: 62,
        };
        let work_id = serde_json::from_value(work.clone()).unwrap();
        fixture
            .reopen()
            .add_user_word(work_id, word.clone())
            .unwrap();
        fixture.ok(
            "settings.input",
            json!({"account_id": work, "patch": {"learning": false, "english": true, "full_width": true}}),
        );
        fixture.ok(
            "settings.appearance",
            json!({"account_id": work, "patch": {"candidate_limit": 9}}),
        );
        fixture.ok(
            "settings.shortcuts",
            json!({"account_id": work, "patch": {"symbols": null}}),
        );
        let before = fixture.slots();
        for chord in ["Ctrl + Alt + Q", "Shift + Q", "Win + Q"] {
            assert!(
                !fixture
                    .call(
                        "settings.shortcuts",
                        json!({"account_id": work, "patch": {"symbols": chord}})
                    )
                    .ok
            );
        }
        assert!(
            !fixture
                .call(
                    "settings.input",
                    json!({"account_id": work, "patch": {"learning": null}})
                )
                .ok
        );
        assert!(
            !fixture
                .call(
                    "settings.appearance",
                    json!({"account_id": work, "patch": {"candidate_limit": 10}})
                )
                .ok
        );
        assert_eq!(fixture.slots(), before);

        let snapshot = fixture.reopen().snapshot().unwrap();
        assert_eq!(json!(snapshot.current), work);
        assert_eq!(snapshot.current, snapshot.default);
        assert!(snapshot.account(original).unwrap().data.input.learning);
        let profile = snapshot.account(snapshot.current).unwrap();
        assert_eq!(profile.name, "Work");
        assert!(!profile.data.input.learning);
        assert!(profile.data.input.english && profile.data.input.western_punctuation);
        assert!(profile.data.input.full_width);
        assert_eq!(profile.data.user_words, [word]);
        assert_eq!(profile.data.appearance.candidate_limit, 9);
        assert_eq!(profile.data.shortcuts.symbols, None);
        assert!(fixture
            .ok("words.list", json!({"account_id": work}))
            .is_object());
        let deleted = fixture.ok("account.delete", json!({"account_id": work}));
        assert_eq!(deleted["current"], json!(original));
    }

    #[test]
    fn native_file_commands_cover_cancellation_write_failure_and_round_trip() {
        let mut fixture = Fixture::new();
        let current = fixture.store.snapshot().unwrap().current;
        let before = fixture.slots();
        for (kind, expected) in [("config", FileKind::Config), ("google", FileKind::Google)] {
            assert!(fixture.ok("file.open", json!({"kind": kind})).is_null());
            assert_eq!(fixture.dialogs.last_open_kind.get(), Some(expected));
        }
        let export = json!({"account_id": current, "sections": {
            "settings": true, "shortcuts": true, "user_words": true
        }});
        assert!(fixture.ok("config.export", export.clone()).is_null());
        fixture.dialogs.saved = Some(fixture.directory.path().join("missing").join("配置.json"));
        assert!(!fixture.call("config.export", export.clone()).ok);
        let blocked = fixture.directory.path().join("directory.json");
        fs::create_dir(&blocked).unwrap();
        fixture.dialogs.saved = Some(blocked.clone());
        assert!(!fixture.call("config.export", export.clone()).ok);
        assert!(blocked.is_dir());
        assert_eq!(fixture.slots(), before);

        let path = fixture.directory.path().join("配置.json");
        fs::write(&path, b"truncated").unwrap();
        assert!(!fixture.call("config.preview", json!({"path": path})).ok);
        assert!(
            !fixture
                .call("config.import", json!({"preview_id": uuid::Uuid::nil(), "name": "副本"}))
                .ok
        );
        assert_eq!(fixture.slots(), before);
        fixture.dialogs.saved = Some(path.clone());
        assert_eq!(fixture.ok("config.export", export), json!(path));
        assert_eq!(
            fs::read(&path).unwrap(),
            fixture
                .store
                .export_account(current, ExportSections::default())
                .unwrap()
        );
        fixture.dialogs.opened = Some(path.clone());
        assert_eq!(
            fixture.ok("file.open", json!({"kind": "config"})),
            json!(path)
        );
        let preview = fixture.ok("config.preview", json!({"path": path}));
        assert_eq!(preview["source_name"], "默认账号");
        assert_eq!(preview["user_word_count"], 0);
        let cancelled = json!({"preview_id": preview["preview_id"]});
        fixture.ok("config.cancel", cancelled.clone());
        assert!(!fixture.call("config.import", json!({"preview_id": preview["preview_id"], "name": "副本"})).ok);
        let replaced = fixture.ok("config.preview", json!({"path": path}));
        let preview = fixture.ok("config.preview", json!({"path": path}));
        let args = |name| json!({"preview_id": preview["preview_id"], "name": name});
        fixture.ok("config.cancel", cancelled);
        assert!(!fixture.call("config.import", json!({"preview_id": replaced["preview_id"], "name": "副本"})).ok);
        fs::write(&path, b"changed after preview").unwrap();
        assert!(
            !fixture
                .call("config.import", args("默认账号"))
                .ok
        );
        let pending = fixture.directory.path().join("profiles.pending");
        fs::create_dir(&pending).unwrap();
        assert!(
            !fixture
                .call("config.import", args("副本"))
                .ok
        );
        assert_eq!(fixture.slots(), before);
        fs::remove_dir(&pending).unwrap();
        let imported = fixture.ok("config.import", args("副本"));
        assert_eq!(imported["current"], imported["accounts"][1]["id"]);
        assert_eq!(imported["default"], json!(current));
        assert_eq!(fixture.reopen().snapshot().unwrap().accounts.len(), 2);
    }

    #[test]
    fn large_dictionary_and_config_round_trip_through_background_host() {
        use std::io::{BufWriter, Write};

        const ADDED: u32 = 35_000;
        const INVALID: u32 = 120;
        const OLD_WORD_LIMIT: u32 = 1_000;
        const MIB: u64 = 1024 * 1024;
        let mut fixture = Fixture::new();
        let current = fixture.store.snapshot().unwrap().current;
        let target = fixture.store.create_account("导入目标").unwrap();
        let seed = (0..OLD_WORD_LIMIT).map(|index| {
            let text = format!("原词{index}");
            UserWord { manual_weight: false, word: Word::new(&text, &text, "yuan ci").unwrap(), weight: 100 }
        }).collect::<Vec<_>>();
        fixture.store.update_profile(target, |data| {
            data.user_words.clone_from(&seed);
            Ok(())
        }).unwrap();

        let path = fixture.directory.path().join("大词库.dic");
        let stem = "𠀀".repeat(39);
        let word = |index| format!("{stem}{}", char::from_u32(0x20001 + index).unwrap());
        let pinyin = format!("{}zhuang zhuang", "a ".repeat(52));
        let mut writer = BufWriter::new(fs::File::create(&path).unwrap());
        for index in 0..ADDED {
            writeln!(writer, "{} 50 {pinyin}", word(index)).unwrap();
        }
        writeln!(writer, "原词0 yuan ci\n{} 1 {pinyin}", word(0)).unwrap();
        for _ in 0..INVALID {
            writeln!(writer, "缺少拼音").unwrap();
        }
        writer.into_inner().unwrap();
        let dictionary_bytes = fs::metadata(&path).unwrap().len();
        assert!(dictionary_bytes > 4 * MIB);
        fixture.dialogs.opened = Some(path.clone());
        let selected = fixture.ok("file.open", json!({"kind": "google"}));
        let preview = fixture.ok("words.google.preview", json!({"account_id": target, "path": selected}));
        assert_eq!(fixture.analysing, [json!(23)]);
        assert_eq!(preview["account_name"], "导入目标");
        assert_eq!(preview["can_confirm"], true);
        for (group, count, samples) in [("added", ADDED, 3), ("duplicate", 2, 2), ("invalid", INVALID, 3)] {
            assert_eq!(preview[group]["count"], count);
            assert_eq!(preview[group]["details"].as_array().unwrap().len(), samples);
        }
        let confirm = json!({"account_id": target, "preview_id": preview["preview_id"]});
        let receipt = fixture.ok("words.google.confirm", confirm.clone());
        assert_eq!(receipt, json!({
            "status": "imported", "account_id": target, "account_name": "导入目标",
            "added": ADDED, "duplicate": 2, "invalid": INVALID,
        }));
        assert!(!fixture.call("words.google.confirm", confirm).ok);
        let words = fixture.store.user_words(target).unwrap();
        assert_eq!(words.len(), (ADDED + OLD_WORD_LIMIT) as usize);
        assert_eq!(&words[..seed.len()], &seed);
        assert!(fixture.store.user_words(current).unwrap().is_empty());

        let first = fixture.ok("words.list", json!({"account_id": target}));
        assert_eq!(first["user_words"].as_array().unwrap().len(), 50);
        let tail = fixture.ok("words.list", json!({"account_id": target, "page": first["pages"].as_u64().unwrap() - 1}));
        let last_word = word(ADDED - 1);
        let last = &tail["user_words"].as_array().unwrap().last().unwrap()["word"];
        assert_eq!(last["simplified"], last_word);
        let found = fixture.ok("words.list", json!({"account_id": target, "query": last_word}));
        assert_eq!(found["user_words"].as_array().unwrap().len(), 1);
        assert_eq!(found["user_words"][0]["word"], *last);

        let config = fixture.directory.path().join("大配置.json");
        fixture.dialogs.saved = Some(config.clone());
        assert_eq!(fixture.ok("config.export", json!({"account_id": target, "sections": {
            "settings": true, "shortcuts": true, "user_words": true, "learned_frequencies": true,
        }})), json!(config));
        let config_bytes = fs::metadata(&config).unwrap().len();
        assert!(config_bytes > 4 * MIB);
        fixture.dialogs.opened = Some(config.clone());
        let selected = fixture.ok("file.open", json!({"kind": "config"}));
        let summary = fixture.ok("config.preview", json!({"path": selected}));
        assert_eq!(summary["user_word_count"], ADDED + OLD_WORD_LIMIT);
        let imported = fixture.ok("config.import", json!({"preview_id": summary["preview_id"], "name": "导出回读"}));
        let imported_id = serde_json::from_value(imported["current"].clone()).unwrap();
        assert!(serde_json::to_vec(&imported).unwrap().len() < 16 * 1024);
        assert_eq!(fixture.reopen().user_words(imported_id).unwrap(), words);

        fixture.ok("words.edit", json!({"account_id": target, "original": {
            "simplified": last_word, "pinyin": pinyin,
        }, "word": {"simplified": last_word, "pinyin": pinyin, "weight": 75}}));
        let edited = fixture.ok("words.list", json!({"account_id": target, "query": last_word}));
        assert_eq!(edited["user_words"][0]["weight"], 75);
        println!("host: dictionary={dictionary_bytes} B, config={config_bytes} B, new={ADDED}, duplicate=2, invalid={INVALID}, persisted={}", words.len());
    }

    #[test]
    fn native_dialog_dispatch_remains_responsive_during_dictionary_analysis() {
        use std::time::Duration;
        let fixture = Fixture::new();
        let path = fixture.directory.path().join("词库.txt");
        fs::write(&path, "春风 chun feng\n").unwrap();
        let current = fixture.store.snapshot().unwrap().current;
        let (events_tx, events) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let worker = spawn_worker(fixture.store.clone(), move |event| {
            let analysing = matches!(event, WorkerEvent::Analysing(_));
            events_tx.send((thread::current().id(), event)).unwrap();
            if analysing {
                paused.recv_timeout(Duration::from_secs(20)).unwrap();
            }
        }).unwrap();
        assert!(worker.send(Work { request: Request {
            id: json!(1), cmd: "words.google.preview".into(), args: json!({"account_id": current, "path": path}),
        }, save_path: None }).is_ok());
        let (worker_id, event) = events.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_ne!(worker_id, thread::current().id());
        assert!(matches!(event, WorkerEvent::Analysing(id) if id == json!(1)));
        assert!(matches!(prepare(&fixture.dialogs, Request {
            id: json!(2), cmd: "file.open".into(), args: json!({"kind": "config"}),
        }), Err(reply) if reply.ok && reply.id == json!(2) && reply.value.is_null()));
        assert_eq!(fixture.dialogs.last_open_kind.get(), Some(FileKind::Config));
        assert!(events.try_recv().is_err());
        resume.send(()).unwrap();
        let (_, event) = events.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(event, WorkerEvent::Reply { reply, .. } if reply.ok && reply.value["added"]["count"] == 1));
    }
}
