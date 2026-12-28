use super::{layout, paint, Core, Scene, Target};
use crate::factory::ModuleGuard;
use std::rc::{Rc, Weak};
use windows::core::{implement, Interface, Result, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::STATE_SYSTEM_UNAVAILABLE;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) fn object(core: &Rc<Core>, hwnd: HWND, wparam: WPARAM, notice: bool) -> Option<LRESULT> {
    let scene = core.state.borrow().scene.clone();
    let content = if notice {
        let text = core.state.borrow().notice.as_ref()?.notice.text.clone();
        let mut bounds = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut bounds) }.ok()?;
        Content::Notice { text, bounds }
    } else {
        Content::Candidates(scene?)
    };
    let accessible: IAccessible = Accessible {
        core: Rc::downgrade(core),
        content,
        _module: ModuleGuard::new(),
    }
    .into();
    Some(unsafe { LresultFromObject(&IAccessible::IID, wparam, &accessible) })
}

pub(super) fn announce(hwnd: HWND, first: bool, selection: Option<usize>) {
    unsafe {
        if first {
            NotifyWinEvent(
                EVENT_OBJECT_NAMECHANGE,
                hwnd,
                OBJID_CLIENT.0,
                CHILDID_SELF as i32,
            );
        }
        if let Some(index) = selection {
            NotifyWinEvent(
                EVENT_OBJECT_SELECTION,
                hwnd,
                OBJID_CLIENT.0,
                index as i32 + 1,
            );
        }
    }
}

enum Content {
    Candidates(Rc<Scene>),
    Notice { text: String, bounds: RECT },
}

// A reader may retain a snapshot after focus or the HWND is gone. Retain the
// DLL while the COM object exists and only invoke actions on its live frame.
#[implement(IAccessible, Agile = false)]
struct Accessible {
    core: Weak<Core>,
    content: Content,
    _module: ModuleGuard,
}

impl Accessible_Impl {
    fn scene(&self) -> Option<&Scene> {
        match &self.content {
            Content::Candidates(scene) => Some(scene),
            Content::Notice { .. } => None,
        }
    }

    fn item(&self, index: i32) -> Result<&layout::Item> {
        let index = usize::try_from(index - 1).map_err(|_| E_INVALIDARG)?;
        self.scene()
            .and_then(|scene| scene.layout.items().nth(index))
            .ok_or(E_INVALIDARG.into())
    }

    fn selection(&self) -> Option<usize> {
        self.scene()?
            .layout
            .rows
            .iter()
            .position(|row| row.selected)
    }

    fn bounds(&self) -> RECT {
        match &self.content {
            Content::Candidates(scene) => layout::rect(
                scene.origin.x,
                scene.origin.y,
                scene.layout.size.cx,
                scene.layout.size.cy,
            ),
            Content::Notice { bounds, .. } => *bounds,
        }
    }
}

fn child(value: &VARIANT) -> Result<i32> {
    let index = i32::try_from(value)?;
    if index < 0 {
        return Err(E_INVALIDARG.into());
    }
    Ok(index)
}

fn spoken_arrow(shortcut: &str) -> Option<&'static str> {
    match shortcut {
        "←" => Some("左箭头"),
        "→" => Some("右箭头"),
        _ => None,
    }
}

