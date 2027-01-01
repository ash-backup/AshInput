use windows::Win32::UI::Input::KeyboardAndMouse::*;
use pinyin_engine::KeyEvent;
use pinyin_profiles::Shortcuts;
use crate::session::{InputKey, UiAction};

#[derive(Clone)]
pub(crate) struct Bindings {
    actions: [(Option<Shortcut>, UiAction); 8],
    page_up: Option<Shortcut>,
    page_down: Option<Shortcut>,
    dismiss_association: Option<Shortcut>,
}

impl Bindings {
    pub fn new(settings: &Shortcuts) -> Self {
        let parse = |binding: &Option<String>| binding.as_deref().and_then(Shortcut::parse);
        Self {
            actions: [
                (&settings.toggle_language, UiAction::ToggleLanguage),
                (&settings.toggle_punctuation, UiAction::TogglePunctuation),
                (&settings.toggle_script, UiAction::ToggleScript),
                (&settings.toggle_width, UiAction::ToggleWidth),
                (&settings.switch_account, UiAction::Accounts),
                (&settings.rare_character, UiAction::ToggleRareCharacter),
                (&settings.symbols, UiAction::Symbols),
                (&settings.handwriting, UiAction::Handwriting),
            ].map(|(binding, action)| (parse(binding), action)),
            page_up: parse(&settings.candidate_page_up),
            page_down: parse(&settings.candidate_page_down),
            dismiss_association: parse(&settings.dismiss_association),
        }
    }

    pub fn action(&self, chord: Shortcut) -> Option<UiAction> {
        self.actions.iter().find(|(binding, _)| *binding == Some(chord)).map(|(_, action)| action.clone())
    }

    pub fn label(&self, action: &UiAction) -> Option<String> {
        self.actions.iter().find(|(_, bound)| bound == action).and_then(|(binding, _)| binding.map(Shortcut::label))
    }

    pub fn page_key(&self, chord: Shortcut) -> Option<InputKey> {
        if self.page_up == Some(chord) {
            Some(InputKey::PageUp)
        } else if self.page_down == Some(chord) {
            Some(InputKey::PageDown)
        } else {
            None
        }
    }

    pub fn dismisses_association(&self, chord: Shortcut) -> bool {
        self.dismiss_association == Some(chord)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShortcutKey {
    Virtual(VIRTUAL_KEY),
    Character(char),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Shortcut {
    key: ShortcutKey,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl Shortcut {
    const PAGE_UP: Self = Self::unmodified(VK_PRIOR);
    const PAGE_DOWN: Self = Self::unmodified(VK_NEXT);
    const SPACE: Self = Self::unmodified(VK_SPACE);
    pub const TOGGLE_SYLLABLE: Self = Self { shift: true, ..Self::unmodified(VK_DOWN) };

    const fn unmodified(key: VIRTUAL_KEY) -> Self {
        Self { key: ShortcutKey::Virtual(key), ctrl: false, alt: false, shift: false }
    }

    pub fn is_paging_punctuation(ch: char) -> bool {
        matches!(ch, '-' | '=' | ',' | '.')
    }

    fn character(ch: char) -> Self {
        Self { key: ShortcutKey::Character(ch), ctrl: false, alt: false, shift: false }
    }

    pub fn panel_page_key(self) -> Option<InputKey> {
        match self {
            Self::PAGE_UP => Some(InputKey::PageUp),
            Self::PAGE_DOWN => Some(InputKey::PageDown),
            _ => None,
        }
    }

    fn label(self) -> String {
        let key = match self.key {
            ShortcutKey::Character(ch) => return ch.to_string(),
            ShortcutKey::Virtual(key) => key,
        };
        match self {
            Self::SHIFT_TAP => return "Shift".into(),
            Self::PAGE_UP => return "PageUp".into(),
            Self::PAGE_DOWN => return "PageDown".into(),
            Self::SPACE => return "Space".into(),
            Self::TOGGLE_SYLLABLE => return "Shift + ↓".into(),
            _ => (),
        }
        let mut label = String::new();
        for (down, modifier) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if down { label.push_str(modifier); label.push_str(" + "); }
        }
        label.push(if key == VK_OEM_PERIOD { '.' } else { key.0 as u8 as char });
        label
    }
    pub const SHIFT_TAP: Self = Self {
        shift: true,
        ..Self::unmodified(VK_SHIFT)
    };

    pub fn parse(binding: &str) -> Option<Self> {
        match binding {
            "Shift" => return Some(Self::SHIFT_TAP),
            "PageUp" => return Some(Self::PAGE_UP),
            "PageDown" => return Some(Self::PAGE_DOWN),
            "Space" => return Some(Self::SPACE),
            "-" | "=" | "," | "." => return Some(Self::character(binding.as_bytes()[0] as char)),
            "ArrowLeft" => return Some(Self::unmodified(VK_LEFT)),
            "ArrowRight" => return Some(Self::unmodified(VK_RIGHT)),
            _ => (),
        }
        let ctrl = binding.strip_prefix("Ctrl + ");
        let rest = ctrl.unwrap_or(binding);
        let alt = rest.strip_prefix("Alt + ");
        let rest = alt.unwrap_or(rest);
        let shift = rest.strip_prefix("Shift + ");
        let key = match shift.unwrap_or(rest).as_bytes() {
            [ch @ (b'A'..=b'Z' | b'0'..=b'9')] => VIRTUAL_KEY(u16::from(*ch)),
            [b'.'] => VK_OEM_PERIOD,
            _ => return None,
        };
        (ctrl.is_some() || alt.is_some()).then_some(Self {
            key: ShortcutKey::Virtual(key),
            ctrl: ctrl.is_some(),
            alt: alt.is_some(),
            shift: shift.is_some(),
        })
    }

    pub fn key_down(key: VIRTUAL_KEY, state: &[u8; 256], context_alt: bool, fallback: Option<&InputKey>) -> Option<Self> {
        let down = |key: VIRTUAL_KEY| state[key.0 as usize] & 0x80 != 0;
        if down(VK_LWIN) || down(VK_RWIN) { return None; }
        let ctrl = down(VK_CONTROL);
        let alt = context_alt || down(VK_MENU);
        let shift = down(VK_SHIFT);
        if ctrl && down(VK_RMENU) { return None; } // AltGr reports synthetic Ctrl+Alt.
        if !ctrl && !alt && !shift {
            // Use the translated character for punctuation so the binding follows the keyboard layout.
            if let Some(InputKey::Engine(KeyEvent::Char(ch))) = fallback {
                if Self::is_paging_punctuation(*ch) { return Some(Self::character(*ch)); }
            }
        }
        let supported = match key {
            VK_PRIOR | VK_NEXT | VK_SPACE | VK_LEFT | VK_RIGHT => !ctrl && !alt && !shift,
            VK_DOWN => shift && !ctrl && !alt,
            VIRTUAL_KEY(0x30..=0x39 | 0x41..=0x5a) | VK_OEM_PERIOD => ctrl || alt,
            _ => false,
        };
        supported.then_some(Self {
            key: ShortcutKey::Virtual(key),
            ctrl,
            alt,
            shift,
        })
    }
}
