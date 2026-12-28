use super::{ProfileCommit, ProfileSession, Profiles};
use crate::session::{InputKey, Session};
use pinyin_engine::KeyEvent;
use pinyin_profiles::{ExportSections, GooglePinyinEncoding, ProfileStore};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

const FILLED_ROWS: usize = 35_000;
const BAD_ROWS: usize = 120;
const MIB: usize = 1024 * 1024;
const TAIL: &str = "雾岫星邮";
const TAIL_PINYIN: &str = "wuxiuxingyou";
const APPENDED: &str = "暮汐云栈";
const APPENDED_PINYIN: &str = "muxiyunzhan";
const OTHER: &str = "独屿晴舟";
const OTHER_PINYIN: &str = "duyuqingzhou";
const OTHER_ACCOUNT: &str = "独立测试账号";
const REOPEN_DIRECTORY: &str = "PINYIN_TSF_LARGE_DICTIONARY_REOPEN_DIRECTORY";
const WRITE_EXTERNAL_UPDATE: &str = "PINYIN_TSF_LARGE_DICTIONARY_WRITE_UPDATE";
const TEST_NAME: &str =
    "profiles::large_dictionary_tests::large_google_dictionary_restart_lookup_and_account_isolation";

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let base = std::env::temp_dir().canonicalize().unwrap();
        for attempt in 0.. {
            let path = base.join(format!(
                "pinyin-tsf-large-dict-{}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create isolated profile directory: {error}"),
            }
        }
        unreachable!()
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        if self
            .0
            .canonicalize()
            .as_ref()
            .is_ok_and(|path| path == &self.0)
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
#[ignore = "large on-disk dictionary and process restart"]
fn large_google_dictionary_restart_lookup_and_account_isolation() {
    if let Some(directory) = std::env::var_os(REOPEN_DIRECTORY) {
        let directory = Path::new(&directory);
        if std::env::var_os(WRITE_EXTERNAL_UPDATE).is_some() {
            append_large_dictionary(directory);
        } else {
            check_reopened_store(directory);
        }
        return;
    }

    let directory = TestDirectory::new();
    write_large_dictionary(&directory.0);
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", TEST_NAME, "--nocapture"])
        .env(REOPEN_DIRECTORY, &directory.0)
        .output()
        .expect("restart test process with a fresh TSF session and profile store");
    let output = String::from_utf8_lossy(&child.stdout);
    println!("{output}");
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        output.contains("round-trip lookup passed"),
        "reopened test did not run"
    );
}

#[test]
fn learning_commit_reconciles_when_another_handle_changes_the_profile() {
    let directory = TestDirectory::new();
    let store = ProfileStore::open(&directory.0).unwrap();
    let account = store.snapshot().unwrap().current;
    let preview = store
        .preview_google_pinyin_import(account, format!("{TAIL} 100 wu xiu xing you\n").as_bytes())
        .unwrap();
    store.confirm_google_pinyin_import(&preview).unwrap();
    let profiles = Profiles::new(store);
    let mut slot = None;
    profiles.refresh(&mut slot).unwrap();
    let session = slot.as_mut().unwrap();
    let commit = commit_candidate(session, TAIL_PINYIN, TAIL);

    let writer = ProfileStore::open(&directory.0).unwrap();
    let other = writer.create_account(OTHER_ACCOUNT).unwrap();
    writer.update_profile(account, |data| {
        data.input.learning = false;
        data.appearance.candidate_limit = 9;
        Ok(())
    }).unwrap();
    writer.switch_account(other).unwrap();

    profiles.record_session_commit(account, Some(session), commit).unwrap();
    assert!(session.revision.is_none());
    profiles.refresh_appearance(session).unwrap();
    assert_eq!(session.appearance.candidate_limit, 9);
    profiles.refresh(&mut slot).unwrap();
    assert_eq!(slot.as_ref().unwrap().account, other);
    let snapshot = writer.snapshot().unwrap();
    assert!(snapshot.account(account).unwrap().data.frequencies.is_empty());
    assert!(snapshot.account(other).unwrap().data.frequencies.is_empty());
}

