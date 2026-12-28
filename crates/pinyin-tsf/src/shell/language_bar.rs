use crate::factory::ModuleGuard;
use crate::registration::CLSID_TIP;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, BSTR, GUID};
use windows::Win32::Foundation::{E_POINTER, POINT, RECT};
use windows::Win32::System::Ole::{
    CONNECT_E_ADVISELIMIT, CONNECT_E_CANNOTCONNECT, CONNECT_E_NOCONNECTION,
};
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, HICON};

pub(crate) enum Click {
    Toggle(POINT),
    Menu(POINT),
}

pub(crate) struct LanguageBar {
    manager: ITfLangBarItemMgr,
    item: ITfLangBarItem,
    state: Rc<ButtonState>,
}

impl LanguageBar {
    pub fn attach(
        manager: &ITfThreadMgr,
        english: bool,
        click: impl Fn(Click) -> Result<()> + 'static,
    ) -> Result<Self> {
        let manager: ITfLangBarItemMgr = manager.cast()?;
        let state = Rc::new(ButtonState {
            english: Cell::new(english),
            active: Cell::new(true),
            hidden: Cell::new(false),
            sink: RefCell::new(None),
            next_cookie: Cell::new(1),
        });
        let item: ITfLangBarItemButton = Button {
            state: state.clone(),
            click: Box::new(click),
            _module: ModuleGuard::new(),
        }
        .into();
        let item: ITfLangBarItem = item.cast()?;
        unsafe { manager.AddItem(&item)? };
        Ok(Self {
            manager,
            item,
            state,
        })
    }

    /// Call the returned notification after dropping the owner's borrow.
    pub fn update(&self, english: bool) -> Option<ITfLangBarItemSink> {
        if self.state.english.replace(english) != english {
            self.state.sink()
        } else {
            None
        }
    }

    #[cfg(test)]
    pub fn button(&self) -> Result<ITfLangBarItemButton> {
        self.item.cast()
    }
}

impl Drop for LanguageBar {
    fn drop(&mut self) {
        self.state.active.set(false);
        let _ = unsafe { self.manager.RemoveItem(&self.item) };
        drop(self.state.sink.take());
    }
}

struct ButtonState {
    english: Cell<bool>,
    active: Cell<bool>,
    hidden: Cell<bool>,
    sink: RefCell<Option<(u32, ITfLangBarItemSink)>>,
    next_cookie: Cell<u32>,
}

impl ButtonState {
    fn sink(&self) -> Option<ITfLangBarItemSink> {
        self.sink.borrow().as_ref().map(|(_, sink)| sink.clone())
    }

    fn label(&self) -> &'static str {
        if self.english.get() {
            "英"
        } else {
            "中"
        }
    }
}

#[implement(ITfLangBarItemButton, ITfSource, Agile = false)]
struct Button {
    state: Rc<ButtonState>,
    click: Box<dyn Fn(Click) -> Result<()>>,
    _module: ModuleGuard,
}

impl ITfLangBarItem_Impl for Button_Impl {
    fn GetInfo(&self, info: *mut TF_LANGBARITEMINFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        let mut value = TF_LANGBARITEMINFO {
            clsidService: CLSID_TIP,
            guidItem: GUID_LBI_INPUTMODE,
            dwStyle: TF_LBI_STYLE_BTN_BUTTON
                | TF_LBI_STYLE_SHOWNINTRAY
                | TF_LBI_STYLE_TEXTCOLORICON,
            ..Default::default()
        };
        for (dest, source) in value
            .szDescription
            .iter_mut()
            .zip(crate::registration::DISPLAY_NAME.encode_utf16())
        {
            *dest = source;
        }
        unsafe { info.write(value) };
        Ok(())
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(if self.state.hidden.get() || !self.state.active.get() {
            TF_LBI_STATUS_HIDDEN
        } else {
            0
        })
    }

    fn Show(&self, show: BOOL) -> Result<()> {
        let hidden = !show.as_bool();
        if self.state.hidden.replace(hidden) != hidden {
            if let Some(sink) = self.state.sink() {
                unsafe { sink.OnUpdate(TF_LBI_STATUS)? };
            }
        }
        Ok(())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(BSTR::from(format!(
            "{} · 左击切换中英文，右击打开菜单",
            self.state.label()
        )))
    }
}

impl ITfLangBarItemButton_Impl for Button_Impl {
    fn OnClick(&self, click: TfLBIClick, point: &POINT, _: *const RECT) -> Result<()> {
        if !self.state.active.get() {
            return Ok(());
        }
        match click {
            TF_LBI_CLK_LEFT => (self.click)(Click::Toggle(*point)),
            TF_LBI_CLK_RIGHT => (self.click)(Click::Menu(*point)),
            _ => Ok(()),
        }
    }

    fn InitMenu(&self, _: Ref<'_, ITfMenu>) -> Result<()> {
        Ok(())
    }
    fn OnMenuSelect(&self, _: u32) -> Result<()> {
        Ok(())
    }

    fn GetIcon(&self) -> Result<HICON> {
        icon(self.state.english.get())
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(self.state.label()))
    }
}

impl ITfSource_Impl for Button_Impl {
    fn AdviseSink(&self, iid: *const GUID, sink: Ref<'_, IUnknown>) -> Result<u32> {
        if !self.state.active.get() || unsafe { iid.as_ref() } != Some(&ITfLangBarItemSink::IID) {
            return Err(CONNECT_E_CANNOTCONNECT.into());
        }
        let sink = sink.ok()?.cast::<ITfLangBarItemSink>()?;
        let mut slot = self.state.sink.borrow_mut();
        if slot.is_some() {
            return Err(CONNECT_E_ADVISELIMIT.into());
        }
        let cookie = self.state.next_cookie.get();
        self.state
            .next_cookie
            .set(if cookie == TF_INVALID_COOKIE - 1 {
                1
            } else {
                cookie + 1
            });
        *slot = Some((cookie, sink));
        Ok(cookie)
    }

    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        if self.state.sink.borrow().as_ref().map(|(active, _)| *active) != Some(cookie) {
            return Err(CONNECT_E_NOCONNECTION.into());
        }
        drop(self.state.sink.take());
        Ok(())
    }
}

fn icon(english: bool) -> Result<HICON> {
    // 16×16 monochrome glyphs. Set XOR bits invert the taskbar background.
    const ZH: [u16; 16] = [
        0, 0x0180, 0x0180, 0x0180, 0x1ff8, 0x1988, 0x1988, 0x1988, 0x1988, 0x1ff8, 0x1988, 0x0180,
        0x0180, 0x0180, 0x0180, 0,
    ];
    const EN: [u16; 16] = [
        0, 0x0810, 0x3ffc, 0x0810, 0x0180, 0x1ff8, 0x1188, 0x1188, 0x3ffc, 0x0180, 0x03c0, 0x0660,
        0x0c30, 0x1818, 0x300c, 0,
    ];
    let rows = if english { EN } else { ZH };
    let mut pixels = [0; 32];
    for (dest, row) in pixels.chunks_exact_mut(2).zip(rows) {
        dest.copy_from_slice(&row.to_be_bytes());
    }
    unsafe { CreateIcon(None, 16, 16, 1, 1, [0xff; 32].as_ptr(), pixels.as_ptr()) }
}
