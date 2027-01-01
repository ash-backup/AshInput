//! In-memory pinyin lookup. An input may contain up to 64 letters (256 raw
//! bytes). Spaces are ignored, while apostrophes force syllable boundaries.

mod spelling;

use spelling::{segments, syllable, Cost, Step};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub pinyin: String,
    pub simplified: String,
    pub traditional: String,
    pub weight: i32,
}

impl Entry {
    pub fn text(&self, traditional: bool) -> &str {
        if traditional && !self.traditional.is_empty() {
            &self.traditional
        } else {
            &self.simplified
        }
    }

    fn normalize(mut self) -> Option<Self> {
        let parts = self
            .pinyin
            .split_whitespace()
            .map(syllable)
            .collect::<Option<Vec<_>>>()?;
        if parts.is_empty() || self.simplified.is_empty() {
            return None;
        }
        self.pinyin = parts.join(" ");
        Some(self)
    }
}

/// A ranked match and whether its winning path used spelling correction.
pub struct SearchMatch {
    pub entry: Entry,
    pub corrected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompositionMatch {
    pub entry: Entry,
    /// Whether the full input matches without abbreviations, fuzzy syllables or edits.
    pub exact: bool,
    /// Whole entry with both complete and abbreviated syllables, without fuzzy or edited input.
    pub mixed: bool,
    /// Dictionary weight with the caller's bonus.
    pub frequency_score: i64,
    /// Whether matching the consumed spelling used correction.
    pub corrected: bool,
    /// Raw UTF-8 byte offset at which the unconsumed spelling starts.
    pub consumed: usize,
    /// Raw UTF-8 byte offsets for the complete path, including any suffix.
    pub syllable_ends: Vec<usize>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CompositionSearch {
    pub matches: Vec<CompositionMatch>,
    /// The entire query splits into known syllables without incomplete spelling,
    /// fuzzy substitutions or edits, even if no single entry covers it.
    pub exact_spelling: bool,
    /// The best whole entry's path, or the best complete segmentation.
    /// Empty when no path covers the input.
    pub preferred_ends: Vec<usize>,
}

/// Both fuzzy matching and spelling correction are opt-in.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MatchOptions {
    /// Symmetric onset or final pairs, e.g. ("z", "zh") or ("an", "ang").
    pub fuzzy_pairs: Vec<(String, String)>,
    /// Allow one insertion, deletion, substitution or adjacent transposition
    /// within a syllable across the entire query.
    pub correction: bool,
}

#[derive(Clone, Debug, Default)]
struct Node {
    children: BTreeMap<usize, usize>,
    words: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Matcher {
    entries: Vec<Entry>,
    syllables: Vec<String>,
    nodes: Vec<Node>,
}

impl Matcher {
    /// Index complete syllables in a trie. Invalid entries are skipped.
    pub fn new(entries: Vec<Entry>) -> Self {
        Self::with_overrides(entries, Vec::new())
    }

    /// Valid account entries replace base entries with the same simplified word
    /// and normalized pronunciation, even when the account weight is lower.
    pub fn with_overrides(base: Vec<Entry>, overrides: Vec<Entry>) -> Self {
        let mut overrides: Vec<_> = overrides.into_iter().filter_map(Entry::normalize).collect();
        let keys: HashSet<_> = overrides
            .iter()
            .map(|entry| (entry.simplified.as_str(), entry.pinyin.as_str()))
            .collect();
        let mut entries: Vec<_> = base
            .into_iter()
            .filter_map(Entry::normalize)
            .filter(|entry| !keys.contains(&(entry.simplified.as_str(), entry.pinyin.as_str())))
            .collect();
        entries.append(&mut overrides);
        // Prefix lookup uses this same array without a second copy of the text.
        entries.sort_unstable_by(|a, b| a.simplified.cmp(&b.simplified));
        let mut ids = BTreeMap::new();
        let mut syllables = Vec::new();
        let mut nodes = vec![Node::default()];
        for (index, entry) in entries.iter().enumerate() {
            let mut node = 0;
            for part in entry.pinyin.split_whitespace() {
                let id = *ids.entry(part).or_insert_with(|| {
                    syllables.push(part.to_owned());
                    syllables.len() - 1
                });
                node = match nodes[node].children.get(&id) {
                    Some(&child) => child,
                    None => {
                        let child = nodes.len();
                        nodes.push(Node::default());
                        nodes[node].children.insert(id, child);
                        child
                    }
                };
            }
            nodes[node].words.push(index);
        }
        Self {
            entries,
            syllables,
            nodes,
        }
    }

