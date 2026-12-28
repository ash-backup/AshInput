use pinyin_matcher::{Entry, MatchOptions, Matcher};

fn entry(py: &str, simplified: &str, traditional: &str, weight: i32) -> Entry {
    Entry {
        pinyin: py.into(),
        simplified: simplified.into(),
        traditional: traditional.into(),
        weight,
    }
}

fn lexicon() -> Vec<Entry> {
    vec![
        entry("ni hao", "你好", "你好", 80),
        entry("ni hao", "拟好", "擬好", 12),
        entry("zhong guo", "中国", "中國", 90),
        entry("zhong guo ren", "中国人", "中國人", 50),
        entry("zhong guo hua", "中国话", "中國話", 30),
        entry("lü", "绿", "綠", 20),
    ]
}

fn lookup(m: &Matcher, raw: &str) -> Vec<Entry> {
    m.search(raw, &MatchOptions::default(), 10, |_| 0)
}

#[test]
fn full_initials_mixed_and_normalization() {
    let m = Matcher::new(lexicon());
    let expected = vec![
        entry("ni hao", "你好", "你好", 80),
        entry("ni hao", "拟好", "擬好", 12),
    ];
    for raw in ["nihao", "ni'hao", "NI’HAO", "niha o", "nh", "nih", "nhao"] {
        assert_eq!(lookup(&m, raw), expected, "{raw}");
    }
    for raw in ["zg", "zhg", "zguo", "zhongg", "zhongguo"] {
        assert_eq!(lookup(&m, raw), [entry("zhong guo", "中国", "中國", 90)]);
    }
    for raw in ["LV", "LÜ", "lü"] {
        assert_eq!(lookup(&m, raw), [entry("lv", "绿", "綠", 20)]);
    }
}

#[test]
fn apostrophe_blocks_crossing_but_preserves_alternative_segmentations() {
    let m = Matcher::new(vec![
        entry("xian", "先", "先", 50),
        entry("xi an", "西安", "西安", 30),
    ]);
    assert_eq!(lookup(&m, "xian").len(), 2);
    assert_eq!(lookup(&m, "xi'an"), [entry("xi an", "西安", "西安", 30)]);
    assert!(lookup(&m, "xia'n").is_empty());
}

#[test]
fn fuzzy_pairs_are_symmetric_and_opt_in() {
    let m = Matcher::new(vec![
        entry("zhong guo", "中国", "中國", 100),
        entry("lan", "蓝", "藍", 20),
        entry("lang", "狼", "狼", 90),
    ]);
    let opts = MatchOptions {
        fuzzy_pairs: vec![("z".into(), "zh".into()), ("ang".into(), "an".into())],
        ..MatchOptions::default()
    };
    assert!(lookup(&m, "zongguo").is_empty());
    assert_eq!(m.search("zongguo", &opts, 1, |_| 0)[0].simplified, "中国");
    assert_eq!(lookup(&m, "lan").len(), 1);
    let lan = m.search("lan", &opts, 2, |_| 0);
    assert_eq!(lan[0].simplified, "蓝");
    assert_eq!(lan[1].simplified, "狼");
    assert_eq!(m.search("lang", &opts, 2, |_| 0)[1].simplified, "蓝");
}

#[test]
fn correction_is_a_single_real_edit_across_the_query() {
    let m = Matcher::new(lexicon());
    let opts = MatchOptions {
        correction: true,
        ..MatchOptions::default()
    };
    for raw in ["nihaoo", "niho", "nihap", "nihoa"] {
        assert!(lookup(&m, raw).is_empty(), "{raw}");
        assert_eq!(
            m.search(raw, &opts, 1, |_| 0)[0].simplified,
            "你好",
            "{raw}"
        );
    }
    for raw in ["nihaooo", "niihaoo"] {
        assert!(m.search(raw, &opts, 10, |_| 0).is_empty(), "{raw}");
    }
}

