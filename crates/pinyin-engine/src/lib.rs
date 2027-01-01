//! Platform-independent input sessions. See docs/engine-api.md for host integration.
mod english;
mod lexicon;
#[doc(hidden)]
pub mod worker_protocol;
mod syllable;

use english::EnglishLexicon;
use pinyin_components::RareIndex;
use pinyin_matcher::{CompositionMatch, Matcher, SearchMatch};
pub use pinyin_matcher::{Entry, MatchOptions};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use syllable::{syllable_ranges, SyllableDraft};

pub type FrequencySnapshot = BTreeMap<String, i32>;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub english: bool,
    pub western_punctuation: bool,
    #[serde(default = "Settings::default_true")]
    pub punctuation_follows_language: bool,
    pub traditional: bool,
    #[serde(default)]
    pub full_width: bool,
    pub learning: bool,
    pub associations: bool,
    /// Maximum total candidate count. A paginating host can request all results
    /// from the matcher with `usize::MAX`.
    pub candidate_limit: usize,
    pub match_options: MatchOptions,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            english: false,
            western_punctuation: false,
            punctuation_follows_language: Self::default_true(),
            traditional: false,
            full_width: false,
            learning: true,
            associations: true,
            candidate_limit: 9,
            match_options: MatchOptions::default(),
        }
    }
}

impl Settings {
    fn default_true() -> bool {
        true
    }

