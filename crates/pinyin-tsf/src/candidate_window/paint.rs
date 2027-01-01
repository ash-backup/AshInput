use super::layout::{self, rect, Font, Layout, Measure, Scale, Target, Text};
use super::theme::{Color, Palette};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteGdiInterop, DWRITE_FACTORY_TYPE_SHARED,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

struct Device(HDC);

impl Device {
    fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.0) };
    }
}

struct OwnedObject(HGDIOBJ);

impl Drop for OwnedObject {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0) };
    }
}

struct Selected(HDC, HGDIOBJ);

impl Selected {
    fn new(dc: HDC, object: HGDIOBJ) -> Self {
        Self(dc, unsafe { SelectObject(dc, object) })
    }
}

impl Drop for Selected {
    fn drop(&mut self) {
        unsafe { SelectObject(self.0, self.1) };
    }
}

pub(super) struct Fonts {
    device: Device,
    fonts: [(OwnedObject, OwnedObject); 6],
    heights: [Cell<Option<i32>>; 6],
    rare: [OwnedObject; 2],
    glyph_lookup: Option<IDWriteGdiInterop>,
}

impl Fonts {
    pub fn new(scale: Scale, font_size: u8) -> Option<Self> {
        let device = Device::new()?;
        let create = |size, face| {
            let font = unsafe {
                CreateFontW(
                    -scale.px(size),
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    face,
                )
            };
            OwnedObject(font.into())
        };
        let size = i32::from(font_size.clamp(16, 24));
        let variable = create(16, w!("Segoe UI Variable Text"));
        let latin = {
            let _selected = Selected::new(device.0, variable.0);
            let mut face = [0; LF_FACESIZE as usize];
            unsafe { GetTextFaceW(device.0, Some(&mut face)) };
            let end = face
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(face.len());
            if String::from_utf16_lossy(&face[..end]).eq_ignore_ascii_case("Segoe UI Variable Text")
            {
                w!("Segoe UI Variable Text")
            } else {
                w!("Segoe UI")
            }
        };
        let fonts = [size, 16, 13, 14, 13, 14]
            .map(|size| (create(size, latin), create(size, w!("Microsoft YaHei UI"))));
        let rare = [create(size, w!("SimSun-ExtB")), create(size, w!("SimSun"))];
        let glyph_lookup = unsafe {
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                .and_then(|factory| factory.GetGdiInterop())
        }
        .ok();
        Some(Self {
            device,
            fonts,
            heights: Default::default(),
            rare,
            glyph_lookup,
        })
    }

    fn font(&self, kind: Font, text: &str) -> HGDIOBJ {
        let (latin, chinese) = &self.fonts[kind as usize];
        if text.chars().all(|character| (character as u32) < 0x2e80) {
            return latin.0;
        }
        if kind == Font::Candidate && text.chars().count() == 1 {
            let glyph = text.chars().next().unwrap();
            for font in [chinese, &self.rare[0], &self.rare[1]] {
                if self.has_glyph(font.0, glyph) {
                    return font.0;
                }
            }
        }
        chinese.0
    }

    fn has_glyph(&self, font: HGDIOBJ, character: char) -> bool {
        let _selected = Selected::new(self.device.0, font);
        let mut glyph = 0;
        let codepoint = u32::from(character);
        if let Ok(unit) = u16::try_from(codepoint) {
            let found = unsafe {
                GetGlyphIndicesW(
                    self.device.0,
                    PCWSTR(&unit),
                    1,
                    &mut glyph,
                    GGI_MARK_NONEXISTING_GLYPHS,
                )
            };
            found != GDI_ERROR as u32 && glyph != 0xffff && glyph != 0
        } else {
            // Look up the scalar in the selected GDI face without splitting UTF-16 surrogates.
            self.glyph_lookup.as_ref().is_some_and(|interop| unsafe {
                interop
                    .CreateFontFaceFromHdc(self.device.0)
                    .and_then(|face| face.GetGlyphIndices(&codepoint, 1, &mut glyph))
                    .is_ok()
                    && glyph != 0
            })
        }
    }
}