#[test]
fn correction_preserves_onset_edits_after_an_apostrophe() {
    let m = Matcher::new(vec![entry("ni za", "拟杂", "擬雜", 10)]);
    let options = MatchOptions {
        correction: true,
        ..MatchOptions::default()
    };
    for raw in ["ni'xza", "ni'a", "ni'xa", "ni'az"] {
        let hits = m.search_matches_for_script(raw, &options, 1, false, |_| 0);
        assert_eq!(hits.len(), 1, "{raw}");
        assert_eq!(hits[0].entry.simplified, "拟杂", "{raw}");
        assert!(hits[0].corrected, "{raw}");
    }
    assert!(m.search("ni'x'za", &options, 1, |_| 0).is_empty());
}

#[test]
fn combines_multiple_words_and_prefers_whole_entries() {
    let mut entries = vec![
        entry("wo", "我", "我", 10),
        entry("ai", "爱", "愛", 20),
        entry("zhong guo", "中国", "中國", 30),
    ];
    let m = Matcher::new(entries.clone());
    let full = entry("wo ai zhong guo", "我爱中国", "我愛中國", 60);
    assert_eq!(lookup(&m, "woaizhongguo"), [full.clone()]);
    assert_eq!(lookup(&m, "wo'ai'zg"), [full]);
    let opts = MatchOptions {
        correction: true,
        ..MatchOptions::default()
    };
    assert_eq!(m.search("woo'ai", &opts, 1, |_| 0)[0].simplified, "我爱");
    assert!(m.search("woo'aii", &opts, 10, |_| 0).is_empty());
    entries.push(entry("wo ai zhong guo", "我爱中国", "我愛中國", 1));
    assert_eq!(lookup(&Matcher::new(entries), "woaizhongguo")[0].weight, 1);
}

#[test]
fn bonus_reorders_without_changing_weights_or_overflowing() {
    let m = Matcher::new(lexicon());
    let hits = m.search("nihao", &MatchOptions::default(), 1, |e| {
        if e.simplified == "拟好" {
            i32::MAX
        } else {
            0
        }
    });
    assert_eq!(hits, [entry("ni hao", "拟好", "擬好", 12)]);
    assert_eq!(lookup(&m, "nihao")[0].simplified, "你好");
}

#[test]
fn associations_return_full_strict_extensions_by_weight() {
    let m = Matcher::new(lexicon());
    assert_eq!(
        m.associations("中国", 1),
        [entry("zhong guo ren", "中国人", "中國人", 50)]
    );
    assert_eq!(m.associations("中国", 10).len(), 2);
    assert!(m.associations("国", 10).is_empty());
    assert!(m.associations("", 10).is_empty());
    assert!(m.associations("中国", 0).is_empty());
}

#[test]
fn ties_and_duplicates_are_stable_even_when_reindexed() {
    let mut rows = vec![
        entry("shi", "时", "時", 10),
        entry("shi", "十", "十", 10),
        entry("shi", "时", "時", 5),
        entry("shi jian", "时间", "時間", 10),
        entry("shi qi", "时期", "時期", 10),
    ];
    let a = Matcher::new(rows.clone());
    rows.reverse();
    let b = Matcher::new(rows);
    let hits = lookup(&a, "shi");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].simplified, "十");
    assert_eq!(hits[1].weight, 10);
    assert_eq!(hits, lookup(&b, "shi"));
    assert_eq!(a.associations("时", 2), b.associations("时", 2));
}

#[test]
fn invalid_and_overlong_inputs_are_bounded() {
    let m = Matcher::new(vec![entry("a", "啊", "啊", 1), entry("aa", "阿", "阿", 2)]);
    for raw in ["", "  ' ", "a8", "汉", "ü:"] {
        assert!(lookup(&m, raw).is_empty());
    }
    assert!(m.search("a", &MatchOptions::default(), 0, |_| 0).is_empty());
    assert!(lookup(&m, &"a".repeat(65)).is_empty());
    assert_eq!(lookup(&m, &"a".repeat(64))[0].simplified, "阿".repeat(32));
}

