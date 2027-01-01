//! Google Pinyin for Windows user dictionary import.
//!
//! The [Google format reference] specifies word, optional frequency, then pinyin.
//! A [documented Windows export] and the [IME WL Converter implementation] use
//! GBK and tab-separated columns. Unicode copies of the same layout are accepted.
//!
//! [Google format reference]: https://support.google.com/pinyin/answer/79331?hl=zh-Hans
//! [documented Windows export]: https://static.jiehan.org/pub/china_censorship_research/%E6%9C%80%E7%BB%88%E8%AE%BA%E6%96%87/document.pdf#page=10
//! [IME WL Converter implementation]: https://github.com/studyzy/imewlconverter/blob/928d3157174dc19ca5089ed7553d070fc114191a/src/ImeWlConverterCore/IME/GooglePinyin.cs#L32-L92

use crate::{AccountId, Error, ProfileStore, Result, UserWord, Word};
use encoding_rs::{DecoderResult, Encoding, GBK, UTF_16BE, UTF_16LE, UTF_8};
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::io::{BufRead, Cursor, Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GooglePinyinEncoding {
    Gbk,
    Utf8,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Eq, PartialEq)]
pub struct GooglePinyinEntry {
    /// One-based line number of the selected source entry.
    pub line: usize,
    pub user_word: UserWord,
    pub source_frequency: Option<u64>,
    /// Whether the formal dictionary contained this word and reading at preview time.
    pub already_exists: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GooglePinyinIssueKind {
    MissingPinyin,
    InvalidFrequency,
    InvalidWordOrPinyin,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GooglePinyinIssue {
    pub line: usize,
    pub kind: GooglePinyinIssueKind,
}

#[derive(Debug)]
pub struct GooglePinyinImportPreview {
    target: AccountId,
    encoding: GooglePinyinEncoding,
    entries: Vec<GooglePinyinEntry>,
    issues: Vec<GooglePinyinIssue>,
    duplicate_lines: usize,
}

impl GooglePinyinImportPreview {
    pub fn target(&self) -> AccountId {
        self.target
    }

    pub fn encoding(&self) -> GooglePinyinEncoding {
        self.encoding
    }

    pub fn entries(&self) -> &[GooglePinyinEntry] {
        &self.entries
    }

    pub fn issues(&self) -> &[GooglePinyinIssue] {
        &self.issues
    }

    /// Number of valid source rows removed as duplicate word and reading pairs.
    pub fn duplicate_lines(&self) -> usize {
        self.duplicate_lines
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GooglePinyinImportResult {
    pub added: usize,
    pub already_present: usize,
}

/// Decode and validate all nonblank rows, in source order, before target deduplication.
pub fn scan_google_pinyin_dictionary(
    bytes: &[u8],
    visit: impl FnMut(std::result::Result<GooglePinyinEntry, GooglePinyinIssue>),
) -> Result<GooglePinyinEncoding> {
    scan_google_pinyin_dictionary_reader(Cursor::new(bytes), visit)
}

/// Scan a buffered dictionary from its current position. The source must remain
/// stable while it is checked for encoding errors and then read line by line.
pub fn scan_google_pinyin_dictionary_reader(
    mut reader: impl BufRead + Seek,
    mut visit: impl FnMut(std::result::Result<GooglePinyinEntry, GooglePinyinIssue>),
) -> Result<GooglePinyinEncoding> {
    let start = reader.stream_position()?;
    let mut prefix = Vec::with_capacity(3);
    (&mut reader).take(3).read_to_end(&mut prefix)?;
    let bom = Encoding::for_bom(&prefix);
    let (mut encoding, bom_len) = bom.unwrap_or((UTF_8, 0));
    let body = SeekFrom::Start(start + bom_len as u64);

    // Prefer UTF-8 for the entire unmarked file. A malformed late chunk can
    // select GBK, so validate the encoding before delivering any rows.
    reader.seek(body)?;
    if !decode_chunks(&mut reader, encoding, |_| {})? {
        if bom.is_some() {
            return Err(Error::Invalid("Google Pinyin dictionary encoding"));
        }
        encoding = GBK;
        reader.seek(body)?;
        if !decode_chunks(&mut reader, encoding, |_| {})? {
            return Err(Error::Invalid("Google Pinyin dictionary encoding"));
        }
    }

    reader.seek(body)?;
    let mut line_number = 0;
    let mut visit_line = |line: &str| {
        line_number += 1;
        let line = line.trim();
        if !line.is_empty() {
            visit(
                parse_line(line_number, line).map_err(|kind| GooglePinyinIssue {
                    line: line_number,
                    kind,
                }),
            );
        }
    };
    let mut line = String::new();
    let valid = decode_chunks(&mut reader, encoding, |chunk| {
        for part in chunk.split_inclusive('\n') {
            line.push_str(part);
            if part.ends_with('\n') {
                visit_line(&line);
                line.clear();
            }
        }
    })?;
    if !valid {
        return Err(Error::Invalid("Google Pinyin dictionary encoding"));
    }
    if !line.is_empty() {
        visit_line(&line);
    }
    Ok(if encoding == UTF_8 {
        GooglePinyinEncoding::Utf8
    } else if encoding == UTF_16LE {
        GooglePinyinEncoding::Utf16Le
    } else if encoding == UTF_16BE {
        GooglePinyinEncoding::Utf16Be
    } else {
        GooglePinyinEncoding::Gbk
    })
}

impl ProfileStore {
    /// Preview a Google Pinyin dictionary for the specified account. Dropping the
    /// preview cancels the import. Blank lines are ignored.
    pub fn preview_google_pinyin_import(
        &self,
        target: AccountId,
        bytes: &[u8],
    ) -> Result<GooglePinyinImportPreview> {
        self.preview_google_pinyin_import_reader(target, Cursor::new(bytes))
    }

    /// Preview without first loading the source file into a byte buffer.
    pub fn preview_google_pinyin_import_reader(
        &self,
        target: AccountId,
        reader: impl BufRead + Seek,
    ) -> Result<GooglePinyinImportPreview> {
        let mut entries = HashMap::new();
        let mut issues = Vec::new();
        let mut duplicate_lines = 0;
        let encoding = scan_google_pinyin_dictionary_reader(reader, |parsed| match parsed {
            Ok(entry) => {
                let (word, pinyin) = entry.user_word.word.key();
                match entries.entry((word.to_owned(), pinyin.to_owned())) {
                    Entry::Vacant(slot) => {
                        slot.insert(entry);
                    }
                    Entry::Occupied(mut slot) => {
                        duplicate_lines += 1;
                        if entry.source_frequency > slot.get().source_frequency {
                            slot.insert(entry);
                        }
                    }
                }
            }
            Err(issue) => issues.push(issue),
        })?;

        let snapshot = self.snapshot()?;
        let profile = snapshot
            .account(target)
            .ok_or(Error::AccountNotFound(target))?;
        let current = &profile.data.user_words;
        let known = word_keys(current);
        let mut entries: Vec<_> = entries.into_values().collect();
        entries.sort_unstable_by_key(|entry| entry.line);
        for entry in &mut entries {
            entry.already_exists = known.contains(&entry.user_word.word.key());
        }
        Ok(GooglePinyinImportPreview {
            target,
            encoding,
            entries,
            issues,
            duplicate_lines,
        })
    }

    /// Confirm into the account captured by the preview. Recheck duplicates
    /// under the store lock. Existing words retain their weights.
    /// A newly added formal word resolves any matching temporary observation.
    pub fn confirm_google_pinyin_import(
        &self,
        preview: &GooglePinyinImportPreview,
    ) -> Result<GooglePinyinImportResult> {
        self.change_if(|state| {
            let index = state.index(preview.target)?;
            let data = &mut state.accounts[index].data;
            let known = word_keys(&data.user_words);
            let pending: Vec<_> = preview
                .entries
                .iter()
                .map(|entry| &entry.user_word)
                .filter(|word| !known.contains(&word.word.key()))
                .collect();
            let added = pending.len();
            if added > 0 {
                let imported: HashSet<_> = pending.iter().map(|word| word.word.key()).collect();
                data.temporary_words
                    .retain(|item| !imported.contains(&item.word.key()));
                data.user_words.extend(pending.into_iter().cloned());
            }
            Ok((
                GooglePinyinImportResult {
                    added,
                    already_present: preview.entries.len() - added,
                },
                added > 0,
            ))
        })
    }
}

fn word_keys(words: &[UserWord]) -> HashSet<(&str, &str)> {
    words.iter().map(|word| word.word.key()).collect()
}

fn decode_chunks(
    reader: &mut impl BufRead,
    encoding: &'static Encoding,
    mut visit: impl FnMut(&str),
) -> Result<bool> {
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut output = [0; 8192];
    let output = std::str::from_utf8_mut(&mut output).expect("zeroed UTF-8 buffer");
    loop {
        let input = reader.fill_buf()?;
        let last = input.is_empty();
        let (status, read, written) =
            decoder.decode_to_str_without_replacement(input, output, last);
        reader.consume(read);
        if matches!(status, DecoderResult::Malformed(..)) {
            return Ok(false);
        }
        visit(&output[..written]);
        if last && status == DecoderResult::InputEmpty {
            return Ok(true);
        }
    }
}

fn parse_line(
    line: usize,
    text: &str,
) -> std::result::Result<GooglePinyinEntry, GooglePinyinIssueKind> {
    use GooglePinyinIssueKind::{InvalidFrequency, InvalidWordOrPinyin, MissingPinyin};

    let mut fields = text.split_whitespace();
    let word = fields.next().ok_or(MissingPinyin)?;
    let second = fields.next().ok_or(MissingPinyin)?;
    let (source_frequency, first_pinyin) =
        if second.starts_with(|c: char| c.is_ascii_digit() || c == '+' || c == '-') {
            let frequency = second.parse::<u64>().map_err(|_| InvalidFrequency)?;
            (Some(frequency), fields.next().ok_or(MissingPinyin)?)
        } else {
            (None, second)
        };
    let pinyin = std::iter::once(first_pinyin)
        .chain(fields)
        .flat_map(|part| part.split(['\'', '’']))
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.strip_suffix(|c| matches!(c, '0'..='5'))
                .filter(|base| !base.is_empty())
                .unwrap_or(part)
        })
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace("u:", "ü")
        .chars()
        .map(|c| match c {
            'ā' | 'á' | 'ǎ' | 'à' => 'a',
            'ē' | 'é' | 'ě' | 'è' => 'e',
            'ī' | 'í' | 'ǐ' | 'ì' => 'i',
            'ō' | 'ó' | 'ǒ' | 'ò' => 'o',
            'ū' | 'ú' | 'ǔ' | 'ù' => 'u',
            'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' => 'ü',
            _ => c,
        })
        .collect::<String>();
    // The source spelling is the only available form for both input scripts.
    let word = Word::new(word, word, &pinyin).map_err(|_| InvalidWordOrPinyin)?;
    let weight = source_frequency.unwrap_or(1).clamp(1, 100) as u8;
    Ok(GooglePinyinEntry {
        line,
        user_word: UserWord { manual_weight: false, word, weight },
        source_frequency,
        already_exists: false,
    })
}