impl Measure for Fonts {
    fn width(&self, font: Font, text: &str) -> i32 {
        self.prefix_width(font, text, text.len())
    }

    fn prefix_width(&self, font: Font, text: &str, end: usize) -> i32 {
        if end == 0 {
            return 0;
        }
        let utf16: Vec<_> = text[..end].encode_utf16().collect();
        let _selected = Selected::new(self.device.0, self.font(font, text));
        let mut size = SIZE::default();
        let _ = unsafe { GetTextExtentPoint32W(self.device.0, &utf16, &mut size) };
        size.cx
    }

    fn height(&self, font: Font) -> i32 {
        let cached = &self.heights[font as usize];
        if let Some(height) = cached.get() {
            return height;
        }
        let mut metrics = TEXTMETRICW::default();
        let _selected = Selected::new(self.device.0, self.fonts[font as usize].1 .0);
        if !unsafe { GetTextMetricsW(self.device.0, &mut metrics).as_bool() } {
            return 1;
        }
        let height = metrics.tmHeight.max(1);
        cached.set(Some(height));
        height
    }

    fn rare_glyph(&self, text: &str) -> String {
        if text.chars().count() != 1 {
            return text.into();
        }
        let glyph = text.chars().next().unwrap();
        if self.has_glyph(self.font(Font::Candidate, text), glyph) {
            text.into()
        } else {
            format!("U+{:04X}", glyph as u32)
        }
    }
}

pub(super) fn offset(bounds: RECT, x: i32, y: i32) -> RECT {
    RECT {
        left: bounds.left + x,
        top: bounds.top + y,
        right: bounds.right + x,
        bottom: bounds.bottom + y,
    }
}

pub(super) struct Canvas<'a> {
    dc: HDC,
    fonts: &'a Fonts,
    inset: i32,
    scale: Scale,
}

