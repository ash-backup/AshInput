use crate::session::{Session, SessionEngine};
use crate::shortcut::Bindings;
use crate::worker::{WorkerEngine, WorkerInstall};
use pinyin_engine::{CommitInfo, Engine, Entry, KeyEvent};
use pinyin_profiles::{
    AccountId, Appearance, Error, InputControls, Profile, ProfileStore, Result, Shortcuts,
    SnapshotRevision, UserWord, Word,
};
use std::cell::{OnceCell, RefCell};
use std::io;
use std::rc::Rc;

#[cfg(test)]
mod large_dictionary_tests;

pub(crate) struct Lexicon {
    words: Vec<UserWord>,
    engine: OnceCell<Engine>,
}

impl Lexicon {
    pub fn new(words: Vec<UserWord>) -> Self {
        Self { words, engine: OnceCell::new() }
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.words.iter().map(|word| {
            let mut entry = Entry::from(word);
            if !word.manual_weight {
                Engine::apply_character_prior(&mut entry);
            }
            entry
        }).collect()
    }

    pub fn session(&self) -> io::Result<Engine> {
        if let Some(engine) = self.engine.get() {
            return Ok(engine.new_session());
        }
        let engine = Engine::load_with_entries(self.entries())?;
        let session = engine.new_session();
        let _ = self.engine.set(engine);
        Ok(session)
    }
}

pub(crate) struct ProfileCommit {
    info: CommitInfo,
    revision: Option<SnapshotRevision>,
}

pub(crate) struct ProfileSession {
    pub account: AccountId,
    pub appearance: Appearance,
    pub shortcuts: Shortcuts,
    pub bindings: Bindings,
    pub mode_indicator: bool,
    pub show_status_window: bool,
    pub input: Session,
    lexicon: Rc<Lexicon>,
    revision: Option<SnapshotRevision>,
    appearance_revision: Option<SnapshotRevision>,
}

impl ProfileSession {
    pub fn take_commit_info(&mut self) -> Option<ProfileCommit> {
        let info = self.input.take_commit_info()?;
        let revision = if info.learned_word.is_some() {
            // Reconcile local learning on the next refresh if persistence fails
            // or the store declines the change.
            self.revision.take()
        } else {
            self.revision.clone()
        };
        Some(ProfileCommit { info, revision })
    }
}

pub(crate) struct Profiles {
    store: ProfileStore,
    worker: Option<WorkerInstall>,
    lexicon: RefCell<Option<Rc<Lexicon>>>,
    idle: RefCell<Option<(SnapshotRevision, InputControls)>>,
}

impl Profiles {
    pub fn open_local() -> Result<Self> {
        let mut profiles = Self::new(ProfileStore::open_local()?);
        profiles.worker = WorkerInstall::for_loaded_dll();
        Ok(profiles)
    }

    pub fn new(store: ProfileStore) -> Self {
        Self {
            store,
            worker: None,
            lexicon: RefCell::new(None),
            idle: RefCell::new(None),
        }
    }

    // Keep only the fields used by the idle status window. Geometry updates
    // reuse them; polls and actions check the committed slots for changes.
    pub fn idle_profile(&self, check_revision: bool) -> Result<InputControls> {
        let mut cache = self.idle.borrow_mut();
        if check_revision || cache.is_none() {
            // A failed check must not let a later move restore stale controls.
            let previous = cache.take();
            let revision = previous.as_ref().map(|(revision, _)| revision);
            if let Some((controls, revision)) = self.store.controls_if_changed(revision)? {
                *cache = Some((revision, controls));
            } else {
                *cache = previous;
            }
        }
        cache.as_ref().map(|(_, profile)| profile.clone()).ok_or(Error::NoValidSnapshot)
    }

