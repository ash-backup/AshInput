use pinyin_engine::{CandidateKind, Engine, Entry, KeyEvent, Preedit};
use KeyEvent::*;

fn session() -> Engine {
    let entries = [
        ("ni hao", "你好", "你好", 10),
        ("ni hao", "拟好", "擬好", 10),
        ("zhong guo", "中国", "中國", 90),
        ("zhong guo hua", "中国话", "中國話", 30),
        ("zhong guo hua ti", "中国话题", "中國話題", 10),
    ];
    Engine::new(
        entries
            .into_iter()
            .map(|(pinyin, simplified, traditional, weight)| Entry {
                pinyin: pinyin.into(),
                simplified: simplified.into(),
                traditional: traditional.into(),
                weight,
            })
            .collect(),
    )
}

#[test]
fn full_width_applies_to_literal_input_without_changing_pinyin_or_chinese_punctuation() {
    let mut engine = session();
    assert_eq!(engine.handle_key(Char('3')).commit, None);
    assert!(engine.handle_key(ToggleWidth).handled);
    assert_eq!(engine.handle_key(Space).commit.as_deref(), Some("　"));
    assert_eq!(engine.handle_key(Char('3')).commit.as_deref(), Some("３"));
    assert_eq!(engine.handle_key(Char(',')).commit.as_deref(), Some("，"));
    type_keys(&mut engine, "nihao");
    assert_eq!(engine.handle_key(Space).commit.as_deref(), Some("你好"));
    type_keys(&mut engine, "nihao");
    assert_eq!(engine.handle_key(Enter).commit.as_deref(), Some("ｎｉｈａｏ"));

    engine.handle_key(ToggleLanguage);
    assert_eq!(engine.handle_key(Char('A')).commit.as_deref(), Some("Ａ"));
    assert_eq!(engine.handle_key(Char('.')).commit.as_deref(), Some("．"));
    assert_eq!(engine.handle_key(InsertSymbol("!".into())).commit.as_deref(), Some("!"));
    engine.handle_key(ToggleWidth);
    assert!(!engine.handle_key(Char('A')).handled);
    assert_eq!(engine.handle_key(Char('.')).commit.as_deref(), Some("."));
}

fn type_keys(engine: &mut Engine, text: &str) -> Preedit {
    for ch in text.chars() {
        let result = engine.handle_key(Char(ch));
        assert!(result.handled);
        assert_eq!(result.commit, None);
    }
    engine.preedit()
}

fn commits(engine: &mut Engine, key: KeyEvent, expected: &str) -> Preedit {
    let result = engine.handle_key(key);
    assert!(result.handled);
    assert_eq!(result.commit.as_deref(), Some(expected));
    result.preedit
}

fn syllable_session() -> Engine {
    Engine::from_tsv(concat!(
        "hong se\t红色\t紅色\t40\nhong\t红\t紅\t20\nhong\t洪\t洪\t10\n",
        "se\t色\t色\t20\nni hao\t你好\t你好\t40\nni\t你\t你\t20\n",
        "hao\t好\t好\t20\nhao\t号\t號\t19\nhao\t浩\t浩\t18\nhao\t耗\t耗\t17\n",
        "hao\t毫\t毫\t16\nhao\t皓\t皓\t15\nhao\t昊\t昊\t14\nhao\t颢\t顥\t13\n",
        "hao\t嚎\t嚎\t12\nhao\t豪\t豪\t11\nma\t吗\t嗎\t20\n",
        "ni hao ma\t你好吗\t你好嗎\t40\nni hao ma ya\t你好吗呀\t你好嗎呀\t30\n",
        "lv\t绿\t綠\t20\n"
    ))
    .unwrap()
}

fn draft_step(
    engine: &mut Engine,
    key: KeyEvent,
    raw: &str,
    display: &str,
    active: &str,
) -> Preedit {
    let result = engine.handle_key(key);
    assert!(result.handled);
    assert_eq!(result.commit, None);
    assert!(engine.take_commit_info().is_none());
    assert_eq!(result.preedit.raw, raw);
    assert_eq!(result.preedit.display_text(), display);
    assert!(result.preedit.can_toggle_syllable);
    let range = result.preedit.syllable.as_ref().unwrap().active.clone();
    assert_eq!(&display[range], active);
    result.preedit
}

