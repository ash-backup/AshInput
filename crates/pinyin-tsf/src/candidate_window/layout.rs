use super::{Presentation, UiAction};
use crate::session::CandidateView;
use crate::session::{PanelKind, SymbolCategory};
use pinyin_engine::CandidateKind;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use windows::Win32::Foundation::{POINT, RECT, SIZE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Scale(pub u32);

impl Scale {
    pub fn px(self, dip: i32) -> i32 {
        ((i64::from(dip) * i64::from(self.0) + 48) / 96) as i32
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Font {
    Candidate,
    Header,
    Number,
    Detail,
    Button,
    Notice,
}

pub(super) trait Measure {
    fn width(&self, font: Font, text: &str) -> i32;
    fn prefix_width(&self, font: Font, text: &str, end: usize) -> i32;
    fn height(&self, font: Font) -> i32;
    fn rare_glyph(&self, text: &str) -> String;
}

// Page capacity probes and the displayed page repeat many measurements. Keep
// candidate text in this cache only for the duration of one layout build.
struct LayoutMeasurements<'a, M> {
    fonts: &'a M,
    widths: RefCell<[HashMap<String, i32>; 6]>,
}

impl<M: Measure> Measure for LayoutMeasurements<'_, M> {
    fn width(&self, font: Font, text: &str) -> i32 {
        let mut widths = self.widths.borrow_mut();
        let font_widths = &mut widths[font as usize];
        if let Some(&width) = font_widths.get(text) {
            return width;
        }
        let width = self.fonts.width(font, text);
        font_widths.insert(text.to_owned(), width);
        width
    }

    fn prefix_width(&self, font: Font, text: &str, end: usize) -> i32 {
        self.fonts.prefix_width(font, text, end)
    }

    fn height(&self, font: Font) -> i32 {
        self.fonts.height(font)
    }

    fn rare_glyph(&self, text: &str) -> String {
        self.fonts.rare_glyph(text)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    Candidate(usize),
    Action(UiAction),
}

#[derive(PartialEq)]
pub(super) struct Item {
    pub target: Target,
    pub bounds: RECT,
    pub enabled: bool,
    pub name: String,
    pub shortcut: Option<String>,
}

pub(super) struct Text {
    pub font: Font,
    pub value: String,
    pub bounds: RECT,
    pub center: bool,
    pub secondary: bool,
}

pub(super) struct Row {
    pub item: Item,
    pub selected: bool,
    pub text: Vec<Text>,
}

pub(super) struct Button {
    pub item: Item,
    pub label: &'static str,
    pub selected: bool,
}

pub(super) struct Layout {
    pub size: SIZE,
    valid_height: (i32, i32),
    pub pad: Option<RECT>,
    pub raw: Option<Row>,
    pub rows: Vec<Row>,
    pub buttons: Vec<Button>,
    pub header: Text,
    pub header_scroll: i32,
    pub underline: Option<RECT>,
    pub caret: Option<RECT>,
    pub divider: RECT,
    pub empty: Option<Text>,
}

impl Layout {
    pub fn fits_height(&self, height: i32) -> bool {
        (self.valid_height.0..=self.valid_height.1).contains(&height)
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.raw
            .iter()
            .chain(&self.rows)
            .map(|row| &row.item)
            .chain(self.buttons.iter().map(|button| &button.item))
    }

    pub fn hit(&self, point: POINT) -> Option<Target> {
        self.items()
            .find(|item| item.enabled && contains(item.bounds, point))
            .map(|item| item.target)
    }

    pub fn tooltip_item(&self, target: Target) -> Option<&Item> {
        if target == Target::Action(UiAction::CommitRaw) {
            let raw = self.raw.as_ref()?;
            return (raw.item.enabled && raw.text.first()?.value != raw.item.name)
                .then_some(&raw.item);
        }
        self.buttons
            .iter()
            .map(|button| &button.item)
            .find(|item| item.enabled && item.target == target)
    }
}

pub(super) struct Tooltip {
    pub origin: POINT,
    pub size: SIZE,
    pub line_height: i32,
    pub lines: Vec<String>,
}

impl Tooltip {
    pub fn fit(
        item: &Item,
        fonts: &impl Measure,
        scale: Scale,
        card: RECT,
        work: RECT,
    ) -> Option<Self> {
        let gap = scale.px(6);
        let padding = 2 * scale.px(8);
        let line_height = fonts.height(Font::Detail) + scale.px(4);
        let label = match &item.shortcut {
            Some(key) if item.target != Target::Action(UiAction::CommitRaw) => {
                format!("{} · {key}", item.name)
            }
            _ => item.name.clone(),
        };
        let button_right = card.left + item.bounds.right;
        let button_top = card.top + item.bounds.top;
        // Prefer a separate card above or below. Near a screen edge a side can
        // offer more room, and narrower wrapping can keep it inside that side.
        for area in [
            RECT {
                top: card.bottom + gap,
                ..work
            },
            RECT {
                bottom: card.top - gap,
                ..work
            },
            RECT {
                left: card.right + gap,
                ..work
            },
            RECT {
                right: card.left - gap,
                ..work
            },
        ] {
            let width = scale.px(420).min(area.right - area.left);
            if width <= padding {
                continue;
            }
            let lines = wrap(fonts, Font::Detail, &label, width - padding);
            let size = SIZE {
                cx: lines
                    .iter()
                    .map(|line| fonts.width(Font::Detail, line))
                    .max()?
                    + padding,
                cy: lines.len() as i32 * line_height + 2 * scale.px(6),
            };
            if size.cx > width || size.cy > area.bottom - area.top {
                continue;
            }
            let origin = POINT {
                x: (button_right - size.cx).clamp(area.left, area.right - size.cx),
                y: button_top.clamp(area.top, area.bottom - size.cy),
            };
            return Some(Self {
                origin,
                size,
                line_height,
                lines,
            });
        }
        None
    }
}

pub(super) struct Placement {
    pub anchor: RECT,
    pub work: RECT,
    pub scale: Scale,
}

impl Placement {
    fn sides(&self) -> (i32, i32, i32, i32) {
        let margin = self.scale.px(8);
        let gap = self.scale.px(6);
        let top = self.work.top.saturating_add(margin);
        let bottom = self.work.bottom.saturating_sub(margin).max(top);
        let above = self.anchor.top.saturating_sub(gap).clamp(top, bottom);
        let below = self.anchor.bottom.saturating_add(gap).clamp(top, bottom);
        (top, above, below, bottom)
    }

    pub fn width(&self) -> i32 {
        (self.work.right - self.work.left - 2 * self.scale.px(8)).max(0)
    }

    pub fn height(&self) -> i32 {
        let (top, above, below, bottom) = self.sides();
        (above - top).max(bottom - below)
    }

    pub fn origin(&self, size: SIZE) -> POINT {
        let (top, above, below, bottom) = self.sides();
        let below_space = bottom - below;
        let above_space = above - top;
        let y = if below_space >= size.cy || (above_space < size.cy && below_space >= above_space) {
            below
        } else {
            above - size.cy
        };
        let left = self.work.left + self.scale.px(8);
        let right = (self.work.right - self.scale.px(8) - size.cx).max(left);
        POINT {
            x: self.anchor.left.clamp(left, right),
            y: y.clamp(top, (bottom - size.cy).max(top)),
        }
    }
}

pub(super) fn rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

pub(super) fn contains(bounds: RECT, point: POINT) -> bool {
    (bounds.left..bounds.right).contains(&point.x) && (bounds.top..bounds.bottom).contains(&point.y)
}

fn width(bounds: RECT) -> i32 {
    bounds.right - bounds.left
}

struct Words {
    word: String,
    reading: Option<String>,
    correction: Option<String>,
    name: String,
}

impl Words {
    fn page(view: &CandidateView, presentation: &Presentation, fonts: &impl Measure) -> Vec<Self> {
        view.preedit
            .candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| {
                let rare = candidate.kind == CandidateKind::RareCharacter;
                let reading = rare.then(|| {
                    if candidate.entry.pinyin.trim().is_empty() {
                        "读音待补".to_owned()
                    } else {
                        candidate.entry.pinyin.clone()
                    }
                });
                let word = if rare {
                    fonts.rare_glyph(&candidate.text)
                } else {
                    candidate.text.clone()
                };
                let correction = presentation
                    .corrections
                    .get(index)
                    .and_then(Option::as_deref)
                    .filter(|spelling| !spelling.is_empty())
                    .map(|spelling| format!("纠错 · {spelling}"));
                let mut name = candidate.text.clone();
                for detail in [&reading, &correction].into_iter().flatten() {
                    name.push_str("，");
                    name.push_str(detail);
                }
                Self {
                    word,
                    reading,
                    correction,
                    name,
                }
            })
            .collect()
    }
}

struct Grid<'a, M> {
    fonts: &'a M,
    scale: Scale,
    max_width: i32,
    max_height: i32,
    vertical: bool,
    row_height: i32,
    valid_height: Cell<(i32, i32)>,
}

