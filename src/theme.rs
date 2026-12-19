//! Refined Windows 11 glass theme palette & DWM Mica/Acrylic surface configuration.

use crate::model::{AccentTint, ThemePreset};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::MARGINS;

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,
    /// DWM system backdrop type: 2 = Mica, 3 = Acrylic (TransientWindow), 4 = Tabbed (Mica Alt)
    pub dwm_backdrop: u32,
    pub surface_bg: D2D1_COLOR_F,
    pub header_bg: D2D1_COLOR_F,
    pub border_subtle: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_shadow: D2D1_COLOR_F,
    pub item_hover_bg: D2D1_COLOR_F,
    pub item_hover_border: D2D1_COLOR_F,
    pub pill_bg: D2D1_COLOR_F,
    pub scrollbar_thumb: D2D1_COLOR_F,
    pub drop_ring: D2D1_COLOR_F,
    pub dwm_border_colorref: u32,
}

#[inline]
pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Detects whether Windows currently uses Dark Mode for apps (`AppsUseLightTheme == 0`).
pub fn is_system_dark_mode() -> bool {
    let subkey: Vec<u16> =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16()
            .collect();
    let value: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        data == 0
    } else {
        true
    }
}

pub fn resolve_palette(preset: ThemePreset, opacity: f32, accent: AccentTint) -> ThemePalette {
    let alpha = opacity.clamp(0.15, 0.94);
    let (ar, ag, ab) = accent.rgb();

    let effective_dark = match preset {
        ThemePreset::ObsidianGlass => true,
        ThemePreset::FrostLight => false,
        ThemePreset::MicaAdaptive => is_system_dark_mode(),
        ThemePreset::PaperMatte => true,
    };

    if effective_dark {
        let (bg_r, bg_g, bg_b, backdrop) = match preset {
            ThemePreset::PaperMatte => (0.11, 0.12, 0.14, 4u32),
            ThemePreset::MicaAdaptive => (0.10, 0.11, 0.13, 2u32),
            _ => (0.09, 0.105, 0.13, 3u32), // Obsidian Glass = rich Acrylic
        };
        ThemePalette {
            is_dark: true,
            dwm_backdrop: backdrop,
            surface_bg: rgba(bg_r, bg_g, bg_b, alpha.clamp(0.16, 0.94)),
            header_bg: rgba(
                bg_r + 0.05,
                bg_g + 0.06,
                bg_b + 0.07,
                (alpha * 0.34).clamp(0.08, 0.36),
            ),
            border_subtle: rgba(1.0, 1.0, 1.0, 0.11),
            text_primary: rgba(0.95, 0.96, 0.98, 0.96),
            text_secondary: rgba(0.75, 0.79, 0.85, 0.82),
            text_shadow: rgba(0.0, 0.0, 0.0, 0.55),
            item_hover_bg: rgba(1.0, 1.0, 1.0, 0.11),
            item_hover_border: rgba(ar, ag, ab, 0.55),
            pill_bg: rgba(1.0, 1.0, 1.0, 0.09),
            scrollbar_thumb: rgba(1.0, 1.0, 1.0, 0.28),
            drop_ring: rgba(ar, ag, ab, 0.85),
            // COLORREF is 0x00BBGGRR: refined architectural graphite hairline
            dwm_border_colorref: 0x003D_3834,
        }
    } else {
        let backdrop = if preset == ThemePreset::MicaAdaptive {
            2u32
        } else {
            3u32
        };
        ThemePalette {
            is_dark: false,
            dwm_backdrop: backdrop,
            surface_bg: rgba(0.96, 0.97, 0.985, alpha.clamp(0.18, 0.94)),
            header_bg: rgba(1.0, 1.0, 1.0, (alpha * 0.34).clamp(0.10, 0.38)),
            border_subtle: rgba(0.08, 0.10, 0.15, 0.10),
            text_primary: rgba(0.10, 0.12, 0.16, 0.95),
            text_secondary: rgba(0.30, 0.34, 0.41, 0.84),
            text_shadow: rgba(1.0, 1.0, 1.0, 0.50),
            item_hover_bg: rgba(0.08, 0.12, 0.20, 0.08),
            item_hover_border: rgba(ar, ag, ab, 0.65),
            pill_bg: rgba(0.08, 0.12, 0.20, 0.07),
            scrollbar_thumb: rgba(0.10, 0.12, 0.16, 0.24),
            drop_ring: rgba(ar, ag, ab, 0.90),
            dwm_border_colorref: 0x00D8_D0C8,
        }
    }
}

/// Removes all DWM borders and shadows for frameless pinned desktop icons (`PaneKind::DesktopPin`).
pub fn apply_desktop_pin_dwm_chrome(hwnd: HWND) {
    unsafe {
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        // DWMWA_COLOR_NONE = 0xFFFFFFFE removes the 1px DWM border completely
        let no_border: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &no_border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Applies Windows 11 rounded corners, immersive theme, and hairline border for DirectComposition
/// glass Panes WITHOUT enabling `DWMWA_SYSTEMBACKDROP_TYPE` (which turns opaque gray whenever a
/// desktop-layer window is unfocused). Per-pixel translucency is rendered directly by DirectComposition.
pub fn apply_pane_dwm_chrome(hwnd: HWND, palette: &ThemePalette) {
    unsafe {
        let dark: BOOL = if palette.is_dark { BOOL(1) } else { BOOL(0) };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let border = palette.dwm_border_colorref;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Applies Windows 11 native DWM Acrylic/Mica backdrop, rounded corners, immersive theme,
/// and subtle hairline border to a top-level HWND. Gracefully falls back on older Windows builds.
pub fn apply_dwm_glass(hwnd: HWND, palette: &ThemePalette) {
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let dark: BOOL = if palette.is_dark { BOOL(1) } else { BOOL(0) };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let backdrop = palette.dwm_backdrop;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let border = palette.dwm_border_colorref;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}
