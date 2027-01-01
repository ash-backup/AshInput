use super::*;
use crate::session::CandidateView;
use pinyin_engine::{Candidate, CandidateKind, Entry, Preedit, SyllablePreedit};
use pinyin_profiles::{Accent, Theme};
use std::ptr::null_mut;
use windows::core::{w, Interface, BOOL};
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};

pub(crate) fn item_point(hwnd: HWND, origin: POINT, bounds: RECT) -> LPARAM {
    let _dpi = DpiScope::physical();
    let mut point = POINT {
        x: origin.x + (bounds.left + bounds.right) / 2,
        y: origin.y + (bounds.top + bounds.bottom) / 2,
    };
    assert!(unsafe { ScreenToClient(hwnd, &mut point) }.as_bool());
    LPARAM(((u32::from(point.y as u16) << 16) | u32::from(point.x as u16)) as isize)
}

pub(crate) fn draw_horizontal_stroke(frame: CandidateFrame) {
    let window = CandidateWindow {
        core: Rc::default(),
    };
    let focus = unsafe { GetFocus() };
    window.show(frame);
    let hwnd = window.core.hwnd.get();
    let scene = window.core.state.borrow().scene.clone().unwrap();
    let pad = scene.layout.pad.unwrap();
    let at = |x| {
        item_point(
            hwnd,
            scene.origin,
            layout::rect(
                pad.left + (pad.right - pad.left) * x / 10,
                (pad.top + pad.bottom) / 2,
                0,
                0,
            ),
        )
    };
    unsafe {
        SendMessageW(hwnd, WM_LBUTTONDOWN, None, Some(at(1)));
        SendMessageW(hwnd, WM_MOUSEMOVE, None, Some(at(5)));
        assert_eq!(
            window.core.state.borrow().press.as_ref().unwrap().ink.len(),
            2
        );
        SendMessageW(hwnd, WM_LBUTTONUP, None, Some(at(9)));
    }
    assert!(window.core.state.borrow().press.is_none());
    assert_eq!(unsafe { GetFocus() }, focus);
}

