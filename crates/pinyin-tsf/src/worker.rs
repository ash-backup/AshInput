use crate::profiles::Lexicon;
use crate::registration::{module_path, read_string};
use pinyin_engine::worker_protocol::{receive, send, Request, Response};
use pinyin_engine::{
    CommitInfo, Engine, FrequencySnapshot, KeyEvent, KeyResult, Preedit, Settings,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufReader, BufWriter};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::ERROR_INVALID_PARAMETER;
use windows::Win32::System::Registry::{REG_ROUTINE_FLAGS, RRF_SUBKEY_WOW6432KEY};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const WORKER_KEY: &str = r"SOFTWARE\PinyinInput\Engine";
const START_TIMEOUT: Duration = Duration::from_secs(4);
const KEY_TIMEOUT: Duration = Duration::from_secs(1);
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
const REPARSE_POINT: u32 = 0x400;

fn installed_value(name: windows::core::PCWSTR) -> Option<String> {
    let key = HSTRING::from(WORKER_KEY);
    let value = read_string(&key, name, RRF_SUBKEY_WOW6432KEY).or_else(|error| {
        // This registry view flag can be rejected on native 32-bit Windows.
        if error.code() == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) {
            read_string(&key, name, REG_ROUTINE_FLAGS::default())
        } else {
            Err(error)
        }
    });
    value.ok().flatten().map(|value| value.to_string_lossy())
}

#[derive(Clone)]
pub(crate) struct WorkerInstall {
    root: PathBuf,
    architecture: &'static str,
    idle: Rc<RefCell<Option<IdleWorker>>>,
}

impl WorkerInstall {
    pub fn for_loaded_dll() -> Option<Self> {
        let root = PathBuf::from(installed_value(w!("Root"))?);
        let architecture = if cfg!(target_pointer_width = "64") {
            "x64"
        } else {
            "x86"
        };
        let dll = PathBuf::from(OsString::from_wide(&module_path().ok()?));
        // A loaded TSF may outlive several full upgrades. Match its own build,
        // while resolving every engine update from the shared Release root.
        let (version, _) = option_env!("PINYIN_RELEASE")?.split_once('+')?;
        Self::matches_dll(&root, architecture, version, &dll)
            .then(|| Self::new(root, architecture))
    }