    /// Check the dictionary for the same simplified word and canonical pinyin
    /// as a search result, regardless of its traditional form or weight.
    pub fn contains_entry(&self, candidate: &Entry) -> bool {
        let first = self
            .entries
            .partition_point(|entry| entry.simplified < candidate.simplified);
        self.entries[first..]
            .iter()
            .take_while(|entry| entry.simplified == candidate.simplified)
            .any(|entry| entry.pinyin == candidate.pinyin)
    }

    /// Whole dictionary entries take precedence over composed phrases.
    /// The bonus changes ranking only, never the returned dictionary weight.
    /// Compositions keep at most 32 distinct alternatives per input offset.
    pub fn search(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        bonus: impl Fn(&Entry) -> i32,
    ) -> Vec<Entry> {
        self.search_for_script(raw, options, limit, false, bonus)
    }

    /// Deduplicate candidates using their output script.
    pub fn search_for_script(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
    ) -> Vec<Entry> {
        self.search_matches_for_script(raw, options, limit, traditional, bonus)
            .into_iter()
            .map(|hit| hit.entry)
            .collect()
    }

    /// Search with the correction status of each ranked, deduplicated match.
    pub fn search_matches_for_script(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
    ) -> Vec<SearchMatch> {
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let Some(input) = segments(raw, &self.syllables, options) else {
            return Vec::new();
        };
        let first = self.word_nodes(&input.steps, 0);
        let whole = self.candidates(&first[input.steps.len()], &bonus);
        let hits = if whole.is_empty() {
            self.compose(&input.steps, &first, traditional, &bonus)
        } else {
            whole
        };
        finish(hits, limit, traditional)
    }

    /// Search whole entries, exact word prefixes and first-syllable characters with a viable suffix.
    /// Separators between syllables are included in the preceding raw range.
    pub fn composition_matches_for_script(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
    ) -> CompositionSearch {
        self.composition_matches(raw, options, limit, traditional, bonus, false)
    }

    /// Rank full exact matches by frequency before truncation when merging
    /// them with exact candidates from another lexicon.
    pub fn composition_matches_by_frequency(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
    ) -> CompositionSearch {
        self.composition_matches(raw, options, limit, traditional, bonus, true)
    }