impl Canvas<'_> {
    #[cfg(test)]
    pub fn has_ink(&self, bounds: RECT, background: Color) -> bool {
        let bounds = offset(bounds, self.inset, self.inset);
        (bounds.top..bounds.bottom).any(|y| {
            (bounds.left..bounds.right).any(|x| {
                let pixel = unsafe { GetPixel(self.dc, x, y) };
                pixel.0 != u32::MAX && pixel != background.gdi()
            })
        })
    }

    fn fill(&self, bounds: RECT, color: Color, radius: i32) {
        let b = offset(bounds, self.inset, self.inset);
        let brush = unsafe { CreateSolidBrush(color.gdi()) };
        let _brush = OwnedObject(brush.into());
        unsafe {
            if radius == 0 {
                FillRect(self.dc, &b, brush);
            } else {
                let region = CreateRoundRectRgn(
                    b.left,
                    b.top,
                    b.right + 1,
                    b.bottom + 1,
                    radius * 2,
                    radius * 2,
                );
                let _region = OwnedObject(region.into());
                let _ = FillRgn(self.dc, region, brush);
            }
        }
    }

    fn label(&self, value: &str, font: Font, bounds: RECT, center: bool, color: Color) {
        // Symbol tabs replace the header. DrawTextW can dereference the
        // dangling pointer of an empty Vec even with a zero character count.
        if value.is_empty() {
            return;
        }
        let mut b = offset(bounds, self.inset, self.inset);
        let mut utf16: Vec<_> = value.encode_utf16().collect();
        let _selected = Selected::new(self.dc, self.fonts.font(font, value));
        unsafe {
            SetTextColor(self.dc, color.gdi());
            DrawTextW(
                self.dc,
                &mut utf16,
                &mut b,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if center { DT_CENTER } else { DT_LEFT },
            );
        }
    }

    fn text(&self, text: &Text, x: i32, y: i32, color: Color) {
        self.label(
            &text.value,
            text.font,
            offset(text.bounds, x, y),
            text.center,
            color,
        );
    }

    pub fn handwriting(
        &self,
        pad: RECT,
        palette: &Palette,
        strokes: &[pinyin_handwriting::Stroke],
        current: &pinyin_handwriting::Stroke,
    ) {
        let px = |dip| self.scale.px(dip).max(1);
        let side = pad.right - pad.left;
        let edge = px(1);
        self.fill(pad, palette.outline, px(7));
        self.fill(
            rect(
                pad.left + edge,
                pad.top + edge,
                side - 2 * edge,
                side - 2 * edge,
            ),
            palette.card,
            px(6),
        );
        let guide = OwnedObject(unsafe { CreatePen(PS_DOT, 1, palette.outline.gdi()) }.into());
        let origin = offset(pad, self.inset, self.inset);
        {
            let _selected = Selected::new(self.dc, guide.0);
            let line = |x, y, end_x, end_y| unsafe {
                let _ = MoveToEx(self.dc, origin.left + x, origin.top + y, None);
                let _ = LineTo(self.dc, origin.left + end_x, origin.top + end_y);
            };
            line(0, side / 2, side, side / 2);
            line(side / 2, 0, side / 2, side);
            line(edge, edge, side - edge, side - edge);
            line(edge, side - edge, side - edge, edge);
        }
        let pen = OwnedObject(unsafe { CreatePen(PS_SOLID, px(3), palette.text.gdi()) }.into());
        let _selected = Selected::new(self.dc, pen.0);
        let position = |v: u8| (i32::from(v) * (side - 1) + 127) / 255;
        for stroke in strokes.iter().chain([current]) {
            let points: Vec<_> = stroke
                .iter()
                .map(|&(x, y)| POINT {
                    x: origin.left + position(x),
                    y: origin.top + position(y),
                })
                .collect();
            if let [dot] = points.as_slice() {
                let r = px(2);
                self.fill(
                    rect(dot.x - self.inset - r, dot.y - self.inset - r, r * 2, r * 2),
                    palette.text,
                    r,
                );
            } else if points.len() > 1 {
                let _ = unsafe { Polyline(self.dc, &points) };
            }
        }
    }

    pub fn candidates(
        &self,
        layout: &Layout,
        palette: &Palette,
        hover: Option<Target>,
        press: Option<Target>,
    ) {
        let px = |dip| self.scale.px(dip);
        let header_color = if layout.header.secondary {
            palette.muted
        } else {
            palette.text
        };
        if layout.header_scroll == 0 {
            self.text(&layout.header, 0, 0, header_color);
        } else {
            let clip = offset(layout.header.bounds, self.inset, self.inset);
            let saved = unsafe { SaveDC(self.dc) };
            if saved != 0 {
                unsafe { IntersectClipRect(self.dc, clip.left, clip.top, clip.right, clip.bottom) };
                let mut bounds = layout.header.bounds;
                bounds.left -= layout.header_scroll;
                self.label(
                    &layout.header.value,
                    layout.header.font,
                    bounds,
                    layout.header.center,
                    header_color,
                );
                let _ = unsafe { RestoreDC(self.dc, saved) };
            }
        }
        if let Some(underline) = layout.underline {
            self.fill(underline, palette.accent, 0);
        }
        if let Some(caret) = layout.caret {
            self.fill(caret, palette.accent, 0);
        }
        self.fill(layout.divider, palette.outline, 0);
        if let Some(empty) = &layout.empty {
            self.text(empty, 0, 0, palette.muted);
        }
        for row in layout.raw.iter().chain(&layout.rows) {
            let hit = hover == Some(row.item.target);
            let down = press == Some(row.item.target);
            let bounds = row.item.bounds;
            if row.selected {
                self.fill(
                    bounds,
                    if down && !palette.high_contrast {
                        palette.accent.mix(Color(0), 10)
                    } else {
                        palette.accent
                    },
                    px(6),
                );
            } else if hit || down {
                self.fill(bounds, palette.outline, px(6));
                self.fill(
                    layout::rect(
                        bounds.left + px(1),
                        bounds.top + px(1),
                        bounds.right - bounds.left - 2 * px(1),
                        bounds.bottom - bounds.top - 2 * px(1),
                    ),
                    if down && !palette.high_contrast {
                        palette.hover.mix(Color(0), 10)
                    } else {
                        palette.hover
                    },
                    px(5),
                );
            }
            for line in &row.text {
                let color = if row.selected {
                    palette.on_accent
                } else if line.secondary {
                    palette.muted
                } else {
                    palette.text
                };
                self.text(line, bounds.left, bounds.top, color);
            }
            if row.selected && palette.high_contrast {
                self.label(
                    "✓",
                    Font::Number,
                    layout::rect(
                        bounds.right - px(10),
                        bounds.top,
                        px(10),
                        bounds.bottom - bounds.top,
                    ),
                    true,
                    palette.on_accent,
                );
            }
        }
        for button in &layout.buttons {
            let bounds = button.item.bounds;
            if button.selected {
                self.fill(bounds, palette.accent, px(7));
            } else if hover == Some(button.item.target) || press == Some(button.item.target) {
                self.fill(bounds, palette.outline, px(7));
                self.fill(
                    layout::rect(
                        bounds.left + px(1),
                        bounds.top + px(1),
                        bounds.right - bounds.left - 2 * px(1),
                        bounds.bottom - bounds.top - 2 * px(1),
                    ),
                    if press == Some(button.item.target) && !palette.high_contrast {
                        palette.hover.mix(Color(0), 10)
                    } else {
                        palette.hover
                    },
                    px(6),
                );
            }
            let color = if button.selected {
                palette.on_accent
            } else if button.item.enabled {
                palette.text
            } else if palette.high_contrast {
                palette.muted
            } else {
                palette.card.mix(palette.muted, 48)
            };
            self.label(button.label, Font::Button, bounds, true, color);
        }
    }

    pub fn candidate_tip(&self, tip: &layout::Tooltip, palette: &Palette) {
        let padding = self.scale.px(8);
        for (index, line) in tip.lines.iter().enumerate() {
            self.label(
                line,
                Font::Detail,
                rect(
                    padding,
                    self.scale.px(6) + index as i32 * tip.line_height,
                    tip.size.cx - 2 * padding,
                    tip.line_height,
                ),
                false,
                palette.text,
            );
        }
    }

    pub fn notice(&self, value: &str, size: SIZE, error: bool, palette: &Palette) {
        let px = |dip| self.scale.px(dip);
        self.label(
            if error { "!" } else { "✓" },
            Font::Notice,
            layout::rect(px(12), 0, px(16), size.cy),
            true,
            if error { palette.error } else { palette.accent },
        );
        self.label(
            value,
            Font::Notice,
            layout::rect(px(34), 0, size.cx - px(46), size.cy),
            false,
            palette.text,
        );
    }

    pub fn status_button(
        &self,
        bounds: RECT,
        label: Option<&str>,
        hovered: bool,
        pressed: bool,
        selected: bool,
        palette: &Palette,
    ) {
        let px = |dip| self.scale.px(dip);
        let mut background = palette.card;
        if hovered || pressed {
            background = if pressed && !palette.high_contrast {
                palette.hover.mix(palette.accent, 15)
            } else {
                palette.hover
            };
            self.fill(bounds, background, px(5));
            if palette.high_contrast {
                self.fill(bounds, palette.outline, 0);
                self.fill(
                    rect(bounds.left + px(1), bounds.top + px(1),
                         bounds.right - bounds.left - 2 * px(1),
                         bounds.bottom - bounds.top - 2 * px(1)),
                    background,
                    0,
                );
            }
        }
        let color = if label.is_some() { palette.accent } else { palette.text };
        let color = if palette.high_contrast { palette.text } else { color };
        if let Some(label) = label {
            self.label(label, Font::Header, bounds, true, color);
            if selected {
                let center = (bounds.left + bounds.right) / 2;
                self.fill(
                    rect(center - px(5), bounds.bottom - px(5), px(10), px(2)),
                    color,
                    px(1),
                );
            }
            return;
        }

        let x = (bounds.left + bounds.right) / 2;
        let y = (bounds.top + bounds.bottom) / 2;
        let points: [POINT; 32] = std::array::from_fn(|index| {
            let angle = (index as f64 + 0.5) * std::f64::consts::TAU / 32.0;
            let radius = f64::from(px(if matches!(index % 4, 1 | 2) { 8 } else { 6 }));
            POINT {
                x: x + self.inset + (angle.cos() * radius).round() as i32,
                y: y + self.inset + (angle.sin() * radius).round() as i32,
            }
        });
        unsafe {
            let brush = OwnedObject(CreateSolidBrush(color.gdi()).into());
            let _brush = Selected::new(self.dc, brush.0);
            let _pen = Selected::new(self.dc, GetStockObject(NULL_PEN));
            let _ = Polygon(self.dc, &points);
        }
        self.fill(rect(x - px(3), y - px(3), 2 * px(3), 2 * px(3)), background, px(3));
    }

    pub fn status_tip(&self, lines: &[String], width: i32, palette: &Palette) {
        let px = |dip| self.scale.px(dip);
        for (index, line) in lines.iter().enumerate() {
            self.label(
                line,
                Font::Button,
                rect(px(8), px(6) + index as i32 * px(20), width - 2 * px(8), px(20)),
                false,
                if index == 0 { palette.text } else { palette.muted },
            );
        }
    }
}

