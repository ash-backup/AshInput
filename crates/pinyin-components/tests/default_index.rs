use pinyin_components::{RareCandidate, RareIndex};
use std::collections::HashSet;
use std::sync::OnceLock;

fn index() -> &'static RareIndex {
    static INDEX: OnceLock<RareIndex> = OnceLock::new();
    INDEX.get_or_init(|| RareIndex::load_default().expect("shipped data should load offline"))
}

fn candidate(character: char, pinyin: &str) -> RareCandidate {
    RareCandidate {
        character,
        pinyin: pinyin.to_owned(),
    }
}

#[test]
fn searches_ordered_repeated_components() {
    assert_eq!(index().search("shuishuishui", 1), [candidate('淼', "miao")]);
    assert_eq!(index().search("jin'jin'jin", 1), [candidate('鑫', "xin")]);
    assert_eq!(index().search("shuishui", 10), [candidate('沝', "zhui")]);
    assert_eq!(
        index().search("shuishuishuishui", 10),
        [candidate('㵘', "man")]
    );
}

#[test]
fn maintains_syllable_boundaries_in_mixed_input() {
    let expected = index().search("shuishuishui", 10);
    for query in [" shui  shui shui ", "SHUI’shuishui", "shui' shui shui"] {
        assert_eq!(index().search(query, 10), expected, "{query}");
    }
    assert_eq!(
        index().search("qian", 10),
        [candidate('凹', "ao"), candidate('氨', "an")]
    );
    assert_eq!(index().search("qi'an", 10), [candidate('氨', "an")]);
    assert_eq!(index().search("nü nü", 1), [candidate('奻', "nuan")]);
}

#[test]
fn expands_nested_components_without_reordering_them() {
    let expected = candidate('燊', "shen");
    assert!(index().search("yan mu", 10).contains(&expected));
    assert!(index().search("huo huo huo mu", 10).contains(&expected));
    assert!(!index().search("mu huo huo huo", 20).contains(&expected));
}

#[test]
fn limits_results_in_stable_order() {
    let all = index().search("shuishuishui", usize::MAX);
    assert_eq!(
        all,
        [
            candidate('淼', "miao"),
            candidate('㴇', "she"),
            candidate('渁', "yuan")
        ]
    );
    assert_eq!(index().search("shui shui shui", 2), all[..2]);
    assert!(index().search("shuishuishui", 0).is_empty());

    let many = index().search("jinjin", usize::MAX);
    assert!(many.len() > 2);
    let unique = many
        .iter()
        .map(|entry| entry.character)
        .collect::<HashSet<_>>();
    assert_eq!(unique.len(), many.len());
    assert_eq!(index().search("jinjin", 2), many[..2]);
}

#[test]
fn returns_no_candidates_for_unknown_or_invalid_input() {
    for query in [
        "", "   ", "zzzzzzz", "淼", "shui3", "'shui", "shui'", "jin''jin",
    ] {
        assert!(index().search(query, 10).is_empty(), "{query}");
    }
}