    fn composition_matches(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
        mix_exact_by_frequency: bool,
    ) -> CompositionSearch {
        let Some(input) = segments(raw, &self.syllables, options) else {
            return CompositionSearch::default();
        };
        let steps = &input.steps;
        let end = steps.len();
        let first = self.word_nodes(steps, 0);
        let suffixes = suffix_paths(steps);
        let exact_spelling = suffixes[0].is_some_and(|path| path.cost.exact());
        let mut hits = self.candidates(&first[end], &bonus);
        let compare = |a: &Candidate<'_>, b: &Candidate<'_>| {
            if mix_exact_by_frequency
                && a.path.end() == end
                && b.path.end() == end
                && a.path.cost.exact()
                && b.path.cost.exact()
            {
                b.frequency_score()
                    .cmp(&a.frequency_score())
                    .then_with(|| compare_whole(a, b))
            } else {
                compare_whole(a, b)
            }
        };
        let preferred_ends = hits
            .iter()
            .min_by(|a, b| compare(a, b))
            .map(|hit| hit.path)
            .or(suffixes[0])
            .map_or_else(Vec::new, |path| path.raw_ends(&input.raw_ends));
        if limit == 0 {
            return CompositionSearch {
                matches: Vec::new(),
                exact_spelling,
                preferred_ends,
            };
        }
        // Reuse the trie walk. A prefix must leave a selectable spelling,
        // and must not break an exact input into an inexact suffix.
        for stop in 1..end {
            let Some(tail) = suffixes[stop] else {
                continue;
            };
            if exact_spelling && !tail.cost.exact() {
                continue;
            }
            for (&node, &path) in &first[stop] {
                if !path.cost.exact() || path.ends.count_ones() < 2 {
                    continue;
                }
                for &index in &self.nodes[node].words {
                    let entry = &self.entries[index];
                    if entry.text(traditional).chars().nth(1).is_some() {
                        hits.push(Candidate::new(entry, path, bonus(entry)));
                    }
                }
            }
        }
        // Exact input only exposes boundaries also present in an exact split.
        let exact_prefix_ends = steps[0]
            .iter()
            .filter(|step| step.cost.exact())
            .fold(0u64, |ends, step| ends | (1 << (step.end - 1)));
        let prefixes = steps[0].iter().filter(|step| {
            step.end < end
                && suffixes[step.end].is_some_and(|tail| {
                    step.cost.plus(tail.cost).is_some()
                        && (!exact_spelling
                            || (tail.cost.exact()
                                && exact_prefix_ends & (1 << (step.end - 1)) != 0))
                })
        });
        hits.extend(self.single_syllable_candidates(prefixes, traditional, &bonus));
        let prefix_len = |hit: &Candidate<'_>| {
            if hit.path.end() == end || hit.path.ends.count_ones() == 1 {
                0
            } else {
                hit.entry.text(traditional).chars().count()
            }
        };
        rank_by(&mut hits, limit, traditional, |a, b| {
            a.path
                .cost
                .corrected()
                .cmp(&b.path.cost.corrected())
                .then_with(|| (a.path.end() != end).cmp(&(b.path.end() != end)))
                .then_with(|| prefix_len(b).cmp(&prefix_len(a)))
                .then_with(|| compare(a, b))
        });
        let matches = hits
            .into_iter()
            .map(|hit| {
                let stop = hit.path.end();
                let tail = suffixes[stop].expect("candidate has a viable suffix");
                CompositionMatch {
                    exact: stop == end && hit.path.cost.exact(),
                    mixed: stop == end && hit.path.cost.mixed(hit.path.ends.count_ones()),
                    frequency_score: hit.frequency_score(),
                    entry: hit.entry.into_owned(),
                    corrected: hit.path.cost.corrected(),
                    consumed: input.raw_ends[stop],
                    syllable_ends: raw_syllable_ends(hit.path.ends | tail.ends, &input.raw_ends),
                }
            })
            .collect();
        CompositionSearch {
            matches,
            exact_spelling,
            preferred_ends,
        }
    }

    /// Search single Han characters whose one syllable consumes the input.
    pub fn single_syllable_matches_for_script(
        &self,
        raw: &str,
        options: &MatchOptions,
        limit: usize,
        traditional: bool,
        bonus: impl Fn(&Entry) -> i32,
    ) -> Vec<SearchMatch> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(input) = segments(raw, &self.syllables, options) else {
            return Vec::new();
        };
        let steps = input.steps[0]
            .iter()
            .filter(|step| step.end == input.steps.len());
        finish(
            self.single_syllable_candidates(steps, traditional, &bonus),
            limit,
            traditional,
        )
    }

    /// Check whether the input matches any single Han character in the output script.
    pub fn has_single_syllable_match(
        &self,
        raw: &str,
        options: &MatchOptions,
        traditional: bool,
    ) -> bool {
        segments(raw, &self.syllables, options).is_some_and(|input| {
            input.steps[0].iter().any(|step| {
                step.end == input.steps.len()
                    && self
                        .single_han_entries(step.id, traditional)
                        .next()
                        .is_some()
            })
        })
    }