#[test]
fn default_first_syllable_selection_defers_commit_and_tracks_script() {
    let mut engine = syllable_session();
    let list = type_keys(&mut engine, "hongse");
    assert_eq!(list.display_text(), "hongse");
    assert!(list.can_toggle_syllable);
    assert!(list.syllable.is_none());
    assert_eq!(list.candidates[0].text, "红色");
    assert_eq!(list.candidates[1].text, "红");
    let next = draft_step(&mut engine, Char('2'), "hongse", "红se", "se");
    assert_eq!(next.candidates[0].text, "色");
    assert!(engine.frequency_snapshot().is_empty());
    draft_step(&mut engine, ToggleScript, "hongse", "紅se", "se");
    let done = commits(&mut engine, Select(0), "紅色");
    assert_eq!(done, Preedit::default());
    let info = engine.take_commit_info().unwrap();
    assert_eq!(info.learned_word.as_deref(), Some("红色"));
    assert!(info.new_word.is_none());
    assert!(engine.take_commit_info().is_none());
    assert_eq!(
        engine.frequency_snapshot().into_iter().collect::<Vec<_>>(),
        [("红色".into(), 1)]
    );
}

#[test]
fn explicit_syllable_selection_undo_resume_and_cancel() {
    let mut engine = syllable_session();
    let initial = type_keys(&mut engine, "ni'hao");
    draft_step(&mut engine, ToggleSyllable, "ni'hao", "ni'hao", "ni");
    draft_step(&mut engine, Space, "ni'hao", "你hao", "hao");
    draft_step(&mut engine, Backspace, "ni'hao", "ni'hao", "ni");
    draft_step(&mut engine, Select(0), "ni'hao", "你hao", "hao");
    assert_eq!(commits(&mut engine, Char('1'), "你好").raw, "");
    assert_eq!(
        engine.take_commit_info().unwrap().learned_word.as_deref(),
        Some("你好")
    );

    let mut engine = syllable_session();
    type_keys(&mut engine, "ni'hao");
    draft_step(&mut engine, Select(1), "ni'hao", "你hao", "hao");
    let whole = engine.handle_key(Escape);
    assert!(whole.handled);
    assert_eq!(whole.commit, None);
    assert_eq!(whole.preedit, initial);
    assert_eq!(engine.handle_key(Escape).preedit, Preedit::default());
    assert!(!engine.handle_key(ToggleSyllable).handled);

    type_keys(&mut engine, "ni'hao");
    draft_step(&mut engine, ToggleSyllable, "ni'hao", "ni'hao", "ni");
    assert_eq!(engine.handle_key(ToggleSyllable).preedit, initial);
    draft_step(&mut engine, ToggleSyllable, "ni'hao", "ni'hao", "ni");
    let edited = engine.handle_key(Backspace).preedit;
    assert_eq!(edited.raw, "ni'ha");
    assert!(edited.syllable.is_none());
    assert!(engine.frequency_snapshot().is_empty());
}