impl<M: Measure> Grid<'_, M> {
    fn px(&self, dip: i32) -> i32 {
        self.scale.px(dip)
    }

    fn fits_height(&self, needed: i32) -> bool {
        let (minimum, maximum) = self.valid_height.get();
        let fits = needed <= self.max_height;
        self.valid_height.set(if fits {
            (minimum.max(needed), maximum)
        } else {
            (minimum, maximum.min(needed - 1))
        });
        fits
    }

    fn row(&self, data: &Words, index: usize, digit: usize, vertical: bool, available: i32) -> Row {
        let number = digit.to_string();
        let padding = self.px(10);
        let number_width = self.fonts.width(Font::Number, &number);
        let text_x = padding + number_width + self.px(6);
        let content = (available - text_x - padding).max(1);
        let reading_right = data
            .reading
            .as_ref()
            .filter(|_| vertical)
            .filter(|reading| {
                self.fonts.width(Font::Candidate, &data.word)
                    + self.px(10)
                    + self.fonts.width(Font::Detail, reading)
                    <= content
            });
        let mut words = wrap(self.fonts, Font::Candidate, &data.word, content);
        let detail_height = self.px(20).max(self.fonts.height(Font::Detail));
        let word_height = self.fonts.height(Font::Candidate);
        let stacked_details = i32::from(data.reading.is_some() && reading_right.is_none())
            + i32::from(data.correction.is_some());
        let reserved_height = self.px(if vertical { 62 + 26 + 3 + 8 } else { 62 + 8 })
            + detail_height * stacked_details;
        let available_height = self.max_height - reserved_height;
        let max_lines = (available_height / word_height).max(1) as usize;
        // Record the height range that preserves this line count, including
        // rows probed while checking other pages and layout orientations.
        let visible_lines = words.len().min(max_lines);
        if visible_lines > 1 {
            self.fits_height(reserved_height + visible_lines as i32 * word_height);
        }
        if words.len() > max_lines {
            self.fits_height(reserved_height + (max_lines as i32 + 1) * word_height);
            words.truncate(max_lines);
            if let Some(last) = words.last_mut() {
                *last = ellipsis(self.fonts, Font::Candidate, &format!("{last}…"), content);
            }
        }
        let word_width = words
            .iter()
            .map(|line| self.fonts.width(Font::Candidate, line))
            .max()
            .unwrap_or(0);
        let mut text = Vec::new();
        let mut y = self.px(4);
        let mut widest = word_width;
        let mut line = |font, value: String, x, y, measured, height, secondary| {
            text.push(Text {
                font,
                value,
                bounds: rect(x, y, measured, height),
                center: false,
                secondary,
            });
        };
        line(
            Font::Number,
            number,
            padding,
            y + (word_height - self.fonts.height(Font::Number)) / 2,
            number_width,
            self.fonts.height(Font::Number),
            true,
        );
        for word in words {
            line(
                Font::Candidate,
                word,
                text_x,
                y,
                word_width.min(content),
                word_height,
                false,
            );
            y += word_height;
        }
        if let Some(reading) = reading_right {
            let measured = self.fonts.width(Font::Detail, reading);
            line(
                Font::Detail,
                reading.clone(),
                text_x + word_width + self.px(10),
                self.px(4) + (word_height - detail_height) / 2,
                measured,
                detail_height,
                true,
            );
            widest += self.px(10) + measured;
        } else if let Some(reading) = &data.reading {
            for reading in wrap(self.fonts, Font::Detail, reading, content) {
                let measured = self.fonts.width(Font::Detail, &reading).min(content);
                widest = widest.max(measured);
                line(
                    Font::Detail,
                    reading,
                    text_x,
                    y,
                    measured,
                    detail_height,
                    true,
                );
                y += detail_height;
            }
        }
        if let Some(correction) = &data.correction {
            for correction in wrap(self.fonts, Font::Detail, correction, content) {
                let measured = self.fonts.width(Font::Detail, &correction).min(content);
                widest = widest.max(measured);
                line(
                    Font::Detail,
                    correction,
                    text_x,
                    y,
                    measured,
                    detail_height,
                    true,
                );
                y += detail_height;
            }
        }
        let natural_height = y + self.px(4);
        let height = natural_height.max(self.px(self.row_height));
        for line in &mut text {
            line.bounds.top += (height - natural_height) / 2;
            line.bounds.bottom += (height - natural_height) / 2;
        }
        Row {
            item: Item {
                target: Target::Candidate(index),
                bounds: rect(0, 0, (text_x + widest + padding).min(available), height),
                enabled: true,
                name: format!("第 {digit} 项，{}", data.name),
                shortcut: Some(digit.to_string()),
            },
            selected: false,
            text,
        }
    }

    fn body(
        &self,
        page: &[Words],
        start: usize,
        highlight: Option<usize>,
    ) -> Option<(Vec<Row>, i32, i32, bool)> {
        if !self.vertical {
            if let Some(body) = self.arrange(page, start, highlight, false) {
                return Some(body);
            }
        }
        self.arrange(page, start, highlight, true)
    }

    fn arrange(
        &self,
        page: &[Words],
        start: usize,
        highlight: Option<usize>,
        vertical: bool,
    ) -> Option<(Vec<Row>, i32, i32, bool)> {
        let inner_width = self.max_width - 2 * self.px(10);
        let paging = self.px(55);
        let has_paging = !page.is_empty();
        let limit = inner_width - if !vertical && has_paging { paging } else { 0 };
        if limit < self.px(36) {
            return None;
        }
        let mut rows = Vec::with_capacity(page.len());
        let mut x = 0;
        let mut y = 0;
        let mut line_height = 0;
        let mut widest = 0;
        let mut second_line = false;
        for (offset, entry) in page.iter().enumerate() {
            let index = start + offset;
            let mut row = self.row(entry, index, offset + 1, vertical, limit);
            row.selected = highlight == Some(index);
            let row_width = width(row.item.bounds);
            let row_height = row.item.bounds.bottom;
            if !vertical && x + row_width > limit {
                if second_line {
                    return None;
                }
                second_line = true;
                y += line_height + self.px(3);
                x = 0;
                line_height = 0;
            }
            row.item.bounds = rect(x, y, row_width, row_height);
            rows.push(row);
            widest = widest.max(x + row_width);
            if vertical {
                y += row_height + self.px(3);
            } else {
                line_height = line_height.max(row_height);
                x += row_width + self.px(3);
            }
        }
        let (body_width, body_height) = if !has_paging {
            (0, self.px(36))
        } else if vertical {
            (widest.max(paging), y + self.px(26))
        } else {
            (widest + paging, y + line_height)
        };
        self.fits_height(self.px(62) + body_height).then_some((
            rows,
            body_width,
            body_height,
            vertical,
        ))
    }
}