pub(super) fn present(
    hwnd: HWND,
    origin: POINT,
    size: SIZE,
    scale: Scale,
    (radius, shadowed): (i32, bool),
    fonts: &Fonts,
    palette: &Palette,
    draw: impl FnOnce(&Canvas<'_>),
) -> bool {
    let inset = if palette.high_contrast || !shadowed {
        0
    } else {
        scale.px(18)
    };
    let extent = SIZE {
        cx: size.cx + 2 * inset,
        cy: size.cy + 2 * inset,
    };
    let position = POINT {
        x: origin.x - inset,
        y: origin.y - inset,
    };
    let Some(device) = Device::new() else {
        return false;
    };
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: extent.cx,
        biHeight: -extent.cy,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bits = null_mut::<c_void>();
    let Ok(bitmap) = (unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) })
    else {
        return false;
    };
    let _bitmap = OwnedObject(bitmap.into());
    if bits.is_null() {
        return false;
    }
    let _selected = Selected::new(device.0, bitmap.into());
    let canvas = Canvas {
        dc: device.0,
        fonts,
        inset,
        scale,
    };
    canvas.fill(layout::rect(0, 0, size.cx, size.cy), palette.outline, 0);
    canvas.fill(
        layout::rect(
            scale.px(1),
            scale.px(1),
            size.cx - 2 * scale.px(1),
            size.cy - 2 * scale.px(1),
        ),
        palette.card,
        scale.px(radius - 1),
    );
    unsafe { SetBkMode(device.0, TRANSPARENT) };
    draw(&canvas);
    let _ = unsafe { GdiFlush() };
    // GDI leaves the alpha byte undefined. Supply it after all drawing, and
    // use premultiplied alpha for the two shadows and the antialiased outline.
    let pixels = unsafe {
        std::slice::from_raw_parts_mut(bits.cast::<u32>(), extent.cx as usize * extent.cy as usize)
    };
    apply_alpha(pixels, size, inset, scale, radius, palette.outline);
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            None,
            Some(&position),
            Some(&extent),
            Some(device.0),
            Some(&POINT::default()),
            COLORREF(0),
            Some(&BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            }),
            ULW_ALPHA,
        )
        .is_ok()
    }
}

