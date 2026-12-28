use pinyin_engine::{Engine, Entry, KeyEvent, Preedit};

fn type_pinyin(engine: &mut Engine, pinyin: &str) -> Preedit {
    for letter in pinyin.chars().filter(|&letter| letter != ' ') {
        assert!(engine.handle_key(KeyEvent::Char(letter)).handled);
    }
    engine.preedit()
}

#[test]
fn fresh_account_ranks_common_words_and_matches_whole_phrases() {
    let bundled = Engine::load_default().unwrap();
    for (pinyin, word) in [
        ("shi", "是"),
        ("de", "的"),
        ("ni", "你"),
        ("wo", "我"),
        ("hen duo", "很多"),
        ("wo men", "我们"),
        ("wei shen me", "为什么"),
        ("yue lai yue", "越来越"),
    ] {
        let mut session = bundled.new_session();
        let preedit = type_pinyin(&mut session, pinyin);
        assert_eq!(preedit.candidates[0].text, word, "{pinyin}");
        assert_eq!(preedit.candidates[0].entry.pinyin, pinyin);
        assert!(session.frequency_snapshot().is_empty());
        let result = session.handle_key(KeyEvent::Space);
        assert_eq!(result.commit.as_deref(), Some(word));
        assert!(session.take_commit_info().unwrap().new_word.is_none());
    }

    let mut traditional = bundled.new_session();
    traditional.handle_key(KeyEvent::ToggleScript);
    assert_eq!(
        type_pinyin(&mut traditional, "shi").candidates[0].text,
        "是"
    );
    traditional.handle_key(KeyEvent::Escape);
    assert_eq!(
        type_pinyin(&mut traditional, "chang shi jian").candidates[0].text,
        "長時間"
    );
}

#[test]
fn bundled_lexicon_keeps_whole_phrases_and_ambiguous_splits_selectable() {
    let mut engine = Engine::load_default().unwrap();
    let mut settings = engine.settings().clone();
    settings.candidate_limit = usize::MAX;
    settings.match_options.correction = true;
    engine.set_settings(settings);

    let hongse = type_pinyin(&mut engine, "hongse");
    assert_eq!(hongse.candidates[0].text, "红色");
    let hong = hongse.candidates.iter().position(|c| c.text == "红").unwrap();
    let correction = (0..hongse.candidates.len())
        .find(|&index| engine.corrected_spelling(index).is_some())
        .unwrap();
    assert!(hong < correction);
    let partial = engine.handle_key(KeyEvent::Select(hong));
    assert_eq!(partial.commit, None);
    assert_eq!(partial.preedit.display_text(), "红se");
    assert!(engine.take_commit_info().is_none());
    let se = partial.preedit.candidates.iter().position(|c| c.text == "色").unwrap();
    let commit = engine.handle_key(KeyEvent::Select(se));
    assert_eq!(commit.commit.as_deref(), Some("红色"));
    assert_eq!(engine.frequency_snapshot()["红色"], 1);
    assert_eq!(engine.frequency_snapshot().len(), 1);

    let liang = type_pinyin(&mut engine, "liang");
    assert_eq!(liang.candidates[0].entry.pinyin, "liang");
    let li = liang.candidates.iter().position(|c| c.entry.pinyin == "li").unwrap();
    assert!(li > 0);
    let partial = engine.handle_key(KeyEvent::Select(li));
    let active = partial.preedit.syllable.as_ref().unwrap().active.clone();
    assert_eq!(partial.commit, None);
    assert_eq!(&partial.preedit.display_text()[active], "ang");
}

#[test]
fn learned_and_personal_weights_still_apply_to_bundled_homophones() {
    let mut account = Engine::load_with_entries(vec![Entry {
        pinyin: "SHI".into(),
        simplified: "时".into(),
        traditional: "時".into(),
        weight: 48,
    }])
    .unwrap();
    let preedit = type_pinyin(&mut account, "shi");
    let personal = preedit
        .candidates
        .iter()
        .position(|item| item.text == "时")
        .unwrap();
    assert_eq!(preedit.candidates[personal].entry.weight, 48);
    for _ in 0..4 {
        let preedit = account.preedit();
        let index = preedit
            .candidates
            .iter()
            .position(|item| item.text == "时")
            .unwrap();
        assert_eq!(
            account
                .handle_key(KeyEvent::Select(index))
                .commit
                .as_deref(),
            Some("时")
        );
        type_pinyin(&mut account, "shi");
    }
    assert_eq!(account.frequency_snapshot()["时"], 4);
    assert_eq!(account.preedit().candidates[0].text, "时");
    assert_eq!(
        type_pinyin(&mut account.new_session(), "shi").candidates[0].text,
        "是"
    );
}

#[test]
#[ignore = "manual before/after lexicon report"]
fn compare_default_lexicon() {
    use std::{fs, time::Instant};

    const SAMPLES: &[(&str, &str)] = &[
        ("shi", "是"),
        ("de", "的"),
        ("ni", "你"),
        ("wo", "我"),
        ("le", "了"),
        ("hao", "好"),
        ("you", "有"),
        ("yi", "一"),
        ("hen duo", "很多"),
        ("hen mang", "很忙"),
        ("hen zhong yao", "很重要"),
        ("chang shi jian", "长时间"),
        ("dian dong qi che", "电动汽车"),
        ("wo men", "我们"),
        ("wei shen me", "为什么"),
        ("mei guan xi", "没关系"),
        ("yue lai yue", "越来越"),
        ("shu ru fa", "输入法"),
    ];
    let before = fs::read_to_string(std::env::var_os("PINYIN_LEXICON_BASELINE").unwrap()).unwrap();
    let after = include_str!("../../../data/lexicon.tsv");
    let mut samples = [Vec::new(), Vec::new()];
    for _ in 0..12 {
        for (timings, tsv) in samples.iter_mut().zip([before.as_str(), after]) {
            let start = Instant::now();
            let engine = Engine::from_tsv(tsv).unwrap();
            timings.push(start.elapsed().as_secs_f64() * 1000.0);
            drop(engine);
        }
    }
    for ((label, tsv), mut timings) in [("before", before.as_str()), ("after", after)]
        .into_iter()
        .zip(samples)
    {
        timings.drain(..2);
        timings.sort_by(f64::total_cmp);
        let median = (timings[4] + timings[5]) / 2.0;
        println!(
            "{label}: rows={} bytes={} load_ms_min={:.2} median={median:.2} max={:.2}",
            tsv.lines().count(),
            tsv.len(),
            timings[0],
            timings[9]
        );
        let engine = Engine::from_tsv(tsv).unwrap();
        for &(pinyin, word) in SAMPLES {
            let direct = tsv.lines().any(|line| {
                let mut fields = line.split('\t');
                fields.next() == Some(pinyin) && fields.next() == Some(word)
            });
            let mut session = engine.new_session();
            let preedit = type_pinyin(&mut session, pinyin);
            let rank = preedit
                .candidates
                .iter()
                .position(|item| item.text == word)
                .map(|i| i + 1);
            let first = preedit
                .candidates
                .first()
                .map_or("", |item| item.text.as_str());
            println!("{pinyin}: {word} direct={direct} rank={rank:?} first={first}");
        }
    }
}