pub(crate) fn exercise_hwnd(mut frame: CandidateFrame, update: impl FnOnce() -> CandidateFrame) {
    let focus_host = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!("焦点宿主"),
            WS_POPUP,
            20,
            20,
            300,
            100,
            None,
            None,
            None,
            None,
        )
    }
    .expect("host HWND");
    let host = TestHost(focus_host);
    unsafe {
        let _ = ShowWindow(host.0, SW_SHOWNOACTIVATE);
        let _ = SetActiveWindow(host.0);
        let _ = SetFocus(Some(host.0));
        assert_eq!(GetFocus(), host.0);
    }
    let window = CandidateWindow {
        core: Rc::new(Core::default()),
    };
    assert!(window.core.hwnd.get().is_invalid());
    let _host_dpi =
        DpiScope(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE) });
    let host_dpi = unsafe { GetThreadDpiAwarenessContext() };
    let work = placement(frame.anchor, HWND::default()).unwrap();
    frame.anchor = layout::rect(work.work.left + 100, work.work.top + 80, 0, 20);
    window.show(frame.clone());
    let hwnd = window.core.hwnd.get();
    assert!(window.has_native_scene());
    let styles = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    assert_eq!(styles & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0);
    assert_eq!(
        unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, None, None) }.0,
        MA_NOACTIVATE as isize
    );
    assert_eq!(unsafe { GetFocus() }, host.0);
    let below = window.core.state.borrow().scene.clone().unwrap();
    window.show(frame.clone());
    assert!(Rc::ptr_eq(&below, window.core.state.borrow().scene.as_ref().unwrap()));
    assert_eq!(below.scale, work.scale);
    assert_eq!(below.scale.0, unsafe { GetDpiForWindow(hwnd) });
    assert!(
        unsafe { AreDpiAwarenessContextsEqual(host_dpi, GetThreadDpiAwarenessContext()) }.as_bool()
    );
    assert_eq!(below.origin.y, frame.anchor.bottom + below.scale.px(6));

    let mut shifted_frame = frame.clone();
    let cursor = physical_cursor();
    let old_hover = window.core.state.borrow().hover;
    let (shifted_anchor, shifted_origin) = [2, -2]
        .into_iter()
        .find_map(|dx| {
            let anchor = paint::offset(frame.anchor, dx, 0);
            let origin = Placement { anchor, ..work }.origin(below.layout.size);
            let hover = cursor.and_then(|point| {
                below.layout.hit(POINT { x: point.x - origin.x, y: point.y - origin.y })
            });
            (origin != below.origin && hover == old_hover).then_some((anchor, origin))
        })
        .expect("same-screen move with unchanged hover");
    shifted_frame.anchor = shifted_anchor;
    let physical_bounds = || {
        let _dpi = DpiScope::physical();
        let mut bounds = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut bounds) }.unwrap();
        bounds
    };
    let bounds = physical_bounds();
    let draws = window.core.candidate_draw_count.get();
    window.show(shifted_frame);
    let shifted = window.core.state.borrow().scene.clone().unwrap();
    assert!(Rc::ptr_eq(&below.layout, &shifted.layout));
    assert_eq!(shifted.origin, shifted_origin);
    assert_eq!(physical_bounds(), paint::offset(bounds, shifted.origin.x - below.origin.x, 0));
    assert_eq!(window.core.candidate_draw_count.get(), draws);

    let baseline_monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    for (monitor, bounds) in monitors() {
        if monitor == baseline_monitor {
            continue;
        }
        let center = layout::rect(
            bounds.left + (bounds.right - bounds.left) / 2,
            bounds.top + (bounds.bottom - bounds.top) / 2,
            0,
            20,
        );
        let destination = placement(center, HWND::default()).unwrap();
        frame.anchor = layout::rect(
            destination.work.left + 100,
            destination.work.top + 80,
            0,
            20,
        );
        window.show(frame.clone());
        let moved = window.core.state.borrow().scene.clone().unwrap();
        assert_eq!(window.core.hwnd.get(), hwnd);
        assert_eq!(
            unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) },
            monitor
        );
        assert_eq!(moved.scale, destination.scale);
        assert_eq!(moved.scale.0, unsafe { GetDpiForWindow(hwnd) });
        assert_eq!(moved.origin.x, frame.anchor.left);
        assert_eq!(moved.origin.y, frame.anchor.bottom + moved.scale.px(6));
        assert_eq!(unsafe { GetFocus() }, host.0);
        eprintln!(
            "Native candidate HWND moved between displays, DPI {} -> {}",
            below.scale.0, moved.scale.0
        );
    }

    frame.anchor = layout::rect(work.work.right - 24, work.work.bottom - 50, 0, 20);
    window.show(frame.clone());
    assert_eq!(window.core.hwnd.get(), hwnd);
    let above = window.core.state.borrow().scene.clone().unwrap();
    assert_eq!(
        above.origin.y + above.layout.size.cy,
        frame.anchor.top - above.scale.px(6)
    );
    assert_eq!(
        above.origin.x + above.layout.size.cx,
        work.work.right - above.scale.px(8)
    );
    let mut actual = RECT::default();
    {
        let _dpi = DpiScope::physical();
        unsafe { GetWindowRect(hwnd, &mut actual) }.unwrap();
    }
    assert!(
        actual.top <= above.origin.y && actual.bottom >= above.origin.y + above.layout.size.cy,
        "HWND {actual:?}, card {:?} {:?}",
        above.origin,
        above.layout.size
    );

    let (index, row) = above
        .layout
        .rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.item.name.ends_with("淼，miao"))
        .unwrap();
    let word = row.text.iter().find(|line| line.value == "淼").unwrap();
    let reading = row.text.iter().find(|line| line.value == "miao").unwrap();
    assert!(reading.bounds.top >= word.bounds.bottom);
    let palette = Palette::fixed(false, Accent::Bamboo);
    let background = if row.selected {
        palette.accent
    } else {
        palette.card
    };
    {
        let _dpi = DpiScope::physical();
        assert!(paint::present(
            hwnd,
            above.origin,
            above.layout.size,
            above.scale,
            (11, true),
            &above.fonts,
            &palette,
            |canvas| {
                canvas.candidates(&above.layout, &palette, None, None);
                for line in [word, reading] {
                    assert!(
                        canvas.has_ink(
                            paint::offset(line.bounds, row.item.bounds.left, row.item.bounds.top),
                            background
                        ),
                        "{} must have visible ink on its own line",
                        line.value
                    );
                }
            }
        ));
    }
    let accessible = unsafe {
        let mut raw = null_mut();
        AccessibleObjectFromWindow(hwnd, OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut raw)
            .unwrap();
        IAccessible::from_raw(raw)
    };
    let child = windows::Win32::System::Variant::VARIANT::from(index as i32 + 1);
    assert!(unsafe { accessible.get_accName(&child) }
        .unwrap()
        .to_string()
        .ends_with("淼，miao"));
    for (action, glyph, name, spoken) in [
        (UiAction::PageUp, "→", "上一页，右箭头", "右箭头"),
        (UiAction::PageDown, "←", "下一页，左箭头", "左箭头"),
    ] {
        let (index, item) = above.layout.items().enumerate()
            .find(|(_, item)| item.target == Target::Action(action))
            .unwrap();
        assert_eq!(item.shortcut.as_deref(), Some(glyph));
        let child = windows::Win32::System::Variant::VARIANT::from(index as i32 + 1);
        assert_eq!(unsafe { accessible.get_accName(&child) }.unwrap().to_string(), name);
        assert_eq!(unsafe { accessible.get_accKeyboardShortcut(&child) }.unwrap().to_string(), spoken);
    }

    let point = item_point(hwnd, above.origin, row.item.bounds);
    let other = above
        .layout
        .rows
        .iter()
        .find(|other| other.item.target != row.item.target)
        .unwrap();
    let other_point = item_point(hwnd, above.origin, other.item.bounds);
    unsafe {
        SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(point));
        SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(other_point));
    }
    {
        let state = window.core.state.borrow();
        assert_eq!(state.hover, Some(other.item.target));
        let frozen = state.press.as_ref().unwrap();
        assert_eq!(frozen.target, Some(row.item.target));
        assert_eq!(frozen.scene.frame.tsf.view.highlight, frame.view.highlight);
    }
    unsafe { SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(other_point)) };
    assert!(window.core.state.borrow().press.is_none());
    let above = window.core.state.borrow().scene.clone().unwrap();
    unsafe { SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(point)) };
    assert!(window.core.state.borrow().press.is_some());
    assert_eq!(unsafe { GetFocus() }, host.0);
    let mut newer = update();
    assert_ne!(newer.view.revision, frame.view.revision);
    newer.anchor = frame.anchor;
    window.show(newer);
    assert!(Rc::ptr_eq(
        &above,
        window.core.state.borrow().scene.as_ref().unwrap()
    ));
    unsafe { SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(point)) };
    assert!(window.core.state.borrow().press.is_none());
    assert_eq!(unsafe { GetFocus() }, host.0);
    assert!(window
        .core
        .state
        .borrow()
        .scene
        .as_ref()
        .is_none_or(|scene| !Rc::ptr_eq(&above, scene)));

    frame.view.preedit = Preedit { raw: "n".into(), ..Preedit::default() };
    frame.view.rare_active = false;
    frame.view.labels.clear();
    frame.view.highlight = None;
    frame.view.page_start = 0;
    frame.view.revision += 10;
    frame.anchor = shifted_anchor;
    let shown_spelling = || {
        window.core.state.borrow().scene.as_ref().unwrap().frame.tsf.view.preedit.raw.clone()
    };
    let dispatch_spelling = || {
        let mut message = MSG::default();
        unsafe {
            assert!(PeekMessageW(&mut message, Some(hwnd), SPELLING_REFRESH, SPELLING_REFRESH, PM_REMOVE).as_bool());
            DispatchMessageW(&message);
            assert!(!PeekMessageW(&mut message, Some(hwnd), SPELLING_REFRESH, SPELLING_REFRESH, PM_REMOVE).as_bool());
        }
    };
    window.show(frame.clone());
    assert_eq!(shown_spelling(), "n");
    let draws = window.core.candidate_draw_count.get();
    for letter in ['i', 'h'] {
        frame.view.preedit.raw.push(letter);
        frame.view.revision += 1;
        window.show(frame.clone());
    }
    assert_eq!(window.core.candidate_draw_count.get(), draws);
    dispatch_spelling();
    assert_eq!(shown_spelling(), "nih");
    assert_eq!(window.core.candidate_draw_count.get(), draws + 1);

    frame.view.preedit.raw.push('a');
    frame.view.revision += 1;
    window.show(frame);
    window.hide();
    dispatch_spelling();
    assert!(!window.has_native_scene());
    assert_eq!(window.core.candidate_draw_count.get(), draws + 1);

    let (instance, name) = {
        let class = window.core.class.borrow();
        let class = class.as_ref().unwrap();
        (class.instance, class.name.clone())
    };
    drop(accessible);
    drop(window);
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    let mut class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        ..Default::default()
    };
    assert!(unsafe { GetClassInfoExW(Some(instance), PCWSTR(name.as_ptr()), &mut class) }.is_err());
}