pub(super) enum Fit {
    Draw(Layout),
    Resize(usize),
    Unavailable,
}

pub(super) fn build(
    view: &CandidateView,
    presentation: &Presentation,
    fonts: &impl Measure,
    place: &Placement,
) -> Fit {
    let scale = place.scale;
    let px = |dip| scale.px(dip);
    let panel = presentation.panel.as_ref();
    if let Some(panel) = panel.filter(|panel| panel.kind == PanelKind::Handwriting) {
        return handwriting(panel, presentation, place);
    }
    let show_raw = panel.is_none() && !view.rare_active && !view.preedit.raw.is_empty();
    let raw_height = if show_raw { px(32) } else { 0 };
    let body_top = px(52) + raw_height;
    let accounts = panel.is_some_and(|panel| panel.kind == PanelKind::Accounts);
    let category = panel.and_then(|panel| match panel.kind {
        PanelKind::Symbols(category) => Some(category),
        _ => None,
    });
    let fonts = &LayoutMeasurements {
        fonts,
        widths: RefCell::default(),
    };
    let grid = Grid {
        fonts,
        scale,
        max_width: place.width().min(if accounts { px(260) } else { i32::MAX }),
        max_height: place.height() - raw_height,
        vertical: accounts || presentation.appearance.vertical_candidates,
        row_height: if accounts { 44 } else { 36 },
        valid_height: Cell::new((0, i32::MAX - raw_height)),
    };
    if grid.max_width < px(185) {
        return Fit::Unavailable;
    }
    let words = panel.map_or_else(
        || Words::page(view, presentation, fonts),
        |panel| {
            panel
                .rows
                .iter()
                .map(|(label, _)| Words {
                    word: label.clone(),
                    reading: None,
                    correction: None,
                    name: label.clone(),
                })
                .collect()
        },
    );
    let count = words.len();
    let configured = if accounts {
        6
    } else {
        usize::from(presentation.appearance.candidate_limit.clamp(1, 9))
    };
    // Check complete pages, including the ones currently offscreen. The last
    // shorter page must not grow the capacity and move its own boundaries.
    let page_size = panel.map_or(view.page_size, |panel| panel.capacity);
    let mut capacity = page_size.max(1);
    if count != 0 && presentation.resize_page.is_some() {
        let fits = |size| {
            words
                .chunks(size)
                .all(|page| grid.body(page, 0, None).is_some())
        };
        capacity = (1..=configured.min(count))
            .rev()
            .find(|size| fits(*size))
            .unwrap_or(1);
        if capacity == count && configured > count {
            capacity = configured;
        }
        if capacity != page_size {
            return Fit::Resize(capacity);
        }
    }
    let start = panel
        .map_or(view.page_start, |panel| panel.range().start)
        .min(count);
    let end = start.saturating_add(capacity).min(count);
    let page = &words[start..end];
    let highlight = panel.map_or(view.highlight, |panel| Some(panel.selection));
    let Some((mut rows, body_width, body_height, vertical)) = grid.body(page, start, highlight)
    else {
        return Fit::Unavailable;
    };
    let candidate = view.preedit.candidates.first();
    let association =
        panel.is_none() && candidate.is_some_and(|entry| entry.kind == CandidateKind::Association);
    let composing = panel.is_none() && !view.preedit.raw.is_empty() && !association;
    let draft = view.preedit.syllable.as_ref().filter(|_| composing);
    let show_syllable = composing && view.preedit.can_toggle_syllable;
    let toggle_width = if show_syllable { px(42) } else { 0 };
    let header = if accounts {
        "切换账号".into()
    } else if category.is_some() {
        String::new()
    } else if association {
        presentation
            .association
            .as_ref()
            .map_or_else(|| "联想".into(), |prefix| format!("联想 · {prefix}"))
    } else if composing {
        view.preedit.display_text().to_owned()
    } else if view.rare_active {
        "输入组成部分，如 huo huo".into()
    } else {
        String::new()
    };
    let minimum = if accounts {
        260
    } else if category.is_some() {
        280
    } else {
        250
    };
    let header_advance = fonts.width(Font::Header, &header);
    let width = (body_width + 2 * px(10))
        .max(px(minimum))
        .min(grid.max_width)
        .max((header_advance + px(142) + toggle_width).min(grid.max_width));
    let height = px(62) + raw_height + body_height;
    let raw = show_raw.then(|| {
        let name = format!("英文原文  {}", view.preedit.raw);
        let bounds = rect(px(10), px(48), width - 2 * px(10), px(26));
        let padding = px(8);
        let available = bounds.right - bounds.left - 2 * padding;
        Row {
            item: Item {
                target: Target::Action(UiAction::CommitRaw),
                bounds,
                enabled: presentation.action.is_some(),
                name: name.clone(),
                shortcut: Some("Enter".into()),
            },
            selected: false,
            text: vec![Text {
                font: Font::Detail,
                value: ellipsis(fonts, Font::Detail, &name, available),
                bounds: rect(padding, 0, available, bounds.bottom - bounds.top),
                center: false,
                secondary: false,
            }],
        }
    });
    let status_left = width - px(10 + 4 * 26);
    let toggle_left = status_left - toggle_width;
    let header_bounds = rect(px(10), px(8), toggle_left - px(19), px(26));
    let header_width = header_bounds.right - header_bounds.left;
    let active = draft
        .map(|draft| draft.active.clone())
        .filter(|active| !active.is_empty() && header.get(active.clone()).is_some());
    let (header_scroll, underline) = active.map_or((0, None), |active| {
        // Measure both boundaries in the face used to draw the entire preedit.
        let start = fonts.prefix_width(Font::Header, &header, active.start);
        let end = fonts.prefix_width(Font::Header, &header, active.end);
        let scroll = (end - header_width).clamp(0, start);
        let left = header_bounds.left + start - scroll;
        let right = (header_bounds.left + end - scroll).min(header_bounds.right);
        let underline = (left < right).then(|| rect(left, px(30), right - left, px(2)));
        (scroll, underline)
    });
    let header_value = if draft.is_some() {
        header
    } else if composing {
        tail(fonts, Font::Header, &header, header_width)
    } else {
        ellipsis(fonts, Font::Header, &header, header_width)
    };
    let caret = (composing && draft.is_none()).then(|| {
        rect(
            px(10) + fonts.width(Font::Header, &header_value) + px(2),
            px(13),
            (scale.px(3) + 1) / 2,
            px(17),
        )
    });
    let header = Text {
        font: Font::Header,
        value: header_value,
        bounds: header_bounds,
        center: false,
        secondary: association,
    };
    let mut buttons = Vec::new();
    let modes = &presentation.modes;
    let states = [
        (
            UiAction::ToggleLanguage,
            if modes.english { "英" } else { "中" },
            if modes.english {
                "英文输入"
            } else {
                "中文输入"
            },
            modes.shortcuts.toggle_language.clone(),
        ),
        (
            UiAction::TogglePunctuation,
            if modes.western_punctuation {
                ".,"
            } else {
                "。，"
            },
            if modes.western_punctuation {
                "英文标点"
            } else {
                "中文标点"
            },
            modes.shortcuts.toggle_punctuation.clone(),
        ),
        (
            UiAction::ToggleScript,
            if modes.traditional { "繁" } else { "简" },
            if modes.traditional {
                "繁体字形"
            } else {
                "简体字形"
            },
            modes.shortcuts.toggle_script.clone(),
        ),
        (UiAction::Menu, "…", "更多选项", None),
    ];
    if let Some(current) = category {
        let tabs = width - px(20);
        for (index, category) in SymbolCategory::ALL.into_iter().enumerate() {
            let left = tabs * index as i32 / 4;
            let right = tabs * (index as i32 + 1) / 4;
            let label = category.label();
            let mut tab = button(
                UiAction::Category(category),
                label,
                label,
                None,
                rect(px(10) + left, px(8), right - left, px(26)),
                presentation.action.is_some(),
            );
            tab.selected = category == current;
            buttons.push(tab);
        }
    } else if panel.is_none() {
        if show_syllable {
            let (label, name) = if draft.is_some() {
                ("整词", "退出逐音节选字")
            } else {
                ("逐字", "进入逐音节选字")
            };
            buttons.push(button(
                UiAction::ToggleSyllable,
                label,
                name,
                Some("Shift+↓".into()),
                rect(toggle_left, px(8), toggle_width, px(26)),
                presentation.action.is_some(),
            ));
        }
        for (index, (action, label, name, shortcut)) in states.into_iter().enumerate() {
            buttons.push(button(
                action,
                label,
                name,
                shortcut,
                rect(status_left + px(index as i32 * 26), px(8), px(26), px(26)),
                presentation.action.is_some(),
            ));
        }
    }
    if !page.is_empty() {
        let paging_y = if vertical {
            body_top + body_height - px(26)
        } else {
            body_top + (body_height - px(26)) / 2
        };
        let keys = &modes.shortcuts;
        let (previous, next) = if accounts {
            (Some("PageUp".into()), Some("PageDown".into()))
        } else {
            (keys.candidate_page_up.clone(), keys.candidate_page_down.clone())
        };
        for (index, (action, label, name, key, enabled)) in [
            (UiAction::PageUp, "‹", "上一页", previous, start > 0),
            (UiAction::PageDown, "›", "下一页", next, end < count),
        ]
        .into_iter()
        .enumerate()
        {
            buttons.push(button(
                action,
                label,
                name,
                key.map(|key| match key.as_str() {
                    "ArrowLeft" => "←".into(),
                    "ArrowRight" => "→".into(),
                    _ => key,
                }),
                rect(width - px(62 - index as i32 * 26), paging_y, px(26), px(26)),
                enabled && presentation.action.is_some(),
            ));
        }
    }
    for row in &mut rows {
        let bounds = &mut row.item.bounds;
        bounds.left += px(10);
        bounds.right = if vertical {
            width - px(10)
        } else {
            bounds.right + px(10)
        };
        bounds.top += body_top;
        bounds.bottom += body_top;
    }
    let empty = (page.is_empty() && (!view.rare_active || composing)).then(|| {
        let hint = if draft.is_some() {
            "此音节无候选"
        } else if view.rare_active {
            "换个部件，或退格减少一项"
        } else {
            "未找到候选，空格或回车输入原文"
        };
        let available = width - 2 * px(10);
        Text {
            font: Font::Detail,
            value: ellipsis(fonts, Font::Detail, hint, available),
            bounds: rect(px(10), body_top, available, px(36)),
            center: false,
            secondary: true,
        }
    });
    let (minimum_height, maximum_height) = grid.valid_height.get();
    Fit::Draw(Layout {
        size: SIZE {
            cx: width,
            cy: height,
        },
        valid_height: (minimum_height + raw_height, maximum_height + raw_height),
        pad: None,
        raw,
        rows,
        buttons,
        header,
        header_scroll,
        underline,
        caret,
        divider: rect(px(10), px(43), width - 2 * px(10), px(1)),
        empty,
    })
}