#[test]
fn three_syllables_use_absolute_indices_and_learn_only_the_full_canonical_word() {
    let mut engine = syllable_session();
    let mut settings = engine.settings().clone();
    settings.candidate_limit = usize::MAX;
    engine.set_settings(settings);
    type_keys(&mut engine, "Ni'Hao’Ma");
    draft_step(&mut engine, ToggleSyllable, "Ni'Hao’Ma", "Ni'Hao’Ma", "Ni");
    let second = draft_step(&mut engine, Char('1'), "Ni'Hao’Ma", "你Hao’Ma", "Hao");
    let index = second
        .candidates
        .iter()
        .position(|candidate| candidate.text == "豪")
        .unwrap();
    assert!(index >= 9);
    draft_step(&mut engine, Select(index), "Ni'Hao’Ma", "你豪Ma", "Ma");
    assert!(engine.frequency_snapshot().is_empty());
    commits(&mut engine, Space, "你豪吗");
    let info = engine.take_commit_info().unwrap();
    let observed = info.new_word.unwrap();
    assert_eq!(observed.pinyin, "ni hao ma");
    assert_eq!(observed.simplified, "你豪吗");
    assert_eq!(observed.traditional, "你豪嗎");
    assert_eq!(info.learned_word.as_deref(), Some("你豪吗"));
    assert_eq!(
        engine.frequency_snapshot().into_iter().collect::<Vec<_>>(),
        [("你豪吗".into(), 1)]
    );

    type_keys(&mut engine, "nihaoma");
    draft_step(&mut engine, ToggleSyllable, "nihaoma", "nihaoma", "ni");
    draft_step(&mut engine, Char('1'), "nihaoma", "你haoma", "hao");
    draft_step(&mut engine, Char('1'), "nihaoma", "你好ma", "ma");
    let next = commits(&mut engine, Char('1'), "你好吗");
    assert_eq!(next.candidates[0].kind, CandidateKind::Association);
    assert_eq!(next.candidates[0].text, "呀");
    assert!(engine.take_commit_info().unwrap().new_word.is_none());
}

#[test]
fn draft_raw_settlement_and_continued_input_preserve_case_and_separators() {
    for key in [Enter, ToggleLanguage] {
        let mut engine = syllable_session();
        type_keys(&mut engine, "Ni'Hao");
        draft_step(&mut engine, Select(1), "Ni'Hao", "你Hao", "Hao");
        assert_eq!(
            commits(&mut engine, key.clone(), "Ni'Hao"),
            Preedit::default()
        );
        assert!(engine.take_commit_info().is_none());
        assert!(engine.frequency_snapshot().is_empty());
        if key == ToggleLanguage {
            for c in ['A', '1'] {
                let result = engine.handle_key(Char(c));
                assert!(!result.handled);
                assert_eq!(result.commit, None);
            }
        }
    }

    let mut engine = syllable_session();
    type_keys(&mut engine, "Ni'Hao");
    draft_step(&mut engine, Select(1), "Ni'Hao", "你Hao", "Hao");
    let resumed = type_keys(&mut engine, "’Ma");
    assert_eq!(resumed.raw, "Ni'Hao’Ma");
    assert_eq!(resumed.display_text(), resumed.raw);
    assert!(resumed.syllable.is_none());
    draft_step(&mut engine, ToggleSyllable, "Ni'Hao’Ma", "Ni'Hao’Ma", "Ni");
    let resumed = type_keys(&mut engine, "y");
    assert_eq!(resumed.raw, "Ni'Hao’May");
    assert!(resumed.syllable.is_none());
    assert!(engine.frequency_snapshot().is_empty());
}

#[test]
fn missing_later_syllable_keeps_revision_and_raw_commit_available() {
    let mut engine = Engine::from_tsv("hong\t红\t紅\t10\nse cai\t色彩\t色彩\t10").unwrap();
    let first = type_keys(&mut engine, "hongse");
    assert!(first.can_toggle_syllable);
    assert_eq!(first.candidates[0].text, "红");
    let empty = draft_step(&mut engine, Space, "hongse", "红se", "se");
    assert!(empty.candidates.is_empty());
    draft_step(&mut engine, Char('1'), "hongse", "红se", "se");
    draft_step(&mut engine, Space, "hongse", "红se", "se");
    draft_step(&mut engine, Backspace, "hongse", "hongse", "hong");
    draft_step(&mut engine, Select(0), "hongse", "红se", "se");
    commits(&mut engine, Enter, "hongse");
    assert!(engine.take_commit_info().is_none());
    assert!(engine.frequency_snapshot().is_empty());

    let mut engine = Engine::from_tsv("hong se\t红色\t紅色\t10").unwrap();
    let whole = type_keys(&mut engine, "hongse");
    assert!(!whole.can_toggle_syllable);
    assert!(!engine.handle_key(ToggleSyllable).handled);
    commits(&mut engine, Space, "红色");
}