fn monitors() -> Vec<(HMONITOR, RECT)> {
    unsafe extern "system" fn record_monitor(
        monitor: HMONITOR,
        _: HDC,
        bounds: *mut RECT,
        list: LPARAM,
    ) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<(HMONITOR, RECT)>);
        list.push((monitor, *bounds));
        BOOL(1)
    }

    let mut list = Vec::<(HMONITOR, RECT)>::new();
    let _dpi = DpiScope::physical();
    assert!(unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(record_monitor),
            LPARAM(&mut list as *mut _ as isize),
        )
    }
    .as_bool());
    list
}

struct TestHost(HWND);

impl Drop for TestHost {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn candidate_window_layout_scales_flips_and_keeps_absolute_page_indices() {
    let mut view = CandidateView {
        preedit: Preedit {
            raw: "shui shui shui".into(),
            candidates: ["水", "沝", "淼", "㵘", "汆", "沝", "淼"]
                .into_iter()
                .map(|word| Candidate {
                    text: word.into(),
                    kind: CandidateKind::RareCharacter,
                    entry: Entry {
                        pinyin: "miao".into(),
                        simplified: word.into(),
                        traditional: word.into(),
                        weight: 0,
                    },
                })
                .collect(),
            ..Preedit::default()
        },
        labels: Vec::new(),
        rare_active: true,
        page_size: 5,
        page_start: 5,
        highlight: Some(5),
        revision: 1,
    };
    let mut presentation = Presentation::default();
    presentation.corrections.resize(7, None);
    presentation.corrections[6] = Some("shui".into());
    let mut prior_width = 0;
    for dpi in [96, 120, 144, 192] {
        let scale = Scale(dpi);
        let place = Placement {
            anchor: layout::rect(-60, 925, 0, 20),
            work: layout::rect(-1600, 0, 1600, 1000),
            scale,
        };
        let fonts = Fonts::new(scale, 18).unwrap();
        presentation.appearance.vertical_candidates = false;
        let Fit::Draw(horizontal) = layout::build(&view, &presentation, &fonts, &place) else {
            panic!("horizontal fit at {dpi}")
        };
        let origin = place.origin(horizontal.size);
        assert!(origin.x < 0);
        assert_eq!(
            origin.y + horizontal.size.cy,
            place.anchor.top - scale.px(6)
        );
        assert_eq!(origin.x + horizontal.size.cx, -scale.px(8));
        assert!(horizontal.size.cx > prior_width);
        prior_width = horizontal.size.cx;
        let [first, second] = horizontal.rows.as_slice() else {
            panic!("two rows on final page")
        };
        assert_eq!(first.item.target, Target::Candidate(5));
        assert_eq!(second.item.target, Target::Candidate(6));
        assert_eq!(first.item.bounds.top, second.item.bounds.top);
        assert!(first.selected && !second.selected);
        assert!(second.text.iter().any(|line| line.value == "纠错 · shui"));
        assert_eq!(
            horizontal.hit(POINT {
                x: second.item.bounds.left + 1,
                y: second.item.bounds.top + 1
            }),
            Some(Target::Candidate(6))
        );
        presentation.appearance.vertical_candidates = true;
        let Fit::Draw(vertical) = layout::build(&view, &presentation, &fonts, &place) else {
            panic!("vertical fit at {dpi}")
        };
        let [first, second] = vertical.rows.as_slice() else {
            panic!("two rows in vertical layout")
        };
        assert_eq!(first.item.bounds.left, second.item.bounds.left);
        assert!(first.item.bounds.bottom <= second.item.bounds.top);
        let word = second.text.iter().find(|line| line.value == "淼").unwrap();
        let reading = second
            .text
            .iter()
            .find(|line| line.value == "miao")
            .unwrap();
        assert!(reading.bounds.left > word.bounds.right);
    }