    fn lexicon(&self, words: &[UserWord]) -> Rc<Lexicon> {
        let mut cache = self.lexicon.borrow_mut();
        if let Some(lexicon) = cache.as_ref().filter(|cached| cached.words == words) {
            return lexicon.clone();
        }
        let lexicon = Rc::new(Lexicon::new(words.to_vec()));
        *cache = Some(lexicon.clone());
        lexicon
    }

    fn input_engine(&self, lexicon: &Rc<Lexicon>) -> Result<SessionEngine> {
        if let Some(worker) = &self.worker {
            Ok(SessionEngine::Worker(Box::new(WorkerEngine::new(worker.clone(), lexicon.clone()))))
        } else {
            Ok(SessionEngine::Local(Box::new(lexicon.session()?)))
        }
    }

    fn session(&self, account: &Profile) -> Result<ProfileSession> {
        let data = &account.data;
        let lexicon = self.lexicon(&data.user_words);
        let mut input = Session::with_engine(self.input_engine(&lexicon)?);
        input.apply_profile(data);
        Ok(ProfileSession {
            account: account.id, appearance: data.appearance.clone(), shortcuts: data.shortcuts.clone(),
            bindings: Bindings::new(&data.shortcuts), mode_indicator: data.input.mode_indicator,
            show_status_window: data.input.show_status_window,
            input, lexicon,
            revision: None,
            appearance_revision: None,
        })
    }

    pub fn accounts(&self) -> Result<Vec<(AccountId, String)>> {
        Ok(self.store.snapshot()?.accounts.into_iter().map(|account| (account.id, account.name)).collect())
    }

    pub fn account(&self, id: Option<AccountId>) -> Result<Option<Profile>> {
        let snapshot = self.store.snapshot()?;
        Ok(snapshot.account(id.unwrap_or(snapshot.current)).cloned())
    }

    pub fn switch(&self, id: AccountId) -> Result<(ProfileSession, String)> {
        let snapshot = self.store.snapshot()?;
        let account = snapshot.account(id).ok_or(Error::AccountNotFound(id))?;
        let session = self.session(account)?;
        let selected = self.store.switch_account(id)?;
        Ok((session, selected.name))
    }

    pub fn refresh_appearance(&self, session: &mut ProfileSession) -> Result<()> {
        let Some((snapshot, revision)) = self.store.snapshot_if_changed(session.appearance_revision.as_ref())? else {
            return Ok(());
        };
        if let Some(account) = snapshot.account(session.account) {
            session.appearance = account.data.appearance.clone();
            session.show_status_window = account.data.input.show_status_window;
            session.mode_indicator = account.data.input.mode_indicator;
            session.input.set_configured_capacity(usize::from(session.appearance.candidate_limit));
        }
        session.appearance_revision = Some(revision);
        Ok(())
    }

    /// Refresh the account and its engine between input sequences.
    pub fn refresh(&self, slot: &mut Option<ProfileSession>) -> Result<()> {
        let previous = slot.as_ref().and_then(|session| session.revision.as_ref());
        let Some((snapshot, revision)) = self.store.snapshot_if_changed(previous)? else {
            return Ok(());
        };
        let account = snapshot
            .account(snapshot.current)
            .ok_or(Error::AccountNotFound(snapshot.current))?;
        let data = &account.data;
        let session = if let Some(session) = slot
            .as_mut()
            .filter(|session| session.account == account.id)
        {
            if session.lexicon.words != data.user_words {
                let lexicon = self.lexicon(&data.user_words);
                session.input.replace_backend(self.input_engine(&lexicon)?);
                session.lexicon = lexicon;
            }
            session.input.apply_profile(data);
            session.appearance = data.appearance.clone();
            session.shortcuts = data.shortcuts.clone();
            session.bindings = Bindings::new(&data.shortcuts);
            session.mode_indicator = data.input.mode_indicator;
            session.show_status_window = data.input.show_status_window;
            session
        } else {
            slot.insert(self.session(account)?)
        };
        session.appearance_revision = Some(revision.clone());
        session.revision = Some(revision);
        Ok(())
    }