fn append_large_dictionary(directory: &Path) {
    let store = ProfileStore::open(directory).unwrap();
    let source = store.snapshot().unwrap().current;
    let preview = store
        .preview_google_pinyin_import(
            source,
            format!("{APPENDED} 100 mu xi yun zhan\n").as_bytes(),
        )
        .unwrap();
    assert_eq!(store.confirm_google_pinyin_import(&preview).unwrap().added, 1);
}

fn write_large_dictionary(directory: &Path) {
    let store = ProfileStore::open(directory).unwrap();
    let source = store.snapshot().unwrap().current;
    let other = store.create_account(OTHER_ACCOUNT).unwrap();
    let preview = store
        .preview_google_pinyin_import(other, format!("{OTHER} 100 du yu qing zhou\n").as_bytes())
        .unwrap();
    assert_eq!(
        store.confirm_google_pinyin_import(&preview).unwrap().added,
        1
    );

    // Unique filler rows use a different spelling from the searchable markers.
    let mut bytes = Vec::new();
    let stem = "啊".repeat(39);
    let pinyin_stem = "a ".repeat(39);
    for index in 0..FILLED_ROWS {
        let suffix = char::from_u32(0x20000 + index as u32).unwrap();
        writeln!(bytes, "{stem}{suffix} 50 {pinyin_stem}wa").unwrap();
    }
    for _ in 0..BAD_ROWS {
        writeln!(bytes, "缺拼音").unwrap();
    }
    writeln!(bytes, "{TAIL} 100 wu xiu xing you").unwrap();
    assert!(bytes.len() > 4 * MIB);

    let start = Instant::now();
    let preview = store.preview_google_pinyin_import(source, &bytes).unwrap();
    let preview_ms = millis(start.elapsed());
    assert_eq!(preview.encoding(), GooglePinyinEncoding::Utf8);
    assert_eq!(preview.entries().len(), FILLED_ROWS + 1);
    assert_eq!(preview.duplicate_lines(), 0);
    assert_eq!(preview.issues().len(), BAD_ROWS);
    assert_eq!(
        preview.entries().last().unwrap().user_word.word.simplified,
        TAIL
    );
    assert_eq!(
        preview.entries().last().unwrap().line,
        FILLED_ROWS + BAD_ROWS + 1
    );
    assert!(preview.entries().iter().all(|entry| !entry.already_exists));

    let start = Instant::now();
    let result = store.confirm_google_pinyin_import(&preview).unwrap();
    let confirm_ms = millis(start.elapsed());
    assert_eq!(result.added, FILLED_ROWS + 1);
    assert_eq!(result.already_present, 0);
    println!("import: {} bytes, {} added, {} invalid; preview {preview_ms:.1} ms, confirm {confirm_ms:.1} ms",
        bytes.len(), result.added, preview.issues().len());
}