    view.highlight = Some(6);
    presentation.resize_page = Some(Rc::new(|_| true));
    let place = Placement {
        anchor: layout::rect(0, 190, 0, 20),
        work: layout::rect(0, 0, 520, 360),
        scale: Scale(96),
    };
    let fonts = Fonts::new(place.scale, 18).unwrap();
    let Fit::Resize(capacity) = layout::build(&view, &presentation, &fonts, &place) else {
        panic!("expected a reduced page")
    };
    assert!((1..view.page_size).contains(&capacity));
    view.page_size = capacity;
    view.page_start = 6 / capacity * capacity;
    let Fit::Draw(resized) = layout::build(&view, &presentation, &fonts, &place) else {
        panic!("resized page should be stable")
    };
    assert!(resized.fits_height(place.height()));
    assert!(!resized.fits_height(resized.size.cy - 1));
    let taller = Placement { work: layout::rect(0, 0, 520, 820), ..place };
    assert!(!resized.fits_height(taller.height()));
    assert!(matches!(
        layout::build(&view, &presentation, &fonts, &taller),
        Fit::Resize(larger) if larger > capacity
    ));
    assert!(resized
        .rows
        .iter()
        .any(|row| row.selected && row.item.target == Target::Candidate(6)));

    presentation.action = Some(Rc::new(|_| true));
    presentation.resize_page = None;
    let place = Placement { work: layout::rect(0, 0, 1200, 800), ..place };
    let assert_page_buttons = |presentation: &Presentation, up, down| {
        let Fit::Draw(scene) = layout::build(&view, presentation, &fonts, &place) else {
            panic!("expected page arrows");
        };
        for (action, name, shortcut, enabled) in [
            (UiAction::PageUp, "上一页", up, true),
            (UiAction::PageDown, "下一页", down, false),
        ] {
            let item = scene.items().find(|item| item.target == Target::Action(action)).unwrap();
            assert_eq!(item.name, name);
            assert_eq!(item.shortcut.as_deref(), shortcut);
            assert_eq!(item.enabled, enabled);
        }
    };
    assert_page_buttons(&presentation, Some("PageUp"), Some("PageDown"));
    presentation.modes.shortcuts.candidate_page_up = Some("Ctrl + Shift + J".into());
    presentation.modes.shortcuts.candidate_page_down = None;
    assert_page_buttons(&presentation, Some("Ctrl + Shift + J"), None);
    presentation.modes.shortcuts.candidate_page_up = Some("ArrowLeft".into());
    presentation.modes.shortcuts.candidate_page_down = Some("ArrowRight".into());
    assert_page_buttons(&presentation, Some("←"), Some("→"));
    presentation.modes.shortcuts.candidate_page_up = None;
    presentation.modes.shortcuts.candidate_page_down = None;
    assert_page_buttons(&presentation, None, None);