#[test]
fn composition_ranks_whole_then_first_syllable_then_correction() {
    let m = Matcher::new(vec![
        entry("hong se", "红色", "紅色", 1),
        entry("hong", "红", "紅", 100),
        entry("se", "色", "色", 10),
        entry("hong she", "红社", "紅社", 1000),
    ]);
    let options = MatchOptions {
        correction: true,
        ..MatchOptions::default()
    };
    let raw = "hongse";
    let result = m.composition_matches_for_script(raw, &options, 3, false, |_| 0);
    assert_eq!(result.preferred_ends, [4, 6]);
    assert_eq!(result.matches.len(), 3);
    assert_eq!(result.matches[0].entry.simplified, "红色");
    assert_eq!(result.matches[0].consumed, raw.len());
    assert!(!result.matches[0].corrected);
    let prefix = &result.matches[1];
    assert_eq!(prefix.entry.simplified, "红");
    assert!(!prefix.corrected);
    assert_eq!(&raw[prefix.consumed..], "se");
    assert_eq!(prefix.syllable_ends, [4, 6]);
    assert_eq!(result.matches[2].entry.simplified, "红社");
    assert!(result.matches[2].corrected);
    assert_eq!(lookup(&m, raw)[0].simplified, "红色");
    assert_eq!(lookup(&m, raw).len(), 1);
}

#[test]
fn composition_prefers_complete_syllable_but_keeps_alternative_split() {
    let m = Matcher::new(vec![
        entry("liang", "两", "兩", 1),
        entry("li ang", "里昂", "里昂", 100),
        entry("li", "里", "里", 30),
        entry("ang", "昂", "昂", 20),
    ]);
    let options = MatchOptions::default();
    let result = m.composition_matches_for_script("liang", &options, 10, false, |_| 0);
    assert_eq!(result.preferred_ends, [5]);
    assert_eq!(result.matches[0].entry.simplified, "两");
    assert_eq!(result.matches[1].entry.simplified, "里昂");
    assert_eq!(result.matches[1].syllable_ends, [2, 5]);
    assert_eq!(result.matches[2].entry.simplified, "里");
    assert_eq!(result.matches[2].consumed, 2);
    assert_eq!(result.matches[2].syllable_ends, [2, 5]);

    let mixed = m.composition_matches_by_frequency("liang", &options, 1, false, |_| 0);
    assert_eq!(mixed.matches[0].entry.simplified, "里昂");
    assert!(mixed.matches[0].exact);
    assert_eq!(mixed.matches[0].frequency_score, 100);

    let raw = "LI'ANG";
    let explicit = m.composition_matches_for_script(raw, &options, 10, false, |_| 0);
    assert_eq!(explicit.preferred_ends, [3, 6]);
    assert_eq!(explicit.matches.len(), 2);
    assert_eq!(explicit.matches[0].entry.simplified, "里昂");
    assert_eq!(&raw[explicit.matches[1].consumed..], "ANG");
    assert!(m
        .single_syllable_matches_for_script(raw, &options, 10, false, |_| 0)
        .is_empty());
}

#[test]
fn composition_uses_original_utf8_ranges_for_fuzzy_and_corrected_spelling() {
    let m = Matcher::new(vec![
        entry("lü se", "绿色", "綠色", 100),
        entry("lü", "绿", "綠", 10),
        entry("se", "色", "色", 10),
    ]);
    let options = MatchOptions {
        fuzzy_pairs: vec![("l".into(), "n".into())],
        correction: true,
    };
    let raw = "NÜ’SEE";
    let result = m.composition_matches_for_script(raw, &options, 10, true, |_| 0);
    assert_eq!(result.preferred_ends, [6, 9]);
    let word = result
        .matches
        .iter()
        .find(|hit| hit.entry.text(true) == "綠色")
        .unwrap();
    assert!(word.corrected);
    assert_eq!(word.consumed, raw.len());
    assert_eq!(word.syllable_ends, [6, 9]);
    let prefix = &result.matches[0];
    assert_eq!(prefix.entry.text(true), "綠");
    assert!(!prefix.corrected);
    assert_eq!(&raw[..prefix.consumed], "NÜ’");
    assert_eq!(&raw[prefix.consumed..], "SEE");
    assert_eq!(prefix.syllable_ends, [6, 9]);
    assert!(m
        .composition_matches_for_script("LÜX’SEE", &options, 10, false, |_| 0)
        .matches
        .is_empty());
}