// Keep the writing square fixed while the candidate count changes.
fn handwriting(panel: &super::Panel, presentation: &Presentation, place: &Placement) -> Fit {
    let px = |dip| place.scale.px(dip);
    let margin = px(12);
    let grid = px(180);
    let top = px(52);
    // At high DPI the caret may split the work area into two short halves.
    // Let origin() clamp the panel over the caret if neither side can fit it.
    let (work_top, _, _, work_bottom) = place.sides();
    let minimum = top + px(150) + margin;
    let available = place.height().max(minimum.min(work_bottom - work_top));
    let side = px(244)
        .min(available - top - margin)
        .min(place.width() - grid - margin * 3);
    if side < px(150) {
        return Fit::Unavailable;
    }
    let pad = rect(margin, top, side, side);
    let left = pad.right + margin;
    let width = left + grid + margin;
    let height = pad.bottom + margin;
    let page = panel.range();
    let count = panel.strokes.len();
    let shortcuts = &presentation.modes.shortcuts;
    let mut buttons = vec![
        button(
            UiAction::UndoStroke,
            "撤销",
            "撤销上一笔",
            Some("Backspace".into()),
            rect(width - px(158), px(7), px(48), px(28)),
            count > 0,
        ),
        button(
            UiAction::ClearStrokes,
            "清空",
            "清空笔迹",
            None,
            rect(width - px(108), px(7), px(48), px(28)),
            count > 0,
        ),
        button(
            UiAction::Dismiss,
            "关闭",
            "关闭手写面板",
            Some("Esc".into()),
            rect(width - px(58), px(7), px(48), px(28)),
            true,
        ),
    ];
    let footer = pad.bottom - px(31);
    let hint = if panel.rows.is_empty() {
        match count {
            0 => "按住鼠标左键书写",
            pinyin_handwriting::MAX_STROKES => "已达笔数上限，请重写",
            _ => "未匹配，请撤销或重写",
        }
        .to_owned()
    } else {
        buttons.extend([
            button(
                UiAction::PageUp,
                "‹",
                "上一页",
                shortcuts.candidate_page_up.clone(),
                rect(left, footer, px(46), px(30)),
                page.start > 0,
            ),
            button(
                UiAction::PageDown,
                "›",
                "下一页",
                shortcuts.candidate_page_down.clone(),
                rect(left + grid - px(46), footer, px(46), px(30)),
                page.end < panel.rows.len(),
            ),
        ]);
        format!(
            "{} / {}",
            page.start / panel.capacity + 1,
            panel.rows.len().div_ceil(panel.capacity)
        )
    };
    let cell_w = grid / 3;
    let cell_h = (footer - top - px(3)) / 3;
    let rows = page
        .enumerate()
        .map(|(i, index)| {
            let name = panel.rows[index].0.clone();
            let number = (i + 1).to_string();
            let bounds = rect(
                left + (i % 3) as i32 * cell_w,
                top + (i / 3) as i32 * cell_h,
                cell_w - px(2),
                cell_h - px(2),
            );
            Row {
                item: Item {
                    target: Target::Candidate(index),
                    bounds,
                    enabled: true,
                    name: name.clone(),
                    shortcut: Some(number.clone()),
                },
                selected: index == panel.selection,
                text: vec![
                    Text {
                        font: Font::Number,
                        value: number,
                        bounds: rect(0, 0, px(17), cell_h),
                        center: true,
                        secondary: true,
                    },
                    Text {
                        font: Font::Candidate,
                        value: name,
                        bounds: rect(px(12), 0, cell_w - px(15), cell_h),
                        center: true,
                        secondary: false,
                    },
                ],
            }
        })
        .collect();
    Fit::Draw(Layout {
        size: SIZE {
            cx: width,
            cy: height,
        },
        valid_height: if height == minimum {
            (0, minimum)
        } else {
            (height, i32::MAX)
        },
        pad: Some(pad),
        raw: None,
        rows,
        buttons,
        header: Text {
            value: format!("手写匹配 · {count} 笔"),
            font: Font::Header,
            bounds: rect(margin, px(7), width - px(175), px(28)),
            center: false,
            secondary: false,
        },
        header_scroll: 0,
        underline: None,
        caret: None,
        divider: rect(margin, px(42), width - 2 * margin, px(1)),
        empty: Some(Text {
            value: hint,
            font: Font::Detail,
            center: true,
            secondary: true,
            bounds: if panel.rows.is_empty() {
                rect(left, top, grid, side)
            } else {
                rect(left + px(46), footer, grid - px(92), px(30))
            },
        }),
    })
}