fn apply_alpha(
    pixels: &mut [u32],
    size: SIZE,
    inset: i32,
    scale: Scale,
    radius: i32,
    outline: Color,
) {
    let width = (size.cx + 2 * inset) as usize;
    let radius = scale.px(radius);
    let shadows = [
        (scale.px(10) as f32, scale.px(26) as f32 / 2.0, 0.10),
        (scale.px(2) as f32, scale.px(6) as f32 / 2.0, 0.06),
    ];
    let shadow: &[_] = if inset == 0 { &[] } else { &shadows };
    for (y, scan) in pixels.chunks_exact_mut(width).enumerate() {
        let y = y as i32 - inset;
        // The straight portions of an interior scanline are fully opaque.
        // Only the rounded corners and pixels outside the card need blending.
        let (start, end) = if (0..size.cy).contains(&y)
            && size.cx >= 2 * radius
            && size.cy >= 2 * radius
        {
            let border = if (radius..size.cy - radius).contains(&y) {
                0
            } else {
                radius
            };
            (inset + border, inset + size.cx - border)
        } else {
            (0, 0)
        };
        let (left, remaining) = scan.split_at_mut(start as usize);
        let (solid, right) = remaining.split_at_mut((end - start) as usize);
        for pixel in solid {
            *pixel |= 0xff00_0000;
        }
        let y = y as f32 + 0.5;
        for (x, pixel) in left.iter_mut().enumerate().chain((end as usize..).zip(right)) {
            let x = x as f32 - inset as f32 + 0.5;
            *pixel = blend_pixel(*pixel, x, y, size, radius as f32, outline, shadow);
        }
    }
}

