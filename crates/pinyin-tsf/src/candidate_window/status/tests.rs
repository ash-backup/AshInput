use super::*;
use windows::core::Interface;
use windows::Win32::UI::Accessibility::*;

#[test]
fn status_window_scales_pixel_bounds_and_hit_targets() {
    for (dpi, expected, hits) in [
        (120, (368, 50), [(6, 46), (51, 91), (96, 136), (141, 181), (186, 226), (231, 271), (276, 316), (321, 361)]),
        (192, (588, 80), [(10, 74), (82, 146), (154, 218), (226, 290), (298, 362), (370, 434), (442, 506), (514, 578)]),
    ] {
        let scale = Scale(dpi);
        let size = size(scale);
        assert_eq!((size.cx, size.cy), expected);
        let geometry = Geometry {
            travel: RECT::default(),
            bounds: layout::rect(-400, -200, size.cx, size.cy),
            work: layout::rect(-1600, -900, 1600, 900),
            scale,
        };
        for (button, (left, right)) in Button::ALL.into_iter().zip(hits) {
            let bounds = geometry.button_bounds(button);
            assert_eq!((bounds.left, bounds.right), (-400 + left, -400 + right));
            assert_eq!(bounds.bottom - bounds.top, scale.px(32));
            assert_eq!(
                geometry.hit(POINT {
                    x: bounds.left,
                    y: bounds.top
                }),
                Some(button)
            );
            assert_eq!(
                geometry.hit(POINT {
                    x: bounds.right - 1,
                    y: bounds.bottom - 1
                }),
                Some(button)
            );
            assert_eq!(
                geometry.hit(POINT {
                    x: bounds.right,
                    y: bounds.top
                }),
                None
            );
            assert_eq!(
                geometry.hit(POINT {
                    x: bounds.left,
                    y: bounds.bottom
                }),
                None
            );
        }
    }
}

#[test]
fn status_window_keeps_its_side_and_recovers_in_negative_work_area() {
    let work = layout::rect(-1600, -920, 1520, 880);
    let host = layout::rect(-1100, -500, 1090, 490);
    let scale = Scale(120);
    let (right, right_geometry) = place(host, work, scale, Side::Right, None, &[]).unwrap();
    assert_eq!(right, Side::Right);
    assert_eq!(right_geometry.bounds, layout::rect(-458, -163, 368, 50));

    let candidate = layout::rect(-390, -155, 181, 30);
    let (left, left_geometry) = place(host, work, scale, right, None, &[candidate]).unwrap();
    assert_eq!(left, Side::Left);
    assert_eq!(left_geometry.bounds, layout::rect(-1090, -163, 368, 50));
    let notice = layout::rect(-1100, -150, 162, 29);
    assert!(place(host, work, scale, left, None, &[candidate, notice]).is_none());
    assert_eq!(
        place(host, work, scale, left, None, &[]),
        Some((left, left_geometry))
    );
    assert!(place(layout::rect(-1100, -500, 129, 490), work, scale, left, None, &[]).is_none());
    assert_eq!(
        place(host, work, scale, left, None, &[]),
        Some((left, left_geometry))
    );

    let caret = layout::rect(-95, -140, 0, 18);
    assert_eq!(
        place(host, work, scale, right, None, &[caret]).unwrap().0,
        Side::Left
    );
}

#[test]
fn status_window_raises_defaults_without_restricting_dragging() {
    let host = layout::rect(0, 0, 800, 600);
    let scale = Scale(96);
    for side in [Side::Right, Side::Left] {
        let panel = place(host, host, scale, side, None, &[]).unwrap().1;
        assert_eq!(panel.bounds.bottom, 600 - 8 - 50);
    }
    let bottom = Relative { x: 1.0, y: 1.0 };
    let manual = place(host, host, scale, Side::Right, Some(bottom), &[]).unwrap().1;
    assert_eq!(manual.bounds.bottom, 600 - 8);
    let short = layout::rect(0, 0, 800, 70);
    let panel = place(short, host, scale, Side::Right, None, &[]).unwrap().1;
    assert_eq!(panel.bounds.top, 8);
}