    let rows = (0..7).map(|_| ("。".into(), ServiceAction::InsertSymbol("。".into()))).collect();
    presentation.panel = Some(Panel::new(crate::session::PanelKind::Symbols(SymbolCategory::Common), rows, 5, 5));
    assert_page_buttons(&presentation, None, None);
    presentation.modes.shortcuts.candidate_page_down = Some("Ctrl + J".into());
    assert_page_buttons(&presentation, None, Some("Ctrl + J"));
}

#[test]
fn handwriting_fits_short_work_area_and_keeps_pad_stable_across_pages() {
    let place = Placement {
        anchor: layout::rect(1330, 340, 0, 40),
        work: layout::rect(0, 0, 1366, 720),
        scale: Scale(192),
    };
    let view = CandidateView {
        preedit: Preedit::default(),
        labels: Vec::new(),
        rare_active: false,
        page_size: 5,
        page_start: 0,
        highlight: None,
        revision: 1,
    };
    let fonts = Fonts::new(place.scale, 18).unwrap();
    let mut presentation = Presentation {
        action: Some(Rc::new(|_| true)),
        panel: Some(Panel::new(
            crate::session::PanelKind::Handwriting,
            Vec::new(),
            0,
            9,
        )),
        ..Presentation::default()
    };
    let build = |presentation: &Presentation| {
        let Fit::Draw(scene) = layout::build(&view, presentation, &fonts, &place) else {
            panic!("the handwriting panel must fit even when the caret is centered");
        };
        let origin = place.origin(scene.size);
        assert!(origin.x >= 0 && origin.x + scene.size.cx <= place.work.right);
        assert!(origin.y >= 0 && origin.y + scene.size.cy <= place.work.bottom);
        assert!(scene.fits_height(place.height()));
        scene
    };
    let empty = build(&presentation);
    let panel = presentation.panel.as_mut().unwrap();
    panel.rows = (0..10)
        .map(|_| ("彧".into(), ServiceAction::InsertSymbol("彧".into())))
        .collect();
    panel.selection = 9;
    let second = build(&presentation);
    assert_eq!(empty.pad.unwrap(), second.pad.unwrap());
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].item.target, Target::Candidate(9));
}