    fn single_syllable_candidates<'a, 's>(
        &'a self,
        steps: impl Iterator<Item = &'s Step>,
        traditional: bool,
        bonus: &impl Fn(&Entry) -> i32,
    ) -> Vec<Candidate<'a>> {
        let mut hits = Vec::new();
        for step in steps {
            let path = MatchPath::from_step(step);
            hits.extend(
                self.single_han_entries(step.id, traditional)
                    .map(|entry| Candidate::new(entry, path, bonus(entry))),
            );
        }
        hits
    }

    fn single_han_entries(&self, id: usize, traditional: bool) -> impl Iterator<Item = &Entry> {
        self.nodes[0]
            .children
            .get(&id)
            .into_iter()
            .flat_map(|&node| &self.nodes[node].words)
            .map(|&index| &self.entries[index])
            .filter(move |entry| single_han(entry.text(traditional)))
    }

    fn compose(
        &self,
        steps: &[Vec<Step>],
        first: &[BTreeMap<usize, MatchPath>],
        traditional: bool,
        bonus: &impl Fn(&Entry) -> i32,
    ) -> Vec<Candidate<'_>> {
        // Only prefixes that already cover all input up to start can grow.
        const BEAM: usize = 32;
        let end = steps.len();
        let mut paths: Vec<_> = first
            .iter()
            .map(|nodes| self.candidates(nodes, bonus))
            .collect();
        let mut cutoffs = vec![None; end + 1];
        for start in 1..end {
            let mut prefixes = std::mem::take(&mut paths[start]);
            if prefixes.is_empty() {
                continue;
            }
            rank(&mut prefixes, BEAM, traditional);
            let words = self.word_nodes(steps, start);
            for stop in start + 1..=end {
                let mut suffixes = self.candidates(&words[stop], bonus);
                if suffixes.is_empty() {
                    continue;
                }
                rank(&mut suffixes, BEAM, traditional);
                let cutoff = cutoffs[stop];
                for prefix in &prefixes {
                    for suffix in &suffixes {
                        let Some(path) = prefix.path.join(suffix.path) else {
                            continue;
                        };
                        // Once the beam has enough unique entries, weaker paths
                        // cannot reach it even with a higher score or bonus.
                        if cutoff
                            .is_some_and(|cutoff| (path.cost, prefix.parts + suffix.parts) > cutoff)
                        {
                            continue;
                        }
                        let mut joined = prefix.join(suffix, path);
                        if stop == end {
                            joined.score += i64::from(bonus(&joined.entry));
                        }
                        paths[stop].push(joined);
                    }
                }
                rank(&mut paths[stop], BEAM, traditional);
                if paths[stop].len() == BEAM {
                    let last = &paths[stop][BEAM - 1];
                    cutoffs[stop] = Some((last.path.cost, last.parts));
                }
            }
        }
        std::mem::take(&mut paths[end])
    }

    // At each input offset keep the best path to each reachable trie node.
    fn word_nodes(&self, steps: &[Vec<Step>], start: usize) -> Vec<BTreeMap<usize, MatchPath>> {
        let mut states = vec![BTreeMap::new(); steps.len() + 1];
        states[start].insert(0usize, MatchPath::default());
        for pos in start..steps.len() {
            let (past, remaining) = states.split_at_mut(pos + 1);
            for (&node, &path) in &past[pos] {
                let node = &self.nodes[node];
                if node.children.is_empty() {
                    continue;
                }
                for step in &steps[pos] {
                    let Some(&child) = node.children.get(&step.id) else {
                        continue;
                    };
                    let Some(next) = path.join(MatchPath::from_step(step)) else {
                        continue;
                    };
                    let target = &mut remaining[step.end - pos - 1];
                    let best = target.entry(child).or_insert(next);
                    if next.preference() < best.preference() {
                        *best = next;
                    }
                }
            }
        }
        states
    }

    fn candidates(
        &self,
        nodes: &BTreeMap<usize, MatchPath>,
        bonus: &impl Fn(&Entry) -> i32,
    ) -> Vec<Candidate<'_>> {
        let mut hits = Vec::new();
        for (&node, &path) in nodes {
            for &index in &self.nodes[node].words {
                let entry = &self.entries[index];
                hits.push(Candidate::new(entry, path, bonus(entry)));
            }
        }
        hits
    }

    /// Return full words that strictly extend a nonempty simplified prefix.
    pub fn associations(&self, simplified_prefix: &str, limit: usize) -> Vec<Entry> {
        self.associations_for_script(simplified_prefix, None, limit, |_| 0)
    }

    /// With a traditional prefix, keep continuations of that exact form.
    pub fn associations_for_script(
        &self,
        simplified_prefix: &str,
        traditional_prefix: Option<&str>,
        limit: usize,
        bonus: impl Fn(&Entry) -> i32,
    ) -> Vec<Entry> {
        if simplified_prefix.is_empty() || limit == 0 {
            return Vec::new();
        }
        let first = self
            .entries
            .partition_point(|entry| entry.simplified.as_str() <= simplified_prefix);
        let mut matches = self.entries[first..]
            .iter()
            .take_while(|e| e.simplified.starts_with(simplified_prefix))
            .filter(|e| {
                traditional_prefix.is_none_or(|prefix| {
                    e.text(true)
                        .strip_prefix(prefix)
                        .is_some_and(|rest| !rest.is_empty())
                })
            })
            .map(|e| Candidate::new(e, MatchPath::default(), bonus(e)))
            .collect();
        rank(&mut matches, limit, traditional_prefix.is_some());
        matches
            .into_iter()
            .map(|hit| hit.entry.into_owned())
            .collect()
    }
}

