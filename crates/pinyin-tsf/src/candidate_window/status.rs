//! Non-activating status controls owned by the TSF apartment.
#[cfg(test)]
pub(super) mod tests;
mod uia;

use super::*;
use crate::service::ModeSnapshot;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};

const GEOMETRY_TIMER: usize = 1;
const TIP_TIMER: usize = 3;
const INVOKE: u32 = WM_APP + 2;
const SETTINGS_NAME: &str = "打开输入法设置";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Button {
    Language,
    Punctuation,
    Width,
    Script,
    Rare,
    Handwriting,
    Symbols,
    Settings,
}

impl Button {
    const ALL: [Self; 8] = [
        Self::Language, Self::Punctuation, Self::Width, Self::Script,
        Self::Rare, Self::Handwriting, Self::Symbols, Self::Settings,
    ];
    const PADDING: i32 = 5;
    const WIDTH: i32 = 32;
    const GAP: i32 = 4;

    fn index(self) -> usize {
        Self::ALL.iter().position(|&button| button == self).unwrap()
    }

    fn bounds(self, scale: Scale) -> RECT {
        let left = Self::PADDING + self.index() as i32 * (Self::WIDTH + Self::GAP);
        RECT {
            left: scale.px(left),
            top: scale.px(4),
            right: scale.px(left + Self::WIDTH),
            bottom: scale.px(36),
        }
    }

    fn action(self) -> ServiceAction {
        match self {
            Self::Language => ServiceAction::ToggleLanguage,
            Self::Punctuation => ServiceAction::TogglePunctuation,
            Self::Width => ServiceAction::ToggleWidth,
            Self::Script => ServiceAction::ToggleScript,
            Self::Rare => ServiceAction::ToggleRareCharacter,
            Self::Handwriting => ServiceAction::Handwriting,
            Self::Symbols => ServiceAction::Symbols,
            Self::Settings => ServiceAction::Settings,
        }
    }

