//! Local profile storage shared by the input host and settings UI.
//!
//! Use `ProfileStore::open_local()` in both Windows processes to share
//! `%LOCALAPPDATA%/PinyinInput/profiles`. Commit changes using an explicit
//! `AccountId` captured by the session. Apply a switched profile's defaults to
//! a fresh engine session after the current composition finishes or is cancelled.
//! The host can map `InputSettings` to engine settings, pass `match_options()`,
//! convert `UserWord` values into matcher entries, and restore `frequencies`.
//! Session-only language, punctuation and script toggles belong to the host.
//!
//! ```no_run
//! use pinyin_profiles::{ExportSections, ProfileStore};
//!
//! let store = ProfileStore::open("profiles")?;
//! let work = store.create_account("工作")?;
//! let active = store.switch_account(work)?;
//! store.update_profile(active.id, |data| {
//!     data.input.correction = true;
//!     Ok(())
//! })?;
//! let json = store.export_account(work, ExportSections::default())?;
//! let preview = ProfileStore::preview_import(&json)?;
//! store.import_account(&preview, "工作副本")?;
//! # Ok::<(), pinyin_profiles::Error>(())
//! ```

use pinyin_matcher::{Entry, MatchOptions};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;
use uuid::Uuid;

mod dictionary;
mod google_pinyin;

use dictionary::WordKey;
pub use dictionary::DictionaryWordSource;

pub use google_pinyin::{
    GooglePinyinEncoding, GooglePinyinEntry, GooglePinyinImportPreview, GooglePinyinImportResult,
    GooglePinyinIssue, GooglePinyinIssueKind,
    scan_google_pinyin_dictionary, scan_google_pinyin_dictionary_reader,
};

