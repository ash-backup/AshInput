use crate::{Entry, SyllablePreedit};
use std::ops::Range;

pub(crate) fn syllable_ranges(raw: &str, ends: &[usize]) -> Option<Vec<Range<usize>>> {
    if ends.len() < 2 || ends.last() != Some(&raw.len()) {
        return None;
    }
    let mut start = 0;
    ends.iter()
        .map(|&end| {
            let part = raw.get(start..end)?;
            let spelling = part.trim_matches(['\'', '’']);
            let leading = part.len() - part.trim_start_matches(['\'', '’']).len();
            let offset = start + leading;
            start = end;
            (!spelling.is_empty() && !spelling.contains(['\'', '’']))
                .then_some(offset..offset + spelling.len())
        })
        .collect()
}

pub(crate) struct SyllableDraft {
    ranges: Vec<Range<usize>>,
    selected: Vec<Entry>,
    pub(crate) single_only: bool,
}

impl SyllableDraft {
    pub(crate) fn new(ranges: Vec<Range<usize>>, single_only: bool) -> Self {
        Self {
            ranges,
            selected: Vec::new(),
            single_only,
        }
    }

    pub(crate) fn active_range(&self) -> Range<usize> {
        self.ranges[self.selected.len()].clone()
    }

    pub(crate) fn preedit(&self, raw: &str, traditional: bool) -> SyllablePreedit {
        let mut text: String = self
            .selected
            .iter()
            .map(|entry| entry.text(traditional))
            .collect();
        let start = text.len();
        let range = self.active_range();
        text.push_str(&raw[range.start..]);
        SyllablePreedit {
            text,
            active: start..start + range.len(),
        }
    }

    pub(crate) fn select(&mut self, entry: Entry, next: Option<Range<usize>>) {
        // Automatic mode keeps one active range per selection, so undo
        // restores the previous word boundary even after resegmentation.
        if let Some(range) = next {
            self.ranges.push(range);
        }
        self.selected.push(entry);
    }

    pub(crate) fn undo(&mut self) -> bool {
        if self.selected.pop().is_none() {
            return false;
        }
        if !self.single_only {
            self.ranges.pop();
        }
        true
    }

    pub(crate) fn completed_entry(&self) -> Option<Entry> {
        (self.selected.len() == self.ranges.len()).then(|| Entry {
            pinyin: self
                .selected
                .iter()
                .map(|entry| entry.pinyin.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            simplified: self
                .selected
                .iter()
                .map(|entry| entry.simplified.as_str())
                .collect(),
            traditional: self.selected.iter().map(|entry| entry.text(true)).collect(),
            weight: self
                .selected
                .iter()
                .fold(0i32, |weight, entry| weight.saturating_add(entry.weight)),
        })
    }
}