#[test]
fn composition_falls_back_to_a_legal_segmentation_and_synthesizes_words() {
    let options = MatchOptions::default();
    let m = Matcher::new(vec![
        entry("wo", "我", "我", 10),
        entry("ai", "爱", "愛", 20),
        entry("zhong guo", "中国", "中國", 30),
    ]);
    let result = m.composition_matches_for_script("woaizhongguo", &options, 2, true, |_| 0);
    assert_eq!(result.preferred_ends, [2, 4, 9, 12]);
    assert_eq!(result.matches[0].entry.text(true), "我愛中國");
    assert_eq!(result.matches[0].consumed, 12);
    assert_eq!(result.matches[1].entry.text(true), "我");
    assert_eq!(result.matches[1].syllable_ends, result.preferred_ends);

    let result = m.composition_matches_for_script("wo'guo", &options, 3, false, |_| 0);
    assert_eq!(result.preferred_ends, [3, 6]);
    assert_eq!(result.matches.len(), 1);
    assert_eq!(result.matches[0].syllable_ends, [3, 6]);
    let result = m.composition_matches_for_script("wo'x", &options, 3, false, |_| 0);
    assert!(result.preferred_ends.is_empty());
    assert!(result.matches.is_empty());

    let result = m.composition_matches_for_script("woai", &options, 0, false, |_| 0);
    assert_eq!(result.preferred_ends, [2, 4]);
    assert!(result.matches.is_empty());
}

#[test]
fn character_matches_filter_before_ranking_and_deduplicate_by_script() {
    let m = Matcher::new(vec![
        entry("lan", "篮", "藍", 20),
        entry("lan", "蓝", "藍", 10),
        entry("lan", "𰻞", "", 5),
        entry("lan", "A", "A", 1000),
        entry("lan", "蓝色", "藍色", 1000),
        entry("lang", "狼", "狼", 1000),
        entry("gan", "干", "乾", 1000),
        entry("l an", "兰", "蘭", 1000),
    ]);
    let options = MatchOptions {
        fuzzy_pairs: vec![("an".into(), "ang".into())],
        correction: true,
    };
    assert!(m.has_single_syllable_match("LAN", &options, true));
    assert!(!m.has_single_syllable_match("LAN'LAN", &options, false));
    let bonus = |e: &Entry| if e.simplified == "蓝" { 20 } else { 0 };
    let simplified = m.single_syllable_matches_for_script("LAN", &options, 3, false, bonus);
    let words: Vec<_> = simplified.iter().map(|hit| hit.entry.text(false)).collect();
    assert_eq!(words, ["蓝", "篮", "𰻞"]);

    let traditional = m.single_syllable_matches_for_script("LAN", &options, 4, true, bonus);
    let words: Vec<_> = traditional.iter().map(|hit| hit.entry.text(true)).collect();
    assert_eq!(words, ["藍", "𰻞", "狼", "乾"]);
    assert_eq!(traditional[0].entry.simplified, "蓝");
    assert!(!traditional[2].corrected);
    assert!(traditional[3].corrected);

    let composition = m.composition_matches_for_script("LAN", &options, 8, true, bonus);
    assert_eq!(
        composition
            .matches
            .iter()
            .filter(|hit| hit.entry.text(true) == "藍")
            .count(),
        1
    );
    assert_eq!(composition.preferred_ends, [3]);
}

#[test]
fn ranking_fills_the_limit_past_duplicate_script_forms() {
    let m = Matcher::new(vec![
        entry("jia", "佳", "甲", 91),
        entry("jia", "家", "甲", 92),
        entry("jia", "假", "甲", 93),
        entry("jia", "价", "甲", 94),
        entry("jia", "夹", "甲", 95),
        entry("jia", "贾", "賈", 10),
        entry("jia", "嘉", "嘉", 5),
    ]);
    let hits = m.search_for_script("jia", &MatchOptions::default(), 2, true, |_| 0);
    assert_eq!(
        hits,
        [entry("jia", "夹", "甲", 95), entry("jia", "贾", "賈", 10)]
    );
}
