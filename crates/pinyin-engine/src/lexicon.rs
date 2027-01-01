use crate::{Engine, EnglishLexicon, Entry};
use pinyin_matcher::Matcher;
use std::collections::HashMap;
use std::io;
use std::sync::LazyLock;
use std::sync::Arc;
use zhhz::{Config, Converter};

impl Engine {
    /// Convert an imported character count to a small bonus over the
    /// strongest standard form for the same reading. Leave new entries alone.
    pub fn apply_character_prior(entry: &mut Entry) {
        if entry.simplified.chars().count() != 1 {
            return;
        }
        static BASE: LazyLock<HashMap<(&str, &str), i32>> = LazyLock::new(|| {
            let mut base = HashMap::new();
            for line in include_str!("../../../data/lexicon.tsv").lines() {
                let mut fields = line.split('\t');
                let (Some(py), Some(text)) = (fields.next(), fields.next()) else {
                    continue;
                };
                if text.chars().count() == 1 {
                    let score = fields.nth(1).unwrap().parse::<i32>().unwrap();
                    let weight = base.entry((py, text)).or_insert(score);
                    *weight = (*weight).max(score);
                }
            }
            base
        });
        let key = (entry.pinyin.as_str(), entry.simplified.as_str());
        if let Some(base) = BASE.get(&key) {
            entry.weight = base + (entry.weight.max(1).ilog2() as i32 + 1) / 2;
        }
    }

    pub fn load_default() -> io::Result<Self> {
        Self::load_with_entries(Vec::new())
    }

    /// Build an account-specific index without changing the built-in lexicon.
    pub fn load_with_entries(mut extra: Vec<Entry>) -> io::Result<Self> {
        let mut entries = Self::parse_tsv(include_str!("../../../data/lexicon.tsv"))?;
        // Normalize before indexing so ranking, composition and associations
        // all deduplicate the same display forms. Keep the original learning key.
        let converter = Converter::new(Config::S2tw);
        for entry in entries.iter_mut().chain(&mut extra) {
            entry.traditional = converter.convert(entry.text(true));
        }
        Ok(Self::with_matcher(
            Arc::new(Matcher::with_overrides(entries, extra)),
            Some(EnglishLexicon::bundled()),
        ))
    }

    pub fn from_tsv(tsv: &str) -> io::Result<Self> {
        Self::parse_tsv(tsv).map(Self::new)
    }

    fn parse_tsv(tsv: &str) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for (index, line) in tsv.trim_start_matches('\u{feff}').lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let invalid = || {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid lexicon entry at line {}", index + 1),
                )
            };
            let mut fields = line.split('\t').map(str::trim);
            let pinyin = fields.next().unwrap_or_default();
            let simplified = fields.next().ok_or_else(invalid)?;
            let traditional = fields.next().ok_or_else(invalid)?;
            let weight = fields
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?;
            if fields.next().is_some()
                || pinyin.is_empty()
                || simplified.is_empty()
                || traditional.is_empty()
            {
                return Err(invalid());
            }
            entries.push(Entry {
                pinyin: pinyin.into(),
                simplified: simplified.into(),
                traditional: traditional.into(),
                weight,
            });
        }
        Ok(entries)
    }
}
