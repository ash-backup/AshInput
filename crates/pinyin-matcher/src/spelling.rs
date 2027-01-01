use crate::MatchOptions;

const MAX_LETTERS: usize = 64;
const MAX_SYLLABLE: usize = 6;

fn normalize_letter(c: char) -> Option<char> {
    match c {
        'ü' | 'Ü' => Some('v'),
        'a'..='z' | 'A'..='Z' => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

pub(crate) fn syllable(value: &str) -> Option<String> {
    let normalized: String = value.chars().map(normalize_letter).collect::<Option<_>>()?;
    (1..=MAX_SYLLABLE)
        .contains(&normalized.len())
        .then_some(normalized)
}

// Derived order is also the search priority. Each step consumes at least one
// letter, so all three counts fit in u8 even before filtering out extra edits.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Cost {
    edits: u8,
    fuzzy: u8,
    incomplete: u8,
}

impl Cost {
    pub fn exact(self) -> bool {
        self == Self::default()
    }

    pub fn mixed(self, syllables: u32) -> bool {
        self.edits == 0 && self.fuzzy == 0 && (1..syllables).contains(&u32::from(self.incomplete))
    }

    pub fn corrected(self) -> bool {
        self.edits > 0
    }

    pub fn plus(self, other: Self) -> Option<Self> {
        let edits = self.edits + other.edits;
        (edits <= 1).then_some(Self {
            edits,
            fuzzy: self.fuzzy + other.fuzzy,
            incomplete: self.incomplete + other.incomplete,
        })
    }
}

pub(crate) struct Step {
    pub id: usize,
    pub end: usize,
    pub cost: Cost,
}

fn initial(s: &str) -> &str {
    if s.starts_with("zh") || s.starts_with("ch") || s.starts_with("sh") {
        &s[..2]
    } else if b"aeiouv".contains(&s.as_bytes()[0]) {
        ""
    } else {
        &s[..1]
    }
}

// Only change the onset or a final. For example n/l must not change the
// closing n of "an". A pair can also describe two complete syllables.
fn substitute(s: &str, from: &str, to: &str) -> Option<String> {
    if s == from || initial(s) == from {
        Some(format!("{to}{}", &s[from.len()..]))
    } else if initial(from).is_empty() {
        s.strip_suffix(from).map(|base| format!("{base}{to}"))
    } else {
        None
    }
}

// The inputs are ASCII. At the first difference there is only one place
// left to insert, delete, replace or transpose adjacent letters.
fn one_edit(a: &[u8], b: &[u8]) -> bool {
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[i..], &b[i..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => a == &b[1..],
        std::cmp::Ordering::Greater => &a[1..] == b,
        std::cmp::Ordering::Equal => {
            (!a.is_empty() && a[1..] == b[1..])
                || (a.len() >= 2 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..])
        }
    }
}

fn add_spelling(
    steps: &mut StepList,
    input: &str,
    start: usize,
    id: usize,
    spelling: &str,
    cost: Cost,
    correction: bool,
) {
    let mut add = |len, cost| {
        steps.push(Step {
            id,
            end: start + len,
            cost,
        })
    };
    let n = spelling.len();
    let abbreviated = Cost {
        incomplete: 1,
        ..cost
    };
    if input.starts_with(spelling) {
        add(n, cost);
    }
    if n > 1 && input.as_bytes()[0] == spelling.as_bytes()[0] {
        add(1, abbreviated);
        let onset = initial(spelling);
        if onset.len() == 2 && input.starts_with(onset) {
            add(2, abbreviated);
        }
    }
    if correction {
        for len in n.saturating_sub(1).max(1)..=(n + 1).min(input.len()) {
            if one_edit(&input.as_bytes()[..len], spelling.as_bytes()) {
                add(
                    len,
                    Cost {
                        edits: 1,
                        incomplete: 0,
                        ..cost
                    },
                );
            }
        }
    }
}

type StepList = Vec<Step>;

pub(crate) struct Segments {
    pub steps: Vec<StepList>,
    // Indexed by normalized offset. Separators between syllables belong to
    // the preceding range so consuming a candidate leaves the next spelling.
    pub raw_ends: Vec<usize>,
}