#[test]
fn draft_symbols_settle_the_whole_candidate_or_full_raw_spelling() {
    for (key, expected) in [(Char(','), "红色，"), (InsertSymbol("℃".into()), "红色℃")] {
        let mut engine = syllable_session();
        type_keys(&mut engine, "hongse");
        draft_step(&mut engine, Select(2), "hongse", "洪se", "se");
        assert_eq!(commits(&mut engine, key, expected), Preedit::default());
        assert_eq!(
            engine.take_commit_info().unwrap().learned_word.as_deref(),
            Some("红色")
        );
        assert_eq!(engine.frequency_snapshot().len(), 1);
    }

    let mut engine = Engine::from_tsv("hong\t红\t紅\t10\nse cai\t色彩\t色彩\t10").unwrap();
    type_keys(&mut engine, "hongse");
    draft_step(&mut engine, Select(0), "hongse", "红se", "se");
    commits(&mut engine, Char('.'), "hongse。");
    assert!(engine.take_commit_info().is_none());
    assert!(engine.frequency_snapshot().is_empty());
}

#[test]
fn fuzzy_and_corrected_syllables_keep_original_utf8_ranges() {
    let mut engine = syllable_session();
    let mut settings = engine.settings().clone();
    settings.match_options.correction = true;
    settings.match_options.fuzzy_pairs = vec![("l".into(), "n".into())];
    engine.set_settings(settings);

    let list = type_keys(&mut engine, "hognse");
    assert!(list.candidates.iter().any(|hit| hit.text == "红色"));
    let first = draft_step(&mut engine, ToggleSyllable, "hognse", "hognse", "hogn");
    assert_eq!(first.candidates[0].text, "红");
    assert_eq!(engine.corrected_spelling(0), Some("hong"));
    draft_step(&mut engine, Char('2'), "hognse", "洪se", "se");
    commits(&mut engine, Space, "洪色");
    assert_eq!(
        engine.take_commit_info().unwrap().new_word.unwrap().pinyin,
        "hong se"
    );

    type_keys(&mut engine, "Nü’se");
    let first = draft_step(&mut engine, ToggleSyllable, "Nü’se", "Nü’se", "Nü");
    assert_eq!(first.candidates[0].text, "绿");
    assert_eq!(engine.corrected_spelling(0), None);
    draft_step(&mut engine, Space, "Nü’se", "绿se", "se");
    commits(&mut engine, Space, "绿色");
    assert_eq!(
        engine.take_commit_info().unwrap().new_word.unwrap().pinyin,
        "lv se"
    );
}

#[test]
fn full_pinyin_selection_learning_and_account_isolation() {
    let mut a = session();
    let list = type_keys(&mut a, "nihao");
    assert_eq!(list.raw, "nihao");
    assert_eq!(list.candidates[0].text, "你好");
    assert_eq!(list.candidates[1].kind, CandidateKind::Pinyin);
    assert_eq!(a.handle_key(Select(2)).preedit, list);
    assert_eq!(commits(&mut a, Char('2'), "拟好"), Preedit::default());
    assert_eq!(type_keys(&mut a, "nihao").candidates[0].text, "拟好");

    let mut b = a.new_session();
    assert_eq!(b.preedit(), Preedit::default());
    assert_eq!(type_keys(&mut b, "nihao").candidates[0].text, "你好");
    b.restore_frequencies(a.frequency_snapshot());
    assert_eq!(b.preedit().candidates[0].text, "拟好");
    b.adjust_frequency("拟好", -2);
    assert_eq!(b.preedit().candidates[0].text, "你好");
    assert_eq!(a.frequency_snapshot()["拟好"], 1);
    assert_eq!(b.frequency_snapshot()["拟好"], -1);
    commits(&mut b, Select(1), "拟好");
    assert!(b.frequency_snapshot().is_empty());
}

#[test]
fn unknown_phrases_never_auto_commit_even_with_a_learning_bonus() {
    let mut engine = session();
    engine.adjust_frequency("你好中国", 1000);
    let phrase = "nihaozhongguo";
    let list = type_keys(&mut engine, phrase);
    assert_eq!(list.candidates.len(), 2);
    assert!(list.candidates.iter().all(|c| c.entry.pinyin == "ni hao"));
    commits(&mut engine, Char(','), "nihaozhongguo，");
    assert!(engine.take_commit_info().is_none());
}

