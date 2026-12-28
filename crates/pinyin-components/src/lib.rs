//! Offline lookup by the ordered Mandarin readings of a character's components.

use std::collections::{HashMap, HashSet};
use std::io;

const BUILT_IN_DATA: &str = include_str!("../../../data/rare/components.tsv");
const MAX_PINYIN_BYTES: usize = u64::BITS as usize;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RareCandidate {
    pub character: char,
    /// Preferred Unihan Mandarin reading, lowercase and without tone marks.
    pub pinyin: String,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    character: char,
    pinyin: &'static str,
    boundaries: u64,
}

pub struct RareIndex {
    by_spelling: HashMap<String, Vec<Entry>>,
}

impl RareIndex {
    /// Load the index embedded in the executable without accessing the filesystem.
    pub fn load_default() -> io::Result<Self> {
        let mut by_spelling: HashMap<String, Vec<Entry>> = HashMap::new();
        for (line_number, line) in BUILT_IN_DATA.lines().enumerate() {
            let (spelling, entry) = parse_row(line).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid built-in component index row {}", line_number + 1),
                )
            })?;
            // Rows for the same spelling are already sorted by the converter.
            by_spelling.entry(spelling).or_default().push(entry);
        }
        if by_spelling.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "built-in component index is empty",
            ));
        }
        Ok(Self { by_spelling })
    }

    /// Match a complete ordered component sequence. Spaces and apostrophes force
    /// syllable boundaries, while unseparated letters can match any valid split.
    /// Each character appears once, in the order defined by the bundled index.
    pub fn search(&self, query: &str, limit: usize) -> Vec<RareCandidate> {
        if limit == 0 {
            return Vec::new();
        }
        let Some((spelling, boundaries)) = normalize(query) else {
            return Vec::new();
        };
        let Some(entries) = self.by_spelling.get(&spelling) else {
            return Vec::new();
        };

        let mut seen = HashSet::new();
        entries
            .iter()
            .filter(|entry| {
                entry.boundaries & boundaries == boundaries && seen.insert(entry.character)
            })
            .take(limit)
            .map(|entry| RareCandidate {
                character: entry.character,
                pinyin: entry.pinyin.to_owned(),
            })
            .collect()
    }
}

fn parse_row(line: &'static str) -> Option<(String, Entry)> {
    let (signature, candidate) = line.split_once('\t')?;
    let (character, pinyin) = candidate.split_once('\t')?;
    let mut characters = character.chars();
    let character = characters.next()?;
    if characters.next().is_some() || !is_syllable(pinyin) || !signature.split(' ').all(is_syllable)
    {
        return None;
    }
    let (spelling, boundaries) = normalize(signature)?;
    Some((
        spelling,
        Entry {
            character,
            pinyin,
            boundaries,
        },
    ))
}

fn is_syllable(text: &str) -> bool {
    (1..=6).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_lowercase())
}

fn normalize(query: &str) -> Option<(String, u64)> {
    let mut spelling = String::new();
    let mut boundaries = 0;
    let mut separator = false;
    let mut apostrophe = false;
    for character in query.trim().chars() {
        let letter = match character {
            'a'..='z' | 'A'..='Z' => character.to_ascii_lowercase(),
            'ü' | 'Ü' => 'v',
            '\'' | '’' if !spelling.is_empty() && !apostrophe => {
                separator = true;
                apostrophe = true;
                continue;
            }
            character if character.is_whitespace() => {
                separator = true;
                continue;
            }
            _ => return None,
        };
        if spelling.len() == MAX_PINYIN_BYTES {
            return None;
        }
        if separator {
            // Each bit marks the byte offset of a syllable start in ASCII pinyin.
            boundaries |= 1u64 << spelling.len();
            separator = false;
            apostrophe = false;
        }
        spelling.push(letter);
    }
    (!spelling.is_empty() && !separator).then_some((spelling, boundaries))
}
