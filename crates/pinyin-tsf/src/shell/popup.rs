use super::{Action, MenuState, Row, FOCUS_HINT};
use windows::core::{w, Error, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    pub owner: HWND,
    pub point: POINT,
}

impl Anchor {
    pub fn from_point(point: POINT) -> Self {
        let active = unsafe { GetActiveWindow() };
        let owner = if active.is_invalid() {
            unsafe { GetForegroundWindow() }
        } else {
            active
        };
        Self { owner, point }
    }

    pub fn at_pointer() -> Self {
        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        Self::from_point(point)
    }
}

struct Popup(HMENU);

impl Popup {
    fn new() -> Result<Self> {
        unsafe { CreatePopupMenu() }.map(Self)
    }

    fn add(&self, flags: MENU_ITEM_FLAGS, id: usize, label: &str) -> Result<()> {
        let text = HSTRING::from(label);
        unsafe { AppendMenuW(self.0, flags, id, &text) }
    }

    fn track(&self, anchor: Anchor) -> Result<u32> {
        if !unsafe { IsWindow(Some(anchor.owner)) }.as_bool() {
            return Err(Error::new(E_FAIL, "无法取得菜单所属窗口。"));
        }
        // Returning the command keeps WM_COMMAND out of the host's window procedure.
        Ok(unsafe {
            TrackPopupMenu(
                self.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                anchor.point.x,
                anchor.point.y,
                None,
                anchor.owner,
                None,
            )
        }
        .0 as u32)
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

pub(crate) fn choose(state: &MenuState, anchor: Anchor) -> Result<Option<Action>> {
    let menu = Popup::new()?;
    let rows = state.rows();
    for (i, row) in rows.iter().enumerate() {
        match row {
            Row::Item {
                label,
                shortcut,
                selected,
                enabled,
                ..
            } => {
                let mut text = label.replace('&', "&&");
                if shortcut.is_some() || selected.is_some() {
                    text.push('\t');
                    text.push_str(shortcut.as_deref().unwrap_or_default());
                    if let Some(selected) = selected {
                        if shortcut.is_some() {
                            text.push_str("　");
                        }
                        text.push_str("✓ ");
                        text.push_str(selected);
                    }
                }
                let flags = if *enabled {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                menu.add(flags, i + 1, &text)?;
            }
            Row::Hint => menu.add(MF_STRING | MF_GRAYED, 0, FOCUS_HINT)?,
            Row::Separator => unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()) }?,
        }
    }
    let selected = menu.track(anchor)?;
    Ok(
        match selected.checked_sub(1).and_then(|i| rows.get(i as usize)) {
            Some(Row::Item {
                action,
                enabled: true,
                ..
            }) => Some(*action),
            _ => None,
        },
    )
}

pub(crate) fn report_error(anchor: Anchor, text: &str) {
    let text = HSTRING::from(text);
    let owner = unsafe { IsWindow(Some(anchor.owner)) }
        .as_bool()
        .then_some(anchor.owner);
    unsafe { MessageBoxW(owner, &text, w!("Ash输入法"), MB_OK | MB_ICONERROR) };
}