#[test]
fn exact_prefixes_rank_by_length_and_undo_one_word_at_a_time() {
    let mut engine = Engine::from_tsv(concat!(
        "ni\t你\t你\t100\nni hao\t你好\t你好\t90\nni hao ma\t你好吗\t你好嗎\t1\n",
        "ma ya\t玛雅\t瑪雅\t5\nma\t吗\t嗎\t60\nya\t呀\t呀\t50\n",
    ))
    .unwrap();
    let raw = "Ni'Hao’Ma'Ya'Ya";
    let list = type_keys(&mut engine, raw);
    let words: Vec<_> = list.candidates.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(words, ["你好吗", "你好", "你"]);
    let next = draft_step(&mut engine, Select(1), raw, "你好Ma'Ya'Ya", "Ma");
    assert_eq!(next.candidates[0].text, "玛雅");
    draft_step(&mut engine, Space, raw, "你好玛雅Ya", "Ya");
    draft_step(&mut engine, Backspace, raw, "你好Ma'Ya'Ya", "Ma");
    draft_step(&mut engine, Backspace, raw, raw, "Ni");
    draft_step(&mut engine, Space, raw, "你好吗Ya'Ya", "Ya");
    draft_step(&mut engine, Space, raw, "你好吗呀Ya", "Ya");
    commits(&mut engine, Space, "你好吗呀呀");
    assert_eq!(
        engine.take_commit_info().unwrap().new_word.unwrap().pinyin,
        "ni hao ma ya ya"
    );
}

#[test]
fn traditional_variants_have_distinct_candidates_and_continuations() {
    let mut engine = Engine::from_tsv(
        "fa\t发\t發\t10\nfa\t发\t髮\t10\nfa zhan\t发展\t發展\t10\nfa xing\t发型\t髮型\t10",
    )
    .unwrap();
    assert_eq!(type_keys(&mut engine, "fa").candidates.len(), 1);
    let traditional = engine.handle_key(ToggleScript).preedit;
    assert_eq!(traditional.candidates.len(), 2);
    assert_eq!(traditional.candidates[0].text, "發");
    assert_eq!(traditional.candidates[1].text, "髮");

    let next = commits(&mut engine, Select(1), "髮");
    assert_eq!(next.candidates.len(), 1);
    assert_eq!(next.candidates[0].text, "型");
}

#[test]
fn correction_and_fuzzy_pairs_refresh_the_unmodified_query() {
    let mut engine = session();
    assert!(type_keys(&mut engine, "nihoa").candidates.is_empty());
    let mut settings = engine.settings().clone();
    settings.match_options.correction = true;
    engine.set_settings(settings.clone());
    assert_eq!(engine.preedit().raw, "nihoa");
    assert_eq!(engine.preedit().candidates[0].entry.pinyin, "ni hao");
    assert_eq!(engine.corrected_spelling(0), Some("ni hao"));
    commits(&mut engine, Space, "你好");
    assert_eq!(engine.corrected_spelling(0), None);
    assert_eq!(type_keys(&mut engine, "nh").candidates[0].text, "你好");
    assert_eq!(engine.corrected_spelling(0), None);
    engine.handle_key(Escape);
    settings.match_options.correction = false;
    engine.set_settings(settings.clone());
    assert!(type_keys(&mut engine, "zongguo").candidates.is_empty());
    settings
        .match_options
        .fuzzy_pairs
        .push(("z".into(), "zh".into()));
    settings.match_options.correction = true;
    engine.set_settings(settings);
    assert_eq!(engine.corrected_spelling(0), None);
    commits(&mut engine, Space, "中国");
}