fn button(
    action: UiAction,
    label: &'static str,
    name: &str,
    shortcut: Option<String>,
    bounds: RECT,
    enabled: bool,
) -> Button {
    Button {
        item: Item {
            target: Target::Action(action),
            bounds,
            enabled,
            name: name.into(),
            shortcut,
        },
        label,
        selected: false,
    }
}

fn wrap(fonts: &impl Measure, font: Font, text: &str, available: i32) -> Vec<String> {
    if fonts.width(font, text) <= available {
        return vec![text.into()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for cluster in text.graphemes(true) {
        let previous = line.len();
        line.push_str(cluster);
        if previous != 0 && fonts.width(font, &line) > available {
            line.truncate(previous);
            lines.push(std::mem::take(&mut line));
            line.push_str(cluster);
        }
    }
    lines.push(line);
    lines
}

fn tail(fonts: &impl Measure, font: Font, text: &str, available: i32) -> String {
    if fonts.width(font, text) <= available {
        return text.into();
    }
    let mut start = text.len();
    for (index, _) in text.grapheme_indices(true).rev() {
        if fonts.width(font, &text[index..]) + fonts.width(font, "…") > available {
            break;
        }
        start = index;
    }
    format!("…{}", &text[start..])
}

pub(super) fn ellipsis(fonts: &impl Measure, font: Font, text: &str, available: i32) -> String {
    if fonts.width(font, text) <= available {
        return text.into();
    }
    let mut end = 0;
    for (index, cluster) in text.grapheme_indices(true) {
        let next = index + cluster.len();
        if fonts.width(font, &text[..next]) + fonts.width(font, "…") > available {
            break;
        }
        end = next;
    }
    format!("{}…", &text[..end])
}
