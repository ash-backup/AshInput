use pinyin_engine::{CandidateKind, Engine, KeyEvent, Preedit};

fn type_text(engine: &mut Engine, raw: &str) -> Preedit {
    for letter in raw.chars() {
        let result = engine.handle_key(KeyEvent::Char(letter));
        assert!(result.handled);
        assert_eq!(result.commit, None);
    }
    let view = engine.preedit();
    assert_eq!(view.raw, raw);
    view
}

fn assert_unlearned_commit(engine: &mut Engine, key: KeyEvent, expected: &str) {
    let frequencies = engine.frequency_snapshot();
    let result = engine.handle_key(key);
    assert!(result.handled);
    assert_eq!(result.commit.as_deref(), Some(expected));
    assert_eq!(result.preedit, Preedit::default());
    assert_eq!(engine.frequency_snapshot(), frequencies);
    assert!(engine.take_commit_info().is_none());
}

#[test]
fn bundled_english_exact_and_typo_commit_without_learning_or_associations() {
    let mut engine = Engine::load_default().unwrap().new_session();
    engine.adjust_frequency("next", 12);
    let view = type_text(&mut engine, "next");
    assert_eq!(view.candidates[0].kind, CandidateKind::English);
    assert_eq!(view.candidates[0].text, "next");
    assert_unlearned_commit(&mut engine, KeyEvent::Space, "next");

    let view = type_text(&mut engine, "nexxt");
    let index = view
        .candidates
        .iter()
        .position(|c| c.kind == CandidateKind::English && c.text == "next")
        .expect("one-edit English suggestion");
    assert!(index > 0);
    assert!(view.candidates[..index]
        .iter()
        .all(|c| c.kind == CandidateKind::Pinyin));
    assert_eq!(engine.corrected_spelling(index), None);
    assert_unlearned_commit(&mut engine, KeyEvent::Select(index), "next");

    type_text(&mut engine, "Next");
    assert_unlearned_commit(&mut engine, KeyEvent::Char('1'), "next");
}

#[test]
fn bundled_exact_pinyin_keeps_chinese_first_and_enter_preserves_the_raw_input() {
    let mut engine = Engine::load_default().unwrap();
    for (raw, pinyin) in [("nihao", "ni hao"), ("you", "you"), ("Ni'Hao", "ni hao")] {
        let view = type_text(&mut engine, raw);
        let first = &view.candidates[0];
        assert_eq!(first.kind, CandidateKind::Pinyin, "{raw}");
        assert_eq!(first.entry.pinyin, pinyin);
        if pinyin == "ni hao" {
            assert_eq!(first.text, "你好");
        }
        assert_unlearned_commit(&mut engine, KeyEvent::Enter, raw);
    }
    type_text(&mut engine, "NeXXt");
    assert_unlearned_commit(&mut engine, KeyEvent::Enter, "NeXXt");

    type_text(&mut engine, "Ni'Hao");
    assert!(engine
        .handle_key(KeyEvent::ToggleSyllable)
        .preedit
        .syllable
        .is_some());
    assert_unlearned_commit(&mut engine, KeyEvent::Enter, "Ni'Hao");
}

#[test]
fn bundled_unknown_input_still_falls_back_to_the_raw_text() {
    let mut engine = Engine::load_default().unwrap();
    assert!(type_text(&mut engine, "vvvvvvvv").candidates.is_empty());
    assert_unlearned_commit(&mut engine, KeyEvent::Space, "vvvvvvvv");
}

#[test]
fn exact_chinese_keeps_first_place_when_english_has_a_higher_score() {
    let mut engine = Engine::load_default().unwrap();
    let view = type_text(&mut engine, "you");
    assert_eq!(
        view.candidates[..3]
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["有", "又", "you"]
    );
    assert_unlearned_commit(&mut engine, KeyEvent::Select(2), "you");

    type_text(&mut engine, "You");
    engine.adjust_frequency("有", -10);
    engine.adjust_frequency("又", -10);
    let mut settings = engine.settings().clone();
    settings.candidate_limit = 1;
    engine.set_settings(settings);
    assert_eq!(engine.preedit().candidates[0].kind, CandidateKind::Pinyin);
    assert_unlearned_commit(&mut engine, KeyEvent::Enter, "You");
    assert_eq!(type_text(&mut engine, "can").candidates[0].text, "惨");
}

#[test]
fn frequent_mixed_chinese_can_beat_english_without_hiding_it() {
    let mut engine = Engine::load_default().unwrap();
    let view = type_text(&mut engine, "went");
    assert_eq!(view.candidates[0].text, "问题");
    assert_eq!(view.candidates[1].text, "went");
    assert_unlearned_commit(&mut engine, KeyEvent::Select(1), "went");

    type_text(&mut engine, "Went");
    assert_eq!(engine.handle_key(KeyEvent::Space).commit.as_deref(), Some("问题"));
    assert_eq!(engine.frequency_snapshot()["问题"], 1);
    engine.handle_key(KeyEvent::Escape);
    assert_eq!(type_text(&mut engine, "want").candidates[0].text, "want");
    assert_unlearned_commit(&mut engine, KeyEvent::Enter, "want");
}

#[test]
fn bundled_abbreviations_and_partial_syllables_keep_frequent_chinese_words_visible() {
    let mut engine = Engine::load_default().unwrap();
    for (raw, text, max_index) in [
        ("d", "的", 0),
        ("br", "比如", 2),
        ("neir", "内容", 0),
        ("nrong", "内容", 0),
        ("neiro", "内容", 0),
        ("neiron", "内容", 0),
    ] {
        let view = type_text(&mut engine, raw);
        let index = view
            .candidates
            .iter()
            .position(|c| c.text == text)
            .unwrap_or_else(|| panic!("{raw}: {text} missing"));
        assert!(index <= max_index, "{raw}: {text} at {index}");
        assert_eq!(view.candidates[index].kind, CandidateKind::Pinyin);
        assert_eq!(engine.corrected_spelling(index), None);
        assert!(view.candidates.iter().all(|c| c.text != raw));
        assert_unlearned_commit(&mut engine, KeyEvent::Enter, raw);
    }

    for raw in ["a", "i", "an", "we"] {
        let view = type_text(&mut engine, raw);
        assert!(view
            .candidates
            .iter()
            .any(|c| c.text == raw && c.kind == CandidateKind::English));
        engine.handle_key(KeyEvent::Escape);
    }
}
