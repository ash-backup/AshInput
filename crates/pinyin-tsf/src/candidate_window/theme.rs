use pinyin_profiles::{Accent, Theme};
use windows::core::w;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Color(pub u32);

impl Color {
    pub fn gdi(self) -> COLORREF {
        COLORREF((self.0.swap_bytes() >> 8) & 0x00ff_ffff)
    }

    pub fn mix(self, other: Self, percent: u32) -> Self {
        let mut rgb = 0;
        for shift in [0, 8, 16] {
            let a = (self.0 >> shift) & 255;
            let b = (other.0 >> shift) & 255;
            rgb |= ((a * (100 - percent) + b * percent) / 100) << shift;
        }
        Self(rgb)
    }
}

pub(super) struct Palette {
    pub card: Color,
    pub text: Color,
    pub muted: Color,
    pub outline: Color,
    pub hover: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub error: Color,
    pub high_contrast: bool,
}

impl Palette {
    pub fn current(theme: Theme, accent: Accent) -> Self {
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let high_contrast = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
                && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
        };
        if high_contrast {
            return Self::high_contrast();
        }
        let dark = match theme {
            Theme::Light => false,
            Theme::Dark => true,
            Theme::System => system_uses_dark_apps(),
        };
        Self::fixed(dark, accent)
    }

    pub fn high_contrast() -> Self {
        let system = |index| Color(unsafe { GetSysColor(index) }.swap_bytes() >> 8);
        let card = system(COLOR_WINDOW);
        let text = system(COLOR_WINDOWTEXT);
        Self {
            card,
            text,
            muted: text,
            outline: text,
            hover: card,
            accent: system(COLOR_HIGHLIGHT),
            on_accent: system(COLOR_HIGHLIGHTTEXT),
            error: text,
            high_contrast: true,
        }
    }

    pub fn fixed(dark: bool, accent: Accent) -> Self {
        let (light, dark_accent) = match accent {
            Accent::Bamboo => (0x08786b, 0x62dac5),
            Accent::LakeBlue => (0x2265bd, 0x86bcff),
            Accent::Indigo => (0x6951bc, 0xbdacff),
            Accent::Rose => (0xab3964, 0xff9abb),
            Accent::Amber => (0xa34e07, 0xffb675),
            Accent::Graphite => (0x495965, 0xb4c2d2),
        };
        let [card, text, muted, outline, hover, accent, on_accent, error] = if dark {
            [
                0x222931,
                0xf2f6fa,
                0xb0bfca,
                0x394550,
                0x303b45,
                dark_accent,
                0x111b20,
                0xff969c,
            ]
        } else {
            [
                0xffffff, 0x172c33, 0x556873, 0xdce4e7, 0xe9eef1, light, 0xffffff, 0xb52b36,
            ]
        }
        .map(Color);
        Self {
            card,
            text,
            muted,
            outline,
            hover,
            accent,
            on_accent,
            error,
            high_contrast: false,
        }
    }
}

fn system_uses_dark_apps() -> bool {
    let mut value = 1u32;
    let mut bytes = size_of::<u32>() as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut bytes),
        )
        .is_ok()
            && value == 0
    }
}