#[test]
fn candidate_window_syllable_keeps_the_active_text_and_hit_targets_in_a_narrow_row() {
    let raw = "ni'wo'ta'men'you'Nü'ma";
    let prefix = "你我他們有";
    let active = "Nü";
    let display = format!("{prefix}{active}'ma");
    let view = CandidateView {
        preedit: Preedit {
            raw: raw.into(),
            candidates: ["女", "旅", "绿", "律"]
                .into_iter()
                .map(|word| Candidate {
                    text: word.into(),
                    kind: CandidateKind::Pinyin,
                    entry: Entry {
                        pinyin: active.into(),
                        simplified: word.into(),
                        traditional: word.into(),
                        weight: 0,
                    },
                })
                .collect(),
            can_toggle_syllable: true,
            syllable: None,
        },
        labels: Vec::new(),
        rare_active: false,
        page_size: 5,
        page_start: 0,
        highlight: Some(0),
        revision: 1,
    };
    let mut presentation = Presentation {
        action: Some(Rc::new(|_| true)),
        resize_page: Some(Rc::new(|_| true)),
        ..Presentation::default()
    };
    presentation.appearance.vertical_candidates = true;
    presentation.appearance.candidate_limit = 5;
    assert_eq!(
        UiAction::ToggleSyllable.service_action(),
        ServiceAction::ToggleSyllable
    );

    for dpi in [96, 120, 192] {
        let scale = Scale(dpi);
        let px = |dip| scale.px(dip);
        let place = Placement {
            anchor: layout::rect(0, px(20), 0, px(20)),
            work: layout::rect(0, 0, px(234), px(268)),
            scale,
        };
        let fonts = Fonts::new(scale, 18).unwrap();
        let build = |view: &CandidateView| layout::build(view, &presentation, &fonts, &place);
        let mut view = view.clone();
        let mut first_bounds = None;
        for (label, name) in [("逐字", "进入逐音节选字"), ("整词", "退出逐音节选字")]
        {
            view.page_size = 5;
            assert!(matches!(build(&view), Fit::Resize(2)));
            view.page_size = 2;
            let Fit::Draw(scene) = build(&view) else {
                panic!("two candidates plus the syllable button should fit at {dpi} DPI");
            };
            let target = Target::Action(UiAction::ToggleSyllable);
            let button = scene
                .buttons
                .iter()
                .find(|button| button.item.target == target)
                .unwrap();
            let item = scene.items().find(|item| item.target == target).unwrap();
            assert_eq!(button.label, label);
            assert_eq!(item.name, name);
            assert_eq!(item.shortcut.as_deref(), Some("Shift+↓"));
            assert!(item.enabled);
            let bounds = item.bounds;
            assert!(bounds.right - bounds.left >= px(42));
            assert!(bounds.bottom - bounds.top >= px(26));
            assert!(scene.header.bounds.right <= bounds.left);
            let language = scene
                .items()
                .find(|item| item.target == Target::Action(UiAction::ToggleLanguage))
                .unwrap();
            assert_eq!(bounds.right, language.bounds.left);
            for point in [
                POINT {
                    x: bounds.left,
                    y: bounds.top,
                },
                POINT {
                    x: bounds.right - 1,
                    y: bounds.bottom - 1,
                },
            ] {
                assert_eq!(scene.hit(point), Some(target));
            }
            assert_eq!(
                scene.hit(POINT {
                    x: bounds.right,
                    y: bounds.top
                }),
                Some(language.target)
            );
            assert_eq!(
                scene.hit(POINT {
                    x: bounds.left,
                    y: bounds.bottom
                }),
                None
            );
            assert_eq!(scene.rows.len(), 2);
            let candidate = &scene.rows[0].item;
            let original = &scene.raw.as_ref().unwrap().item;
            assert_eq!(original.name, format!("英文原文  {raw}"));
            assert_eq!(original.shortcut.as_deref(), Some("Enter"));
            assert!(original.bounds.bottom <= candidate.bounds.top);
            assert_eq!(
                scene.hit(POINT { x: original.bounds.left, y: original.bounds.top }),
                Some(Target::Action(UiAction::CommitRaw)),
            );
            assert_eq!(
                scene.hit(POINT {
                    x: candidate.bounds.left,
                    y: candidate.bounds.top
                }),
                Some(Target::Candidate(0))
            );

            if let Some(before) = first_bounds {
                assert_eq!((bounds, candidate.bounds), before);
                let underline = scene.underline.expect("active syllable underline");
                assert_eq!(scene.header.value, display);
                assert!(scene.header_scroll > 0);
                let start = fonts.prefix_width(layout::Font::Header, &display, prefix.len());
                let end =
                    fonts.prefix_width(layout::Font::Header, &display, prefix.len() + active.len());
                assert_eq!(
                    underline.left,
                    scene.header.bounds.left + start - scene.header_scroll
                );
                assert_eq!(underline.right - underline.left, end - start);
                assert!(underline.left >= scene.header.bounds.left);
                assert!(underline.right <= scene.header.bounds.right);
                assert!(scene.caret.is_none());
            } else {
                assert!(scene.underline.is_none());
                assert_eq!(scene.header_scroll, 0);
                first_bounds = Some((bounds, candidate.bounds));
                view.preedit.syllable = Some(SyllablePreedit {
                    text: display.clone(),
                    active: prefix.len()..prefix.len() + active.len(),
                });
            }
        }

        view.preedit.candidates.clear();
        view.highlight = None;
        let Fit::Draw(empty) = build(&view) else {
            panic!("empty draft should fit")
        };
        assert_eq!(empty.empty.as_ref().unwrap().value, "此音节无候选");
        assert!(empty.rows.is_empty());
        assert!(empty
            .items()
            .any(|item| item.target == Target::Action(UiAction::ToggleSyllable)));
        view.preedit.syllable = None;
        view.preedit.can_toggle_syllable = false;
        let Fit::Draw(whole) = build(&view) else {
            panic!("empty whole-word view should fit")
        };
        assert!(whole
            .items()
            .all(|item| item.target != Target::Action(UiAction::ToggleSyllable)));
    }
}