fn check_reopened_store(directory: &Path) {
    let start = Instant::now();
    let store = ProfileStore::open(directory).unwrap();
    let open_ms = millis(start.elapsed());
    let profiles = Profiles::new(store.clone());
    let start = Instant::now();
    let controls = profiles.idle_profile(true).unwrap();
    let idle_ms = millis(start.elapsed());
    assert!(profiles.lexicon.borrow().is_none());
    let mut slot = None;
    let start = Instant::now();
    profiles.refresh(&mut slot).unwrap();
    let load_ms = millis(start.elapsed());
    let session = slot.as_mut().unwrap();
    let source = session.account;
    assert_eq!(controls.account, source);
    assert_eq!(controls.appearance, session.appearance);
    assert_eq!(controls.shortcuts, session.shortcuts);
    assert_eq!(session.lexicon.words.len(), FILLED_ROWS + 1);
    let start = Instant::now();
    assert!(candidate_present(&mut session.input, TAIL_PINYIN, TAIL));
    let first_ms = millis(start.elapsed());
    assert!(!candidate_present(
        &mut session.input,
        APPENDED_PINYIN,
        APPENDED
    ));
    let original_lexicon = Rc::downgrade(&session.lexicon);
    println!("restart: store {open_ms:.1} ms, idle controls {idle_ms:.3} ms, first refresh and index {load_ms:.1} ms, first lookup {first_ms:.1} ms");

    let query_count = 10;
    let start = Instant::now();
    for _ in 0..query_count {
        assert!(candidate_present(&mut session.input, TAIL_PINYIN, TAIL));
    }
    let query_ms = millis(start.elapsed()) / f64::from(query_count);

    // An idle probe and its key-down can both take the service's refresh path.
    let mut refresh_elapsed = Duration::ZERO;
    let probe_key = InputKey::Engine(KeyEvent::Char('w'));
    for _ in 0..query_count {
        assert!(!slot.as_ref().unwrap().input.composing());
        let start = Instant::now();
        profiles.refresh(&mut slot).unwrap();
        assert!(slot.as_ref().unwrap().input.would_handle(&probe_key));
        profiles.refresh(&mut slot).unwrap();
        refresh_elapsed += start.elapsed();
        let session = slot.as_mut().unwrap();
        assert!(Rc::ptr_eq(
            &original_lexicon.upgrade().unwrap(),
            &session.lexicon
        ));
        assert!(candidate_present(&mut session.input, TAIL_PINYIN, TAIL));
    }
    let refresh_ms = millis(refresh_elapsed) / f64::from(query_count);
    println!("repeat: {query_count} lookups, {query_ms:.1} ms/lookup; {refresh_ms:.1} ms per idle probe/key-down refresh pair with same index");

    profiles.idle_profile(true).unwrap();
    let mut commit_elapsed = Duration::ZERO;
    let mut post_commit_refresh_elapsed = Duration::ZERO;
    for _ in 0..query_count {
        let session = slot.as_mut().unwrap();
        let commit = commit_candidate(session, TAIL_PINYIN, TAIL);
        assert!(session.revision.is_none());
        let start = Instant::now();
        profiles.record_session_commit(source, Some(session), commit).unwrap();
        commit_elapsed += start.elapsed();
        let revision = session.revision.as_ref().expect("commit advances its loaded revision");
        assert_eq!(session.appearance_revision.as_ref(), Some(revision));
        assert_eq!(profiles.idle.borrow().as_ref().map(|(revision, _)| revision), Some(revision));
        assert!(store.snapshot_if_changed(Some(revision)).unwrap().is_none());
        let start = Instant::now();
        profiles.refresh(&mut slot).unwrap();
        post_commit_refresh_elapsed += start.elapsed();
        assert!(Rc::ptr_eq(
            &original_lexicon.upgrade().unwrap(),
            &slot.as_ref().unwrap().lexicon,
        ));
    }
    let commit_ms = millis(commit_elapsed) / f64::from(query_count);
    let post_commit_refresh_ms = millis(post_commit_refresh_elapsed) / f64::from(query_count);
    println!("commit: {query_count} saved, {commit_ms:.1} ms/save; {post_commit_refresh_ms:.1} ms per post-commit refresh with same index");

    let other = profiles
        .accounts()
        .unwrap()
        .into_iter()
        .find(|(_, name)| name == OTHER_ACCOUNT)
        .unwrap()
        .0;
    let start = Instant::now();
    let (mut isolated, _) = profiles.switch(other).unwrap();
    let switch_other_ms = millis(start.elapsed());
    assert_eq!(isolated.account, other);
    assert!(candidate_present(&mut isolated.input, OTHER_PINYIN, OTHER));
    assert!(!candidate_present(&mut isolated.input, TAIL_PINYIN, TAIL));

    let start = Instant::now();
    let (mut returned, _) = profiles.switch(source).unwrap();
    let switch_back_ms = millis(start.elapsed());
    assert_eq!(returned.account, source);
    assert!(candidate_present(&mut returned.input, TAIL_PINYIN, TAIL));
    assert!(!candidate_present(&mut returned.input, OTHER_PINYIN, OTHER));
    assert!(!candidate_present(
        &mut returned.input,
        APPENDED_PINYIN,
        APPENDED
    ));
    let previous_lexicon = Rc::downgrade(&returned.lexicon);
    slot = Some(returned);
    profiles.refresh(&mut slot).unwrap();

    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", TEST_NAME, "--nocapture"])
        .env(REOPEN_DIRECTORY, directory)
        .env(WRITE_EXTERNAL_UPDATE, "1")
        .output()
        .expect("append dictionary in another process");
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr),
    );
    let start = Instant::now();
    profiles.refresh(&mut slot).unwrap();
    let hot_ms = millis(start.elapsed());
    assert!(previous_lexicon.upgrade().is_none());
    let current = slot.as_mut().unwrap();
    assert_eq!(current.account, source);
    assert_eq!(current.lexicon.words.len(), FILLED_ROWS + 2);
    assert!(candidate_present(
        &mut current.input,
        APPENDED_PINYIN,
        APPENDED
    ));
    assert!(candidate_present(&mut current.input, TAIL_PINYIN, TAIL));
    println!("switch: source to isolated {switch_other_ms:.1} ms, isolated to source {switch_back_ms:.1} ms; append refresh {hot_ms:.1} ms");

    let writer = ProfileStore::open(directory).unwrap();
    let snapshot = writer.snapshot().unwrap();
    assert_eq!(snapshot.account(source).unwrap().data.frequencies[TAIL], query_count);
    assert!(snapshot.account(other).unwrap().data.frequencies.is_empty());
    let start = Instant::now();
    let export = writer.export_account(source, ExportSections::ALL).unwrap();
    let preview = ProfileStore::preview_import(&export).unwrap();
    assert_eq!(preview.user_word_count(), FILLED_ROWS + 2);
    let restored = writer.import_account(&preview, "往返测试账号").unwrap();
    let round_trip_ms = millis(start.elapsed());
    let start = Instant::now();
    profiles.refresh(&mut slot).unwrap();
    let restore_refresh_ms = millis(start.elapsed());
    let current = slot.as_mut().unwrap();
    assert_eq!(current.account, restored);
    assert!(candidate_present(&mut current.input, TAIL_PINYIN, TAIL));
    assert!(candidate_present(
        &mut current.input,
        APPENDED_PINYIN,
        APPENDED
    ));
    assert!(!candidate_present(&mut current.input, OTHER_PINYIN, OTHER));
    println!("round-trip lookup passed: {} exported bytes, {round_trip_ms:.1} ms export/preview/import, {restore_refresh_ms:.1} ms refresh", export.len());
}

fn commit_candidate(session: &mut ProfileSession, raw: &str, word: &str) -> ProfileCommit {
    session.input.reset();
    type_candidate(&mut session.input, raw);
    let mut view = session.input.view();
    let index = view.preedit.candidates.iter()
        .position(|candidate| candidate.entry.simplified == word)
        .expect("candidate is visible before commit");
    while index >= view.page_start + view.page_size {
        assert!(session.input.handle(InputKey::PageDown).handled);
        view = session.input.view();
    }
    let result = session.input.handle(InputKey::Select { revision: view.revision, index });
    assert_eq!(result.commit.as_deref(), Some(word));
    session.take_commit_info().expect("learn from the committed word")
}

fn candidate_present(session: &mut Session, raw: &str, word: &str) -> bool {
    type_candidate(session, raw);
    let found = session.view()
        .preedit
        .candidates
        .iter()
        .any(|candidate| candidate.entry.simplified == word);
    session.reset();
    found
}

fn type_candidate(session: &mut Session, raw: &str) {
    for key in raw.chars() {
        assert!(
            session
                .handle(InputKey::Engine(KeyEvent::Char(key)))
                .handled
        );
    }
    let view = session.view();
    assert_eq!(view.preedit.raw, raw);
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}