#[test]
fn status_window_scales_custom_position_and_restores_it_after_avoidance() {
    let work = layout::rect(-2000, -1000, 2000, 1000);
    let host = layout::rect(-1800, -900, 1074, 456);
    let position = Relative { x: 0.25, y: 0.5 };
    let at = |host, scale, obstacles: &[RECT]| {
        place(host, work, scale, Side::Right, Some(position), obstacles).unwrap().1
    };
    let panel = at(host, Scale(96), &[]);
    assert_eq!(panel.bounds, layout::rect(-1601, -692, 294, 40));
    assert_eq!(Relative::from_origin(panel.travel, -3000, 0), Relative { x: 0.0, y: 1.0 });
    let blocked = at(host, Scale(96), &[panel.bounds]);
    assert!(!overlaps(blocked.bounds, panel.bounds, 8));
    assert_eq!(at(host, Scale(96), &[]), panel);

    let resized = layout::rect(-1700, -800, 948, 712);
    assert_eq!(at(resized, Scale(192), &[]).bounds, layout::rect(-1602, -484, 588, 80));
    let exact = at(layout::rect(-500, -200, 310, 56), Scale(96), &[]);
    assert_eq!(Relative::from_origin(exact.travel, 0, 0).origin(exact.travel), POINT { x: -492, y: -192 });
}

#[test]
fn fullscreen_uses_monitor_bounds_even_on_negative_coordinates() {
    let monitor = layout::rect(-1920, -30, 1920, 1080);
    assert!(covers_monitor(monitor, monitor));
    assert!(covers_monitor(layout::rect(-1922, -31, 1924, 1083), monitor));
    assert!(!covers_monitor(layout::rect(-1920, -30, 1920, 1040), monitor));
    assert!(!covers_monitor(layout::rect(-1920, 0, 1920, 1050), monitor));
}

#[test]
fn status_window_uses_shared_theme_and_high_contrast_colors() {
    use pinyin_profiles::{Accent, Theme};
    let accents = [
        Accent::Bamboo,
        Accent::LakeBlue,
        Accent::Indigo,
        Accent::Rose,
        Accent::Amber,
        Accent::Graphite,
    ];
    for accent in accents {
        for (theme, dark) in [(Theme::Light, false), (Theme::Dark, true)] {
            let palette = Palette::current(theme, accent);
            if palette.high_contrast {
                assert_eq!(palette.card.gdi().0, unsafe { GetSysColor(COLOR_WINDOW) });
                assert_eq!(palette.text.gdi().0, unsafe {
                    GetSysColor(COLOR_WINDOWTEXT)
                });
                assert_eq!(palette.outline, palette.text);
            } else {
                let expected = Palette::fixed(dark, accent);
                assert_eq!(palette.card, expected.card);
                assert_eq!(palette.hover, expected.hover);
                assert_eq!(palette.accent, expected.accent);
            }
        }
    }
    let palette = Palette::current(Theme::System, Accent::Bamboo);
    assert!(
        palette.high_contrast
            || [false, true]
                .into_iter()
                .any(|dark| palette.card == Palette::fixed(dark, Accent::Bamboo).card)
    );
    let contrast = Palette::high_contrast();
    assert!(contrast.high_contrast);
    assert_eq!(contrast.card.gdi().0, unsafe { GetSysColor(COLOR_WINDOW) });
    assert_eq!(contrast.text.gdi().0, unsafe {
        GetSysColor(COLOR_WINDOWTEXT)
    });
    assert_eq!(contrast.outline, contrast.text);
}

fn accessible_name(item: &IRawElementProviderFragment) -> String {
    let simple = item.cast::<IRawElementProviderSimple>().unwrap();
    let name = unsafe { simple.GetPropertyValue(UIA_NamePropertyId) }.unwrap();
    unsafe {
        let value = &*name.Anonymous.Anonymous;
        assert_eq!(value.vt, windows::Win32::System::Variant::VT_BSTR);
        value.Anonymous.bstrVal.to_string()
    }
}