impl IDispatch_Impl for Accessible_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        _: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IAccessible_Impl for Accessible_Impl {
    fn accParent(&self) -> Result<IDispatch> {
        Err(E_NOTIMPL.into())
    }
    fn accChildCount(&self) -> Result<i32> {
        Ok(self
            .scene()
            .map_or(0, |scene| scene.layout.items().count() as i32))
    }
    fn get_accChild(&self, value: &VARIANT) -> Result<IDispatch> {
        self.item(child(value)?)?;
        Err(S_FALSE.into())
    }
    fn get_accName(&self, value: &VARIANT) -> Result<BSTR> {
        let index = child(value)?;
        if index != 0 {
            let item = self.item(index)?;
            if let Some(arrow) = item.shortcut.as_deref().and_then(spoken_arrow) {
                return Ok(BSTR::from(format!("{}，{arrow}", item.name)));
            }
            return Ok(BSTR::from(item.name.as_str()));
        }
        let name = match &self.content {
            Content::Candidates(scene) => {
                let frame = &scene.frame.tsf;
                let (start, capacity) = frame.panel.as_ref().map_or_else(
                    || (frame.view.page_start, frame.view.page_size),
                    |panel| (panel.range().start, panel.capacity),
                );
                let first = scene
                    .layout
                    .rows
                    .first()
                    .map(|row| row.item.name.as_str())
                    .or_else(|| {
                        scene.layout.empty.as_ref()
                            .filter(|_| frame.view.preedit.syllable.is_some())
                            .map(|hint| hint.value.as_str())
                    })
                    .unwrap_or("");
                format!("候选窗，第 {} 页，{first}", start / capacity.max(1) + 1)
            }
            Content::Notice { text, .. } => text.clone(),
        };
        Ok(BSTR::from(name))
    }
    fn get_accValue(&self, _: &VARIANT) -> Result<BSTR> {
        Err(S_FALSE.into())
    }
    fn get_accDescription(&self, _: &VARIANT) -> Result<BSTR> {
        Err(S_FALSE.into())
    }
    fn get_accRole(&self, value: &VARIANT) -> Result<VARIANT> {
        let index = child(value)?;
        let role = if index == 0 {
            if self.scene().is_some() {
                ROLE_SYSTEM_LIST
            } else {
                ROLE_SYSTEM_ALERT
            }
        } else {
            match self.item(index)?.target {
                Target::Candidate(_) => ROLE_SYSTEM_LISTITEM,
                Target::Action(_) => ROLE_SYSTEM_PUSHBUTTON,
            }
        };
        Ok(VARIANT::from(role as i32))
    }
    fn get_accState(&self, value: &VARIANT) -> Result<VARIANT> {
        let index = child(value)?;
        let state = if index == 0 {
            STATE_SYSTEM_READONLY
        } else {
            let item = self.item(index)?;
            let mut state = if item.enabled {
                0
            } else {
                STATE_SYSTEM_UNAVAILABLE.0
            };
            if matches!(item.target, Target::Candidate(_)) {
                state |= STATE_SYSTEM_SELECTABLE;
            }
            if self.selection() == Some(index as usize - 1) {
                state |= STATE_SYSTEM_SELECTED;
            }
            state
        };
        Ok(VARIANT::from(state as i32))
    }
    fn get_accHelp(&self, _: &VARIANT) -> Result<BSTR> {
        Err(S_FALSE.into())
    }
    fn get_accHelpTopic(&self, _: *mut BSTR, _: &VARIANT) -> Result<i32> {
        Err(S_FALSE.into())
    }
    fn get_accKeyboardShortcut(&self, value: &VARIANT) -> Result<BSTR> {
        self.item(child(value)?)?
            .shortcut
            .as_deref()
            .map(|key| BSTR::from(spoken_arrow(key).unwrap_or(key)))
            .ok_or(S_FALSE.into())
    }
    fn accFocus(&self) -> Result<VARIANT> {
        Ok(VARIANT::default())
    }
    fn accSelection(&self) -> Result<VARIANT> {
        Ok(self
            .selection()
            .map_or_else(VARIANT::default, |index| VARIANT::from(index as i32 + 1)))
    }
    fn get_accDefaultAction(&self, value: &VARIANT) -> Result<BSTR> {
        let item = self.item(child(value)?)?;
        if !item.enabled {
            return Err(S_FALSE.into());
        }
        Ok(BSTR::from(if matches!(item.target, Target::Candidate(_)) {
            "选词"
        } else {
            "按下"
        }))
    }
    fn accSelect(&self, _: i32, _: &VARIANT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn accLocation(
        &self,
        left: *mut i32,
        top: *mut i32,
        width: *mut i32,
        height: *mut i32,
        value: &VARIANT,
    ) -> Result<()> {
        if [left, top, width, height]
            .into_iter()
            .any(|pointer| pointer.is_null())
        {
            return Err(E_POINTER.into());
        }
        let index = child(value)?;
        let bounds = self.bounds();
        let bounds = if index == 0 {
            bounds
        } else {
            paint::offset(self.item(index)?.bounds, bounds.left, bounds.top)
        };
        unsafe {
            left.write(bounds.left);
            top.write(bounds.top);
            width.write(bounds.right - bounds.left);
            height.write(bounds.bottom - bounds.top);
        }
        Ok(())
    }
    fn accNavigate(&self, direction: i32, value: &VARIANT) -> Result<VARIANT> {
        let index = child(value)?;
        let count = self.accChildCount()?;
        let next = match direction as u32 {
            NAVDIR_FIRSTCHILD if index == 0 => 1,
            NAVDIR_LASTCHILD if index == 0 => count,
            NAVDIR_NEXT if (1..count).contains(&index) => index + 1,
            NAVDIR_PREVIOUS if index > 1 => index - 1,
            _ => return Ok(VARIANT::default()),
        };
        Ok(if (1..=count).contains(&next) {
            VARIANT::from(next)
        } else {
            VARIANT::default()
        })
    }
    fn accHitTest(&self, x: i32, y: i32) -> Result<VARIANT> {
        let bounds = self.bounds();
        if !layout::contains(bounds, POINT { x, y }) {
            return Ok(VARIANT::default());
        }
        let point = POINT {
            x: x - bounds.left,
            y: y - bounds.top,
        };
        let index = self.scene().and_then(|scene| {
            scene
                .layout
                .items()
                .position(|item| layout::contains(item.bounds, point))
        });
        Ok(VARIANT::from(index.map_or(0, |index| index as i32 + 1)))
    }
    fn accDoDefaultAction(&self, value: &VARIANT) -> Result<()> {
        let item = self.item(child(value)?)?;
        let Some(core) = self.core.upgrade() else {
            return Err(E_FAIL.into());
        };
        let Content::Candidates(scene) = &self.content else {
            return Err(E_FAIL.into());
        };
        let live = core.state.borrow().scene.clone();
        if !item.enabled
            || !live
                .as_ref()
                .is_some_and(|active| Rc::ptr_eq(active, scene))
        {
            return Err(E_FAIL.into());
        }
        let applied = match item.target {
            Target::Candidate(index) => scene.frame.tsf.select(index),
            Target::Action(action) => scene
                .frame
                .presentation
                .action
                .as_ref()
                .is_some_and(|perform| perform(action)),
        };
        if applied {
            Ok(())
        } else {
            Err(E_FAIL.into())
        }
    }
    fn put_accName(&self, _: &VARIANT, _: &BSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn put_accValue(&self, _: &VARIANT, _: &BSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