#[test]
fn traditional_and_chained_associations_commit_only_the_remainder() {
    let mut engine = session();
    type_keys(&mut engine, "zhongguo");
    let list = engine.handle_key(ToggleScript).preedit;
    assert_eq!(list.candidates[0].text, "中國");
    let next = commits(&mut engine, Space, "中國");
    assert!(next.raw.is_empty());
    assert_eq!(next.candidates[0].kind, CandidateKind::Association);
    assert_eq!(next.candidates[0].entry.simplified, "中国话");
    assert_eq!(next.candidates[0].text, "話");
    engine.handle_key(ToggleScript);
    commits(&mut engine, Char('1'), "话");
    engine.handle_key(ToggleScript);
    assert_eq!(commits(&mut engine, Select(0), "題"), Preedit::default());
    let saved = engine.frequency_snapshot();
    assert_eq!(saved["中国话"], 1);
    assert_eq!(saved["中国话题"], 1);
    assert!(!saved.contains_key("话"));
}

#[test]
fn new_input_and_symbols_dismiss_suggestions_without_selecting_them() {
    let mut engine = session();
    type_keys(&mut engine, "zhongguo");
    commits(&mut engine, Space, "中国");
    assert_eq!(type_keys(&mut engine, "nihao").raw, "nihao");
    commits(&mut engine, Char(','), "你好，");
    type_keys(&mut engine, "zhongguo");
    commits(&mut engine, Space, "中国");
    assert_eq!(
        commits(&mut engine, InsertSymbol("℃".into()), "℃"),
        Preedit::default()
    );
    assert!(!engine.frequency_snapshot().contains_key("中国话"));
}

#[test]
fn punctuation_follows_the_target_language_by_default() {
    let mut engine = session();
    engine.handle_key(ToggleLanguage);
    commits(&mut engine, Char('.'), ".");
    engine.handle_key(ToggleLanguage);
    commits(&mut engine, Char('.'), "。");
    engine.handle_key(TogglePunctuation);
    engine.handle_key(ToggleLanguage);
    commits(&mut engine, Char('.'), ".");
}

#[test]
fn language_and_punctuation_switch_independently() {
    let mut engine = session();
    let mut settings = engine.settings().clone();
    settings.punctuation_follows_language = false;
    engine.set_settings(settings);
    engine.handle_key(ToggleLanguage);
    for ch in ['A', 'y', '2', ' '] {
        let result = engine.handle_key(Char(ch));
        assert!(!result.handled);
        assert_eq!(result.commit, None);
        assert_eq!(result.preedit, Preedit::default());
    }
    commits(&mut engine, Char('.'), "。");
    engine.handle_key(TogglePunctuation);
    commits(&mut engine, Char('.'), ".");
    assert!(engine.settings().english);
    engine.handle_key(ToggleLanguage);
    type_keys(&mut engine, "ni'hao");
    commits(&mut engine, Char('!'), "你好!");
    engine.handle_key(TogglePunctuation);
    commits(&mut engine, Char('"'), "“");
    commits(&mut engine, Char('"'), "”");
    type_keys(&mut engine, "nihao");
    commits(&mut engine, InsertSymbol("→★".into()), "你好→★");
}

#[test]
fn editing_cancellation_and_raw_commit_do_not_learn() {
    let mut engine = session();
    type_keys(&mut engine, "nihaox");
    assert_eq!(engine.handle_key(Backspace).preedit.raw, "nihao");
    commits(&mut engine, Enter, "nihao");
    type_keys(&mut engine, "zzz");
    commits(&mut engine, Space, "zzz");
    type_keys(&mut engine, "Ni");
    commits(&mut engine, ToggleLanguage, "Ni");
    engine.handle_key(ToggleLanguage);
    type_keys(&mut engine, "nihao");
    assert_eq!(engine.handle_key(Escape).preedit, Preedit::default());
    assert!(!engine.handle_key(Backspace).handled);
    assert!(engine.frequency_snapshot().is_empty());
}

#[test]
fn manual_weights_survive_disabled_learning_and_saturate() {
    let mut engine = session();
    let mut settings = engine.settings().clone();
    settings.learning = false;
    settings.associations = false;
    settings.candidate_limit = 1;
    engine.set_settings(settings);
    engine.adjust_frequency("拟好", i32::MAX);
    engine.adjust_frequency("拟好", 1);
    assert_eq!(engine.frequency_snapshot()["拟好"], i32::MAX);
    assert_eq!(type_keys(&mut engine, "nihao").candidates.len(), 1);
    commits(&mut engine, Space, "拟好");
    type_keys(&mut engine, "zhongguo");
    assert_eq!(commits(&mut engine, Space, "中国"), Preedit::default());
    assert_eq!(engine.frequency_snapshot().len(), 1);
}

