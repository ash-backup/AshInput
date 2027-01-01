use crate::{Candidate, CandidateKind, Entry};
use std::collections::HashMap;
use std::sync::OnceLock;

const MIN_CORRECTION_LENGTH: usize = 3;
const MAX_CORRECTION_LENGTH: usize = 32;
const MAX_CORRECTIONS: usize = 3;

#[derive(Clone, Copy)]
pub(crate) struct EnglishWord {
    pub(crate) text: &'static str,
    pub(crate) weight: i32,
}

impl EnglishWord {
    pub(crate) fn candidate(self) -> Candidate {
        Candidate {
            text: self.text.to_owned(),
            entry: Entry {
                pinyin: String::new(),
                simplified: self.text.to_owned(),
                traditional: self.text.to_owned(),
                weight: self.weight,
            },
            kind: CandidateKind::English,
        }
    }
}

pub(crate) struct EnglishLexicon {
    words: Vec<EnglishWord>,
    ranks: HashMap<&'static [u8], usize>,
}

impl EnglishLexicon {
    pub(crate) fn bundled() -> &'static Self {
        static LEXICON: OnceLock<EnglishLexicon> = OnceLock::new();
        LEXICON.get_or_init(|| Self::new(include_str!("../../../data/english/words.tsv")))
    }

    fn new(tsv: &'static str) -> Self {
        let words: Vec<_> = tsv
            .lines()
            .map(|line| {
                let (text, weight) = line.split_once('\t').expect("English word and weight");
                EnglishWord {
                    text,
                    weight: weight.parse().expect("English word frequency weight"),
                }
            })
            .collect();
        let ranks = words
            .iter()
            .enumerate()
            .map(|(rank, word)| (word.text.as_bytes(), rank))
            .collect();
        Self { words, ranks }
    }

    pub(crate) fn exact(&self, raw: &str) -> Option<EnglishWord> {
        let spelling = raw.as_bytes().to_ascii_lowercase();
        self.ranks
            .get(spelling.as_slice())
            .map(|&rank| self.words[rank])
    }

    pub(crate) fn corrections(&self, raw: &str, limit: usize) -> Vec<EnglishWord> {
        if limit == 0
            || !(MIN_CORRECTION_LENGTH..=MAX_CORRECTION_LENGTH).contains(&raw.len())
            || !raw.bytes().all(|letter| letter.is_ascii_alphabetic())
        {
            return Vec::new();
        }
        let mut spelling = raw.as_bytes().to_ascii_lowercase();

        // Generate the one-edit neighborhood instead of scanning the word list.
        let mut matches = Vec::new();
        let mut check = |spelling: &[u8]| matches.extend(self.ranks.get(spelling).copied());
        let len = spelling.len();
        for index in 0..len {
            let original = spelling.remove(index);
            check(&spelling);
            spelling.insert(index, original);

            for letter in b'a'..=b'z' {
                if letter != original {
                    spelling[index] = letter;
                    check(&spelling);
                }
            }
            spelling[index] = original;

            if index + 1 < len && spelling[index] != spelling[index + 1] {
                spelling.swap(index, index + 1);
                check(&spelling);
                spelling.swap(index, index + 1);
            }
        }
        for index in 0..=len {
            spelling.insert(index, b'a');
            for letter in b'a'..=b'z' {
                spelling[index] = letter;
                check(&spelling);
            }
            spelling.remove(index);
        }
        matches.sort_unstable();
        matches.dedup();
        matches
            .into_iter()
            .take(limit.min(MAX_CORRECTIONS))
            .map(|rank| self.words[rank])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CandidateKind, Engine, Entry, KeyEvent};
    use pinyin_matcher::Matcher;
    use std::sync::Arc;

    #[test]
    fn corrections_use_one_edit_and_follow_the_word_list_order() {
        fn corrections(words: &EnglishLexicon, raw: &str, limit: usize) -> Vec<&'static str> {
            words
                .corrections(raw, limit)
                .into_iter()
                .map(|word| word.text)
                .collect()
        }
        let words = EnglishLexicon::new("next\t30\ntext\t29\nnest\t28\nnet\t27\nnexus\t26\n");
        assert_eq!(words.exact("NeXT").unwrap().text, "next");
        assert_eq!(corrections(&words, "nexxt", 9), ["next"]);
        assert_eq!(corrections(&words, "nxt", 9), ["next", "net"]);
        assert_eq!(corrections(&words, "nset", 9), ["nest", "net"]);
        assert_eq!(corrections(&words, "nexs", 9), ["next", "nexus"]);
        assert_eq!(corrections(&words, "txet", 9), ["text"]);
        assert_eq!(corrections(&words, "test", 9), ["text", "nest"]);
        assert_eq!(corrections(&words, "test", 1), ["text"]);
        let words = EnglishLexicon::new("best\t20\nrest\t19\npest\t18\nwest\t17\n");
        assert_eq!(corrections(&words, "test", 20), ["best", "rest", "pest"]);
        for raw in ["te", "te'st", "té st", "tezzz", &"t".repeat(33)] {
            assert!(corrections(&words, raw, 20).is_empty(), "{raw}");
        }
    }

    #[test]
    fn exact_english_precedes_partial_initial_fuzzy_and_corrected_pinyin() {
        static LEXICON: OnceLock<EnglishLexicon> = OnceLock::new();
        let english = LEXICON
            .get_or_init(|| EnglishLexicon::new("nih\t30\nnan\t25\nnex\t20\nnihao\t9\nnet\t8\n"));
        let matcher = Arc::new(Matcher::new(
            [
                ("ni", "你"),
                ("hao", "好"),
                ("ni hao", "你好"),
                ("ni ha ou", "你哈欧"),
                ("lan", "蓝"),
                ("nei", "内"),
            ]
            .into_iter()
            .map(|(pinyin, text)| Entry {
                pinyin: pinyin.into(),
                simplified: text.into(),
                traditional: text.into(),
                weight: 10,
            })
            .collect(),
        ));
        let mut engine = Engine::with_matcher(matcher, Some(english));
        let mut settings = engine.settings().clone();
        settings.match_options.fuzzy_pairs = vec![("n".into(), "l".into())];
        settings.match_options.correction = true;
        engine.set_settings(settings);

        for (raw, chinese, is_corrected) in [
            ("nih", "你", false),
            ("nan", "蓝", false),
            ("nex", "内", true),
        ] {
            for letter in raw.chars() {
                engine.handle_key(KeyEvent::Char(letter));
            }
            let view = engine.preedit();
            assert_eq!(view.candidates[0].kind, CandidateKind::English, "{raw}");
            assert_eq!(engine.corrected_spelling(0), None);
            let index = view
                .candidates
                .iter()
                .position(|hit| hit.text == chinese)
                .unwrap();
            assert_eq!(view.candidates[index].kind, CandidateKind::Pinyin);
            assert_eq!(
                engine.corrected_spelling(index),
                is_corrected.then_some("nei")
            );
            if raw == "nih" {
                let selected = engine.handle_key(KeyEvent::Select(index));
                assert_eq!(selected.commit, None);
                assert!(selected.preedit.syllable.is_some());
                engine.handle_key(KeyEvent::Escape);
            }
            engine.handle_key(KeyEvent::Escape);
        }
        for letter in "nihao".chars() {
            engine.handle_key(KeyEvent::Char(letter));
        }
        let view = engine.preedit();
        assert_eq!(view.candidates[0].kind, CandidateKind::Pinyin);
        assert_eq!(view.candidates[0].text, "你好");
        assert_eq!(view.candidates[1].text, "nihao");

        engine.handle_key(KeyEvent::Escape);
        for letter in "ney".chars() {
            engine.handle_key(KeyEvent::Char(letter));
        }
        let view = engine.preedit();
        assert_eq!(view.candidates[0].text, "内");
        assert_eq!(engine.corrected_spelling(0), Some("nei"));
        assert!(view.candidates[1..]
            .iter()
            .all(|candidate| candidate.kind == CandidateKind::English));
        assert!(view
            .candidates
            .iter()
            .any(|candidate| candidate.text == "net"));
    }
}