// Keep alternatives as edges between input offsets. Never enumerate the
// Cartesian product of all possible pinyin segmentations.
pub(crate) fn segments(
    raw: &str,
    syllables: &[String],
    options: &MatchOptions,
) -> Option<Segments> {
    if raw.len() > MAX_LETTERS * 4 {
        return None;
    }
    let mut input = String::new();
    let mut ends = Vec::new();
    let mut raw_ends = vec![0];
    for (offset, c) in raw.char_indices() {
        if matches!(c, '\'' | '’') {
            ends.resize(input.len(), input.len());
        } else if !c.is_whitespace() {
            if !input.is_empty() {
                raw_ends.push(offset);
            }
            input.push(normalize_letter(c)?);
        }
    }
    if input.is_empty() || input.len() > MAX_LETTERS {
        return None;
    }
    ends.resize(input.len(), input.len());
    raw_ends.push(raw.len());
    let mut starting_with = [0u64; 26];
    let mut next_letter = [0u64; 26];
    for (start, (letter, &end)) in input.bytes().zip(&ends).enumerate() {
        starting_with[usize::from(letter - b'a')] |= 1 << start;
        if start + 1 < end {
            let next = input.as_bytes()[start + 1];
            next_letter[usize::from(next - b'a')] |= 1 << start;
        }
    }
    let all_offsets = u64::MAX >> (64 - input.len());
    let mut pairs = Vec::new();
    for (a, b) in &options.fuzzy_pairs {
        if let (Some(a), Some(b)) = (syllable(a), syllable(b)) {
            if a != b {
                pairs.push((a.clone(), b.clone()));
                pairs.push((b, a));
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();

    let mut steps: Vec<StepList> = (0..input.len()).map(|_| Vec::new()).collect();
    for (id, s) in syllables.iter().enumerate() {
        let mut add = |spelling: &str, fuzzy| {
            let letters = spelling.as_bytes();
            let first = usize::from(letters[0] - b'a');
            let mut offsets = starting_with[first];
            if options.correction {
                if let Some(&second) = letters.get(1) {
                    let second = usize::from(second - b'a');
                    // After one edit, one of the first two letters must still
                    // occur within the first two positions of this syllable.
                    offsets |= next_letter[first] | starting_with[second] | next_letter[second];
                } else {
                    offsets = all_offsets;
                }
            }
            while offsets != 0 {
                let start = offsets.trailing_zeros() as usize;
                offsets &= offsets - 1;
                let part = &input[start..ends[start]];
                let starts_group = start == 0 || ends[start - 1] == start;
                // Glued interjections and the erhua suffix compete with ordinary initials.
                let ambiguous_initial = matches!(spelling, "m" | "n" | "ng" | "r")
                    && !(starts_group && part.len() == spelling.len());
                let cost = Cost {
                    fuzzy: u8::from(fuzzy),
                    incomplete: u8::from(ambiguous_initial),
                    ..Cost::default()
                };
                add_spelling(
                    &mut steps[start],
                    part,
                    start,
                    id,
                    spelling,
                    cost,
                    options.correction,
                );
            }
        };
        add(s, false);
        for (from, to) in &pairs {
            if let Some(variant) = substitute(s, from, to) {
                add(&variant, true);
            }
        }
    }
    // Complete a trailing syllable prefix only if it ends in the current
    // group and is not already a full syllable at that offset.
    let end = input.len();
    let last_group = ends.partition_point(|&group_end| group_end < end);
    let first_completion = last_group.max(end.saturating_sub(MAX_SYLLABLE - 1));
    for (start, list) in steps
        .iter_mut()
        .enumerate()
        .take(end.saturating_sub(1))
        .skip(first_completion)
    {
        if list.iter().any(|step| step.end == end && step.cost.exact()) {
            continue;
        }
        let prefix = &input[start..];
        for (id, spelling) in syllables.iter().enumerate() {
            if spelling.len() > prefix.len() && spelling.starts_with(prefix) {
                list.push(Step {
                    id,
                    end,
                    cost: Cost {
                        incomplete: 1,
                        ..Cost::default()
                    },
                });
            }
        }
    }
    for list in &mut steps {
        list.sort_unstable_by_key(|step| (step.id, step.end, step.cost));
        list.dedup_by_key(|step| (step.id, step.end));
    }
    Some(Segments { steps, raw_ends })
}