#[test]
fn tsv_handles_bom_crlf_and_reports_malformed_rows() {
    let mut engine = Engine::from_tsv("\u{feff}han yu\t汉语\t漢語\t95\r\n").unwrap();
    type_keys(&mut engine, "hanyu");
    engine.handle_key(ToggleScript);
    commits(&mut engine, Space, "漢語");
    for row in [
        "a\t啊\t啊",
        "a\t\t啊\t10",
        "a\t啊\t啊\tx",
        "a\t啊\t啊\t1\t2",
    ] {
        let error = Engine::from_tsv(&format!("\n{row}")).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("line 2"));
    }
}

#[test]
fn bundled_lexicon_works_offline() {
    let mut engine = Engine::load_default().unwrap();
    type_keys(&mut engine, "nihao");
    commits(&mut engine, Space, "你好");
}

#[test]
fn account_word_and_bundled_word_share_one_candidate_list() {
    let mut engine = Engine::load_with_entries(vec![Entry {
        pinyin: "ni hao".into(),
        simplified: "拟号".into(),
        traditional: "擬號".into(),
        weight: 110,
    }])
    .unwrap();
    let list = type_keys(&mut engine, "nihao");
    assert_eq!(list.candidates[0].text, "拟号");
    assert_eq!(list.candidates[1].text, "你好");
}

#[test]
fn observes_drafted_words_once_and_reports_learning_independently() {
    let mut engine = syllable_session();
    for learning in [true, false] {
        let mut settings = engine.settings().clone();
        settings.learning = learning;
        engine.set_settings(settings);
        type_keys(&mut engine, "hongse");
        draft_step(&mut engine, Select(2), "hongse", "洪se", "se");
        assert!(engine.take_commit_info().is_none());
        commits(&mut engine, Space, "洪色");
        let info = engine.take_commit_info().unwrap();
        let word = info.new_word.unwrap();
        assert_eq!(word.pinyin, "hong se");
        assert_eq!(word.simplified, "洪色");
        assert_eq!(info.learned_word.as_deref(), learning.then_some("洪色"));
        assert!(engine.take_commit_info().is_none());
        assert_eq!(engine.frequency_snapshot()["洪色"], 1);
    }
}

#[test]
fn ordinary_commits_do_not_observe_new_words() {
    let mut engine = session();
    type_keys(&mut engine, "zhongguo");
    commits(&mut engine, Space, "中国");
    let known = engine.take_commit_info().unwrap();
    assert_eq!(known.new_word, None);
    assert_eq!(known.learned_word.as_deref(), Some("中国"));

    commits(&mut engine, Char('1'), "话");
    let association = engine.take_commit_info().unwrap();
    assert_eq!(association.new_word, None);
    assert_eq!(association.learned_word.as_deref(), Some("中国话"));

    commits(&mut engine, InsertSymbol("℃".into()), "℃");
    assert!(engine.take_commit_info().is_none());
    type_keys(&mut engine, "nihaozhongguo");
    commits(&mut engine, Enter, "nihaozhongguo");
    assert!(engine.take_commit_info().is_none());
    type_keys(&mut engine, "zzz");
    commits(&mut engine, Char(','), "zzz，");
    assert!(engine.take_commit_info().is_none());
}