    pub fn apply_width(&self, ch: char) -> char {
        if !self.full_width {
            return ch;
        }
        match ch {
            ' ' => '\u{3000}',
            '!'..='~' => char::from_u32(u32::from(ch) + 0xfee0).unwrap_or(ch),
            _ => ch,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum KeyEvent {
    Char(char),
    Space,
    Enter,
    Backspace,
    Escape,
    Select(usize),
    ToggleLanguage,
    TogglePunctuation,
    ToggleScript,
    ToggleSyllable,
    ToggleRareCharacter,
    InsertSymbol(String),
    ToggleWidth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CandidateKind {
    Pinyin,
    English,
    Association,
    RareCharacter,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Candidate {
    pub text: String,
    pub entry: Entry,
    pub kind: CandidateKind,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preedit {
    pub raw: String,
    pub candidates: Vec<Candidate>,
    pub can_toggle_syllable: bool,
    pub syllable: Option<SyllablePreedit>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SyllablePreedit {
    pub text: String,
    /// UTF-8 byte range of the active syllable in the display text.
    pub active: Range<usize>,
}

impl Preedit {
    pub fn display_text(&self) -> &str {
        self.syllable.as_ref().map_or(&self.raw, |view| &view.text)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KeyResult {
    pub handled: bool,
    pub commit: Option<String>,
    pub preedit: Preedit,
}

/// Signals for the host to persist after applying the key's commit.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CommitInfo {
    pub new_word: Option<Entry>,
    pub learned_word: Option<String>,
}

struct PinyinCandidate {
    corrected: bool,
    draft_ranges: Option<(Range<usize>, Range<usize>)>,
}

pub struct Engine {
    matcher: Arc<Matcher>,
    english_lexicon: Option<&'static EnglishLexicon>,
    settings: Settings,
    frequencies: FrequencySnapshot,
    view: Preedit,
    pinyin_candidates: Vec<Option<PinyinCandidate>>,
    syllable_ranges: Vec<Range<usize>>,
    draft: Option<SyllableDraft>,
    prefix: Option<Entry>,
    rare: Option<&'static RareIndex>,
    commit_info: Option<CommitInfo>,
    single_quote_open: bool,
    double_quote_open: bool,
}

impl Engine {
    pub fn new(entries: Vec<Entry>) -> Self {
        Self::with_matcher(Arc::new(Matcher::new(entries)), None)
    }

    fn with_matcher(
        matcher: Arc<Matcher>,
        english_lexicon: Option<&'static EnglishLexicon>,
    ) -> Self {
        Self {
            matcher,
            english_lexicon,
            settings: Settings::default(),
            frequencies: FrequencySnapshot::new(),
            view: Preedit::default(),
            pinyin_candidates: Vec::new(),
            syllable_ranges: Vec::new(),
            draft: None,
            prefix: None,
            rare: None,
            commit_info: None,
            single_quote_open: false,
            double_quote_open: false,
        }
    }

    /// Share the index without sharing settings, learning or pending input.
    pub fn new_session(&self) -> Self {
        Self::with_matcher(Arc::clone(&self.matcher), self.english_lexicon)
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn set_settings(&mut self, mut settings: Settings) {
        settings.candidate_limit = settings.candidate_limit.max(1);
        if settings.english != self.settings.english {
            self.clear();
        }
        self.settings = settings;
        self.refresh();
    }

    pub fn preedit(&self) -> Preedit {
        self.view.clone()
    }

    /// Return the dictionary spelling when the indexed candidate used correction.
    pub fn corrected_spelling(&self, index: usize) -> Option<&str> {
        let hit = self.pinyin_candidates.get(index)?.as_ref()?;
        hit.corrected
            .then(|| self.view.candidates[index].entry.pinyin.as_str())
    }

    pub fn rare_active(&self) -> bool {
        self.rare.is_some()
    }

    /// Consume the signals from the last key. Every key clears unclaimed signals.
    pub fn take_commit_info(&mut self) -> Option<CommitInfo> {
        self.commit_info.take()
    }

    pub fn frequency_snapshot(&self) -> FrequencySnapshot {
        self.frequencies.clone()
    }

    pub fn restore_frequencies(&mut self, mut snapshot: FrequencySnapshot) {
        snapshot.retain(|key, value| !key.is_empty() && *value != 0);
        self.frequencies = snapshot;
        self.refresh();
    }

    pub fn adjust_frequency(&mut self, simplified: &str, delta: i32) {
        if !simplified.is_empty() {
            self.bump(simplified, delta);
            self.refresh();
        }
    }

    fn bump(&mut self, word: &str, delta: i32) {
        let value = self.frequencies.entry(word.to_owned()).or_default();
        *value = value.saturating_add(delta);
        if *value == 0 {
            self.frequencies.remove(word);
        }
    }

    fn clear(&mut self) {
        self.view = Preedit::default();
        self.pinyin_candidates.clear();
        self.syllable_ranges.clear();
        self.draft = None;
        self.prefix = None;
        self.rare = None;
    }

    fn refresh(&mut self) {
        self.pinyin_candidates.clear();
        self.syllable_ranges.clear();
        self.view.can_toggle_syllable = false;
        self.view.syllable = None;
        let limit = self.settings.candidate_limit;
        if let Some(index) = self.rare {
            self.view.candidates = index
                .search(&self.view.raw, limit)
                .into_iter()
                .map(|hit| {
                    let text = hit.character.to_string();
                    Candidate {
                        entry: Entry {
                            pinyin: hit.pinyin,
                            simplified: text.clone(),
                            traditional: text.clone(),
                            weight: 0,
                        },
                        text,
                        kind: CandidateKind::RareCharacter,
                    }
                })
                .collect();
            return;
        }
        if let Some(draft) = &self.draft {
            let display = draft.preedit(&self.view.raw, self.settings.traditional);
            self.view.syllable = Some(display);
            self.view.can_toggle_syllable = true;
            if !draft.single_only {
                self.refresh_composition(draft.active_range().start);
                return;
            }
            let matches = self.single_syllable_matches(&self.view.raw[draft.active_range()]);
            self.set_pinyin_candidates(matches.into_iter().map(
                |SearchMatch { entry, corrected }| {
                    (
                        entry,
                        PinyinCandidate {
                            corrected,
                            draft_ranges: None,
                        },
                    )
                },
            ));
            return;
        }
        if !self.view.raw.is_empty() {
            self.refresh_composition(0);
            return;
        }
        let Some(prefix) = self.prefix.as_ref().filter(|_| self.settings.associations) else {
            self.clear();
            return;
        };
        let traditional = self.settings.traditional;
        let prefix_text = prefix.text(traditional);
        let skip = prefix_text.chars().count();
        self.view.candidates = self
            .matcher
            .associations_for_script(
                &prefix.simplified,
                traditional.then_some(prefix_text),
                limit,
                |entry| self.frequency_bonus(entry),
            )
            .into_iter()
            .filter_map(|entry| {
                let text: String = entry.text(traditional).chars().skip(skip).collect();
                (!text.is_empty()).then_some(Candidate {
                    text,
                    entry,
                    kind: CandidateKind::Association,
                })
            })
            .collect();
        if self.view.candidates.is_empty() {
            self.prefix = None;
        }
    }

    fn frequency_bonus(&self, entry: &Entry) -> i32 {
        self.frequencies
            .get(&entry.simplified)
            .copied()
            .unwrap_or(0)
    }

    fn single_syllable_matches(&self, raw: &str) -> Vec<SearchMatch> {
        self.matcher.single_syllable_matches_for_script(
            raw,
            &self.settings.match_options,
            self.settings.candidate_limit,
            self.settings.traditional,
            |entry| self.frequency_bonus(entry),
        )
    }

    fn refresh_composition(&mut self, offset: usize) {
        let raw = &self.view.raw[offset..];
        let english_lexicon = self.english_lexicon.filter(|_| self.draft.is_none());
        let limit = self.settings.candidate_limit;
        let english = english_lexicon.and_then(|lexicon| lexicon.exact(raw));
        let search_pinyin = if english.is_some() {
            Matcher::composition_matches_by_frequency
        } else {
            Matcher::composition_matches_for_script
        };
        let search = search_pinyin(
            &self.matcher,
            raw,
            &self.settings.match_options,
            limit,
            self.settings.traditional,
            |entry: &Entry| self.frequency_bonus(entry),
        );
        let english_position = english.map(|word| {
            let score = i64::from(word.weight);
            // Reserve the first slot for exact Chinese. A mixed spelling
            // (e.g. wen + t) can win that slot on frequency alone.
            let chinese_first = search.matches.first().is_some_and(|hit| {
                hit.exact || (hit.mixed && hit.frequency_score >= score)
            });
            search
                .matches
                .iter()
                .take_while(|hit| hit.exact && hit.frequency_score >= score)
                .count()
                .max(usize::from(chinese_first))
        });
        let corrections =
            english_lexicon
                .filter(|_| english.is_none())
                .map_or_else(Vec::new, |lexicon| {
                    let available = limit.saturating_sub(search.matches.len());
                    // Keep one typo suggestion selectable when incomplete pinyin
                    // fills the list. Full pinyin and the first choice keep their slots.
                    let available = if !search.exact_spelling && limit > 1 {
                        available.max(1)
                    } else {
                        available
                    };
                    lexicon.corrections(raw, available)
                });
        let preferred = syllable_ranges(raw, &search.preferred_ends);
        if let Some(ranges) = preferred.as_ref().filter(|_| self.draft.is_none()) {
            let first_end = search.preferred_ends[0];
            let has_single = search.matches.iter().any(|hit| hit.consumed == first_end)
                || self.matcher.has_single_syllable_match(
                    &raw[ranges[0].clone()],
                    &self.settings.match_options,
                    self.settings.traditional,
                );
            self.view.can_toggle_syllable = has_single;
        }
        let raw_len = raw.len();
        let matches: Vec<_> = search
            .matches
            .into_iter()
            .filter_map(
                |CompositionMatch {
                     entry,
                     corrected,
                     consumed,
                     syllable_ends,
                     ..
                 }| {
                    let draft_ranges = if consumed < raw_len {
                        let count = syllable_ends.iter().position(|&end| end == consumed)? + 1;
                        let ranges = syllable_ranges(raw, &syllable_ends)?;
                        let path = preferred
                            .as_ref()
                            .filter(|path| path.starts_with(&ranges[..count]))
                            .unwrap_or(&ranges);
                        let absolute = |r: &Range<usize>| offset + r.start..offset + r.end;
                        Some((absolute(&path[0]), absolute(path.get(count)?)))
                    } else {
                        None
                    };
                    Some((
                        entry,
                        PinyinCandidate {
                            corrected,
                            draft_ranges,
                        },
                    ))
                },
            )
            .collect();
        if self.draft.is_none() && self.view.can_toggle_syllable {
            self.syllable_ranges = preferred.unwrap_or_default();
        }
        self.set_pinyin_candidates(matches);
        if let (Some(word), Some(index)) = (english, english_position) {
            if index < limit {
                self.view.candidates.insert(index, word.candidate());
                self.pinyin_candidates.insert(index, None);
            }
        }
        let pinyin_limit = limit - corrections.len();
        self.view.candidates.truncate(pinyin_limit);
        self.pinyin_candidates.truncate(pinyin_limit);
        for word in corrections {
            self.view.candidates.push(word.candidate());
            self.pinyin_candidates.push(None);
        }
    }

    fn set_pinyin_candidates(
        &mut self,
        matches: impl IntoIterator<Item = (Entry, PinyinCandidate)>,
    ) {
        self.view.candidates = matches
            .into_iter()
            .map(|(entry, metadata)| {
                self.pinyin_candidates.push(Some(metadata));
                Self::pinyin_candidate(entry, self.settings.traditional)
            })
            .collect();
    }

    fn pinyin_candidate(entry: Entry, traditional: bool) -> Candidate {
        let text = entry.text(traditional).to_owned();
        Candidate {
            text,
            entry,
            kind: CandidateKind::Pinyin,
        }
    }

    fn select(&mut self, index: usize) -> Option<String> {
        let candidate = self.view.candidates.get(index)?.clone();
        let mut next = None;
        if let Some((first, remaining)) = self
            .pinyin_candidates
            .get_mut(index)
            .and_then(Option::as_mut)
            .and_then(|hit| hit.draft_ranges.take())
        {
            self.draft
                .get_or_insert_with(|| SyllableDraft::new(vec![first], false));
            next = Some(remaining);
        }
        if let Some(draft) = &mut self.draft {
            draft.select(candidate.entry, next);
            if let Some(entry) = draft.completed_entry() {
                let candidate = Self::pinyin_candidate(entry, self.settings.traditional);
                return Some(self.commit_candidate(candidate, true));
            }
            self.refresh();
            return None;
        }
        Some(self.commit_candidate(candidate, true))
    }

    fn commit_candidate(&mut self, candidate: Candidate, suggest: bool) -> String {
        self.clear();
        if matches!(
            candidate.kind,
            CandidateKind::English | CandidateKind::RareCharacter
        ) {
            return candidate.text;
        }

        let learned_word = self.settings.learning.then(|| {
            self.bump(&candidate.entry.simplified, 1);
            candidate.entry.simplified.clone()
        });
        let new_word = (candidate.kind == CandidateKind::Pinyin
            && candidate.entry.simplified.chars().nth(1).is_some()
            && !self.matcher.contains_entry(&candidate.entry))
        .then(|| candidate.entry.clone());
        if new_word.is_some() || learned_word.is_some() {
            self.commit_info = Some(CommitInfo {
                new_word,
                learned_word,
            });
        }
        if suggest && self.settings.associations {
            self.prefix = Some(candidate.entry);
            self.refresh();
        }
        candidate.text
    }

    fn take_raw(&mut self) -> Option<String> {
        let raw = std::mem::take(&mut self.view.raw);
        self.clear();
        (!raw.is_empty()).then(|| {
            if self.settings.full_width {
                raw.chars().map(|ch| self.settings.apply_width(ch)).collect()
            } else {
                raw
            }
        })
    }

    fn insert_symbol(&mut self, symbol: String) -> Option<String> {
        if symbol.is_empty() {
            return None;
        }
        let mut text = if self.rare_active() || self.view.raw.is_empty() {
            self.clear();
            String::new()
        } else {
            let traditional = self.settings.traditional;
            let whole = self
                .matcher
                .composition_matches_for_script(
                    &self.view.raw,
                    &self.settings.match_options,
                    1,
                    traditional,
                    |entry| self.frequency_bonus(entry),
                )
                .matches
                .into_iter()
                .find(|hit| hit.consumed == self.view.raw.len());
            whole
                .map(|hit| {
                    self.commit_candidate(Self::pinyin_candidate(hit.entry, traditional), false)
                })
                .or_else(|| self.take_raw())
                .unwrap_or_default()
        };
        text.push_str(&symbol);
        Some(text)
    }

    fn toggle_rare(&mut self) {
        if self.rare_active() {
            self.clear();
        } else if self.view.raw.is_empty() {
            static INDEX: OnceLock<Option<RareIndex>> = OnceLock::new();
            if let Some(index) = INDEX.get_or_init(|| RareIndex::load_default().ok()) {
                self.clear();
                self.rare = Some(index);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> KeyResult {
        use KeyEvent::*;
        self.commit_info = None;
        let rare = self.rare_active();
        let active = rare || !self.view.raw.is_empty() || self.prefix.is_some();
        let mut handled = true;
        let commit = match key {
            ToggleLanguage => {
                self.settings.english = !self.settings.english;
                if self.settings.punctuation_follows_language {
                    self.settings.western_punctuation = self.settings.english;
                }
                if rare {
                    self.clear();
                    None
                } else {
                    self.take_raw()
                }
            }
            TogglePunctuation => {
                self.settings.western_punctuation = !self.settings.western_punctuation;
                None
            }
            ToggleWidth => {
                self.settings.full_width = !self.settings.full_width;
                None
            }
            ToggleScript => {
                self.settings.traditional = !self.settings.traditional;
                self.refresh();
                None
            }
            ToggleSyllable => {
                handled = self.view.can_toggle_syllable;
                if handled {
                    if self.draft.take().is_none() {
                        self.draft = Some(SyllableDraft::new(
                            std::mem::take(&mut self.syllable_ranges),
                            true,
                        ));
                    }
                    self.refresh();
                }
                None
            }
            ToggleRareCharacter => {
                self.toggle_rare();
                None
            }
            InsertSymbol(symbol) => self.insert_symbol(symbol),
            Select(index) => self.select(index),
            Char(c @ '1'..='9')
                if rare || self.draft.is_some() || !self.view.candidates.is_empty() =>
            {
                self.select((c as u8 - b'1') as usize)
            }
            Space | Char(' ') if rare => {
                if !self.view.raw.is_empty() {
                    self.view.raw.push(' ');
                    self.refresh();
                }
                None
            }
            Char(' ') if self.settings.full_width && self.view.raw.is_empty() => {
                self.insert_symbol(self.settings.apply_width(' ').to_string())
            }
            Space | Char(' ') if active => {
                if self.draft.is_some() || !self.view.candidates.is_empty() {
                    self.select(0)
                } else {
                    self.take_raw()
                }
            }
            Enter if rare => None,
            Enter if !self.view.raw.is_empty() => self.take_raw(),
            Escape if self.draft.take().is_some() => {
                self.refresh();
                None
            }
            Escape if active => {
                self.clear();
                None
            }
            Backspace if active => {
                if !self.draft.as_mut().is_some_and(SyllableDraft::undo) {
                    self.draft = None;
                    self.view.raw.pop();
                }
                self.prefix = None;
                self.refresh();
                None
            }
            Char(c) if self.is_pinyin(c) => {
                self.draft = None;
                self.prefix = None;
                self.view.raw.push(c);
                self.refresh();
                None
            }
            _ if rare => {
                handled = false;
                None
            }
            Char(c) if c.is_ascii_punctuation() => {
                let symbol = self.punctuation(c);
                let symbol = if self.settings.full_width {
                    symbol.chars().map(|ch| self.settings.apply_width(ch)).collect()
                } else {
                    symbol
                };
                self.insert_symbol(symbol)
            }
            Space if self.settings.full_width => self.insert_symbol(self.settings.apply_width(' ').to_string()),
            Char(c) if (!self.view.raw.is_empty() && !c.is_control())
                || (self.settings.full_width && (c.is_ascii_graphic() || c == ' ')) =>
            {
                self.insert_symbol(self.settings.apply_width(c).to_string())
            }
            _ => {
                if self.prefix.is_some() {
                    self.clear();
                }
                handled = false;
                None
            }
        };
        KeyResult {
            handled,
            commit,
            preedit: self.preedit(),
        }
    }

    fn is_pinyin(&self, c: char) -> bool {
        (self.rare_active() || !self.settings.english)
            && (c.is_ascii_alphabetic()
                || matches!(c, 'ü' | 'Ü')
                || (!self.view.raw.is_empty() && matches!(c, '\'' | '’')))
    }

    fn punctuation(&mut self, c: char) -> String {
        if self.settings.western_punctuation {
            return c.to_string();
        }
        match c {
            ',' => "，",
            '.' => "。",
            '!' => "！",
            '?' => "？",
            ':' => "：",
            ';' => "；",
            '(' => "（",
            ')' => "）",
            '[' => "【",
            ']' => "】",
            '<' => "《",
            '>' => "》",
            '\\' => "、",
            '^' => "……",
            '_' => "——",
            '$' => "￥",
            '\'' => {
                self.single_quote_open = !self.single_quote_open;
                if self.single_quote_open {
                    "‘"
                } else {
                    "’"
                }
            }
            '"' => {
                self.double_quote_open = !self.double_quote_open;
                if self.double_quote_open {
                    "“"
                } else {
                    "”"
                }
            }
            _ => return c.to_string(),
        }
        .into()
    }
}
