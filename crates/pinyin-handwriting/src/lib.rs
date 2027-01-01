//! Native adaptation of gugray/hanzi_lookup (LGPL-3.0), 2027-01-02.
//! See data/handwriting/README.md for source, changes and data license.
use std::sync::LazyLock;

/// Coordinates in the writing square, positive y downwards.
pub type Point = (u8, u8);
pub type Stroke = Vec<Point>;
pub const MAX_STROKES: usize = 48;
const MAX_SEGMENTS: usize = 64;

// Direction (one turn = 256), relative length, and packed 4-bit x/y midpoint.
type Segment = [u8; 3];

struct Template {
    character: char,
    strokes: usize,
    segments: &'static [Segment],
}

// Upstream bincode 1: u64 count, then UTF-8 char, u16 stroke count,
// u64 segment count and packed triples. Borrow directly from the DLL image.
fn take<const N: usize>(data: &mut &'static [u8]) -> &'static [u8; N] {
    let (head, rest) = data.split_first_chunk().unwrap();
    *data = rest;
    head
}

static TEMPLATES: LazyLock<Vec<Template>> = LazyLock::new(|| {
    let mut data = &include_bytes!("../../../data/handwriting/mmah.bin")[..];
    let count = u64::from_le_bytes(*take::<8>(&mut data));
    let mut templates = Vec::with_capacity(count as usize);
    for _ in 0..count {
        // All characters in this pinned dataset use three UTF-8 bytes.
        let character = std::str::from_utf8(take::<3>(&mut data))
            .unwrap()
            .chars()
            .next()
            .unwrap();
        let strokes = u16::from_le_bytes(*take::<2>(&mut data)) as usize;
        let len = u64::from_le_bytes(*take::<8>(&mut data)) as usize;
        let (segments, rest) = data.split_at(len * 3);
        data = rest;
        templates.push(Template {
            character,
            strokes,
            segments: segments.as_chunks().0,
        });
    }
    assert!(data.is_empty());
    templates
});

fn distance(a: Point, b: Point) -> f32 {
    let x = a.0.abs_diff(b.0) as f32;
    let y = a.1.abs_diff(b.1) as f32;
    (x * x + y * y).sqrt()
}

// HanziLookup's local and running length ratios detect corners and curves.
// Suppress tiny pivots from mouse jitter, keeping the stroke endpoints.
fn pivots(points: &[Point]) -> Vec<Point> {
    // Ignore adjacent pixel jitter before accumulating path length. Always
    // preserve pen-up, including taps and very short dot strokes.
    let mut sampled = vec![points[0]];
    for &point in points.iter().skip(1).take(points.len().saturating_sub(2)) {
        if distance(point, *sampled.last().unwrap()) >= 6. {
            sampled.push(point);
        }
    }
    sampled.push(*points.last().unwrap());
    let mut result = vec![points[0]];
    let mut running = 0.;
    for triple in sampled.windows(3) {
        let [a, b, c] = [triple[0], triple[1], triple[2]];
        let (ab, bc) = (distance(a, b), distance(b, c));
        running += ab;
        let start = *result.last().unwrap();
        if (ab + bc > 1.1 * distance(a, c) || running + bc > 1.09 * distance(start, c))
            && distance(start, b) >= 10.
        {
            result.push(b);
            running = 0.;
        }
    }
    let end = *points.last().unwrap();
    if result.len() > 1 && distance(*result.last().unwrap(), end) < 10. {
        result.pop();
    }
    result.push(end);
    result
}

fn analyze(strokes: &[Stroke]) -> Vec<Segment> {
    let (mut left, mut top, mut right, mut bottom) = (255, 255, 0, 0);
    for &(x, y) in strokes.iter().flatten() {
        left = left.min(x);
        right = right.max(x);
        top = top.min(y);
        bottom = bottom.max(y);
    }
    let side = (right - left).max(bottom - top).max(1) as f32;
    let center = |a: u8, b: u8, min: u8, max: u8| {
        let delta = a as f32 + b as f32 - min as f32 - max as f32;
        ((1. + delta / side) * 7.5).round() as u8
    };
    let mut segments = Vec::new();
    for stroke in strokes {
        for pair in pivots(stroke).windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let angle = (a.1 as f32 - b.1 as f32).atan2(b.0 as f32 - a.0 as f32);
            let direction = (angle * 256. / std::f32::consts::TAU).round() as i32 as u8;
            let length = (distance(a, b) * 255. / (side * std::f32::consts::SQRT_2)).round() as u8;
            let pos = center(a.0, b.0, left, right) << 4 | center(a.1, b.1, top, bottom);
            // A mouse tap counts as a short dot, including inside longer characters.
            segments.push([direction, length.max(8), pos]);
        }
    }
    segments
}