    fn matches_dll(root: &Path, architecture: &str, version: &str, dll: &Path) -> bool {
        let expected = root.join(version).join(architecture).join("pinyin_tsf.dll");
        root.is_absolute()
            && dll.to_str().zip(expected.to_str())
                .is_some_and(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
    }

    fn new(root: PathBuf, architecture: &'static str) -> Self {
        Self {
            root,
            architecture,
            idle: Rc::new(RefCell::new(None)),
        }
    }

    fn active_path(&self) -> Option<PathBuf> {
        let version = installed_value(w!("ActiveV1"))?;
        if !(3..=4).contains(&version.split('.').count())
            || !version.split('.').all(|part| {
                part.parse::<u16>().is_ok() && part.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return None;
        }
        Some(
            self.root
                .join(self.architecture)
                .join(format!("pinyin-engine-worker-v1-{version}.exe")),
        )
    }

    fn allows_launch(&self, path: &Path) -> bool {
        // Check the executable, architecture, Release and product directories.
        path.ancestors().take(4).all(|entry| {
            fs::symlink_metadata(entry)
                .is_ok_and(|meta| meta.file_attributes() & REPARSE_POINT == 0)
        })
    }
}

struct Worker {
    child: Child,
    requests: SyncSender<Request>,
    replies: Receiver<Response>,
    io: Option<JoinHandle<()>>,
}

struct IdleWorker {
    path: PathBuf,
    process: Worker,
    lexicon: Rc<Lexicon>,
}

impl Worker {
    fn launch(path: &Path) -> io::Result<Self> {
        let mut child = Command::new(path)
            .arg("--stdio-v1")
            .current_dir(path.parent().expect("worker directory"))
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = BufWriter::new(child.stdin.take().expect("worker stdin"));
        let mut output = BufReader::new(child.stdout.take().expect("worker stdout"));
        let (requests, pending) = mpsc::sync_channel(1);
        let (complete, replies) = mpsc::sync_channel(1);
        let io = thread::Builder::new().spawn(move || {
            while let Ok(request) = pending.recv() {
                if send(&mut input, &request).is_err() {
                    break;
                }
                let Ok(Some(reply)) = receive(&mut output) else {
                    break;
                };
                if complete.send(reply).is_err() {
                    break;
                }
            }
        });
        match io {
            Ok(io) => Ok(Self {
                child,
                requests,
                replies,
                io: Some(io),
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn exchange(&self, request: Request, timeout: Duration) -> Option<Response> {
        self.requests.try_send(request).ok()?;
        self.replies.recv_timeout(timeout).ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let (closed, _) = mpsc::sync_channel(0);
        drop(std::mem::replace(&mut self.requests, closed));
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(io) = self.io.take() {
            let _ = io.join();
        }
    }
}

pub(crate) struct WorkerEngine {
    install: WorkerInstall,
    lexicon: Rc<Lexicon>,
    worker: Option<(PathBuf, Worker)>,
    local: Option<Engine>,
    retry_after: Option<Instant>,
    settings: Settings,
    frequencies: FrequencySnapshot,
    preedit: Preedit,
    rare_active: bool,
    corrected: Vec<usize>,
    commit_info: Option<CommitInfo>,
}

impl WorkerEngine {
    pub fn new(install: WorkerInstall, lexicon: Rc<Lexicon>) -> Self {
        Self {
            install,
            lexicon,
            worker: None,
            local: None,
            retry_after: None,
            settings: Settings::default(),
            frequencies: FrequencySnapshot::new(),
            preedit: Preedit::default(),
            rare_active: false,
            corrected: Vec::new(),
            commit_info: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn preedit(&self) -> Preedit {
        self.preedit.clone()
    }
    pub fn rare_active(&self) -> bool {
        self.rare_active
    }
    pub fn take_commit_info(&mut self) -> Option<CommitInfo> {
        self.commit_info.take()
    }

    #[cfg(test)]
    pub fn frequency_snapshot(&self) -> FrequencySnapshot {
        self.frequencies.clone()
    }

    pub fn corrected_spelling(&self, index: usize) -> Option<&str> {
        if let Some(local) = &self.local {
            return local.corrected_spelling(index);
        }
        self.corrected
            .binary_search(&index)
            .ok()
            .and_then(|_| self.preedit.candidates.get(index))
            .map(|candidate| candidate.entry.pinyin.as_str())
    }

    pub fn configure(&mut self, settings: Settings, frequencies: &FrequencySnapshot) {
        if self.settings == settings && self.frequencies == *frequencies {
            return;
        }
        self.settings = settings;
        self.frequencies.clone_from(frequencies);
        if let Some((_, worker)) = &self.worker {
            let request = Request::Configure {
                settings: self.settings.clone(),
                frequencies: self.frequencies.clone(),
            };
            if let Some(reply) = worker.exchange(request, KEY_TIMEOUT) {
                self.accept(reply);
            } else {
                self.disconnect();
            }
        }
        if let Some(local) = &mut self.local {
            local.set_settings(self.settings.clone());
            local.restore_frequencies(self.frequencies.clone());
            self.preedit = local.preedit();
            self.rare_active = local.rare_active();
            self.commit_info = None;
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> KeyResult {
        self.handle_key_with(event, WorkerInstall::active_path)
    }

    fn handle_key_with(
        &mut self,
        event: KeyEvent,
        active_path: impl FnOnce(&WorkerInstall) -> Option<PathBuf>,
    ) -> KeyResult {
        let begins_word =
            matches!(event, KeyEvent::Char(c) if c.is_ascii_alphabetic() || matches!(c, 'ü' | 'Ü'));
        let between_words = !self.rare_active
            && self.preedit.raw.is_empty()
            && (self.preedit.candidates.is_empty() || begins_word);
        if between_words
            && event != KeyEvent::Escape
            && self.retry_after.is_none_or(|retry| retry <= Instant::now())
        {
            self.refresh_worker(active_path(&self.install));
        }
        if let Some((_, worker)) = &self.worker {
            if let Some(reply) = worker.exchange(Request::Key(event.clone()), KEY_TIMEOUT) {
                return self.accept(reply);
            }
            self.disconnect();
            if !between_words {
                // The previous candidate index is only meaningful in the lost session.
                return self.empty_result();
            }
        }
        if self.local.is_none() && event != KeyEvent::Escape {
            self.local = self.lexicon.session().ok().map(|mut engine| {
                engine.set_settings(self.settings.clone());
                engine.restore_frequencies(self.frequencies.clone());
                engine
            });
        }
        if let Some(local) = &mut self.local {
            let result = local.handle_key(event);
            self.settings = local.settings().clone();
            self.rare_active = local.rare_active();
            self.preedit.clone_from(&result.preedit);
            self.commit_info = local.take_commit_info();
            self.track_learning();
            result
        } else {
            self.empty_result()
        }
    }

    fn refresh_worker(&mut self, active_path: Option<PathBuf>) {
        if let Some(path) = active_path {
            if self
                .worker
                .as_ref()
                .is_some_and(|(running, _)| *running == path)
            {
                return;
            }
            let idle = self.install.idle.borrow_mut().take();
            if let Some(idle) = idle.filter(|idle| idle.path == path) {
                let same_lexicon = Rc::ptr_eq(&idle.lexicon, &self.lexicon);
                if self.begin_session(path.clone(), idle.process, same_lexicon) {
                    return;
                }
            }
            if self.install.allows_launch(&path) {
                if let Ok(worker) = Worker::launch(&path) {
                    if self.begin_session(path, worker, false) {
                        return;
                    }
                }
            }
        }
        self.retry_after = Some(Instant::now() + RETRY_INTERVAL);
    }

    fn begin_session(&mut self, path: PathBuf, worker: Worker, same_lexicon: bool) -> bool {
        let request = Request::BeginSession {
            entries: (!same_lexicon).then(|| self.lexicon.entries()),
            settings: self.settings.clone(),
            frequencies: self.frequencies.clone(),
        };
        let Some(reply) = worker.exchange(request, START_TIMEOUT) else {
            return false;
        };
        self.accept(reply);
        self.worker = Some((path, worker));
        self.local = None;
        self.retry_after = None;
        true
    }

    fn accept(&mut self, reply: Response) -> KeyResult {
        self.settings = reply.settings;
        self.preedit.clone_from(&reply.result.preedit);
        self.rare_active = reply.rare_active;
        self.corrected = reply.corrected;
        self.commit_info = reply.commit_info;
        self.track_learning();
        reply.result
    }

    fn track_learning(&mut self) {
        if let Some(word) = self
            .commit_info
            .as_ref()
            .and_then(|info| info.learned_word.as_ref())
        {
            let count = self.frequencies.entry(word.clone()).or_default();
            *count = count.saturating_add(1);
            if *count == 0 {
                self.frequencies.remove(word);
            }
        }
    }

    fn disconnect(&mut self) {
        self.worker = None;
        self.retry_after = Some(Instant::now() + RETRY_INTERVAL);
        self.preedit = Preedit::default();
        self.corrected.clear();
        self.rare_active = false;
        self.commit_info = None;
    }

    fn empty_result(&self) -> KeyResult {
        KeyResult {
            handled: false,
            commit: None,
            preedit: self.preedit.clone(),
        }
    }
}

impl Drop for WorkerEngine {
    fn drop(&mut self) {
        if let Some((path, process)) = self.worker.take() {
            let idle = IdleWorker {
                path,
                process,
                lexicon: self.lexicon.clone(),
            };
            drop(self.install.idle.replace(Some(idle)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_root_matches_only_the_loaded_release_and_architecture() {
        let root = Path::new(r"C:\Program Files\PinyinInput\Release");
        let matches = |path: &str| WorkerInstall::matches_dll(
            root, "x64", "0.1.7", &root.join(path),
        );
        assert!(matches(r"0.1.7\X64\pinyin_tsf.dll"));
        assert!(!matches(r"0.1.8\x64\pinyin_tsf.dll"));
        assert!(!matches(r"0.1.7\x86\pinyin_tsf.dll"));
        assert!(!matches(r"x64\pinyin_tsf.dll"));
        assert!(!matches(r"..\Debug\x64\pinyin_tsf.dll"));
    }

    #[test]
    #[ignore = "set PINYIN_TEST_ENGINE_WORKER and optionally PINYIN_TEST_NEXT_ENGINE_WORKER"]
    fn live_worker_switch_preserves_composition_and_recovers_from_exit() {
        let executable =
            fs::canonicalize(std::env::var_os("PINYIN_TEST_ENGINE_WORKER").unwrap()).unwrap();
        let dir = executable.parent().unwrap();
        let upgrade = std::env::var_os("PINYIN_TEST_NEXT_ENGINE_WORKER");
        struct CopyGuard(Option<PathBuf>);
        impl Drop for CopyGuard {
            fn drop(&mut self) {
                if let Some(path) = &self.0 {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let mut cleanup = CopyGuard(None);
        let next = if let Some(path) = &upgrade {
            fs::canonicalize(path).unwrap()
        } else {
            let path = dir.join(format!("pinyin-worker-test-{}.exe", std::process::id()));
            fs::copy(&executable, &path).unwrap();
            cleanup.0 = Some(path.clone());
            path
        };
        let install = WorkerInstall::new(dir.parent().unwrap().to_owned(), "x64");
        let lexicon = Rc::new(Lexicon::new(Vec::new()));
        let mut engine = WorkerEngine::new(install.clone(), lexicon.clone());
        let settings = Settings {
            traditional: true,
            ..Settings::default()
        };
        engine.configure(settings, &FrequencySnapshot::new());

        let first = engine.handle_key_with(KeyEvent::Char('n'), |_| Some(executable.clone()));
        assert_eq!(first.preedit.raw, "n");
        let original_pid = engine.worker.as_ref().unwrap().1.child.id();
        for letter in "ihao".chars() {
            engine.handle_key_with(KeyEvent::Char(letter), |_| {
                panic!("update checked during composition")
            });
        }
        assert_eq!(engine.worker.as_ref().unwrap().1.child.id(), original_pid);
        let commit = engine.handle_key_with(KeyEvent::Select(0), |_| {
            panic!("update checked during commit")
        });
        assert_eq!(commit.commit.as_deref(), Some("你好"));
        assert_eq!(
            engine.take_commit_info().unwrap().learned_word.as_deref(),
            Some("你好")
        );

        let after = engine.handle_key_with(KeyEvent::Char('n'), |_| Some(next.clone()));
        assert_eq!(after.preedit.raw, "n");
        assert_ne!(engine.worker.as_ref().unwrap().1.child.id(), original_pid);
        assert!(engine.settings().traditional);
        assert_eq!(engine.frequencies.get("你好"), Some(&1));

        let child = &mut engine.worker.as_mut().unwrap().1.child;
        child.kill().unwrap();
        child.wait().unwrap();
        let interrupted = engine.handle_key_with(KeyEvent::Char('i'), |_| unreachable!());
        assert!(interrupted.preedit.raw.is_empty());
        assert!(interrupted.commit.is_none());

        engine.retry_after = None;
        let reconnected = engine.handle_key_with(KeyEvent::Char('n'), |_| Some(next.clone()));
        assert_eq!(reconnected.preedit.raw, "n");
        assert!(engine.worker.is_some());
        assert_eq!(engine.frequencies.get("你好"), Some(&1));
        let pid = engine.worker.as_ref().unwrap().1.child.id();
        drop(engine);
        let mut next_session = WorkerEngine::new(install, lexicon);
        let fresh = next_session.handle_key_with(KeyEvent::Char('h'), |_| Some(next));
        assert_eq!(fresh.preedit.raw, "h");
        assert_eq!(next_session.worker.as_ref().unwrap().1.child.id(), pid);
        assert!(!next_session.settings().traditional);
        assert!(next_session.frequencies.is_empty());
        if upgrade.is_some() {
            next_session.handle_key_with(KeyEvent::Escape, |_| unreachable!());
            let toggled = next_session.handle_key_with(KeyEvent::ToggleWidth, |_| None);
            assert!(toggled.handled);
            assert!(next_session.settings().full_width);
            let space = next_session.handle_key_with(KeyEvent::Space, |_| None);
            assert_eq!(space.commit.as_deref(), Some("　"));
        }
    }
}