#[derive(Clone, Copy, Default)]
struct MatchPath {
    cost: Cost,
    // The normalized query has at most 64 letters. Bit zero marks the end
    // after its first letter, and bit 63 marks the end after its 64th.
    ends: u64,
}

impl MatchPath {
    fn from_step(step: &Step) -> Self {
        Self {
            cost: step.cost,
            ends: 1 << (step.end - 1),
        }
    }

    fn join(self, other: Self) -> Option<Self> {
        Some(Self {
            cost: self.cost.plus(other.cost)?,
            ends: self.ends | other.ends,
        })
    }

    fn end(self) -> usize {
        (u64::BITS - self.ends.leading_zeros()) as usize
    }

    fn preference(self) -> (Cost, u32, u64) {
        // With equal match costs, use fewer syllables and prefer a longer
        // first syllable at the first differing boundary.
        (self.cost, self.ends.count_ones(), self.ends.reverse_bits())
    }

    fn raw_ends(self, offsets: &[usize]) -> Vec<usize> {
        raw_syllable_ends(self.ends, offsets)
    }
}

fn raw_syllable_ends(mut ends: u64, offsets: &[usize]) -> Vec<usize> {
    let mut result = Vec::with_capacity(ends.count_ones() as usize);
    while ends != 0 {
        result.push(offsets[ends.trailing_zeros() as usize + 1]);
        ends &= ends - 1;
    }
    result
}

fn suffix_paths(steps: &[Vec<Step>]) -> Vec<Option<MatchPath>> {
    let end = steps.len();
    let mut suffixes = vec![None; end + 1];
    suffixes[end] = Some(MatchPath::default());
    for start in (0..end).rev() {
        suffixes[start] = steps[start]
            .iter()
            .filter_map(|step| MatchPath::from_step(step).join(suffixes[step.end]?))
            .min_by_key(|path| path.preference());
    }
    suffixes
}

fn single_han(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        chars.next(),
        Some(
            '\u{3007}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{2a6df}'
            | '\u{2a700}'..='\u{2ee5f}'
            | '\u{2f800}'..='\u{2fa1f}'
            | '\u{30000}'..='\u{3347f}',
        )
    ) && chars.next().is_none()
}

struct Candidate<'a> {
    entry: Cow<'a, Entry>,
    path: MatchPath,
    parts: usize,
    score: i64,
}