#[test]
fn candidate_window_tooltips_keep_the_complete_label_outside_the_card() {
    let mut view = CandidateView {
        preedit: Preedit {
            raw: String::new(),
            candidates: Vec::new(),
            can_toggle_syllable: true,
            syllable: None,
        },
        labels: Vec::new(),
        rare_active: false,
        page_size: 5,
        page_start: 0,
        highlight: None,
        revision: 1,
    };
    let presentation = Presentation {
        action: Some(Rc::new(|_| true)),
        ..Presentation::default()
    };
    for scale in [Scale(120), Scale(192)] {
        let px = |dip| scale.px(dip);
        let place = Placement {
            anchor: layout::rect(-px(240), px(540), 0, px(20)),
            work: layout::rect(-px(440), 0, px(440), px(600)),
            scale,
        };
        let fonts = Fonts::new(scale, 18).unwrap();
        for length in [60, 220] {
            let spelling = "mwqv".repeat(length / 4);
            view.preedit.raw.clone_from(&spelling);
            let Fit::Draw(scene) = layout::build(&view, &presentation, &fonts, &place) else {
                panic!("original spelling should fit with a truncated row");
            };
            let card = layout::rect(-scene.size.cx, px(600) - scene.size.cy, scene.size.cx, scene.size.cy);
            let item = scene.tooltip_item(Target::Action(UiAction::CommitRaw)).unwrap();
            assert!(scene.raw.as_ref().unwrap().text[0].value.ends_with('…'));
            let tooltip = layout::Tooltip::fit(item, &fonts, scale, card, place.work).unwrap();
            assert!(tooltip.lines.len() > 1);
            assert_eq!(tooltip.lines.concat(), format!("英文原文  {spelling}"));
            assert!(tooltip.origin.y + tooltip.size.cy < card.top);
            assert!(tooltip.origin.x >= place.work.left);
            assert!(tooltip.origin.x + tooltip.size.cx <= place.work.right);
            assert!(tooltip.lines.iter().all(|line| {
                fonts.width(layout::Font::Detail, line) <= tooltip.size.cx - 2 * px(8)
            }));
        }

        view.preedit.raw = "ni'hao".into();
        let Fit::Draw(scene) = layout::build(&view, &presentation, &fonts, &place) else {
            panic!("short spelling should fit");
        };
        assert!(scene.tooltip_item(Target::Action(UiAction::CommitRaw)).is_none());
        let toggle = scene.tooltip_item(Target::Action(UiAction::ToggleSyllable)).unwrap();
        let card = layout::rect(-scene.size.cx, px(600) - scene.size.cy, scene.size.cx, scene.size.cy);
        let tooltip = layout::Tooltip::fit(toggle, &fonts, scale, card, place.work).unwrap();
        assert_eq!(tooltip.lines, ["进入逐音节选字 · Shift+↓"]);
    }
}

