use crate::worker::WorkerEngine;
use pinyin_engine::{CandidateKind, CommitInfo, Engine, FrequencySnapshot, KeyEvent, KeyResult, Preedit, Settings};
use pinyin_profiles::{AccountId, ProfileData};
use std::sync::atomic::{AtomicU64, Ordering};

pub const PAGE_SIZE: usize = 5;
// Keep the full ranked result for paging. Appearance sets the visible page size.
const CANDIDATE_LIMIT: usize = usize::MAX;

// A delayed click must not match a replacement context, even on its first page.
fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKey {
    Engine(KeyEvent),
    Digit(u8),
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    /// Absolute index from the view captured on mouse-down.
    Select { revision: u64, index: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UiAction {
    Select(usize), PageUp, PageDown, ToggleLanguage, TogglePunctuation, ToggleScript, ToggleWidth,
    ToggleSyllable, CommitRaw,
    Handwriting, Stroke(pinyin_handwriting::Stroke), UndoStroke, ClearStrokes,
    ToggleRareCharacter, Symbols, SymbolCategory(SymbolCategory), InsertSymbol(String),
    Accounts, SwitchAccount(AccountId), Menu, Settings, Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SymbolCategory { Common, Punctuation, Math, Special }

impl SymbolCategory {
    pub const ALL: [Self; 4] = [Self::Common, Self::Punctuation, Self::Math, Self::Special];

    pub fn label(self) -> &'static str {
        match self { Self::Common => "常用", Self::Punctuation => "中文标点", Self::Math => "数学", Self::Special => "特殊符号" }
    }

    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Self::Common => &["。", "，", "、", "！", "？", "……", "——", "“”", "《》", "；"],
            Self::Punctuation => &["，", "。", "、", "；", "：", "？", "！", "“”", "‘’", "《》", "（）", "……", "——"],
            Self::Math => &["±", "×", "÷", "≠", "≈", "≤", "≥", "∞", "√", "∑"],
            Self::Special => &["★", "☆", "●", "◆", "→", "℃", "￥", "®", "©", "✓"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelKind { Symbols(SymbolCategory), Accounts, Handwriting }

#[derive(Clone)]
pub(crate) struct Panel {
    pub kind: PanelKind,
    pub strokes: std::rc::Rc<Vec<pinyin_handwriting::Stroke>>,
    pub rows: Vec<(String, UiAction)>,
    pub selection: usize,
    pub capacity: usize,
}

impl Panel {
    pub fn new(kind: PanelKind, rows: Vec<(String, UiAction)>, selection: usize, capacity: usize) -> Self {
        Self { kind, rows, selection, capacity, strokes: Default::default() }
    }

    pub fn update_handwriting(&mut self, action: &UiAction) -> bool {
        if self.kind != PanelKind::Handwriting { return false; }
        let strokes = std::rc::Rc::make_mut(&mut self.strokes);
        match action {
            UiAction::Stroke(points) if !points.is_empty() && strokes.len() < pinyin_handwriting::MAX_STROKES => {
                strokes.push(points.clone());
            }
            UiAction::UndoStroke => { strokes.pop(); }
            UiAction::ClearStrokes => strokes.clear(),
            _ => return false,
        }
        self.selection = 0;
        self.rows = pinyin_handwriting::recognize(strokes, self.capacity * 3).into_iter()
            .map(|ch| (ch.to_string(), UiAction::InsertSymbol(ch.to_string()))).collect();
        true
    }

    pub fn range(&self) -> std::ops::Range<usize> {
        let start = self.selection / self.capacity * self.capacity;
        start..(start + self.capacity).min(self.rows.len())
    }

    pub fn choose(&self, index: usize) -> Option<UiAction> {
        self.range().contains(&index).then(|| self.rows[index].1.clone())
    }

    pub fn key(&mut self, key: &InputKey, probe: bool) -> (bool, Option<UiAction>) {
        use InputKey::*;
        let page = self.range();
        if matches!(key, Engine(KeyEvent::Escape)) { return (true, Some(UiAction::Dismiss)); }
        if self.kind == PanelKind::Handwriting && matches!(key, Engine(KeyEvent::Backspace)) {
            return (true, Some(UiAction::UndoStroke));
        }
        if page.is_empty() { return (false, None); }
        let selection = match *key {
            Up if self.kind == PanelKind::Accounts => self.selection.saturating_sub(1),
            Down if self.kind == PanelKind::Accounts => (self.selection + 1).min(self.rows.len() - 1),
            Left | Up => if self.selection == page.start { page.end - 1 } else { self.selection - 1 },
            Right | Down => if self.selection + 1 == page.end { page.start } else { self.selection + 1 },
            PageUp if page.start > 0 => page.start - self.capacity,
            PageDown if page.end < self.rows.len() => page.end,
            Select { index, .. } => return (self.choose(index).is_some(), self.choose(index)),
            Digit(n @ 1..=9) => {
                let index = page.start + usize::from(n) - 1;
                if matches!(self.kind, PanelKind::Accounts) && page.contains(&index) { index }
                else { return (true, self.choose(index)); }
            }
            Engine(KeyEvent::Enter | KeyEvent::Space) => return (true, self.choose(self.selection)),
            _ => return (false, None),
        };
        if !probe { self.selection = selection; }
        (true, None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateView {
    /// Full engine result. The visible slice starts at `page_start`.
    pub preedit: Preedit,
    /// Display text indexed alongside `preedit.candidates`.
    pub labels: Vec<String>,
    pub rare_active: bool,
    pub page_size: usize,
    pub page_start: usize,
    /// Absolute index, absent for empty results.
    pub highlight: Option<usize>,
    pub revision: u64,
}

impl CandidateView {
    pub(crate) fn has_content(&self) -> bool {
        self.rare_active || !self.preedit.raw.is_empty() || !self.preedit.candidates.is_empty()
    }

    fn new(preedit: Preedit, rare_active: bool, page_size: usize, preferred: Option<usize>) -> Self {
        let highlight = (!preedit.candidates.is_empty()).then_some(preferred.unwrap_or(0));
        let labels = preedit
            .candidates
            .iter()
            .map(|candidate| {
                if candidate.kind == CandidateKind::RareCharacter {
                    format!("{} [{}]", candidate.text, candidate.entry.pinyin)
                } else {
                    candidate.text.clone()
                }
            })
            .collect();
        Self {
            preedit,
            labels,
            rare_active,
            page_size,
            page_start: highlight.unwrap_or(0) / page_size * page_size,
            highlight,
            revision: next_revision(),
        }
    }
}

pub struct Session {
    engine: SessionEngine,
    view: CandidateView,
    configured_capacity: usize,
    available_capacity: Option<usize>,
}

pub(crate) enum SessionEngine {
    Local(Box<Engine>),
    Worker(Box<WorkerEngine>),
}

impl SessionEngine {
    fn settings(&self) -> &Settings {
        match self { Self::Local(engine) => engine.settings(), Self::Worker(engine) => engine.settings() }
    }

    fn configure(&mut self, settings: Settings, frequencies: &FrequencySnapshot) {
        match self {
            Self::Local(engine) => {
                if engine.settings() != &settings {
                    engine.set_settings(settings);
                }
                if engine.frequency_snapshot() != *frequencies {
                    engine.restore_frequencies(frequencies.clone());
                }
            }
            Self::Worker(engine) => engine.configure(settings, frequencies),
        }
    }

    fn preedit(&self) -> Preedit {
        match self { Self::Local(engine) => engine.preedit(), Self::Worker(engine) => engine.preedit() }
    }

    fn rare_active(&self) -> bool {
        match self { Self::Local(engine) => engine.rare_active(), Self::Worker(engine) => engine.rare_active() }
    }

    fn corrected_spelling(&self, index: usize) -> Option<&str> {
        match self {
            Self::Local(engine) => engine.corrected_spelling(index),
            Self::Worker(engine) => engine.corrected_spelling(index),
        }
    }

    fn take_commit_info(&mut self) -> Option<CommitInfo> {
        match self { Self::Local(engine) => engine.take_commit_info(), Self::Worker(engine) => engine.take_commit_info() }
    }

    #[cfg(test)]
    fn frequency_snapshot(&self) -> FrequencySnapshot {
        match self {
            Self::Local(engine) => engine.frequency_snapshot(),
            Self::Worker(engine) => engine.frequency_snapshot(),
        }
    }

    fn handle_key(&mut self, event: KeyEvent) -> KeyResult {
        match self { Self::Local(engine) => engine.handle_key(event), Self::Worker(engine) => engine.handle_key(event) }
    }
}

enum Action {
    Ignore,
    Consume,
    Highlight(usize),
    Send(KeyEvent),
}

impl Session {
    #[cfg(test)]
    pub fn new(mut engine: Engine) -> Self {
        if engine.settings().candidate_limit != CANDIDATE_LIMIT {
            let mut settings = engine.settings().clone();
            settings.candidate_limit = CANDIDATE_LIMIT;
            engine.set_settings(settings);
        }
        Self::with_engine(SessionEngine::Local(Box::new(engine)))
    }

    pub fn with_engine(engine: SessionEngine) -> Self {
        let view = CandidateView::new(engine.preedit(), engine.rare_active(), PAGE_SIZE, None);
        Self { engine, view, configured_capacity: PAGE_SIZE, available_capacity: None }
    }

    pub fn modes(&self) -> (bool, bool, bool) {
        let settings = self.engine.settings();
        (settings.english, settings.western_punctuation, settings.traditional)
    }

    pub fn full_width(&self) -> bool { self.engine.settings().full_width }

    pub fn apply_width(&self, ch: char) -> char { self.engine.settings().apply_width(ch) }

    pub fn rare_active(&self) -> bool { self.engine.rare_active() }

    pub fn set_configured_capacity(&mut self, capacity: usize) {
        self.configured_capacity = capacity;
        self.set_available_capacity(self.available_capacity);
    }

    pub fn set_available_capacity(&mut self, capacity: Option<usize>) {
        self.available_capacity = capacity;
        let size = self.configured_capacity.min(capacity.unwrap_or(usize::MAX)).max(1);
        if size != self.view.page_size {
            self.view.page_size = size;
            self.view.page_start = self.view.highlight.unwrap_or(0) / size * size;
            self.view.revision = next_revision();
        }
    }

    pub fn revision(&self) -> u64 { self.view.revision }

    pub(crate) fn corrected_spelling(&self, index: usize) -> Option<&str> {
        self.engine.corrected_spelling(index)
    }

    pub fn composing(&self) -> bool {
        self.engine.rare_active() || !self.view.preedit.raw.is_empty()
    }

    pub fn associating(&self) -> bool {
        self.view.preedit.candidates.first().is_some_and(|candidate| {
            candidate.kind == CandidateKind::Association
        })
    }

    #[cfg(test)]
    pub fn replace_engine(&mut self, engine: Engine) {
        self.replace_backend(SessionEngine::Local(Box::new(engine)));
    }

    pub fn replace_backend(&mut self, mut engine: SessionEngine) {
        engine.configure(self.engine.settings().clone(), &FrequencySnapshot::new());
        self.engine = engine;
        self.reset();
    }

    pub fn apply_profile(&mut self, data: &ProfileData) {
        let settings = Settings {
            english: data.input.english,
            western_punctuation: data.input.western_punctuation,
            punctuation_follows_language: data.input.punctuation_follows_language,
            traditional: data.input.traditional,
            full_width: data.input.full_width,
            learning: data.input.learning,
            associations: data.input.associations,
            candidate_limit: CANDIDATE_LIMIT,
            match_options: data.input.match_options(),
        };
        self.engine.configure(settings, &data.frequencies);
        let preedit = self.engine.preedit();
        if preedit != self.view.preedit || self.engine.rare_active() != self.view.rare_active {
            self.view = CandidateView::new(preedit, self.engine.rare_active(), self.view.page_size, None);
        }
        self.set_configured_capacity(usize::from(data.appearance.candidate_limit));
    }

    pub fn take_commit_info(&mut self) -> Option<CommitInfo> {
        self.engine.take_commit_info()
    }

    pub fn view(&self) -> CandidateView {
        self.view.clone()
    }

    pub(crate) fn has_view(&self) -> bool {
        self.view.has_content()
    }

    pub(crate) fn has_candidates(&self) -> bool {
        !self.view.preedit.candidates.is_empty()
    }

    pub fn raw(&self) -> &str {
        &self.view.preedit.raw
    }

    pub(crate) fn display_text(&self) -> &str {
        self.view.preedit.display_text()
    }

    pub(crate) fn syllable_active(&self) -> bool {
        self.view.preedit.syllable.is_some()
    }

    /// Cancel pending input without replacing the account's settings or learning.
    pub fn reset(&mut self) {
        // Escape first leaves syllable selection, then cancels the composition.
        if self.syllable_active() {
            self.engine.handle_key(KeyEvent::Escape);
        }
        let result = self.engine.handle_key(KeyEvent::Escape);
        self.view = CandidateView::new(result.preedit, false, self.view.page_size, None);
    }

    fn action(&self, key: &InputKey) -> Action {
        use Action::*;
        use InputKey::*;

        let start = self.view.page_start;
        let count = self.view.preedit.candidates.len();
        let page_size = self.view.page_size;
        let end = (start + page_size).min(count);
        let rare = self.engine.rare_active();
        let syllable = self.syllable_active();
        let select = |index| {
            if (start..end).contains(&index) {
                Send(KeyEvent::Select(index))
            } else {
                Ignore
            }
        };
        let digit = |n: u8| {
            let index = start + usize::from(n) - 1;
            if (rare || syllable) && index >= end {
                Consume
            } else {
                select(index)
            }
        };
        match *key {
            Left | Up | Right | Down => {
                let Some(current) = self.view.highlight else {
                    return Ignore;
                };
                let len = end - start;
                let step = if matches!(key, Left | Up) { len - 1 } else { 1 };
                Highlight(start + (current - start + step) % len)
            }
            PageUp if start > 0 => Highlight(start - page_size),
            PageDown if end < count => Highlight(end),
            PageUp | PageDown => Ignore,
            Select { revision, index } if revision == self.view.revision => select(index),
            Select { .. } => Ignore,
            Digit(n @ 1..=9) if count > 0 || rare || syllable => digit(n),
            Digit(n @ 1..=9) if self.full_width() => Send(KeyEvent::Char(char::from(b'0' + n))),
            Digit(_) => Ignore,
            Engine(KeyEvent::Char(c @ '1'..='9')) if count > 0 || rare || syllable || !self.full_width() => digit(c as u8 - b'0'),
            Engine(KeyEvent::Select(index)) => select(index),
            Engine(KeyEvent::ToggleSyllable) if !self.view.preedit.can_toggle_syllable => Ignore,
            Engine(KeyEvent::Space | KeyEvent::Char(' ')) if syllable => {
                self.view.highlight.map_or(Consume, |index| Send(KeyEvent::Select(index)))
            }
            Engine(KeyEvent::Space | KeyEvent::Char(' ')) if rare => Send(KeyEvent::Space),
            Engine(KeyEvent::Space | KeyEvent::Char(' ')) if self.full_width() && self.associating() => {
                Send(KeyEvent::Char(' '))
            }
            Engine(KeyEvent::Space | KeyEvent::Char(' ')) => {
                Send(self.view.highlight.map_or(KeyEvent::Space, KeyEvent::Select))
            }
            Engine(ref event) => Send(event.clone()),
        }
    }

    /// TSF may probe the same key repeatedly. Never run the engine during a probe.
    pub fn would_handle(&self, key: &InputKey) -> bool {
        let preedit = &self.view.preedit;
        let composing = !preedit.raw.is_empty();
        let rare = self.engine.rare_active();
        match self.action(key) {
            Action::Ignore => false,
            Action::Consume | Action::Highlight(_) => true,
            Action::Send(event) => match event {
                KeyEvent::Space if self.full_width() => true,
                KeyEvent::Space | KeyEvent::Escape | KeyEvent::Backspace => {
                    rare || composing || self.associating()
                }
                KeyEvent::Enter => rare || composing,
                KeyEvent::Char(c) if rare => {
                    c.is_ascii_alphabetic() || matches!(c, 'ü' | 'Ü')
                        || (composing && matches!(c, '\'' | '’'))
                }
                KeyEvent::Char(c) => {
                    c.is_ascii_punctuation()
                        || (self.full_width() && (c.is_ascii_graphic() || c == ' '))
                        || (composing && !c.is_control())
                        || (!self.engine.settings().english
                            && (c.is_ascii_alphabetic() || matches!(c, 'ü' | 'Ü')))
                }
                KeyEvent::Select(_)
                | KeyEvent::ToggleSyllable
                | KeyEvent::ToggleLanguage
                | KeyEvent::TogglePunctuation
                | KeyEvent::ToggleScript
                | KeyEvent::ToggleWidth
                | KeyEvent::ToggleRareCharacter
                | KeyEvent::InsertSymbol(_) => true,
            },
        }
    }

    pub(crate) fn needs_key_callback(&self, key: &InputKey) -> bool {
        self.would_handle(key)
            || (matches!(key, InputKey::Engine(KeyEvent::Enter))
                && self.associating())
    }

    /// Forward engine events even when the probe was false. For example, Enter
    /// dismisses an association while remaining available to the host.
    pub fn handle(&mut self, key: InputKey) -> KeyResult {
        let handled = match self.action(&key) {
            Action::Send(event) => return self.send(event),
            Action::Ignore => false,
            Action::Consume => true,
            Action::Highlight(index) => {
                self.view.highlight = Some(index);
                self.view.page_start = index / self.view.page_size * self.view.page_size;
                self.view.revision = next_revision();
                true
            }
        };
        KeyResult {
            handled,
            commit: None,
            preedit: self.view.preedit.clone(),
        }
    }

    fn send(&mut self, event: KeyEvent) -> KeyResult {
        let script_changed = event == KeyEvent::ToggleScript;
        let result = self.engine.handle_key(event);
        let rare = self.engine.rare_active();
        if script_changed || result.commit.is_some() || result.preedit != self.view.preedit
            || rare != self.view.rare_active {
            // Switching scripts can change deduplication and thus absolute indices.
            let preferred = self.view.highlight.filter(|_| script_changed).and_then(|i| {
                let entry = &self.view.preedit.candidates[i].entry;
                result.preedit.candidates.iter().position(|c| &c.entry == entry)
            });
            self.view = CandidateView::new(result.preedit.clone(), rare, self.view.page_size, preferred);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputKey::{Digit, Down, Left, PageDown, PageUp, Right, Select, Up};
    use KeyEvent::{Backspace, Char, Enter, Escape, Space};

    fn engine() -> Engine {
        Engine::from_tsv(
            "ni hao\t你好\t你好\t100\n\
             ni hao\t拟好\t擬好\t90\n\
             ni hao ma\t你好吗\t你好嗎\t80\n\
             ni\t你\t你\t100\n\
             ni\t尼\t尼\t90\n\
             ni\t泥\t泥\t80\n\
             ni\t妮\t妮\t70\n\
             ni\t拟\t擬\t60\n\
             ni\t腻\t膩\t50\n\
             ni\t逆\t逆\t40\n\
             ni\t倪\t倪\t30\n\
             ni\t匿\t匿\t20\n\
             ni\t霓\t霓\t10",
        )
        .unwrap()
    }

    fn press(session: &mut Session, key: InputKey) -> KeyResult {
        let before = session.view();
        let predicted = session.would_handle(&key);
        assert_eq!(session.view(), before);
        let result = session.handle(key);
        assert_eq!(result.handled, predicted);
        assert_eq!(result.preedit, session.view().preedit);
        result
    }

    fn type_raw(session: &mut Session, raw: &str) {
        for ch in raw.chars() {
            let result = press(session, InputKey::Engine(Char(ch)));
            assert!(result.handled && result.commit.is_none());
        }
        assert_eq!(session.view().preedit.raw, raw);
    }

    fn commit(session: &mut Session, key: InputKey, expected: &str) {
        let result = press(session, key);
        assert!(result.handled);
        assert_eq!(result.commit.as_deref(), Some(expected));
    }

    fn syllable_session() -> Session {
        let mut session = Session::new(Engine::from_tsv(
            "ni hao\t你好\t你好\t100\n\
             ni\t你\t你\t100\n\
             ni\t尼\t尼\t90\n\
             ni\t拟\t擬\t80\n\
             hao\t好\t好\t100\n\
             hao\t号\t號\t90",
        ).unwrap());
        session.set_available_capacity(Some(2));
        session
    }

    #[test]
    fn syllable_selection_pages_digits_and_versioned_clicks() {
        let mut session = syllable_session();
        type_raw(&mut session, "ni'hao");
        let toggle = InputKey::Engine(KeyEvent::ToggleSyllable);
        assert!(press(&mut session, toggle).handled);
        assert!(press(&mut session, PageDown).handled);
        let old = session.view();
        assert_eq!(old.highlight, Some(2));
        assert_eq!(old.labels[2], "拟");
        assert!(!press(&mut session, PageDown).handled);
        let picked = press(&mut session, Digit(1));
        assert!(picked.commit.is_none());
        assert_eq!(picked.preedit.raw, "ni'hao");
        assert_eq!(picked.preedit.display_text(), "拟hao");
        assert!(session.take_commit_info().is_none());
        let next = session.view();
        assert_eq!((next.page_start, next.highlight), (0, Some(0)));
        assert_ne!(next.revision, old.revision);
        assert!(!press(&mut session, Select { revision: old.revision, index: 0 }).handled);
        commit(&mut session, Select { revision: next.revision, index: 0 }, "拟好");
        let learned = session.take_commit_info().unwrap();
        assert_eq!(learned.learned_word.as_deref(), Some("拟好"));
        assert_eq!(learned.new_word.unwrap().pinyin, "ni hao");
        assert!(session.take_commit_info().is_none());
    }

    #[test]
    fn syllable_undo_script_cancel_and_full_reset() {
        let mut session = syllable_session();
        let toggle = InputKey::Engine(KeyEvent::ToggleSyllable);
        assert!(!press(&mut session, toggle.clone()).handled);
        type_raw(&mut session, "Ni'Hao");
        press(&mut session, toggle.clone());
        press(&mut session, PageDown);
        press(&mut session, InputKey::Engine(Space));
        let traditional = press(&mut session, InputKey::Engine(KeyEvent::ToggleScript));
        assert_eq!(traditional.preedit.display_text(), "擬Hao");
        let undo = press(&mut session, InputKey::Engine(Backspace));
        assert_eq!(undo.preedit.display_text(), "Ni'Hao");
        assert!(undo.preedit.syllable.is_some());
        assert_eq!(session.view().highlight, Some(0));
        let exit = press(&mut session, InputKey::Engine(Escape));
        assert!(!exit.preedit.raw.is_empty());
        assert!(exit.preedit.syllable.is_none());
        assert_eq!(session.view().page_start, 0);
        press(&mut session, toggle.clone());
        let delete = press(&mut session, InputKey::Engine(Backspace));
        assert_eq!(delete.preedit.raw, "Ni'Ha");
        assert!(delete.preedit.syllable.is_none());
        press(&mut session, InputKey::Engine(Escape));
        type_raw(&mut session, "Ni'Hao");
        press(&mut session, toggle);
        press(&mut session, Digit(1));
        session.reset();
        assert!(!session.composing());
        assert!(session.take_commit_info().is_none());
    }

    #[test]
    fn syllable_empty_page_preserves_draft_until_raw_commit() {
        let engine = Engine::from_tsv("ni hao\t你好\t你好\t100\nni\t你\t你\t100").unwrap();
        let mut session = Session::new(engine);
        type_raw(&mut session, "ni'hao");
        press(&mut session, InputKey::Engine(KeyEvent::ToggleSyllable));
        press(&mut session, Digit(1));
        let empty = session.view();
        assert!(empty.preedit.syllable.is_some());
        assert!(empty.labels.is_empty());
        assert_eq!(empty.highlight, None);
        assert!(!press(&mut session, PageDown).handled);
        assert!(press(&mut session, Digit(1)).commit.is_none());
        assert!(press(&mut session, InputKey::Engine(Space)).commit.is_none());
        assert_eq!(session.view(), empty);
        commit(&mut session, InputKey::Engine(Enter), "ni'hao");
        assert!(session.take_commit_info().is_none());
    }

    #[test]
    fn bundled_nihao_accepts_first_digit_and_space() {
        let mut s = Session::new(Engine::load_default().unwrap());
        for key in [Digit(1), InputKey::Engine(Space)] {
            type_raw(&mut s, "nihao");
            commit(&mut s, key, "你好");
        }
        assert_eq!(s.engine.frequency_snapshot()["你好"], 2);
    }

    #[test]
    fn rare_digit_only_selects_candidates_on_the_visible_page() {
        let mut session = Session::new(engine());
        press(&mut session, InputKey::Engine(KeyEvent::ToggleRareCharacter));
        type_raw(&mut session, "jinjin");
        let view = session.view();
        assert!(view.preedit.candidates.len() > view.page_size);
        let off_page = InputKey::Digit((view.page_size + 1) as u8);
        assert!(session.would_handle(&off_page));
        let result = press(&mut session, off_page);
        assert!(result.handled && result.commit.is_none());
        assert_eq!(session.view(), view);

        press(&mut session, InputKey::PageDown);
        let candidate = &view.preedit.candidates[view.page_size];
        commit(&mut session, InputKey::Digit(1), &candidate.text);
        assert!(!session.view().rare_active);
    }

    #[test]
    fn nihao_digits_space_and_association_commit_only_once() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "nihao");
        commit(&mut s, Digit(2), "拟好");
        type_raw(&mut s, "nihao");
        commit(&mut s, InputKey::Engine(Space), "你好");
        let view = s.view();
        assert!(view.preedit.raw.is_empty());
        assert_eq!(view.preedit.candidates[0].kind, CandidateKind::Association);
        assert_eq!(view.preedit.candidates[0].text, "吗");
        commit(&mut s, Digit(1), "吗");
        assert_eq!(s.engine.frequency_snapshot()["你好吗"], 1);
        assert!(!press(&mut s, InputKey::Engine(Space)).handled);
    }

    #[test]
    fn enter_keeps_spelling_and_empty_results_have_no_highlight() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "ni'hao");
        commit(&mut s, InputKey::Engine(Enter), "ni'hao");
        type_raw(&mut s, "zzz");
        assert_eq!(s.view().highlight, None);
        for key in [Up, PageDown, Digit(1)] {
            assert!(!press(&mut s, key).handled);
        }
        commit(&mut s, InputKey::Engine(Space), "zzz");
        assert!(s.engine.frequency_snapshot().is_empty());
    }

    #[test]
    fn escape_and_backspace_cancel_composition_and_suggestions() {
        let mut s = Session::new(engine());
        for key in [Backspace, Escape] {
            type_raw(&mut s, "ni");
            assert_eq!(press(&mut s, InputKey::Engine(Backspace)).preedit.raw, "n");
            assert!(press(&mut s, InputKey::Engine(key.clone())).handled);
            assert_eq!(s.view().preedit, Preedit::default());
            type_raw(&mut s, "nihao");
            commit(&mut s, Digit(1), "你好");
            let result = press(&mut s, InputKey::Engine(key));
            assert!(result.handled && result.commit.is_none());
            assert_eq!(result.preedit, Preedit::default());
        }
    }

    #[test]
    fn pages_do_not_wrap_arrows_wrap_only_within_the_visible_page() {
        let mut engine = engine();
        let mut settings = engine.settings().clone();
        settings.candidate_limit = 3;
        engine.set_settings(settings);
        let mut s = Session::new(engine);
        type_raw(&mut s, "ni");
        assert_eq!(s.view().preedit.candidates.len(), 10);
        for (key, index) in [(Left, 4), (Right, 0), (Up, 4)] {
            assert!(press(&mut s, key).handled);
            assert_eq!(s.view().highlight, Some(index));
        }
        let first = s.view();
        for key in [PageUp, Digit(6), Digit(0), Digit(10)] {
            assert!(!press(&mut s, key).handled);
            assert_eq!(s.view(), first);
        }
        assert!(press(&mut s, PageDown).handled);
        assert_eq!(s.view().page_start, 5);
        assert_eq!(s.view().highlight, Some(5));
        press(&mut s, Up);
        let last = s.view();
        assert_eq!(last.highlight, Some(9));
        for key in [PageDown, Digit(6)] {
            assert!(!press(&mut s, key).handled);
            assert_eq!(s.view(), last);
        }
        press(&mut s, Down);
        assert_eq!(s.view().highlight, Some(5));
        press(&mut s, PageUp);
        assert_eq!(s.view().page_start, 0);
        assert_eq!(s.view().highlight, Some(0));
        press(&mut s, PageDown);
        commit(&mut s, Digit(4), "匿");
        type_raw(&mut s, "ni");
        press(&mut s, PageDown);
        press(&mut s, Right);
        commit(&mut s, InputKey::Engine(Space), "逆");
    }

    #[test]
    fn click_requires_current_revision_and_visible_absolute_index() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "ni");
        let old = s.view().revision;
        press(&mut s, PageDown);
        let view = s.view();
        let revision = view.revision;
        for key in [
            Select {
                revision: old,
                index: 5,
            },
            Select { revision, index: 0 },
            Select {
                revision,
                index: usize::MAX,
            },
        ] {
            assert!(!press(&mut s, key).handled);
            assert_eq!(s.view(), view);
        }
        let click = Select { revision, index: 5 };
        commit(&mut s, click.clone(), "腻");
        assert!(!press(&mut s, click).handled);
        assert_eq!(s.engine.frequency_snapshot()["腻"], 1);
    }

    #[test]
    fn probes_do_not_learn_or_dismiss_but_unconsumed_enter_dismisses() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "nihao");
        for _ in 0..2 {
            assert!(s.would_handle(&Digit(1)));
            assert!(s.would_handle(&InputKey::Engine(Space)));
        }
        assert!(s.engine.frequency_snapshot().is_empty());
        commit(&mut s, Digit(1), "你好");
        assert!(!s.would_handle(&InputKey::Engine(Enter)));
        assert!(s.needs_key_callback(&InputKey::Engine(Enter)));
        assert_eq!(s.view().preedit.candidates[0].text, "吗");
        let result = press(&mut s, InputKey::Engine(Enter));
        assert!(!result.handled && result.commit.is_none());
        assert_eq!(result.preedit, Preedit::default());
        assert!(!s.needs_key_callback(&InputKey::Engine(Enter)));
    }

    #[test]
    fn reset_and_replacement_context_invalidate_clicks_and_isolate_learning() {
        let engine = engine();
        let mut a = Session::new(engine.new_session());
        let mut b = Session::new(engine);
        type_raw(&mut a, "nihao");
        type_raw(&mut b, "nihao");
        let click = Select {
            revision: a.view().revision,
            index: 0,
        };
        assert!(!press(&mut b, click.clone()).handled);
        commit(&mut b, Digit(2), "拟好");
        b.reset();
        assert_eq!(b.engine.frequency_snapshot()["拟好"], 1);
        assert!(a.engine.frequency_snapshot().is_empty());
        assert_eq!(a.view().preedit.raw, "nihao");
        a.reset();
        assert_eq!(a.view().preedit, Preedit::default());
        type_raw(&mut a, "nihao");
        assert!(!press(&mut a, click).handled);
    }

    #[test]
    fn mode_switches_keep_target_and_language_switch_commits_raw() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "ni");
        press(&mut s, PageDown);
        press(&mut s, InputKey::Engine(KeyEvent::TogglePunctuation));
        press(&mut s, InputKey::Engine(KeyEvent::ToggleScript));
        assert_eq!(s.view().highlight, Some(5));
        assert_eq!(s.view().page_start, 5);
        commit(&mut s, InputKey::Engine(Space), "膩");
        type_raw(&mut s, "nihao");
        commit(&mut s, InputKey::Engine(KeyEvent::ToggleLanguage), "nihao");
        assert!(!press(&mut s, InputKey::Engine(Char('a'))).handled);
        commit(&mut s, InputKey::Engine(Char(',')), ",");
    }

    #[test]
    fn symbols_settle_the_first_match_but_never_accept_a_suggestion() {
        let mut s = Session::new(engine());
        type_raw(&mut s, "nihao");
        press(&mut s, Right);
        let symbol = InputKey::Engine(KeyEvent::InsertSymbol("℃".into()));
        commit(&mut s, symbol, "你好℃");
        assert_eq!(s.view().preedit, Preedit::default());
        type_raw(&mut s, "nihao");
        commit(&mut s, Digit(1), "你好");
        commit(&mut s, InputKey::Engine(Char(',')), "，");
        assert_eq!(s.view().preedit, Preedit::default());
        assert!(!s.engine.frequency_snapshot().contains_key("你好吗"));
    }

    #[test]
    fn script_switch_tracks_the_entry_when_deduplication_changes_its_index() {
        let mut s = Session::new(
            Engine::from_tsv(
                "ni\t你\t你\t30\n\
                 ni\t你\t妳\t20\n\
                 ni\t拟\t擬\t10",
            )
            .unwrap(),
        );
        type_raw(&mut s, "ni");
        press(&mut s, Right);
        assert_eq!(s.view().highlight, Some(1));
        press(&mut s, InputKey::Engine(KeyEvent::ToggleScript));
        assert_eq!(s.view().highlight, Some(2));
        commit(&mut s, InputKey::Engine(Space), "擬");
    }
}