const VERSION: u32 = 1;
const STORE_FORMAT: &str = "pinyin-profile-store";
const EXPORT_FORMAT: &str = "pinyin-profile";
const MAX_TEMPORARY_WORDS: usize = 1_000;
const MAX_FREQUENCIES: usize = 10_000;
const SLOTS: [&str; 2] = ["profiles-a.json", "profiles-b.json"];

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(&'static str),
    InvalidShortcut { action: &'static str, chord: String },
    ShortcutConflict { first: &'static str, second: &'static str, chord: String },
    UnsupportedVersion(u32),
    AccountNotFound(AccountId),
    DuplicateName,
    LastAccount,
    NoValidSnapshot,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "profile I/O: {e}"),
            Self::Json(e) => write!(f, "profile JSON: {e}"),
            Self::Invalid(field) => write!(f, "invalid profile field: {field}"),
            Self::InvalidShortcut { action, chord } => {
                write!(f, "invalid shortcut {chord:?} for {action}")
            }
            Self::ShortcutConflict { first, second, chord } => {
                write!(f, "shortcut {chord:?} is shared by {first} and {second}")
            }
            Self::UnsupportedVersion(version) => write!(f, "unsupported profile version {version}"),
            Self::AccountNotFound(id) => write!(f, "account {} does not exist", id.0),
            Self::DuplicateName => f.write_str("account name already exists"),
            Self::LastAccount => f.write_str("the last account cannot be deleted"),
            Self::NoValidSnapshot => f.write_str("no valid profile snapshot is available"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        if error.is_io() {
            Self::Io(error.into())
        } else {
            Self::Json(error)
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
pub type FrequencySnapshot = BTreeMap<String, i32>;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(Uuid);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSettings {
    pub english: bool,
    pub western_punctuation: bool,
    #[serde(default = "InputSettings::default_true")]
    pub punctuation_follows_language: bool,
    pub traditional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_width: bool,
    pub learning: bool,
    pub associations: bool,
    pub correction: bool,
    pub mode_indicator: bool,
    #[serde(default = "InputSettings::default_true")]
    pub show_status_window: bool,
    pub collect_temporary_words: bool,
    pub fuzzy_enabled: bool,
    pub fuzzy_retroflex: bool,
    pub fuzzy_n_l: bool,
    pub fuzzy_nasal_finals: bool,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            english: false,
            western_punctuation: false,
            punctuation_follows_language: Self::default_true(),
            traditional: false,
            full_width: false,
            learning: true,
            associations: true,
            correction: false,
            mode_indicator: true,
            show_status_window: Self::default_true(),
            collect_temporary_words: true,
            fuzzy_enabled: false,
            fuzzy_retroflex: true,
            fuzzy_n_l: false,
            fuzzy_nasal_finals: false,
        }
    }
}

impl InputSettings {
    fn default_true() -> bool {
        true
    }

    pub fn match_options(&self) -> MatchOptions {
        let groups: [(bool, &[(&str, &str)]); 3] = [
            (self.fuzzy_retroflex, &[("z", "zh"), ("c", "ch"), ("s", "sh")]),
            (self.fuzzy_n_l, &[("n", "l")]),
            (self.fuzzy_nasal_finals, &[("an", "ang"), ("en", "eng"), ("in", "ing")]),
        ];
        let fuzzy_pairs = groups
            .into_iter()
            .filter(|(enabled, _)| self.fuzzy_enabled && *enabled)
            .flat_map(|(_, pairs)| pairs.iter().map(|&(a, b)| (a.into(), b.into())))
            .collect();
        MatchOptions { fuzzy_pairs, correction: self.correction }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    Bamboo,
    LakeBlue,
    Indigo,
    Rose,
    Amber,
    Graphite,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    pub accent: Accent,
    pub vertical_candidates: bool,
    pub font_size: u8,
    pub candidate_limit: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Light,
            accent: Accent::Bamboo,
            vertical_candidates: false,
            font_size: 18,
            candidate_limit: 5,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcuts {
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub toggle_language: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub toggle_punctuation: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub toggle_script: Option<String>,
    #[serde(default)]
    pub toggle_width: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub switch_account: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub rare_character: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub symbols: Option<String>,
    #[serde(default)]
    pub handwriting: Option<String>,
    #[serde(default = "Shortcuts::default_candidate_page_up")]
    pub candidate_page_up: Option<String>,
    #[serde(default = "Shortcuts::default_candidate_page_down")]
    pub candidate_page_down: Option<String>,
    #[serde(default = "Shortcuts::default_dismiss_association")]
    pub dismiss_association: Option<String>,
}

impl Shortcuts {
    fn default_candidate_page_up() -> Option<String> {
        Some("PageUp".into())
    }

    fn default_candidate_page_down() -> Option<String> {
        Some("PageDown".into())
    }

    fn default_dismiss_association() -> Option<String> {
        Some("Space".into())
    }

    fn validate(&self) -> Result<()> {
        let paging = &["PageUp", "PageDown", "-", "=", ",", ".", "ArrowLeft", "ArrowRight"][..];
        let legacy = &["Shift"][..];
        let bindings = [
            ("toggle_language", &self.toggle_language, legacy),
            ("toggle_punctuation", &self.toggle_punctuation, legacy),
            ("toggle_script", &self.toggle_script, legacy),
            ("toggle_width", &self.toggle_width, legacy),
            ("switch_account", &self.switch_account, legacy),
            ("rare_character", &self.rare_character, legacy),
            ("symbols", &self.symbols, legacy),
            ("handwriting", &self.handwriting, legacy),
            ("candidate_page_up", &self.candidate_page_up, paging),
            ("candidate_page_down", &self.candidate_page_down, paging),
            ("dismiss_association", &self.dismiss_association, &["Space"][..]),
        ];
        let mut seen = BTreeMap::new();
        for (action, binding, unmodified) in bindings {
            let Some(chord) = binding.as_deref() else { continue };
            // The accepted spelling and modifier order make each chord canonical.
            if !unmodified.contains(&chord) && !valid_modified_chord(chord) {
                return Err(Error::InvalidShortcut { action, chord: chord.into() });
            }
            if let Some(first) = seen.insert(chord, action) {
                return Err(Error::ShortcutConflict { first, second: action, chord: chord.into() });
            }
        }
        Ok(())
    }
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            toggle_language: Some("Shift".into()),
            toggle_punctuation: Some("Ctrl + .".into()),
            toggle_script: Some("Ctrl + Shift + F".into()),
            toggle_width: None,
            switch_account: Some("Ctrl + Alt + Q".into()),
            rare_character: Some("Ctrl + Alt + R".into()),
            symbols: Some("Ctrl + Alt + S".into()),
            handwriting: None,
            candidate_page_up: Self::default_candidate_page_up(),
            candidate_page_down: Self::default_candidate_page_down(),
            dismiss_association: Self::default_dismiss_association(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Word {
    pub simplified: String,
    pub traditional: String,
    /// Lowercase syllables separated by single spaces, using `v` for `ü`.
    #[serde(deserialize_with = "deserialize_pinyin")]
    pub pinyin: String,
}

impl Word {
    pub fn new(simplified: &str, traditional: &str, pinyin: &str) -> Result<Self> {
        let word = Self {
            simplified: simplified.trim().into(),
            traditional: traditional.trim().into(),
            pinyin: normalize_pinyin(pinyin),
        };
        word.validate()?;
        Ok(word)
    }

    fn validate(&self) -> Result<()> {
        if !valid_text(&self.simplified, 40) || !valid_text(&self.traditional, 40) {
            return Err(Error::Invalid("word text"));
        }
        validate_pinyin(&self.pinyin)
    }

    fn key(&self) -> (&str, &str) {
        (&self.simplified, &self.pinyin)
    }
}

fn validate_pinyin(pinyin: &str) -> Result<()> {
    let mut letters = 0;
    for syllable in pinyin.split(' ') {
        if !(1..=6).contains(&syllable.len()) || !syllable.bytes().all(|c| c.is_ascii_lowercase()) {
            return Err(Error::Invalid("pinyin"));
        }
        letters += syllable.len();
    }
    if letters > 64 || pinyin.len() > 120 {
        return Err(Error::Invalid("pinyin"));
    }
    Ok(())
}

fn normalize_pinyin(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().replace('ü', "v")
}

fn deserialize_pinyin<'de, D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    let pinyin = String::deserialize(decoder)?;
    Ok(normalize_pinyin(&pinyin))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserWord {
    /// Legacy snapshots have no provenance. Only explicit character edits
    /// bypass the built-in frequency prior.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual_weight: bool,
    pub word: Word,
    pub weight: u8,
}

impl From<&UserWord> for Entry {
    fn from(value: &UserWord) -> Self {
        Self {
            pinyin: value.word.pinyin.clone(),
            simplified: value.word.simplified.clone(),
            traditional: value.word.traditional.clone(),
            weight: value.weight.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporaryWord {
    pub word: Word,
    pub observations: u32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileData {
    pub input: InputSettings,
    pub appearance: Appearance,
    pub shortcuts: Shortcuts,
    pub user_words: Vec<UserWord>,
    pub temporary_words: Vec<TemporaryWord>,
    /// Signed learning deltas keyed by simplified output. Manual weights are in `user_words`.
    pub frequencies: FrequencySnapshot,
}

impl ProfileData {
    fn export_frequencies(&self) -> FrequencySnapshot {
        let formal_texts: HashSet<_> = self.user_words.iter()
            .map(|item| item.word.simplified.as_str())
            .collect();
        let mut frequencies = self.frequencies.clone();
        for item in &self.temporary_words {
            let text = item.word.simplified.as_str();
            if !formal_texts.contains(text) {
                frequencies.remove(text);
            }
        }
        frequencies
    }

    fn validate(&self) -> Result<()> {
        if ![16, 18, 20, 22, 24].contains(&self.appearance.font_size)
            || !(3..=9).contains(&self.appearance.candidate_limit)
        {
            return Err(Error::Invalid("appearance"));
        }
        self.shortcuts.validate()?;
        validate_words(self.user_words.iter().map(|item| &item.word))?;
        if self.temporary_words.len() > MAX_TEMPORARY_WORDS {
            return Err(Error::Invalid("word count"));
        }
        validate_words(self.temporary_words.iter().map(|item| &item.word))?;
        if self.user_words.iter().any(|item| !(1..=100).contains(&item.weight))
            || self.temporary_words.iter().any(|item| item.observations == 0)
        {
            return Err(Error::Invalid("word weight or observations"));
        }
        if self.frequencies.len() > MAX_FREQUENCIES
            || self.frequencies.keys().any(|word| !valid_text(word, 64))
        {
            return Err(Error::Invalid("frequency snapshot"));
        }
        Ok(())
    }
}

fn valid_text(value: &str, max_chars: usize) -> bool {
    !value.is_empty() && value.trim() == value
        && value.chars().count() <= max_chars && !value.chars().any(char::is_control)
}

fn valid_modified_chord(chord: &str) -> bool {
    let key = if let Some(rest) = chord.strip_prefix("Ctrl + ") {
        rest.strip_prefix("Alt + ").unwrap_or(rest)
    } else if let Some(rest) = chord.strip_prefix("Alt + ") {
        rest
    } else {
        return false;
    };
    matches!(key.strip_prefix("Shift + ").unwrap_or(key).as_bytes(), [b'A'..=b'Z' | b'0'..=b'9' | b'.'])
}

fn validate_words<'a>(words: impl Iterator<Item = &'a Word>) -> Result<()> {
    let mut seen = HashSet::new();
    for word in words {
        word.validate()?;
        if !seen.insert(word.key()) {
            return Err(Error::Invalid("duplicate word and pinyin"));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: AccountId,
    pub name: String,
    pub data: ProfileData,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub default: AccountId,
    pub current: AccountId,
    pub accounts: Vec<Profile>,
    pub needs_setup: bool,
    /// At least one on-disk snapshot failed validation and another was readable.
    pub recovered_from_backup: bool,
}

impl Snapshot {
    pub fn account(&self, id: AccountId) -> Option<&Profile> {
        self.accounts.iter().find(|profile| profile.id == id)
    }
}

/// Portable export sections. Pending-only words stay local even when a learned
/// frequency has the same simplified text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExportSections {
    pub settings: bool,
    pub shortcuts: bool,
    pub user_words: bool,
    pub learned_frequencies: bool,
}

impl ExportSections {
    pub const ALL: Self = Self { learned_frequencies: true, ..Self::DEFAULT };
    const DEFAULT: Self = Self {
        settings: true, shortcuts: true, user_words: true, learned_frequencies: false,
    };

    fn is_empty(self) -> bool {
        !(self.settings || self.shortcuts || self.user_words || self.learned_frequencies)
    }
}

impl Default for ExportSections {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportSettings {
    input: InputSettings,
    appearance: Appearance,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    format: String,
    version: u32,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    settings: Option<ExportSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortcuts: Option<Shortcuts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_words: Option<Vec<UserWord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    learned_frequencies: Option<FrequencySnapshot>,
}

#[derive(Debug)]
pub struct ImportPreview {
    source_name: String,
    sections: ExportSections,
    data: ProfileData,
}

impl ImportPreview {
    pub fn source_name(&self) -> &str { &self.source_name }
    pub fn sections(&self) -> ExportSections { self.sections }
    pub fn user_word_count(&self) -> usize { self.data.user_words.len() }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    format: String,
    version: u32,
    generation: u64,
    default: AccountId,
    current: AccountId,
    accounts: Vec<Profile>,
    #[serde(default, skip_serializing_if = "is_false")]
    setup_complete: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    ignored_temporary_words: BTreeMap<AccountId, BTreeSet<WordKey>>,
}

fn is_false(value: &bool) -> bool { !*value }

impl State {
    fn index(&self, id: AccountId) -> Result<usize> {
        self.accounts.iter().position(|profile| profile.id == id).ok_or(Error::AccountNotFound(id))
    }

    fn validate(&self) -> Result<()> {
        if self.generation == 0 {
            return Err(Error::Invalid("generation"));
        }
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        for profile in &self.accounts {
            if !valid_text(&profile.name, 16) {
                return Err(Error::Invalid("account name"));
            }
            if !names.insert(profile.name.to_lowercase()) {
                return Err(Error::DuplicateName);
            }
            if profile.id.0.is_nil() || !ids.insert(profile.id) {
                return Err(Error::Invalid("account ID"));
            }
            profile.data.validate()?;
        }
        for (id, words) in &self.ignored_temporary_words {
            if !ids.contains(id) {
                return Err(Error::Invalid("ignored word account"));
            }
            for word in words {
                word.validate()?;
            }
        }
        self.index(self.default)?;
        self.index(self.current)?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct Header {
    format: String,
    version: u32,
}

fn check_header(format: &str, version: u32, expected_format: &str) -> Result<()> {
    if format != expected_format {
        return Err(Error::Invalid("format"));
    }
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    Ok(())
}

fn read_state(mut file: File) -> Result<State> {
    // Slice deserialization avoids serde_json's byte-at-a-time reader on
    // typical dictionary files. Bound the extra memory in 32-bit hosts.
    const SLICE_LIMIT: u64 = 16 * 1024 * 1024;
    let size = file.metadata()?.len();
    let parsed = if size <= SLICE_LIMIT {
        let mut bytes = Vec::with_capacity(size as usize + 1);
        Read::by_ref(&mut file).take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "profile changed while reading").into());
        }
        serde_json::from_slice(&bytes)
    } else {
        serde_json::from_reader(BufReader::new(&mut file))
    };
    let state: State = match parsed {
        Ok(state) => state,
        Err(error) if error.is_io() => return Err(error.into()),
        Err(error) => {
            // A future layout may fail to deserialize as State. Protect it from
            // replacement even when the other slot contains a readable State.
            file.rewind()?;
            let header: Header = serde_json::from_reader(BufReader::new(file))?;
            check_header(&header.format, header.version, STORE_FORMAT)?;
            return Err(error.into());
        }
    };
    check_header(&state.format, state.version, STORE_FORMAT)?;
    state.validate()?;
    Ok(state)
}

struct Loaded {
    state: State,
    slot: usize,
    recovered: bool,
}

/// A change token for a previously loaded snapshot of the same store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotRevision([Option<SlotRevision>; SLOTS.len()]);

/// Current account settings needed by the idle input indicator.
#[derive(Clone)]
pub struct InputControls {
    pub account: AccountId,
    pub input: InputSettings,
    pub appearance: Appearance,
    pub shortcuts: Shortcuts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SlotRevision {
    size: u64,
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
    header: Vec<u8>,
}

struct CachedState {
    revision: SnapshotRevision,
    loaded: Loaded,
}

/// The committed store revisions on either side of a recorded input.
pub struct RecordedInput {
    pub before: SnapshotRevision,
    pub after: SnapshotRevision,
    /// Whether the caller's local +1 is reflected in the store.
    pub learning_in_sync: bool,
}

/// A handle to a local profile directory. Each operation takes the same OS file
/// lock when loading or changing the committed snapshot.
#[derive(Clone)]
pub struct ProfileStore {
    directory: PathBuf,
    cache: Arc<Mutex<Option<CachedState>>>,
}

impl fmt::Debug for ProfileStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileStore").field("directory", &self.directory).finish()
    }
}

impl ProfileStore {
    /// The canonical directory that identifies this store across handles.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Open the shared Windows store at `%LOCALAPPDATA%/PinyinInput/profiles`.
    pub fn open_local() -> Result<Self> {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|directory| !directory.is_empty())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is unset"))?;
        Self::open(PathBuf::from(local_app_data).join("PinyinInput").join("profiles"))
    }

    pub fn open(directory: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(directory.as_ref())?;
        let store = Self {
            directory: directory.as_ref().canonicalize()?,
            cache: Arc::new(Mutex::new(None)),
        };
        let _lock = store.lock()?;
        let revision = store.snapshot_revision()?;
        if let Some(loaded) = store.load()? {
            *store.lock_cache() = Some(CachedState { revision, loaded });
        } else {
            let id = AccountId(Uuid::new_v4());
            store.save(&State {
                format: STORE_FORMAT.into(), version: VERSION, generation: 1,
                default: id, current: id,
                accounts: vec![Profile { id, name: "默认账号".into(), data: ProfileData::default() }],
                setup_complete: false,
                ignored_temporary_words: BTreeMap::new(),
            }, 0)?;
        }
        Ok(store)
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        let _lock = self.lock()?;
        self.load_snapshot()
    }

    /// Reload a previously read snapshot when either committed slot changes.
    /// The unchanged path also works while another process writes the staging file.
    pub fn snapshot_if_changed(
        &self,
        previous: Option<&SnapshotRevision>,
    ) -> Result<Option<(Snapshot, SnapshotRevision)>> {
        self.read_if_changed(previous, |loaded| {
            let state = &loaded.state;
            Ok(Snapshot {
                default: state.default,
                current: state.current,
                accounts: state.accounts.clone(),
                needs_setup: !state.setup_complete,
                recovered_from_backup: loaded.recovered,
            })
        })
    }

    /// Avoid cloning every account's dictionary when opening the indicator.
    pub fn controls_if_changed(
        &self,
        previous: Option<&SnapshotRevision>,
    ) -> Result<Option<(InputControls, SnapshotRevision)>> {
        self.read_if_changed(previous, |loaded| {
            let state = &loaded.state;
            let data = &state.accounts[state.index(state.current)?].data;
            Ok(InputControls {
                account: state.current,
                input: data.input.clone(),
                appearance: data.appearance.clone(),
                shortcuts: data.shortcuts.clone(),
            })
        })
    }

    fn read_if_changed<T>(
        &self,
        previous: Option<&SnapshotRevision>,
        project: impl FnOnce(&Loaded) -> Result<T>,
    ) -> Result<Option<(T, SnapshotRevision)>> {
        if let Some(previous) = previous {
            if &self.snapshot_revision()? == previous {
                return Ok(None);
            }
        }
        let _lock = self.lock()?;
        let revision = self.snapshot_revision()?;
        if Some(&revision) == previous {
            return Ok(None);
        }
        let mut cache = self.lock_cache();
        let cached = self.load_cached(revision, cache.take())?.ok_or(Error::NoValidSnapshot)?;
        let snapshot = project(&cached.loaded)?;
        let revision = cached.revision.clone();
        *cache = Some(cached);
        Ok(Some((snapshot, revision)))
    }

    fn lock_cache(&self) -> MutexGuard<'_, Option<CachedState>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Call under the store lock. Both committed slots must match, including
    // the backup, before reusing a previously validated state.
    fn load_cached(
        &self,
        revision: SnapshotRevision,
        previous: Option<CachedState>,
    ) -> Result<Option<CachedState>> {
        if let Some(cached) = previous.filter(|cached| cached.revision == revision) {
            return Ok(Some(cached));
        }
        Ok(self.load()?.map(|loaded| CachedState { revision, loaded }))
    }

    fn snapshot_revision(&self) -> Result<SnapshotRevision> {
        let mut revisions = [None, None];
        for (name, revision) in SLOTS.iter().zip(&mut revisions) {
            let file = match File::open(self.directory.join(name)) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let metadata = file.metadata()?;
            // The store writes the generation before the account data. Include
            // it in the token even on volumes with coarse timestamps.
            let mut header = Vec::with_capacity(128);
            file.take(128).read_to_end(&mut header)?;
            *revision = Some(SlotRevision {
                size: metadata.len(),
                created: metadata.created().ok(),
                modified: metadata.modified().ok(),
                header,
            });
        }
        Ok(SnapshotRevision(revisions))
    }

    fn load_snapshot(&self) -> Result<Snapshot> {
        let Loaded { state, recovered, .. } = self.load()?.ok_or(Error::NoValidSnapshot)?;
        Ok(Snapshot {
            default: state.default, current: state.current, accounts: state.accounts,
            needs_setup: !state.setup_complete,
            recovered_from_backup: recovered,
        })
    }

    /// Create an account with defaults. A separate switch selects it.
    pub fn create_account(&self, name: &str) -> Result<AccountId> {
        self.add_account(name, ProfileData::default(), false)
    }

    pub fn rename_account(&self, id: AccountId, name: &str) -> Result<()> {
        self.change(|state| {
            let index = state.index(id)?;
            state.accounts[index].name = name.trim().into();
            Ok(())
        })
    }

    /// If the default is deleted, prefer the surviving current account, then
    /// the oldest surviving account. If the current is deleted, select the default.
    pub fn delete_account(&self, id: AccountId) -> Result<()> {
        self.change(|state| {
            let index = state.index(id)?;
            if state.accounts.len() == 1 {
                return Err(Error::LastAccount);
            }
            state.accounts.remove(index);
            state.ignored_temporary_words.remove(&id);
            if state.default == id {
                state.default = if state.current != id { state.current } else { state.accounts[0].id };
            }
            if state.current == id {
                state.current = state.default;
            }
            Ok(())
        })
    }

    pub fn set_default_account(&self, id: AccountId) -> Result<()> {
        self.change(|state| {
            state.index(id)?;
            state.default = id;
            Ok(())
        })
    }

    /// Persist the selection and return the exact profile selected by this operation.
    pub fn switch_account(&self, id: AccountId) -> Result<Profile> {
        self.change(|state| {
            let index = state.index(id)?;
            state.current = id;
            Ok(state.accounts[index].clone())
        })
    }

    /// Atomically edit one profile. Make only data edits in the callback.
    /// The callback runs under the store lock and must avoid calling the store.
    pub fn update_profile(&self, id: AccountId, edit: impl FnOnce(&mut ProfileData) -> Result<()>) -> Result<()> {
        self.change(|state| {
            let index = state.index(id)?;
            edit(&mut state.accounts[index].data)
        })
    }

    /// Apply the wizard draft and persist completion in the same snapshot.
    /// The input and appearance edits are applied to the latest profile under the store lock.
    pub fn finish_setup(
        &self,
        id: AccountId,
        name: &str,
        edit: impl FnOnce(&mut InputSettings, &mut Appearance) -> Result<()>,
    ) -> Result<()> {
        self.change(|state| {
            let index = state.index(id)?;
            let profile = &mut state.accounts[index];
            edit(&mut profile.data.input, &mut profile.data.appearance)?;
            profile.name = name.trim().into();
            state.setup_complete = true;
            Ok(())
        })
    }

    /// Accept the current defaults on first run and defer temporary-word collection.
    pub fn skip_setup(&self, id: AccountId) -> Result<()> {
        self.change_if(|state| {
            let index = state.index(id)?;
            if state.setup_complete {
                return Ok(((), false));
            }
            state.accounts[index].data.input.collect_temporary_words = false;
            state.setup_complete = true;
            Ok(((), true))
        })
    }

    pub fn export_account(&self, id: AccountId, sections: ExportSections) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.export_account_to_writer(id, sections, &mut bytes)?;
        Ok(bytes)
    }

    /// Write a configuration package and flush the writer before reporting success.
    pub fn export_account_to_writer(
        &self,
        id: AccountId,
        sections: ExportSections,
        writer: impl Write,
    ) -> Result<()> {
        if sections.is_empty() {
            return Err(Error::Invalid("export sections"));
        }
        let snapshot = self.snapshot()?;
        let Profile { name, data, .. } = snapshot.accounts.into_iter()
            .find(|profile| profile.id == id).ok_or(Error::AccountNotFound(id))?;
        let learned_frequencies = sections.learned_frequencies.then(|| data.export_frequencies());
        let export = Export {
            format: EXPORT_FORMAT.into(), version: VERSION, name,
            settings: sections.settings.then_some(ExportSettings { input: data.input, appearance: data.appearance }),
            shortcuts: sections.shortcuts.then_some(data.shortcuts),
            user_words: sections.user_words.then_some(data.user_words),
            learned_frequencies,
        };
        let mut writer = BufWriter::new(writer);
        serde_json::to_writer_pretty(&mut writer, &export)?;
        writer.flush()?;
        Ok(())
    }

    pub fn preview_import(bytes: &[u8]) -> Result<ImportPreview> {
        match Self::preview_import_reader(bytes) {
            Err(error @ Error::Json(_)) => {
                let header: Header = serde_json::from_slice(bytes)?;
                check_header(&header.format, header.version, EXPORT_FORMAT)?;
                Err(error)
            }
            result => result,
        }
    }

    /// Read and validate a configuration package without buffering the whole JSON file.
    pub fn preview_import_reader(reader: impl Read) -> Result<ImportPreview> {
        let export: Export = serde_json::from_reader(BufReader::new(reader))?;
        check_header(&export.format, export.version, EXPORT_FORMAT)?;
        if !valid_text(&export.name, 16) {
            return Err(Error::Invalid("source account name"));
        }
        let sections = ExportSections {
            settings: export.settings.is_some(), shortcuts: export.shortcuts.is_some(),
            user_words: export.user_words.is_some(), learned_frequencies: export.learned_frequencies.is_some(),
        };
        if sections.is_empty() {
            return Err(Error::Invalid("export sections"));
        }
        let mut data = ProfileData {
            shortcuts: export.shortcuts.unwrap_or_default(),
            user_words: export.user_words.unwrap_or_default(),
            frequencies: export.learned_frequencies.unwrap_or_default(),
            ..ProfileData::default()
        };
        if let Some(settings) = export.settings {
            data.input = settings.input;
            data.appearance = settings.appearance;
        }
        data.validate()?;
        Ok(ImportPreview { source_name: export.name, sections, data })
    }

    /// Confirm a preview by creating and selecting a new account in a single commit.
    pub fn import_account(&self, preview: &ImportPreview, name: &str) -> Result<AccountId> {
        self.add_account(name, preview.data.clone(), true)
    }

    fn add_account(&self, name: &str, data: ProfileData, select: bool) -> Result<AccountId> {
        self.change(|state| {
            let id = AccountId(Uuid::new_v4());
            state.accounts.push(Profile { id, name: name.trim().into(), data });
            if select {
                state.current = id;
            }
            Ok(id)
        })
    }

    fn change<T>(&self, edit: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        self.change_if(|state| edit(state).map(|outcome| (outcome, true)))
    }

    fn change_if<T>(&self, edit: impl FnOnce(&mut State) -> Result<(T, bool)>) -> Result<T> {
        let _lock = self.lock()?;
        let Loaded { mut state, slot, .. } = self.load()?.ok_or(Error::NoValidSnapshot)?;
        let (outcome, changed) = edit(&mut state)?;
        if changed {
            state.generation = state.generation.checked_add(1).ok_or(Error::Invalid("generation"))?;
            state.validate()?;
            self.save(&state, 1 - slot)?;
        }
        Ok(outcome)
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(self.directory.join("profiles.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn load(&self) -> Result<Option<Loaded>> {
        let mut newest: Option<Loaded> = None;
        let mut corrupt = false;
        for (slot, name) in SLOTS.iter().enumerate() {
            let file = match File::open(self.directory.join(name)) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            match read_state(file) {
                Ok(state) => {
                    if let Some(previous) = &newest {
                        if state.generation == previous.state.generation {
                            return Err(Error::NoValidSnapshot);
                        }
                        if state.generation < previous.state.generation {
                            continue;
                        }
                    }
                    newest = Some(Loaded { state, slot, recovered: false });
                }
                Err(e @ (Error::UnsupportedVersion(_) | Error::Io(_))) => return Err(e),
                Err(_) => corrupt = true,
            }
        }
        match newest {
            Some(mut loaded) => {
                loaded.recovered = corrupt;
                Ok(Some(loaded))
            }
            None if corrupt => Err(Error::NoValidSnapshot),
            None => Ok(None),
        }
    }

    fn save(&self, state: &State, slot: usize) -> Result<()> {
        let staging = self.directory.join("profiles.pending");
        let target = self.directory.join(SLOTS[slot]);
        remove_if_present(&staging)?;
        let file = OpenOptions::new().create_new(true).write(true).open(&staging)?;
        let synced = (|| -> Result<()> {
            let mut writer = BufWriter::with_capacity(256 * 1024, file);
            serde_json::to_writer(&mut writer, state)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            Ok(())
        })();
        // Only the inactive slot is replaced. The latest valid slot stays readable
        // across a failed or interrupted write, including between remove and rename.
        let committed = synced.and_then(|()| {
            remove_if_present(&target)?;
            fs::rename(&staging, target)?;
            Ok(())
        });
        if committed.is_err() {
            let _ = remove_if_present(&staging);
        }
        committed
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod dictionary;
    mod large_transfers;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!("pinyin-profiles-{}", Uuid::new_v4()));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn open(&self) -> ProfileStore {
            ProfileStore::open(&self.0).unwrap()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn populate(store: &ProfileStore, id: AccountId, word: Word, weight: u8) {
        store.update_profile(id, |data| {
            data.input.correction = weight == 80;
            data.appearance.theme = if weight == 80 { Theme::Dark } else { Theme::System };
            data.shortcuts.symbols = Some(format!("Ctrl + {}", weight / 10));
            data.frequencies.insert(word.simplified.clone(), -i32::from(weight));
            data.user_words.push(UserWord { manual_weight: false, word, weight });
            data.temporary_words.push(TemporaryWord {
                word: Word::new("天气", "天氣", "tian qi")?,
                observations: weight.into(),
            });
            Ok(())
        }).unwrap();
    }

    #[test]
    fn isolates_all_profile_data_across_switch_and_restart() {
        let directory = TempDir::new();
        let store = directory.open();
        let personal = store.snapshot().unwrap().current;
        let work = store.create_account("工作").unwrap();
        populate(&store, personal, Word::new("女儿", "女兒", "NÜ er").unwrap(), 80);
        populate(&store, work, Word::new("青竹", "青竹", "qing zhu").unwrap(), 60);
        store.set_default_account(work).unwrap();
        let work_data = store.switch_account(work).unwrap().data;
        let personal_data = store.switch_account(personal).unwrap().data;
        assert_eq!(Entry::from(&personal_data.user_words[0]).pinyin, "nv er");
        assert!(personal_data.input.match_options().correction);
        assert!(!work_data.input.match_options().correction);
        assert_ne!(personal_data.appearance, work_data.appearance);
        assert_ne!(personal_data.shortcuts, work_data.shortcuts);
        assert_ne!(personal_data.user_words, work_data.user_words);
        assert_ne!(personal_data.temporary_words, work_data.temporary_words);
        assert_ne!(personal_data.frequencies, work_data.frequencies);
        drop(store);

        let snapshot = directory.open().snapshot().unwrap();
        assert_eq!(snapshot.default, work);
        assert_eq!(snapshot.current, personal);
        assert_eq!(snapshot.account(personal).unwrap().data, personal_data);
        assert_eq!(snapshot.account(work).unwrap().data, work_data);
    }

    #[test]
    fn renames_and_deletes_accounts_with_consistent_selection() {
        let directory = TempDir::new();
        let store = directory.open();
        let initial = store.snapshot().unwrap().current;
        let first = store.create_account("First").unwrap();
        let second = store.create_account("Second").unwrap();
        assert!(matches!(store.rename_account(second, " first "), Err(Error::DuplicateName)));
        store.rename_account(first, "常用").unwrap();
        assert_eq!(store.switch_account(first).unwrap().name, "常用");
        store.delete_account(initial).unwrap();
        assert_eq!(store.snapshot().unwrap().default, first);
        store.delete_account(first).unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        assert_eq!((snapshot.default, snapshot.current), (second, second));
        assert!(matches!(store.delete_account(second), Err(Error::LastAccount)));
        assert!(matches!(store.switch_account(first), Err(Error::AccountNotFound(id)) if id == first));
    }

    #[test]
    fn exports_selected_sections_and_imports_into_a_new_account() {
        let directory = TempDir::new();
        let store = directory.open();
        let source = store.snapshot().unwrap().current;
        let word = Word::new("青竹", "青竹", "qing zhu").unwrap();
        populate(&store, source, word, 80);
        let original = store.snapshot().unwrap().account(source).unwrap().clone();
        let full = store.export_account(source, ExportSections::ALL).unwrap();
        let preview = ProfileStore::preview_import(&full).unwrap();
        assert_eq!(preview.source_name(), original.name);
        assert_eq!(preview.user_word_count(), 1);
        assert_eq!(preview.sections(), ExportSections::ALL);
        assert!(matches!(store.import_account(&preview, &original.name), Err(Error::DuplicateName)));
        let restored = store.import_account(&preview, "副本").unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        let mut expected = original.data.clone();
        expected.temporary_words.clear();
        assert_eq!(snapshot.current, restored);
        assert_eq!(snapshot.default, source);
        assert_eq!(snapshot.account(restored).unwrap().data, expected);
        assert_eq!(snapshot.account(source).unwrap(), &original);

        let selected = ExportSections { settings: false, ..ExportSections::default() };
        let bytes = store.export_account(source, selected).unwrap();
        let preview = ProfileStore::preview_import(&bytes).unwrap();
        assert_eq!(preview.sections(), selected);
        assert_eq!(preview.data.input, InputSettings::default());
        assert_eq!(preview.data.appearance, Appearance::default());
        assert!(preview.data.frequencies.is_empty());
    }

    #[test]
    fn status_window_is_account_scoped_and_round_trips_through_settings() {
        let directory = TempDir::new();
        let store = directory.open();
        let personal = store.snapshot().unwrap().current;
        let work = store.create_account("工作").unwrap();
        assert!(store.snapshot().unwrap().account(work).unwrap().data.input.show_status_window);
        store.update_profile(work, |data| {
            data.input.show_status_window = false;
            Ok(())
        }).unwrap();
        assert!(!store.switch_account(work).unwrap().data.input.show_status_window);
        assert!(store.switch_account(personal).unwrap().data.input.show_status_window);
        drop(store);

        let store = directory.open();
        let snapshot = store.snapshot().unwrap();
        assert!(snapshot.account(personal).unwrap().data.input.show_status_window);
        assert!(!snapshot.account(work).unwrap().data.input.show_status_window);

        let settings_only = ExportSections {
            settings: true, shortcuts: false, user_words: false, learned_frequencies: false,
        };
        let bytes = store.export_account(work, settings_only).unwrap();
        let export: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(export["settings"]["input"]["show_status_window"], false);
        let preview = ProfileStore::preview_import(&bytes).unwrap();
        assert_eq!(preview.sections, settings_only);
        assert!(!preview.data.input.show_status_window);
        let restored = store.import_account(&preview, "恢复").unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        assert!(!snapshot.account(restored).unwrap().data.input.show_status_window);
    }

    #[test]
    fn missing_options_default_on_for_legacy_accounts_and_exports() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        store.update_profile(id, |data| {
            data.input.mode_indicator = false;
            Ok(())
        }).unwrap();

        let remove_new_options = |input: &mut serde_json::Value| {
            assert!(input.as_object_mut().unwrap().remove("show_status_window").is_some());
            assert!(input.as_object_mut().unwrap().remove("punctuation_follows_language").is_some());
        };
        let bytes = store.export_account(id, ExportSections::default()).unwrap();
        let mut export: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        remove_new_options(&mut export["settings"]["input"]);
        let preview = ProfileStore::preview_import(&serde_json::to_vec(&export).unwrap()).unwrap();
        assert!(preview.data.input.show_status_window);
        assert!(preview.data.input.punctuation_follows_language);
        assert!(!preview.data.input.mode_indicator);

        let slot = directory.0.join(SLOTS[store.load().unwrap().unwrap().slot]);
        let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&slot).unwrap()).unwrap();
        remove_new_options(&mut state["accounts"][0]["data"]["input"]);
        fs::write(slot, serde_json::to_vec(&state).unwrap()).unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        assert!(!snapshot.recovered_from_backup);
        let input = &snapshot.account(id).unwrap().data.input;
        assert!(input.show_status_window);
        assert!(input.punctuation_follows_language);
        assert!(!input.mode_indicator);
    }

    #[test]
    fn candidate_shortcuts_migrate_legacy_accounts_and_exports() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        store.update_profile(id, |data| {
            data.shortcuts.toggle_language = None;
            data.shortcuts.symbols = Some("Shift".into());
            Ok(())
        }).unwrap();
        let expected = store.snapshot().unwrap().account(id).unwrap().data.shortcuts.clone();

        let remove_new_fields = |shortcuts: &mut serde_json::Value| {
            let fields = shortcuts.as_object_mut().unwrap();
            for field in ["candidate_page_up", "candidate_page_down", "dismiss_association", "toggle_width"] {
                assert!(fields.remove(field).is_some());
            }
        };
        let bytes = store.export_account(id, ExportSections::default()).unwrap();
        let mut export: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        remove_new_fields(&mut export["shortcuts"]);
        let preview = ProfileStore::preview_import(&serde_json::to_vec(&export).unwrap()).unwrap();
        assert_eq!(preview.data.shortcuts, expected);

        let slot = directory.0.join(SLOTS[store.load().unwrap().unwrap().slot]);
        let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&slot).unwrap()).unwrap();
        remove_new_fields(&mut state["accounts"][0]["data"]["shortcuts"]);
        fs::write(slot, serde_json::to_vec(&state).unwrap()).unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        assert!(!snapshot.recovered_from_backup);
        assert_eq!(snapshot.account(id).unwrap().data.shortcuts, expected);
        assert_eq!(expected.candidate_page_up.as_deref(), Some("PageUp"));
        assert_eq!(expected.candidate_page_down.as_deref(), Some("PageDown"));
        assert_eq!(expected.dismiss_association.as_deref(), Some("Space"));
        assert_eq!(expected.toggle_width, None);
    }

    #[test]
    fn candidate_shortcuts_export_and_import_preserve_individual_nulls() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        store.update_profile(id, |data| {
            data.shortcuts.candidate_page_up = None;
            data.shortcuts.candidate_page_down = Some("PageUp".into());
            data.shortcuts.dismiss_association = None;
            Ok(())
        }).unwrap();
        let bytes = store.export_account(id, ExportSections::default()).unwrap();
        let mut export: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(export["version"], VERSION);
        assert_eq!(export["shortcuts"].as_object().unwrap().len(), 11);
        assert_eq!(export["shortcuts"]["candidate_page_up"], serde_json::Value::Null);
        assert_eq!(export["shortcuts"]["candidate_page_down"], "PageUp");
        assert_eq!(export["shortcuts"]["dismiss_association"], serde_json::Value::Null);

        let preview = ProfileStore::preview_import(&bytes).unwrap();
        let restored = store.import_account(&preview, "恢复").unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        let expected = &snapshot.account(id).unwrap().data.shortcuts;
        assert_eq!(&snapshot.account(restored).unwrap().data.shortcuts, expected);
        assert_eq!(expected.candidate_page_up, None);
        assert_eq!(expected.dismiss_association, None);

        // Missing and explicitly cleared fields are independent in the same export.
        export["shortcuts"].as_object_mut().unwrap().remove("dismiss_association");
        let mixed = ProfileStore::preview_import(&serde_json::to_vec(&export).unwrap()).unwrap();
        assert_eq!(mixed.data.shortcuts.candidate_page_up, None);
        assert_eq!(mixed.data.shortcuts.dismiss_association.as_deref(), Some("Space"));
    }

    #[test]
    fn invalid_imports_and_failed_updates_leave_both_slots_untouched() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        populate(&store, id, Word::new("女儿", "女兒", "nv er").unwrap(), 80);
        let slots_before = SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap());
        let bytes = store.export_account(id, ExportSections::ALL).unwrap();
        let export: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

        let mut invalid = export.clone();
        invalid["version"] = 2.into();
        assert!(matches!(ProfileStore::preview_import(&serde_json::to_vec(&invalid).unwrap()), Err(Error::UnsupportedVersion(2))));
        invalid = export.clone();
        invalid["shortcuts"]["symbols"] = invalid["shortcuts"]["switch_account"].clone();
        assert!(ProfileStore::preview_import(&serde_json::to_vec(&invalid).unwrap()).is_err());
        invalid["shortcuts"].as_object_mut().unwrap().remove("symbols");
        assert!(ProfileStore::preview_import(&serde_json::to_vec(&invalid).unwrap()).is_err());
        invalid = export.clone();
        let mut duplicate = invalid["user_words"][0].clone();
        duplicate["word"]["pinyin"] = "NÜ er".into();
        invalid["user_words"].as_array_mut().unwrap().push(duplicate);
        assert!(ProfileStore::preview_import(&serde_json::to_vec(&invalid).unwrap()).is_err());
        invalid = export;
        invalid["settings"]["appearance"]["candidate_limit"] = 10.into();
        assert!(ProfileStore::preview_import(&serde_json::to_vec(&invalid).unwrap()).is_err());
        assert!(ProfileStore::preview_import(b"{\"version\":").is_err());

        let result = store.update_profile(id, |data| {
            data.temporary_words.clear();
            data.user_words[0].weight = 0;
            Ok(())
        });
        assert!(matches!(result, Err(Error::Invalid(_))));
        fs::create_dir(directory.0.join("profiles.pending")).unwrap();
        assert!(matches!(store.rename_account(id, "保存失败"), Err(Error::Io(_))));
        assert_eq!(SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap()), slots_before);
    }

    #[test]
    fn recovers_previous_generation_and_preserves_unreadable_store() {
        let directory = TempDir::new();
        let store = directory.open();
        let (initial, revision) = store.snapshot_if_changed(None).unwrap().unwrap();
        fs::write(directory.0.join("profiles.pending"), b"in-progress").unwrap();
        assert!(store.snapshot_if_changed(Some(&revision)).unwrap().is_none());

        let writer = directory.open();
        let added = writer.create_account("账本").unwrap();
        let (updated, revision) = store.snapshot_if_changed(Some(&revision)).unwrap().unwrap();
        assert!(updated.account(added).is_some());
        assert!(store.snapshot_if_changed(Some(&revision)).unwrap().is_none());
        fs::write(directory.0.join(SLOTS[1]), b"truncated").unwrap();
        let (recovered, revision) = store.snapshot_if_changed(Some(&revision)).unwrap().unwrap();
        assert!(recovered.recovered_from_backup);
        assert_eq!(recovered.accounts, initial.accounts);
        assert!(store.snapshot_if_changed(Some(&revision)).unwrap().is_none());
        store.rename_account(initial.current, "恢复").unwrap();
        assert!(!directory.open().snapshot().unwrap().recovered_from_backup);

        let latest = directory.0.join(SLOTS[1]);
        let mut future: serde_json::Value = serde_json::from_slice(&fs::read(&latest).unwrap()).unwrap();
        future["version"] = 2.into();
        future["future_field"] = true.into();
        let newer_version = serde_json::to_vec(&future).unwrap();
        fs::write(&latest, &newer_version).unwrap();
        assert!(matches!(ProfileStore::open(&directory.0), Err(Error::UnsupportedVersion(2))));
        assert_eq!(fs::read(&latest).unwrap(), newer_version);

        fs::write(&latest, b"broken latest").unwrap();
        fs::write(directory.0.join(SLOTS[0]), b"broken backup").unwrap();
        assert!(matches!(ProfileStore::open(&directory.0), Err(Error::NoValidSnapshot)));
        assert_eq!(fs::read(&latest).unwrap(), b"broken latest");
    }

    #[test]
    fn recorded_input_reuses_validated_words_across_writes_and_invalidates_on_failure() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        populate(&store, id, Word::new("女儿", "女兒", "nv er").unwrap(), 80);
        let (_, revision) = store.snapshot_if_changed(None).unwrap().unwrap();
        let allocation = store.lock_cache().as_ref().unwrap().loaded.state.accounts[0]
            .data.user_words.as_ptr();

        let recorded = store.record_input_with_revision(id, None, Some("女儿"))
            .unwrap().unwrap();
        assert_eq!(recorded.before, revision);
        assert_ne!(recorded.before, recorded.after);
        assert!(recorded.learning_in_sync);
        assert_eq!(store.lock_cache().as_ref().unwrap().loaded.state.accounts[0]
            .data.user_words.as_ptr(), allocation);

        let staging = directory.0.join("profiles.pending");
        fs::create_dir(&staging).unwrap();
        assert!(matches!(store.record_input(id, None, Some("女儿")), Err(Error::Io(_))));
        assert!(store.lock_cache().is_none());
        assert!(store.snapshot_if_changed(Some(&recorded.after)).unwrap().is_none());
        fs::remove_dir(staging).unwrap();
        let committed = recorded.after;

        let writer = directory.open();
        writer.update_profile(id, |data| {
            data.input.learning = false;
            Ok(())
        }).unwrap();
        let recorded = store.record_input_with_revision(id, None, Some("女儿"))
            .unwrap().unwrap();
        assert_eq!(recorded.before, recorded.after);
        assert_ne!(recorded.before, committed);
        assert!(!recorded.learning_in_sync);
        assert_eq!(writer.snapshot().unwrap().account(id).unwrap().data.frequencies["女儿"], -79);
    }

    #[test]
    fn google_pinyin_recognizes_documented_gbk_export_and_unicode_copies() {
        // Two rows from the documented Windows export, encoded as GBK.
        // https://static.jiehan.org/pub/china_censorship_research/%E6%9C%80%E7%BB%88%E8%AE%BA%E6%96%87/document.pdf#page=10
        let gbk = b"\xb0\xa1\t666\ta\r\n\xb0\xa2\t5\ta\r\n";
        let unicode = "啊\t666\ta\r\n阿\t5\ta\r\n";
        let directory = TempDir::new();
        let store = directory.open();
        let target = store.snapshot().unwrap().current;
        let preview = store.preview_google_pinyin_import(target, gbk).unwrap();
        assert_eq!(preview.encoding(), GooglePinyinEncoding::Gbk);
        assert!(preview.issues().is_empty());
        assert_eq!(preview.entries()[0].user_word.word.simplified, "啊");
        assert_eq!(preview.entries()[0].user_word.weight, 100);
        assert_eq!(preview.entries()[0].source_frequency, Some(666));
        assert_eq!(preview.entries()[1].user_word.word.simplified, "阿");
        assert_eq!(preview.entries()[1].user_word.weight, 5);

        let utf8_bom = format!("\u{feff}{unicode}");
        let mut utf16le = vec![0xff, 0xfe];
        let mut utf16be = vec![0xfe, 0xff];
        for unit in unicode.encode_utf16() {
            utf16le.extend(unit.to_le_bytes());
            utf16be.extend(unit.to_be_bytes());
        }
        for (input, encoding) in [
            (unicode.as_bytes(), GooglePinyinEncoding::Utf8),
            (utf8_bom.as_bytes(), GooglePinyinEncoding::Utf8),
            (&utf16le, GooglePinyinEncoding::Utf16Le),
            (&utf16be, GooglePinyinEncoding::Utf16Be),
        ] {
            let copy = store.preview_google_pinyin_import(target, input).unwrap();
            assert_eq!(copy.encoding(), encoding);
            assert_eq!(copy.entries(), preview.entries());
        }
        for input in [
            b"\xef\xbb\xbf\xff".as_slice(),
            b"\xff\xfe\x00".as_slice(),
            b"\xb0".as_slice(),
        ] {
            assert!(matches!(
                store.preview_google_pinyin_import(target, input),
                Err(Error::Invalid("Google Pinyin dictionary encoding"))
            ));
        }
    }

    #[test]
    fn google_pinyin_previews_normalized_rows_and_line_errors_without_writing() {
        use GooglePinyinIssueKind::*;

        let directory = TempDir::new();
        let store = directory.open();
        let target = store.snapshot().unwrap().current;
        let before = fs::read(directory.0.join(SLOTS[0])).unwrap();
        // The first row follows Google's official format example.
        // https://support.google.com/pinyin/answer/79331?hl=zh-Hans
        let source = concat!(
            "谷歌 1 gu ge\r\n", "女儿\t7\tNÜ3'ER2\r\n", "女儿\t105\tnǚ ér\n",
            "\n", "女兒 0 NU: ER\n", "西安 xi’an\n", "行 xing\n", "行 hang\n",
            "空项 9\n", "坏词 -6 huai ci\n", "错词 cuo/ci\n",
            "坏频 18446744073709551616 huai pin\n",
        );
        let preview = store.preview_google_pinyin_import(target, source.as_bytes()).unwrap();
        assert_eq!(preview.target(), target);
        assert_eq!(preview.duplicate_lines(), 1);
        assert_eq!(
            preview.entries().iter().map(|entry| (
                entry.line,
                entry.user_word.word.pinyin.as_str(),
                entry.source_frequency,
                entry.user_word.weight,
            )).collect::<Vec<_>>(),
            [
                (1, "gu ge", Some(1), 1),
                (3, "nv er", Some(105), 100),
                (5, "nv er", Some(0), 1),
                (6, "xi an", None, 1),
                (7, "xing", None, 1),
                (8, "hang", None, 1),
            ],
        );
        assert_eq!(
            preview.issues(),
            [
                GooglePinyinIssue { line: 9, kind: MissingPinyin },
                GooglePinyinIssue { line: 10, kind: InvalidFrequency },
                GooglePinyinIssue { line: 11, kind: InvalidWordOrPinyin },
                GooglePinyinIssue { line: 12, kind: InvalidFrequency },
            ],
        );
        drop(preview);
        assert_eq!(fs::read(directory.0.join(SLOTS[0])).unwrap(), before);
        assert!(!directory.0.join(SLOTS[1]).exists());
        assert!(store.snapshot().unwrap().account(target).unwrap().data.user_words.is_empty());
    }

    #[test]
    fn google_pinyin_confirms_into_original_target_and_reloads_for_matching() {
        let directory = TempDir::new();
        let store = directory.open();
        let target = store.snapshot().unwrap().current;
        let other = store.create_account("其他").unwrap();
        populate(&store, target, Word::new("女儿", "女兒", "nv er").unwrap(), 80);
        populate(&store, other, Word::new("青竹", "青竹", "qing zhu").unwrap(), 60);
        store.observe_temporary_word(target, Word::new("春雨", "春雨", "chun yu").unwrap()).unwrap();
        let source = "女儿 99 nv er\n天气 7 tian qi\n西安 11 xi'an\n";
        let preview = store.preview_google_pinyin_import(target, source.as_bytes()).unwrap();
        assert!(preview.entries()[0].already_exists);
        assert!(!preview.entries()[1].already_exists);

        // A second handle changes the account after the first preview.
        let second = directory.open();
        let overlap = second.preview_google_pinyin_import(target, "西安 6 xi an".as_bytes()).unwrap();
        assert_eq!(second.confirm_google_pinyin_import(&overlap).unwrap().added, 1);
        second.switch_account(other).unwrap();
        let baseline = second.snapshot().unwrap();
        assert_eq!(
            store.confirm_google_pinyin_import(&preview).unwrap(),
            GooglePinyinImportResult { added: 1, already_present: 2 },
        );
        let slots = SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap());

        let reopened = directory.open();
        let snapshot = reopened.snapshot().unwrap();
        let imported = &snapshot.account(target).unwrap().data;
        assert_eq!(snapshot.current, other);
        assert_eq!(snapshot.default, baseline.default);
        assert_eq!(snapshot.account(other), baseline.account(other));
        let mut expected = baseline.account(target).unwrap().data.clone();
        expected.user_words.push(preview.entries()[1].user_word.clone());
        expected.temporary_words.retain(|item| item.word.simplified != "天气");
        assert_eq!(imported, &expected);
        let user_words = reopened.user_words(target).unwrap();
        let matcher = pinyin_matcher::Matcher::new(user_words.iter().map(Entry::from).collect());
        let matches = matcher.search("tianqi", &MatchOptions::default(), 5, |_| 0);
        assert_eq!((matches[0].simplified.as_str(), matches[0].weight), ("天气", 7));

        let repeated = reopened.preview_google_pinyin_import(target, source.as_bytes()).unwrap();
        assert!(repeated.entries().iter().all(|entry| entry.already_exists));
        assert_eq!(
            reopened.confirm_google_pinyin_import(&repeated).unwrap(),
            GooglePinyinImportResult { added: 0, already_present: 3 },
        );
        assert_eq!(SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap()), slots);

        let json = reopened.export_account(target, ExportSections::ALL).unwrap();
        let migrated = ProfileStore::preview_import(&json).unwrap();
        let copy = reopened.import_account(&migrated, "JSON 副本").unwrap();
        let snapshot = reopened.snapshot().unwrap();
        assert_eq!(snapshot.account(copy).unwrap().data.user_words, imported.user_words);
    }

    #[test]
    fn google_pinyin_failed_write_preserves_prior_state_and_can_retry() {
        let directory = TempDir::new();
        let store = directory.open();
        let id = store.snapshot().unwrap().current;
        populate(&store, id, Word::new("青竹", "青竹", "qing zhu").unwrap(), 60);
        let before = store.snapshot().unwrap();
        let slots = SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap());
        let preview = store.preview_google_pinyin_import(id, "西安 xi an".as_bytes()).unwrap();

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            // Allow reads while preventing replacement of the inactive slot.
            let inactive = OpenOptions::new().read(true).share_mode(1)
                .open(directory.0.join(SLOTS[0])).unwrap();
            assert!(matches!(store.confirm_google_pinyin_import(&preview), Err(Error::Io(_))));
            drop(inactive);
            assert!(!directory.0.join("profiles.pending").exists());
        }
        #[cfg(not(windows))]
        {
            let staging = directory.0.join("profiles.pending");
            fs::create_dir(&staging).unwrap();
            assert!(matches!(store.confirm_google_pinyin_import(&preview), Err(Error::Io(_))));
            fs::remove_dir(&staging).unwrap();
        }
        assert_eq!(SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap()), slots);
        assert_eq!(directory.open().snapshot().unwrap().accounts, before.accounts);
        assert_eq!(store.confirm_google_pinyin_import(&preview).unwrap().added, 1);
    }

    #[test]
    fn concurrent_handles_merge_profile_edits() {
        let directory = TempDir::new();
        let settings = directory.open();
        let engine = directory.open();
        let id = settings.snapshot().unwrap().current;
        let worker = std::thread::spawn(move || {
            for _ in 0..8 {
                engine.update_profile(id, |data| {
                    *data.frequencies.entry("青竹".into()).or_default() += 1;
                    Ok(())
                }).unwrap();
            }
        });
        settings.update_profile(id, |data| {
            data.appearance.theme = Theme::Dark;
            Ok(())
        }).unwrap();
        worker.join().unwrap();
        let snapshot = directory.open().snapshot().unwrap();
        let data = &snapshot.account(id).unwrap().data;
        assert_eq!(data.frequencies["青竹"], 8);
        assert_eq!(data.appearance.theme, Theme::Dark);
    }
}