#[test]
fn candidate_window_uses_all_six_theme_pairs() {
    let pairs = [
        (Accent::Bamboo, 0x08786b, 0x62dac5),
        (Accent::LakeBlue, 0x2265bd, 0x86bcff),
        (Accent::Indigo, 0x6951bc, 0xbdacff),
        (Accent::Rose, 0xab3964, 0xff9abb),
        (Accent::Amber, 0xa34e07, 0xffb675),
        (Accent::Graphite, 0x495965, 0xb4c2d2),
    ];
    for (accent, light, dark) in pairs {
        assert_eq!(Palette::fixed(false, accent).accent.0, light);
        assert_eq!(Palette::fixed(true, accent).accent.0, dark);
    }
    assert_eq!(Palette::fixed(false, Accent::Bamboo).card.0, 0xffffff);
    assert_eq!(Palette::fixed(true, Accent::Bamboo).card.0, 0x222931);
    let _ = Palette::current(Theme::System, Accent::Bamboo);
}

#[test]
fn candidate_window_notice_replaces_the_previous_popup_and_expires() {
    let window = CandidateWindow {
        core: Rc::new(Core::default()),
    };
    let work = placement(RECT::default(), HWND::default()).unwrap().work;
    let anchor = layout::rect(work.left + 20, work.top + 30, 0, 20);
    let notice = |text: &str, error| Notice {
        text: text.into(),
        appearance: Appearance::default(),
        error,
    };
    window.show_notice(anchor, notice("中文 · 中文标点 · 简体", false));
    let hwnd = window.core.notification_hwnd.get();
    assert!(!hwnd.is_invalid());
    assert!(unsafe { IsWindowVisible(hwnd) }.as_bool());
    assert!(window.core.hwnd.get().is_invalid());
    window.show_notice(anchor, notice("已切换到 工作", false));
    assert_eq!(window.core.notification_hwnd.get(), hwnd);
    let mut state = window.core.state.borrow_mut();
    let active = state.notice.as_mut().unwrap();
    assert_eq!(active.notice.text, "已切换到 工作");
    assert!(active.until.saturating_duration_since(Instant::now()) <= Duration::from_millis(900));
    active.until = Instant::now();
    drop(state);
    unsafe { SendMessageW(hwnd, WM_TIMER, Some(WPARAM(NOTICE_TIMER)), None) };
    assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
}