// Sample the original monotone cubic Bézier scoring curves once.
fn curve(x: f32, (x1, y1): (f32, f32), (x2, y2): (f32, f32), y0: f32) -> f32 {
    let cubic = |t: f32, a: f32, b: f32, c: f32| {
        let u = 1. - t;
        u * u * u * a + 3. * u * t * (u * b + t * c) + t * t * t
    };
    let (mut low, mut high) = (0., 1.);
    for _ in 0..18 {
        let mid = (low + high) / 2.;
        if cubic(mid, 0., x1, x2) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    cubic(high, y0, y1, y2)
}

static DIRECTION: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| curve(i as f32 / 256., (0.5, 1.), (0.25, -2.), 1.)));
static LENGTH: LazyLock<[f32; 129]> =
    LazyLock::new(|| std::array::from_fn(|i| curve(i as f32 / 129., (0.25, 1.), (0.75, 1.), 0.)));
static POSITION: LazyLock<[f32; 451]> =
    LazyLock::new(|| std::array::from_fn(|i| 1. - (i as f32).sqrt() / 22.));

fn similarity([dir, len, pos]: Segment, [d, l, p]: Segment) -> f32 {
    let mut angle = DIRECTION[dir.abs_diff(d) as usize];
    // Direction matters less for short dots.
    angle += (1. - angle).min(1.) * (1. - len as f32 / 64.).max(0.);
    let ratio = (len.min(l) as f32 * 128. / len.max(l) as f32).round() as usize;
    let score = angle * LENGTH[ratio];
    let dx = (pos >> 4).abs_diff(p >> 4) as usize;
    let dy = (pos & 15).abs_diff(p & 15) as usize;
    let proximity = POSITION[dx * dx + dy * dy];
    if score > 0. {
        score * proximity
    } else {
        score / proximity
    }
}

// Banded alignment, with a penalty for skipped segments in either sequence.
fn score(input: &[Segment], template: &[Segment], band: usize) -> f32 {
    const SKIP: f32 = 1.75 / 256.;
    let n = template.len();
    let mut row: [f32; MAX_SEGMENTS + 1] = std::array::from_fn(|i| -0.33 * 1.75 * i as f32);
    for (i, &a) in input.iter().enumerate() {
        let start = i.saturating_sub(band);
        let end = (i + band + 1).min(n);
        let mut diagonal = row[start];
        row[start] = if start == 0 {
            -0.33 * 1.75 * (i + 1) as f32
        } else {
            f32::NEG_INFINITY
        };
        for j in start..end {
            let b = template[j];
            let skip = (row[j + 1] - a[1] as f32 * SKIP).max(row[j] - b[1] as f32 * SKIP);
            let paired = diagonal + similarity(a, b);
            diagonal = row[j + 1];
            row[j + 1] = skip.max(paired);
        }
        if end < n {
            row[end + 1] = f32::NEG_INFINITY;
        }
    }
    row[n]
}

/// Rank the closest complete characters for the strokes written so far.
pub fn recognize(strokes: &[Stroke], limit: usize) -> Vec<char> {
    if limit == 0
        || strokes.is_empty()
        || strokes.len() > MAX_STROKES
        || strokes.iter().any(Vec::is_empty)
    {
        return Vec::new();
    }
    let input = analyze(strokes);
    if input.len() > MAX_SEGMENTS {
        return Vec::new();
    }
    let band = (input.len() / 3).max(2);
    let tolerance = (strokes.len() + 2) / 5;
    let mut results = Vec::new();
    for template in TEMPLATES.iter() {
        if template.strokes.abs_diff(strokes.len()) > tolerance
            || template.segments.len().abs_diff(input.len()) > band
        {
            continue;
        }
        let mut value = score(&input, template.segments, band);
        if strokes.len() == template.strokes {
            value += value.abs() * 0.01 * 10usize.saturating_sub(strokes.len()) as f32;
        }
        results.push((value, template.character));
    }
    results.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    results.into_iter().take(limit).map(|(_, ch)| ch).collect()
}

#[cfg(test)]
mod tests;