    // Patch only the selected mode so a frozen composition cannot undo edits from another window.
    pub fn save_mode(&self, event: &KeyEvent, modes: &crate::service::ModeSnapshot) -> Result<()> {
        self.store.update_profile(modes.account, |data| {
            let input = &mut data.input;
            match event {
                KeyEvent::ToggleLanguage => {
                    input.english = modes.english;
                    if input.punctuation_follows_language {
                        input.western_punctuation = modes.english;
                    }
                }
                KeyEvent::TogglePunctuation => input.western_punctuation = modes.western_punctuation,
                KeyEvent::ToggleScript => input.traditional = modes.traditional,
                KeyEvent::ToggleWidth => input.full_width = modes.full_width,
                _ => unreachable!("expected a mode switch"),
            }
            Ok(())
        })
    }

    pub fn record_session_commit(
        &self,
        account: AccountId,
        session: Option<&mut ProfileSession>,
        commit: ProfileCommit,
    ) -> Result<()> {
        let ProfileCommit { info, revision } = commit;
        let word = info
            .new_word
            .and_then(|entry| Word::new(&entry.simplified, &entry.traditional, &entry.pinyin).ok());
        let Some(recorded) = self.store
            .record_input_with_revision(account, word, info.learned_word.as_deref())? else {
            return Ok(());
        };
        if let Some((revision, _)) = self.idle.borrow_mut().as_mut() {
            if *revision == recorded.before {
                *revision = recorded.after.clone();
            }
        }
        if let Some(session) = session.filter(|session| session.account == account) {
            if session.appearance_revision.as_ref() == Some(&recorded.before) {
                session.appearance_revision = Some(recorded.after.clone());
            }
            let live_revision = if info.learned_word.is_some() { None } else { revision.as_ref() };
            if recorded.learning_in_sync
                && revision.as_ref() == Some(&recorded.before)
                && session.revision.as_ref() == live_revision
            {
                session.revision = Some(recorded.after);
            }
        }
        Ok(())
    }
}

#[test]
fn imported_characters_keep_their_prior_after_word_prefixes() {
    let item = |ch: &str, weight, manual_weight| UserWord {
        word: Word::new(ch, ch, "yi").unwrap(),
        weight,
        manual_weight,
    };
    let lexicon = Lexicon::new(vec![
        item("异", 2, false),
        item("钇", 37, false),
        item("已", 1, true),
    ]);
    let mut engine = lexicon.session().unwrap();
    let mut settings = engine.settings().clone();
    settings.candidate_limit = usize::MAX;
    engine.set_settings(settings);
    for ch in "yiciyuan".chars() {
        engine.handle_key(KeyEvent::Char(ch));
    }
    let view = engine.preedit();
    let first_single = view.candidates.iter().position(|c| c.entry.pinyin == "yi").unwrap();
    assert!(first_single > 0);
    assert!(view.candidates[..first_single].iter().all(|c| c.entry.pinyin == "yi ci"));
    assert!(view.candidates[first_single..].iter().all(|c| c.entry.pinyin == "yi"));
    let rank = |ch| view.candidates.iter().position(|c| c.text == ch).unwrap();
    assert!(rank("异") - first_single < 9);
    assert!(rank("异") < rank("钇"));
    assert_eq!(view.candidates[rank("已")].entry.weight, 1);
    for ch in ["异", "次", "元"] {
        let index = engine.preedit().candidates.iter().position(|c| c.text == ch).unwrap();
        let result = engine.handle_key(KeyEvent::Select(index));
        assert_eq!(result.commit.as_deref(), (ch == "元").then_some("异次元"));
    }
    let info = engine.take_commit_info().unwrap();
    assert_eq!(info.new_word.unwrap().pinyin, "yi ci yuan");
    assert_eq!(info.learned_word.as_deref(), Some("异次元"));
}