    fn label(self, modes: &ModeSnapshot) -> Option<&'static str> {
        Some(match self {
            Self::Language => if modes.english { "英" } else { "中" },
            Self::Punctuation => if modes.western_punctuation { "." } else { "。" },
            Self::Width => if modes.full_width { "全" } else { "半" },
            Self::Script => if modes.traditional { "繁" } else { "简" },
            Self::Rare => "生",
            Self::Handwriting => "写",
            Self::Symbols => "符",
            Self::Settings => return None,
        })
    }

    fn name(self, modes: &ModeSnapshot) -> &'static str {
        match self {
            Self::Language if modes.english => "当前英文输入，切换到中文",
            Self::Language => "当前中文输入，切换到英文",
            Self::Punctuation if modes.western_punctuation => "当前英文标点，切换到中文标点",
            Self::Punctuation => "当前中文标点，切换到英文标点",
            Self::Width if modes.full_width => "当前全角，切换到半角",
            Self::Width => "当前半角，切换到全角",
            Self::Script if modes.traditional => "当前繁体，切换到简体",
            Self::Script => "当前简体，切换到繁体",
            Self::Rare if modes.rare => "退出生僻字模式",
            Self::Rare => "进入生僻字模式",
            Self::Handwriting => "打开手写匹配面板",
            Self::Symbols => "打开符号面板",
            Self::Settings => SETTINGS_NAME,
        }
    }

    fn shortcut(self, modes: &ModeSnapshot) -> Option<&str> {
        match self {
            Self::Language => &modes.shortcuts.toggle_language,
            Self::Punctuation => &modes.shortcuts.toggle_punctuation,
            Self::Width => &modes.shortcuts.toggle_width,
            Self::Script => &modes.shortcuts.toggle_script,
            Self::Rare => &modes.shortcuts.rare_character,
            Self::Handwriting => &modes.shortcuts.handwriting,
            Self::Symbols => &modes.shortcuts.symbols,
            Self::Settings => return None,
        }
        .as_deref()
        .filter(|binding| !binding.is_empty())
    }

    fn tip(self, modes: &ModeSnapshot) -> Vec<String> {
        let mut lines = vec![self.name(modes).into()];
        if let Some(shortcut) = self.shortcut(modes) {
            lines.push(format!("快捷键：{shortcut}"));
        }
        lines.push("按住左键拖动状态浮窗".into());
        lines
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Side {
    Right,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    bounds: RECT,
    travel: RECT,
    work: RECT,
    scale: Scale,
}

impl Geometry {
    fn hit(self, point: POINT) -> Option<Button> {
        Button::ALL
            .into_iter()
            .find(|button| layout::contains(self.button_bounds(*button), point))
    }

    fn button_bounds(self, button: Button) -> RECT {
        paint::offset(button.bounds(self.scale), self.bounds.left, self.bounds.top)
    }
}

fn size(scale: Scale) -> SIZE {
    SIZE {
        cx: scale.px(2 * Button::PADDING + Button::WIDTH * Button::ALL.len() as i32
            + Button::GAP * (Button::ALL.len() as i32 - 1)),
        cy: scale.px(40),
    }
}

fn intersection(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

fn overlaps(a: RECT, b: RECT, gap: i32) -> bool {
    a.left < b.right.saturating_add(gap)
        && a.right > b.left.saturating_sub(gap)
        && a.top < b.bottom.saturating_add(gap)
        && a.bottom > b.top.saturating_sub(gap)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Relative {
    x: f64,
    y: f64,
}

impl Relative {
    fn from_origin(travel: RECT, x: i32, y: i32) -> Self {
        let fraction = |value: i32, min: i32, max: i32| {
            if min == max {
                1.0
            } else {
                f64::from(value.clamp(min, max) - min) / f64::from(max - min)
            }
        };
        Self {
            x: fraction(x, travel.left, travel.right),
            y: fraction(y, travel.top, travel.bottom),
        }
    }

    fn origin(self, travel: RECT) -> POINT {
        POINT {
            x: travel.left + (self.x * f64::from(travel.right - travel.left)).round() as i32,
            y: travel.top + (self.y * f64::from(travel.bottom - travel.top)).round() as i32,
        }
    }
}

fn place(
    host: RECT,
    work: RECT,
    scale: Scale,
    preferred: Side,
    custom: Option<Relative>,
    obstacles: &[RECT],
) -> Option<(Side, Geometry)> {
    let visible = intersection(host, work);
    let gap = scale.px(8);
    let size = size(scale);
    if visible.right - visible.left < size.cx + 2 * gap
        || visible.bottom - visible.top < size.cy + 2 * gap
    {
        return None;
    }
    // Inclusive limits for the top-left corner, after reserving the panel and margin.
    let travel = RECT {
        left: visible.left + gap,
        top: visible.top + gap,
        right: visible.right - gap - size.cx,
        bottom: visible.bottom - gap - size.cy,
    };
    let try_at = |side, x, y| {
        let bounds = layout::rect(x, y, size.cx, size.cy);
        (!obstacles.iter().any(|&other| overlaps(bounds, other, gap))).then_some((
            side,
            Geometry { bounds, travel, work, scale },
        ))
    };
    if let Some(position) = custom {
        let point = position.origin(travel);
        if let Some(result) = try_at(preferred, point.x, point.y) {
            return Some(result);
        }
    }
    // Keep default placements above bottom action rows without limiting manual dragging.
    let default_y = (travel.bottom - scale.px(50)).max(travel.top);
    let other = if preferred == Side::Right { Side::Left } else { Side::Right };
    [preferred, other].into_iter().find_map(|side| {
        let x = match side {
            Side::Right => travel.right,
            Side::Left => travel.left,
        };
        try_at(side, x, default_y)
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_FOREGROUND_HOST: Cell<Option<HWND>> = const { Cell::new(None) };
}

pub(super) fn foreground_host(window: HWND) -> Option<HWND> {
    let host = unsafe { GetAncestor(window, GA_ROOT) };
    let foreground = unsafe { GetForegroundWindow() };
    #[cfg(test)]
    let foreground = TEST_FOREGROUND_HOST.with(Cell::get).unwrap_or(foreground);
    (!host.is_invalid()
        && foreground == host
        && unsafe { IsWindowVisible(host).as_bool() && !IsIconic(host).as_bool() })
    .then_some(host)
}

fn covers_monitor(client: RECT, monitor: RECT) -> bool {
    client.left <= monitor.left && client.top <= monitor.top
        && client.right >= monitor.right && client.bottom >= monitor.bottom
}

pub(crate) fn fullscreen_host(host: HWND) -> bool {
    let _dpi = DpiScope::physical();
    unsafe {
        if host == GetDesktopWindow() || host == GetShellWindow() {
            return false;
        }
        let monitor = MonitorFromWindow(host, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut client = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool()
            || GetClientRect(host, &mut client).is_err()
        {
            return false;
        }
        // Client bounds exclude the caption and resize borders of normal maximized windows.
        let mut origin = POINT::default();
        if !ClientToScreen(host, &mut origin).as_bool() {
            return false;
        }
        covers_monitor(paint::offset(client, origin.x, origin.y), info.rcMonitor)
    }
}

fn panel_host(window: HWND) -> Option<HWND> {
    foreground_host(window).filter(|&host| !fullscreen_host(host))
}

fn host_bounds(host: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(
            host,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            GetWindowRect(host, &mut rect).ok()?;
        }
    }
    Some(rect)
}

pub(crate) fn notice_anchor(host: HWND) -> Option<RECT> {
    let _dpi = DpiScope::physical();
    let bounds = host_bounds(foreground_host(host)?)?;
    let work = placement(bounds, HWND::default())?.work;
    let visible = intersection(bounds, work);
    (visible.right > visible.left && visible.bottom > visible.top).then(|| {
        layout::rect(
            visible.left + (visible.right - visible.left) / 2,
            visible.top + (visible.bottom - visible.top) / 2,
            1,
            1,
        )
    })
}

fn visible_bounds(hwnd: HWND) -> Option<RECT> {
    if hwnd.is_invalid() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return None;
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Interaction {
    button: Button,
    version: (u64, u64),
    account: pinyin_profiles::AccountId,
}

impl Interaction {
    fn new(button: Button, frame: &StatusFrame) -> Self {
        Self {
            button,
            version: frame.version(),
            account: frame.modes.account,
        }
    }
}

#[derive(Clone, Copy)]
struct Press {
    action: Interaction,
    start: POINT,
    origin: POINT,
    preview: Option<Relative>,
}

#[derive(Default)]
struct State {
    frame: Option<StatusFrame>,
    geometry: Option<Geometry>,
    side: Option<(HWND, HMONITOR, Side)>,
    hover: Option<Button>,
    press: Option<Press>,
    positions: Vec<(HWND, Relative)>,
    pending_invoke: Option<Interaction>,
    tip_ready: bool,
}

#[derive(Default)]
pub(super) struct Status {
    state: RefCell<State>,
    hwnd: Cell<HWND>,
    tip: Cell<HWND>,
    epoch: Cell<u64>,
    refresh_queued: Cell<bool>,
    #[cfg(test)]
    draw_count: Cell<usize>,
}

impl Status {
    pub fn owns(&self, hwnd: HWND) -> bool {
        hwnd == self.hwnd.get() || hwnd == self.tip.get()
    }

    pub fn show(&self, core: &Rc<Core>, frame: StatusFrame) -> bool {
        let was_hidden = self.state.borrow().frame.is_none();
        let (host_changed, version_changed, repaint, old_modes) = {
            let state = self.state.borrow();
            state
                .frame
                .as_ref()
                .map_or((false, false, true, None), |previous| {
                    (
                        previous.host != frame.host,
                        previous.version() != frame.version()
                            || previous.modes.account != frame.modes.account,
                        previous.appearance != frame.appearance
                            || previous.modes != frame.modes
                            || (previous.version() != frame.version() && state.press.is_some()),
                        (state.geometry.is_some()
                            && previous.host == frame.host
                            && previous.modes != frame.modes)
                            .then(|| previous.modes.clone()),
                    )
                })
        };
        if host_changed {
            self.hide();
        } else if version_changed {
            self.cancel_press();
            self.state.borrow_mut().pending_invoke = None;
        }
        let redraw = repaint || host_changed;
        self.state.borrow_mut().frame = Some(frame);
        if (was_hidden || host_changed) && !self.hwnd.get().is_invalid() {
            self.start_timer();
        }
        let shown = self.update(core, redraw);
        if let Some(previous) = old_modes.filter(|_| shown) {
            uia::modes_changed(core, &previous);
        }
        shown
    }

    pub fn sync(&self, core: &Rc<Core>) {
        // Recovery goes through the service so the visible result and its edit
        // context become current together.
        if self.state.borrow().geometry.is_some() {
            self.update(core, false);
        }
    }

    fn obstacles(&self, core: &Core, anchor: Option<RECT>) -> Vec<RECT> {
        let candidate = if unsafe { IsWindowVisible(core.hwnd.get()).as_bool() } {
            core.state.borrow().scene.as_ref().map(|scene| {
                layout::rect(
                    scene.origin.x,
                    scene.origin.y,
                    scene.layout.size.cx,
                    scene.layout.size.cy,
                )
            })
        } else {
            None
        };
        let notice = core.notification_bounds.get().filter(|_| unsafe {
            IsWindowVisible(core.notification_hwnd.get()).as_bool()
        });
        anchor.into_iter().chain(candidate).chain(notice).collect()
    }

    fn start_timer(&self) {
        unsafe { SetTimer(Some(self.hwnd.get()), GEOMETRY_TIMER, 120, None) };
    }

    fn update(&self, core: &Rc<Core>, redraw: bool) -> bool {
        let Some((frame_host, anchor)) = self
            .state
            .borrow()
            .frame
            .as_ref()
            .map(|frame| (frame.host, frame.anchor))
        else {
            return false;
        };
        let Some(host) = foreground_host(frame_host).filter(|_| !core.closed.get()) else {
            self.hide();
            return false;
        };
        if fullscreen_host(host) {
            self.conceal();
            return false;
        }
        let _dpi = DpiScope::physical();
        let Some(bounds) = host_bounds(host) else {
            self.hide();
            return false;
        };
        let target = anchor.unwrap_or(bounds);
        let monitor = unsafe { MonitorFromRect(&target, MONITOR_DEFAULTTONEAREST) };
        if self.hwnd.get().is_invalid() {
            let at = POINT {
                x: target.left,
                y: target.top,
            };
            if core.popup(&self.hwnd, WINDOW_EX_STYLE(0), at).is_err() {
                return false;
            }
            self.start_timer();
        }
        let hwnd = self.hwnd.get();
        let previous = self.state.borrow().side;
        let preferred = previous
            .filter(|&(window, screen, _)| window == host && screen == monitor)
            .map_or(Side::Right, |(_, _, side)| side);
        self.state.borrow_mut().side = Some((host, monitor, preferred));
        let Some(place_info) = placement_on_monitor(target, hwnd, monitor) else {
            self.conceal();
            return false;
        };
        let obstacles = self.obstacles(core, anchor);
        let (preview, saved) = {
            let state = self.state.borrow();
            let saved = state.positions.iter().find(|p| p.0 == host).map(|p| p.1);
            (state.press.and_then(|p| p.preview), saved)
        };
        let Some((side, geometry)) = place(
            bounds,
            place_info.work,
            place_info.scale,
            preferred,
            preview.or(saved),
            // Follow the pointer across obstacles. Reapply avoidance on release.
            if preview.is_some() { &[] } else { &obstacles },
        ) else {
            self.conceal();
            return false;
        };
        let (previous_geometry, interactive) = {
            let state = self.state.borrow();
            let pressed = state.press.is_some() && preview.is_none();
            (state.geometry, state.hover.is_some() || pressed)
        };
        let changed = previous_geometry != Some(geometry);
        if changed && preview.is_none() {
            self.clear_interaction();
        }
        {
            let mut state = self.state.borrow_mut();
            state.geometry = Some(geometry);
            state.side = Some((host, monitor, side));
        }
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let moved = changed
            && !redraw
            && !interactive
            && visible
            && previous_geometry.is_some_and(|previous| {
                previous.scale == geometry.scale
                    && previous.work == geometry.work
                    && previous.bounds != geometry.bounds
            })
            && unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    geometry.bounds.left,
                    geometry.bounds.top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                )
            }
            .is_ok();
        if !moved && (redraw || changed || !visible) && !self.draw(core) {
            self.conceal();
            return false;
        }
        // An independently appearing candidate/notice can cover an open tooltip.
        if self.state.borrow().tip_ready {
            self.draw_tip(core, &obstacles, redraw || changed);
        }
        unsafe { IsWindowVisible(hwnd).as_bool() }
    }

    fn draw(&self, core: &Core) -> bool {
        let (frame, geometry, hover, press) = {
            let state = self.state.borrow();
            let (Some(frame), Some(geometry)) = (state.frame.clone(), state.geometry) else {
                return false;
            };
            (
                frame,
                geometry,
                state.hover,
                state.press.filter(|p| p.preview.is_none()).map(|p| p.action.button),
            )
        };
        let Some(fonts) = core.fonts(geometry.scale, frame.appearance.font_size) else {
            return false;
        };
        let palette = Palette::current(frame.appearance.theme, frame.appearance.accent);
        let at = POINT {
            x: geometry.bounds.left,
            y: geometry.bounds.top,
        };
        let hwnd = self.hwnd.get();
        let _dpi = DpiScope::physical();
        #[cfg(test)]
        self.draw_count.set(self.draw_count.get() + 1);
        let drawn =
            paint::present(
                hwnd,
                at,
                size(geometry.scale),
                geometry.scale,
                (8, false),
                &fonts,
                &palette,
                |canvas| {
                    for button in Button::ALL {
                        let label = button.label(&frame.modes);
                        canvas.status_button(
                            button.bounds(geometry.scale),
                            label,
                            hover == Some(button),
                            hover == Some(button) && press == Some(button),
                            button == Button::Rare && frame.modes.rare,
                            &palette,
                        );
                    }
                },
            );
        if drawn && !unsafe { IsWindowVisible(hwnd).as_bool() } {
            show_window(hwnd);
        }
        drawn
    }

    fn draw_tip(&self, core: &Rc<Core>, obstacles: &[RECT], redraw: bool) {
        let (frame, geometry, button) = {
            let state = self.state.borrow();
            let (Some(frame), Some(geometry), Some(button)) =
                (state.frame.clone(), state.geometry, state.hover)
            else {
                return;
            };
            (frame, geometry, button)
        };
        let lines = button.tip(&frame.modes);
        let scale = geometry.scale;
        let Some(fonts) = core.fonts(scale, frame.appearance.font_size) else {
            return;
        };
        let size = SIZE {
            cx: lines
                .iter()
                .map(|line| fonts.width(layout::Font::Button, line))
                .max()
                .unwrap_or(0)
                + scale.px(20),
            cy: lines.len() as i32 * scale.px(20) + 2 * scale.px(6),
        };
        let work = geometry.work;
        if size.cx > work.right - work.left {
            hide_window(self.tip.get());
            return;
        }
        let button = geometry.button_bounds(button);
        let x = ((button.left + button.right - size.cx) / 2).clamp(work.left, work.right - size.cx);
        let gap = scale.px(8);
        let y = [
            geometry.bounds.top - gap - size.cy,
            geometry.bounds.bottom + gap,
        ]
        .into_iter()
        .find(|&y| {
            y >= work.top
                && y + size.cy <= work.bottom
                && !obstacles
                    .iter()
                    .any(|&other| overlaps(layout::rect(x, y, size.cx, size.cy), other, gap))
        });
        let Some(y) = y else {
            hide_window(self.tip.get());
            return;
        };
        let at = POINT { x, y };
        let _dpi = DpiScope::physical();
        if !redraw && visible_bounds(self.tip.get()) == Some(layout::rect(x, y, size.cx, size.cy)) {
            return;
        }
        let Ok(tip) = core.popup(&self.tip, WS_EX_TRANSPARENT, at) else {
            return;
        };
        // The hovered content changes only on an explicit redraw or hover transition.
        let palette = Palette::current(frame.appearance.theme, frame.appearance.accent);
        if paint::present(
            tip,
            at,
            size,
            scale,
            (8, false),
            &fonts,
            &palette,
            |canvas| canvas.status_tip(&lines, size.cx, &palette),
        ) {
            if !unsafe { IsWindowVisible(tip).as_bool() } {
                show_window(tip);
            }
        } else {
            hide_window(tip);
        }
    }

    fn drag(&self, core: &Rc<Core>, point: POINT) -> bool {
        let mut state = self.state.borrow_mut();
        let (Some(geometry), Some(press)) = (state.geometry, state.press.as_mut()) else {
            return false;
        };
        let dx = point.x - press.start.x;
        let dy = point.y - press.start.y;
        let first = press.preview.is_none();
        if first && dx.abs() < geometry.scale.px(4) && dy.abs() < geometry.scale.px(4) {
            return false;
        }
        press.preview = Some(Relative::from_origin(
            geometry.travel,
            press.origin.x + dx,
            press.origin.y + dy,
        ));
        state.hover = None;
        drop(state);
        self.update(core, first);
        true
    }

    fn cancel_press(&self) {
        self.state.borrow_mut().press = None;
        release(self.hwnd.get());
    }

    fn clear_interaction(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.hover = None;
            state.tip_ready = false;
            state.pending_invoke = None;
        }
        let hwnd = self.hwnd.get();
        if !hwnd.is_invalid() {
            let _ = unsafe { KillTimer(Some(hwnd), TIP_TIMER) };
        }
        hide_window(self.tip.get());
        self.cancel_press();
    }

    fn conceal(&self) {
        if self.state.borrow_mut().geometry.take().is_some() {
            self.epoch.set(self.epoch.get().wrapping_add(1));
        }
        self.clear_interaction();
        hide_window(self.hwnd.get());
    }

    pub fn hide(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.frame = None;
            state.side = None;
        }
        self.conceal();
        let hwnd = self.hwnd.get();
        if !hwnd.is_invalid() {
            let _ = unsafe { KillTimer(Some(hwnd), GEOMETRY_TIMER) };
        }
    }

    pub fn close(&self) {
        self.hide();
        for hwnd in [self.tip.get(), self.hwnd.get()] {
            if !hwnd.is_invalid() {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
    }

    fn hit(&self, point: POINT) -> Option<Button> {
        self.state.borrow().geometry?.hit(point)
    }

    fn hover(&self, core: &Core, button: Option<Button>) {
        {
            let mut state = self.state.borrow_mut();
            if state.hover == button {
                return;
            }
            state.hover = button;
            state.tip_ready = false;
        }
        let hwnd = self.hwnd.get();
        let _ = unsafe { KillTimer(Some(hwnd), TIP_TIMER) };
        hide_window(self.tip.get());
        if button.is_some() && self.state.borrow().press.is_none() {
            unsafe { SetTimer(Some(hwnd), TIP_TIMER, TOOLTIP_MS, None) };
        }
        if !self.draw(core) {
            self.conceal();
        }
    }

    fn action(&self, interaction: Interaction) -> bool {
        let frame = {
            let state = self.state.borrow();
            state.frame.clone().zip(state.geometry)
        };
        frame.is_some_and(|(frame, _)| {
            visible_bounds(self.hwnd.get()).is_some()
                && panel_host(frame.host).is_some()
                && interaction == Interaction::new(interaction.button, &frame)
                && frame.action(interaction.button.action())
        })
    }

    pub(super) fn message(
        &self,
        core: &Rc<Core>,
        hwnd: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> Option<LRESULT> {
        if hwnd == self.tip.get() {
            return match message {
                WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
                WM_NCHITTEST => Some(LRESULT(HTTRANSPARENT as isize)),
                WM_NCDESTROY => {
                    self.tip.set(HWND::default());
                    None
                }
                _ => None,
            };
        }
        match message {
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_NCHITTEST => {
                return Some(LRESULT(if self.hit(message_point(lp)).is_some() {
                    HTCLIENT as isize
                } else {
                    HTTRANSPARENT as isize
                }))
            }
            WM_GETOBJECT if lp.0 as i32 == uia::ROOT_ID => return uia::object(core, hwnd, wp, lp),
            WM_MOUSEMOVE => {
                let point = screen_point(hwnd, lp);
                if self.drag(core, point) {
                    return Some(LRESULT(0));
                }
                track_mouse_leave(hwnd);
                self.hover(core, self.hit(point));
            }
            WM_MOUSELEAVE => self.hover(core, None),
            WM_LBUTTONDOWN => {
                let start = screen_point(hwnd, lp);
                let button = self.hit(start);
                let mut state = self.state.borrow_mut();
                let press = button
                    .zip(state.frame.as_ref())
                    .map(|(button, frame)| Interaction::new(button, frame));
                if let (Some(action), Some(geometry)) = (press, state.geometry) {
                    state.press = Some(Press {
                        action,
                        start,
                        origin: POINT { x: geometry.bounds.left, y: geometry.bounds.top },
                        preview: None,
                    });
                    state.hover = button;
                    state.tip_ready = false;
                    drop(state);
                    let _ = unsafe { KillTimer(Some(hwnd), TIP_TIMER) };
                    hide_window(self.tip.get());
                    // Across input queues a non-foreground HWND can still receive in-window releases.
                    unsafe { SetCapture(hwnd) };
                    if !self.draw(core) {
                        self.conceal();
                    }
                }
            }
            WM_LBUTTONUP => {
                let point = screen_point(hwnd, lp);
                self.drag(core, point);
                let pressed = self.state.borrow_mut().press.take();
                release(hwnd);
                if let Some(Press { preview: Some(position), .. }) = pressed {
                    let mut state = self.state.borrow_mut();
                    if let Some((host, _, _)) = state.side {
                        state.positions.retain(|&(window, _)| {
                            window != host && unsafe { IsWindow(Some(window)).as_bool() }
                        });
                        state.positions.push((host, position));
                    }
                    drop(state);
                    self.sync(core);
                } else if let Some(Press { action: press, .. }) = pressed {
                    if !self.draw(core) {
                        self.conceal();
                    }
                    if self.hit(point) == Some(press.button) {
                        self.action(press);
                    }
                    if self.state.borrow().hover.is_some() {
                        unsafe { SetTimer(Some(hwnd), TIP_TIMER, TOOLTIP_MS, None) };
                    }
                }
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                if self.state.borrow().press.is_some() {
                    self.cancel_press();
                    self.update(core, true);
                }
            }
            WM_TIMER if wp.0 == GEOMETRY_TIMER => {
                if self.state.borrow().press.is_some()
                    && unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } >= 0
                {
                    self.cancel_press();
                    self.update(core, true);
                }
                // User32 also pumps this independent timer during a drag.
                if !crate::shell::moving_window() {
                    self.sync(core);
                }
            }
            WM_TIMER if wp.0 == TIP_TIMER => {
                let _ = unsafe { KillTimer(Some(hwnd), TIP_TIMER) };
                let anchor = {
                    let mut state = self.state.borrow_mut();
                    state.tip_ready = state.hover.is_some() && state.press.is_none();
                    state.frame.as_ref().and_then(|frame| frame.anchor)
                };
                self.draw_tip(core, &self.obstacles(core, anchor), true);
            }
            INVOKE => {
                let invoke = self.state.borrow_mut().pending_invoke.take();
                if let Some(invoke) = invoke {
                    self.action(invoke);
                }
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_DPICHANGED
            | WM_DISPLAYCHANGE => {
                if !self.refresh_queued.replace(true)
                    && unsafe { PostMessageW(Some(hwnd), REFRESH, WPARAM(0), LPARAM(0)) }.is_err()
                {
                    self.refresh_queued.set(false);
                }
            }
            REFRESH => {
                self.refresh_queued.set(false);
                if self.state.borrow().geometry.is_some() {
                    self.update(core, true);
                }
                let frame = self.state.borrow().frame.clone();
                if let Some(frame) = frame {
                    frame.refresh();
                }
            }
            WM_NCDESTROY => {
                self.refresh_queued.set(false);
                self.hwnd.set(HWND::default());
                self.hide();
                let tip = self.tip.get();
                if !tip.is_invalid() {
                    let _ = unsafe { DestroyWindow(tip) };
                }
                uia::destroy(hwnd);
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}