fn blend_pixel(
    pixel: u32,
    x: f32,
    y: f32,
    size: SIZE,
    radius: f32,
    outline: Color,
    shadow: &[(f32, f32, f32)],
) -> u32 {
    let distance = rounded_distance(x, y, size, radius);
    if distance <= -0.5 {
        return pixel | 0xff00_0000;
    }
    let coverage = (0.5 - distance).clamp(0.0, 1.0);
    let shade = shadow
        .iter()
        .map(|&(shift, blur, opacity)| {
            let distance = rounded_distance(x, y - shift, size, radius);
            ((blur - distance) / (2.0 * blur)).clamp(0.0, 1.0) * opacity
        })
        .sum::<f32>()
        * (1.0 - coverage);
    let channel = |shift| {
        ((((outline.0 >> shift) & 255u32) as f32 * coverage + 25.0 * shade).round() as u32) << shift
    };
    (((coverage + shade) * 255.0).round() as u32) << 24 | channel(16) | channel(8) | channel(0)
}

fn rounded_distance(x: f32, y: f32, size: SIZE, radius: f32) -> f32 {
    let half_x = size.cx as f32 / 2.0;
    let half_y = size.cy as f32 / 2.0;
    let x = (x - half_x).abs() - (half_x - radius);
    let y = (y - half_y).abs() - (half_y - radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

#[cfg(test)]
#[test]
fn candidate_window_alpha_matches_per_pixel_blending() {
    for dpi in [96, 144, 192] {
        let scale = Scale(dpi);
        let shadows = [
            (scale.px(10) as f32, scale.px(26) as f32 / 2.0, 0.10),
            (scale.px(2) as f32, scale.px(6) as f32 / 2.0, 0.06),
        ];
        for (width, height, radius, shadowed) in [(313, 125, 11, true), (85, 26, 8, false), (11, 19, 8, false)] {
            let size = SIZE { cx: scale.px(width), cy: scale.px(height) };
            let inset = if shadowed { scale.px(18) } else { 0 };
            let outline = Color(0x4142_a1);
            let width = size.cx + 2 * inset;
            let height = size.cy + 2 * inset;
            let mut pixels: Vec<_> = (0..(width * height) as u32)
                .map(|index| index.wrapping_mul(0x00ab_19cf))
                .collect();
            let expected: Vec<_> = pixels.iter().enumerate().map(|(index, &pixel)| {
                let x = index as i32 % width - inset;
                let y = index as i32 / width - inset;
                blend_pixel(pixel, x as f32 + 0.5, y as f32 + 0.5, size, scale.px(radius) as f32, outline,
                    if shadowed { &shadows } else { &[] })
            }).collect();
            apply_alpha(&mut pixels, size, inset, scale, radius, outline);
            assert_eq!(pixels, expected, "{dpi} DPI, {}×{}, shadows {shadowed}", size.cx, size.cy);
        }
    }
}