pub(crate) fn exercise_window(current: impl Fn() -> StatusFrame, wait_mode: impl Fn(bool), check_symbols: impl FnOnce(&dyn CandidatePresenter)) {
    let window = CandidateWindow {
        core: Rc::default(),
    };
    let focus = unsafe { GetFocus() };
    let show = || {
        let mut frame = current();
        frame.anchor = None;
        assert!(window.show_status(frame));
    };
    show();
    let status = &window.core.status;
    let hwnd = status.hwnd.get();
    let draws = status.draw_count.get();
    show();
    assert_eq!(status.draw_count.get(), draws);
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    assert_eq!(
        style & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0,
        (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0
    );
    let activation = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, None, None) };
    assert_eq!(activation.0, MA_NOACTIVATE as isize);

    let geometry = status.state.borrow().geometry.unwrap();
    let root = uia::test_root(&window.core);
    let language = unsafe { root.Navigate(NavigateDirection_FirstChild) }.unwrap();
    let mut item = language.clone();
    for (button, name) in Button::ALL.into_iter().zip([
        "当前中文输入，切换到英文", "当前中文标点，切换到英文标点",
        "当前半角，切换到全角", "当前简体，切换到繁体",
        "进入生僻字模式", "打开手写匹配面板", "打开符号面板", SETTINGS_NAME,
    ]) {
        assert_eq!(accessible_name(&item), name);
        let rect = unsafe { item.BoundingRectangle() }.unwrap();
        let bounds = geometry.button_bounds(button);
        assert_eq!(
            (rect.left, rect.top, rect.width, rect.height),
            (
                f64::from(bounds.left),
                f64::from(bounds.top),
                f64::from(bounds.right - bounds.left),
                f64::from(bounds.bottom - bounds.top),
            )
        );
        if button != Button::Settings {
            item = unsafe { item.Navigate(NavigateDirection_NextSibling) }.unwrap();
        }
    }
    let settings = item;
    let symbols = unsafe { settings.Navigate(NavigateDirection_PreviousSibling) }.unwrap();
    assert_eq!(accessible_name(&symbols), "打开符号面板");

    let symbols_point = super::super::tests::item_point(
        hwnd,
        POINT { x: geometry.bounds.left, y: geometry.bounds.top },
        Button::Symbols.bounds(geometry.scale),
    );
    unsafe {
        SendMessageW(hwnd, WM_LBUTTONDOWN, None, Some(symbols_point));
        SendMessageW(hwnd, WM_LBUTTONUP, None, Some(symbols_point));
    }
    check_symbols(&window);
    show();

    let language_point = super::super::tests::item_point(
        hwnd,
        POINT {
            x: geometry.bounds.left,
            y: geometry.bounds.top,
        },
        Button::Language.bounds(geometry.scale),
    );
    unsafe {
        SendMessageW(hwnd, WM_MOUSEMOVE, None, Some(language_point));
        SendMessageW(hwnd, WM_TIMER, Some(WPARAM(TIP_TIMER)), None);
    }
    assert!(visible_bounds(status.tip.get()).is_some());
    unsafe {
        SendMessageW(hwnd, WM_LBUTTONDOWN, None, Some(language_point));
        SendMessageW(hwnd, WM_LBUTTONUP, None, Some(language_point));
    }
    wait_mode(true);
    show();
    assert_eq!(accessible_name(&language), "当前英文输入，切换到中文");
    assert_eq!(unsafe { GetFocus() }, focus);

    // A second action advances the frame while the first physical press is held.
    unsafe { SendMessageW(hwnd, WM_LBUTTONDOWN, None, Some(language_point)) };
    assert!(status.state.borrow().press.is_some());
    let invoke_pattern = |item: &IRawElementProviderFragment| {
        let simple = item.cast::<IRawElementProviderSimple>().unwrap();
        let pattern = unsafe { simple.GetPatternProvider(UIA_InvokePatternId) }.unwrap();
        pattern.cast::<IInvokeProvider>().unwrap()
    };
    let invoke = invoke_pattern(&language);
    unsafe { invoke.Invoke() }.unwrap();
    // Dispatch only the queued automation action before any physical-button watchdog.
    unsafe { SendMessageW(hwnd, INVOKE, None, None) };
    wait_mode(false);
    show();
    assert!(status.state.borrow().press.is_none());
    unsafe { SendMessageW(hwnd, WM_LBUTTONUP, None, Some(language_point)) };
    wait_mode(false);
    assert_eq!(unsafe { GetFocus() }, focus);

    let settings_invoke = invoke_pattern(&settings);
    unsafe { settings_invoke.Invoke() }.unwrap();
    assert_eq!(
        status
            .state
            .borrow()
            .pending_invoke
            .map(|press| press.button),
        Some(Button::Settings)
    );
    window.hide_status();
    assert!(unsafe { settings_invoke.Invoke() }.is_err());
    show();
    assert!(status.state.borrow().pending_invoke.is_none());
    let host = current().host;
    let _dpi = DpiScope::physical();
    let original = host_bounds(host).unwrap();
    let resize = |width| unsafe {
        SetWindowPos(
            host,
            None,
            0,
            0,
            width,
            original.bottom - original.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap()
    };
    resize(56);
    assert!(!window.show_status(current()));
    assert!(visible_bounds(hwnd).is_none());
    resize(original.right - original.left);
    show();
    assert_eq!(status.hwnd.get(), hwnd);

    let mut host_rect = RECT::default();
    unsafe { GetWindowRect(host, &mut host_rect) }.unwrap();
    let monitor = unsafe { MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    assert!(unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool());
    let set_host = |bounds: RECT| unsafe {
        SetWindowPos(
            host, None, bounds.left, bounds.top,
            bounds.right - bounds.left, bounds.bottom - bounds.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        ).unwrap();
        SendMessageW(hwnd, WM_TIMER, Some(WPARAM(GEOMETRY_TIMER)), None);
    };
    set_host(info.rcMonitor);
    assert!(fullscreen_host(host));
    assert!(visible_bounds(hwnd).is_none());
    assert!(!window.show_status(current()));
    assert!(unsafe { symbols.BoundingRectangle() }.is_err());
    set_host(host_rect);
    show();
    assert!(visible_bounds(hwnd).is_some());

    let move_host = |dx, dy| unsafe {
        SetWindowPos(
            host,
            None,
            host_rect.left + dx,
            host_rect.top + dy,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
        SendMessageW(hwnd, WM_TIMER, Some(WPARAM(GEOMETRY_TIMER)), None);
    };
    let foreground = unsafe { GetForegroundWindow() };
    let before = status.state.borrow().geometry.unwrap();
    let previous_host = host_bounds(host).unwrap();
    // The test host can be DPI virtualized. Use its observed physical frame
    // displacement, including any rounding applied by User32.
    let expected_bounds = || {
        let actual = host_bounds(host).unwrap();
        paint::offset(before.bounds, actual.right - previous_host.right, actual.bottom - previous_host.bottom)
    };
    let draws = status.draw_count.get();
    crate::shell::TEST_MOVING.set(true);
    move_host(16, 12);
    crate::shell::TEST_MOVING.set(false);
    assert_eq!(visible_bounds(hwnd), Some(before.bounds));
    unsafe { SendMessageW(hwnd, WM_TIMER, Some(WPARAM(GEOMETRY_TIMER)), None) };
    let after = status.state.borrow().geometry.unwrap();
    assert_ne!(after.bounds, before.bounds);
    assert_eq!(after.bounds, expected_bounds());
    assert_eq!(visible_bounds(hwnd), Some(after.bounds));
    assert_eq!(status.draw_count.get(), draws);
    assert_eq!(unsafe { GetFocus() }, focus);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);

    let moved_language_point = super::super::tests::item_point(
        hwnd,
        POINT {
            x: after.bounds.left,
            y: after.bounds.top,
        },
        Button::Language.bounds(after.scale),
    );
    unsafe { SendMessageW(hwnd, WM_MOUSEMOVE, None, Some(moved_language_point)) };
    assert_eq!(status.state.borrow().hover, Some(Button::Language));
    let draws = status.draw_count.get();
    move_host(0, 0);
    assert_eq!(visible_bounds(hwnd), Some(expected_bounds()));
    assert_eq!(status.state.borrow().hover, None);
    assert_eq!(status.draw_count.get(), draws + 1);

    // After the popup moves, the same physical grab point is again over Language.
    let send = |message, dy: i32| unsafe {
        let lp = LPARAM(moved_language_point.0 + ((dy as isize) << 16));
        SendMessageW(hwnd, message, None, Some(lp));
    };
    let initial = status.state.borrow().geometry.unwrap().bounds;
    send(WM_LBUTTONDOWN, 0);
    send(WM_MOUSEMOVE, -1);
    assert_eq!(visible_bounds(hwnd), Some(initial));
    send(WM_MOUSEMOVE, -32);
    let dragged = paint::offset(initial, 0, -32);
    assert_eq!(visible_bounds(hwnd), Some(dragged));
    status.sync(&window.core);
    send(WM_LBUTTONUP, 0);
    assert_eq!(visible_bounds(hwnd), Some(dragged));
    window.hide_status();
    show();
    assert_eq!(visible_bounds(hwnd), Some(dragged));
    send(WM_LBUTTONDOWN, 0);
    send(WM_MOUSEMOVE, -16);
    assert_ne!(visible_bounds(hwnd), Some(dragged));
    send(WM_CANCELMODE, 0);
    assert_eq!(visible_bounds(hwnd), Some(dragged));
    assert_eq!(unsafe { GetFocus() }, focus);
    assert!(!current().modes.english);

    assert!(!status.hwnd.get().is_invalid());
    drop(window);
    assert!(!unsafe { IsWindow(Some(hwnd)).as_bool() });
    assert!(unsafe { invoke.Invoke() }.is_err());
}