#[test]
fn confirmed_words_rank_after_reload_and_account_weights_can_lower_defaults() {
    let mut engine = Engine::load_default().unwrap();
    type_keys(&mut engine, "nihaozhongguo");
    for ch in ["你", "好", "中", "国"] {
        let index = engine.preedit().candidates.iter().position(|c| c.text == ch).unwrap();
        let result = engine.handle_key(Select(index));
        assert_eq!(result.commit.as_deref(), (ch == "国").then_some("你好中国"));
    }
    let observed = engine.take_commit_info().unwrap().new_word.unwrap();
    let alternate = Entry {
        simplified: "拟好中国".into(),
        traditional: "擬好中國".into(),
        weight: 50,
        ..observed.clone()
    };
    let competitor = Entry {
        pinyin: "ni hao".into(),
        simplified: "拟好".into(),
        traditional: "擬好".into(),
        weight: 50,
    };
    let mut reloaded = Engine::load_with_entries(vec![
        Entry {
            weight: 70,
            ..observed
        },
        alternate,
        competitor,
        Entry {
            pinyin: "NI   HAO".into(),
            simplified: "你好".into(),
            traditional: "你好".into(),
            weight: 10,
        },
    ])
    .unwrap();
    reloaded.restore_frequencies(engine.frequency_snapshot());
    let list = type_keys(&mut reloaded, "nihaozhongguo");
    assert_eq!(list.candidates[0].text, "你好中国");
    assert_eq!(list.candidates[0].entry.weight, 70);
    assert_eq!(list.candidates[1].text, "拟好中国");
    commits(&mut reloaded, Space, "你好中国");
    assert!(reloaded.take_commit_info().unwrap().new_word.is_none());

    let list = type_keys(&mut reloaded, "nihao");
    assert_eq!(list.candidates[0].text, "拟好");
    assert_eq!(list.candidates[1].entry.weight, 10);
    reloaded.adjust_frequency("你好", 41);
    assert_eq!(reloaded.preedit().candidates[0].text, "你好");
    reloaded.adjust_frequency("你好", -41);
    assert_eq!(reloaded.preedit().candidates[0].text, "拟好");
}

#[test]
fn rare_mode_edits_component_pinyin_and_commits_only_the_selected_character() {
    let mut engine = session();
    let ordinary = type_keys(&mut engine, "nihao");
    assert_eq!(engine.handle_key(ToggleRareCharacter).preedit, ordinary);
    assert!(!engine.rare_active());
    engine.handle_key(Escape);

    let entered = engine.handle_key(ToggleRareCharacter);
    assert!(entered.handled && engine.rare_active());
    assert_eq!(entered.preedit, Preedit::default());
    type_keys(&mut engine, "shui'shui");
    let separator = engine.handle_key(Space);
    assert_eq!(separator.commit, None);
    assert_eq!(separator.preedit.raw, "shui'shui ");
    let results = type_keys(&mut engine, "shuix");
    assert!(results.candidates.is_empty());
    let edited = engine.handle_key(Backspace);
    assert_eq!(edited.preedit.raw, "shui'shui shui");
    let first = &edited.preedit.candidates[0];
    assert_eq!(first.kind, CandidateKind::RareCharacter);
    assert_eq!(first.text, "淼");
    assert_eq!(first.entry.pinyin, "miao");
    assert!(edited
        .preedit
        .candidates
        .iter()
        .all(|c| c.text.chars().count() == 1));
    assert_eq!(engine.handle_key(Enter).commit, None);
    assert_eq!(engine.handle_key(Select(99)).preedit, edited.preedit);
    assert_eq!(commits(&mut engine, Char('1'), "淼"), Preedit::default());
    assert!(!engine.rare_active());
    assert!(engine.take_commit_info().is_none());
    assert!(engine.frequency_snapshot().is_empty());

    engine.handle_key(ToggleRareCharacter);
    type_keys(&mut engine, "jin jin jin");
    commits(&mut engine, Select(0), "鑫");
    assert!(!engine.rare_active());
}

#[test]
fn rare_mode_escape_exits_with_or_without_a_query() {
    let mut engine = session();
    for query in ["", "shui shui shui"] {
        engine.handle_key(ToggleRareCharacter);
        type_keys(&mut engine, query);
        assert!(engine.rare_active());
        let cancelled = engine.handle_key(Escape);
        assert!(cancelled.handled);
        assert_eq!(cancelled.commit, None);
        assert_eq!(cancelled.preedit, Preedit::default());
        assert!(!engine.rare_active());
    }
    type_keys(&mut engine, "nihao");
    commits(&mut engine, Space, "你好");
}