impl<'a> Candidate<'a> {
    fn new(entry: &'a Entry, path: MatchPath, bonus: i32) -> Self {
        Self {
            entry: Cow::Borrowed(entry),
            path,
            parts: 1,
            score: i64::from(entry.weight) + i64::from(bonus),
        }
    }

    fn frequency_score(&self) -> i64 {
        self.score / self.parts as i64
    }

    fn join(&self, other: &Self, path: MatchPath) -> Self {
        let a = &self.entry;
        let b = &other.entry;
        Self {
            entry: Cow::Owned(Entry {
                pinyin: joined_text(&a.pinyin, " ", &b.pinyin),
                simplified: joined_text(&a.simplified, "", &b.simplified),
                traditional: joined_text(a.text(true), "", b.text(true)),
                weight: a.weight.saturating_add(b.weight),
            }),
            path,
            parts: self.parts + other.parts,
            score: self.score + other.score,
        }
    }
}

fn joined_text(first: &str, separator: &str, second: &str) -> String {
    let mut joined = String::with_capacity(first.len() + separator.len() + second.len());
    joined.push_str(first);
    joined.push_str(separator);
    joined.push_str(second);
    joined
}

fn compare_candidates(a: &Candidate<'_>, b: &Candidate<'_>) -> Ordering {
    a.path
        .cost
        .cmp(&b.path.cost)
        .then_with(|| a.parts.cmp(&b.parts))
        .then_with(|| b.score.cmp(&a.score))
        .then_with(|| a.entry.simplified.cmp(&b.entry.simplified))
        .then_with(|| a.entry.traditional.cmp(&b.entry.traditional))
        .then_with(|| a.entry.pinyin.cmp(&b.entry.pinyin))
        .then_with(|| b.entry.weight.cmp(&a.entry.weight))
        .then_with(|| a.path.preference().cmp(&b.path.preference()))
}

fn compare_whole(a: &Candidate<'_>, b: &Candidate<'_>) -> Ordering {
    a.path
        .cost
        .cmp(&b.path.cost)
        .then_with(|| (a.path.ends.count_ones() != 1).cmp(&(b.path.ends.count_ones() != 1)))
        .then_with(|| compare_candidates(a, b))
}

fn rank(hits: &mut Vec<Candidate<'_>>, limit: usize, traditional: bool) {
    rank_by(hits, limit, traditional, compare_candidates);
}

fn rank_by(
    hits: &mut Vec<Candidate<'_>>,
    limit: usize,
    traditional: bool,
    mut compare: impl FnMut(&Candidate<'_>, &Candidate<'_>) -> Ordering,
) {
    if limit == 0 {
        hits.clear();
        return;
    }
    // Give common duplicate forms room in the sorted prefix. Sort the rest
    // only when that prefix cannot fill the requested number of unique hits.
    let prefix_len = limit.saturating_mul(2).min(hits.len());
    if prefix_len < hits.len() {
        hits.select_nth_unstable_by(prefix_len, &mut compare);
    }
    let (prefix, rest) = hits.split_at_mut(prefix_len);
    prefix.sort_unstable_by(&mut compare);
    let rest = std::iter::once_with(|| {
        rest.sort_unstable_by(compare);
        rest.iter()
    });
    let mut seen = HashSet::new();
    let ranked: Vec<_> = prefix
        .iter()
        .chain(rest.flatten())
        .enumerate()
        .filter_map(|(index, hit)| seen.insert(hit.entry.text(traditional)).then_some(index))
        .take(limit)
        .collect();
    for (target, source) in ranked.iter().copied().enumerate() {
        hits.swap(target, source);
    }
    hits.truncate(ranked.len());
}

fn finish(mut hits: Vec<Candidate<'_>>, limit: usize, traditional: bool) -> Vec<SearchMatch> {
    rank(&mut hits, limit, traditional);
    hits.into_iter()
        .map(|hit| SearchMatch {
            entry: hit.entry.into_owned(),
            corrected: hit.path.cost.corrected(),
        })
        .collect()
}
