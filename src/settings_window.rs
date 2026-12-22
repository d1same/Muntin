//! Muntin Studio — Clean, friendly native Direct2D Settings & Appearance window.
//! Live theme preview, opacity slider, desktop controls, hotkeys, updates, and live RAM diagnostics.

use crate::desktop::{collect_diagnostics, primary_work_area, to_wide};
use crate::error::Result;
use crate::updater::is_store_managed_updates;
use crate::model::{AccentTint, AppConfig, FormatPreset, IconSizePreset, PaneKind, ThemePreset};
use crate::renderer::{draw_text, point_in_rect, rect_f, GraphicsContext};
use crate::theme::{apply_dwm_glass, resolve_palette, rgba};
use crate::tray::load_app_icon;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_USERDATA, HMENU, HWND_TOP, IDC_ARROW, SWP_SHOWWINDOW, SW_HIDE, WM_CLOSE, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_MINIMIZEBOX,
    WS_SYSMENU,
};

const SETTINGS_CLASS: &str = "MuntinStudioSettingsWindow";
const WIN_W: i32 = 660;
const WIN_H: i32 = 570;

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    SetTheme(ThemePreset),
    SetOpacity(f32),
    SetIconSize(IconSizePreset),
    ToggleAnimations,
    ToggleSnapToGrid,
    ToggleRollUpOnHover,
    ToggleItemCounts,
    ToggleChameleon,
    TogglePageBar,
    ToggleHideNativeIcons,
    ToggleDoubleClickHide,
    ToggleRouteNewToInbox,
    OpenStartupSettings,
    NewPane,
    NewSmartPane(FormatPreset),
    NewFolderPortal,
    EditPaneRules(String),
    ReorganizeDesktop,
    TidyLayout,
    SaveSnapshot,
    ExportBackup,
    ImportBackup,
    CheckUpdates,
    OpenUpdateRelease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Appearance,
    Desktop,
    Rules,
    System,
}

struct HitZone {
    rect: D2D_RECT_F,
    action: HitAction,
}

#[derive(Clone)]
enum HitAction {
    SelectTab(Tab),
    Event(SettingsEvent),
}

struct SettingsInner {
    hwnd: HWND,
    gfx: Rc<GraphicsContext>,
    target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    cfg: AppConfig,
    icon_cache_count: usize,
    update_status: String,
    pending_update_version: Option<String>,
    tab: Tab,
    visible: bool,
    hovered_zone: Option<usize>,
    hit_zones: Vec<HitZone>,
    events: Rc<RefCell<Vec<SettingsEvent>>>,
}

pub struct SettingsWindow {
    hwnd: HWND,
    inner_ptr: *mut SettingsInner,
}

impl SettingsWindow {
    fn register_class() -> Result<()> {
        static ONCE: Once = Once::new();
        let mut err = None;
        ONCE.call_once(|| {
            let cls = to_wide(SETTINGS_CLASS);
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(settings_wnd_proc),
                    hInstance: hinst,
                    hIcon: load_app_icon(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: PCWSTR(cls.as_ptr()),
                    ..Default::default()
                };
                if RegisterClassExW(&wc) == 0 {
                    err = Some(windows::core::Error::from_win32());
                }
            }
        });
        if let Some(e) = err {
            return Err(e.into());
        }
        Ok(())
    }

    pub fn create(
        gfx: Rc<GraphicsContext>,
        cfg: &AppConfig,
        events: Rc<RefCell<Vec<SettingsEvent>>>,
    ) -> Result<Self> {
        Self::register_class()?;
        let cls = to_wide(SETTINGS_CLASS);
        let title = to_wide("Muntin Studio — Settings & Appearance");
        let (wx, wy, ww, wh) = primary_work_area();
        let x = wx + (ww - WIN_W) / 2;
        let y = wy + (wh - WIN_H) / 2;

        let default_status = if is_store_managed_updates() {
            "Managed automatically by Microsoft Store".to_string()
        } else {
            format!("Standalone v{} — Ready to check for updates", env!("CARGO_PKG_VERSION"))
        };

        let inner = Box::new(SettingsInner {
            hwnd: HWND::default(),
            gfx,
            target: None,
            brush: None,
            cfg: cfg.clone(),
            icon_cache_count: 0,
            update_status: default_status,
            pending_update_version: None,
            tab: Tab::Appearance,
            visible: false,
            hovered_zone: None,
            hit_zones: Vec::new(),
            events,
        });
        let inner_ptr = Box::into_raw(inner);

        let hwnd = unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            CreateWindowExW(
                WS_EX_APPWINDOW,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                x,
                y,
                WIN_W,
                WIN_H,
                HWND::default(),
                HMENU::default(),
                hinst,
                None,
            )
        };
        let hwnd = match hwnd {
            Ok(h) => h,
            Err(e) => {
                unsafe { drop(Box::from_raw(inner_ptr)) };
                return Err(e.into());
            }
        };

        unsafe {
            (*inner_ptr).hwnd = hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, inner_ptr as isize);
            let palette = resolve_palette(cfg.appearance.theme, 0.88, AccentTint::Glacier);
            apply_dwm_glass(hwnd, &palette);
        }

        Ok(Self { hwnd, inner_ptr })
    }

    pub fn show(&self, cfg: &AppConfig, icon_cache_count: usize) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            inner.cfg = cfg.clone();
            inner.icon_cache_count = icon_cache_count;
            inner.visible = true;
            let palette = resolve_palette(cfg.appearance.theme, 0.88, AccentTint::Glacier);
            apply_dwm_glass(self.hwnd, &palette);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn refresh(&self, cfg: &AppConfig, icon_cache_count: usize) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            inner.cfg = cfg.clone();
            inner.icon_cache_count = icon_cache_count;
            if inner.visible {
                let palette = resolve_palette(cfg.appearance.theme, 0.88, AccentTint::Glacier);
                apply_dwm_glass(self.hwnd, &palette);
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    pub fn set_update_status(&self, msg: String, pending_version: Option<String>) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            inner.update_status = msg;
            inner.pending_update_version = pending_version;
            if inner.visible {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.inner_ptr.is_null() {
                drop(Box::from_raw(self.inner_ptr));
                self.inner_ptr = std::ptr::null_mut();
            }
        }
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),

        WM_CLOSE => {
            inner.visible = false;
            inner.target = None;
            inner.brush = None;
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            if inner.visible {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let next_hover = inner
                    .hit_zones
                    .iter()
                    .position(|hz| point_in_rect(x, y, hz.rect));
                if next_hover != inner.hovered_zone {
                    inner.hovered_zone = next_hover;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            if !inner.visible {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut matched = None;
            for hz in &inner.hit_zones {
                if point_in_rect(x, y, hz.rect) {
                    matched = Some(hz.action.clone());
                    break;
                }
            }
            if let Some(act) = matched {
                match act {
                    HitAction::SelectTab(t) => {
                        inner.tab = t;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    HitAction::Event(ev) => {
                        inner.events.borrow_mut().push(ev);
                    }
                }
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            render_settings(inner);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn render_settings(inner: &mut SettingsInner) {
    let mut cr = windows::Win32::Foundation::RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(inner.hwnd, &mut cr);
    let cw = (cr.right - cr.left).max(1) as u32;
    let ch = (cr.bottom - cr.top).max(1) as u32;

    if inner.target.is_none() {
        if let Ok(rt) = inner.gfx.create_hwnd_target(inner.hwnd, cw, ch) {
            if let Ok(brush) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None) {
                inner.target = Some(rt);
                inner.brush = Some(brush);
            }
        }
    }
    let (Some(ref rt), Some(ref brush)) = (&inner.target, &inner.brush) else {
        return;
    };

    inner.hit_zones.clear();
    let palette = resolve_palette(inner.cfg.appearance.theme, 0.90, AccentTint::Glacier);
    let w = cw as f32;
    let h = ch as f32;
    let sidebar_w = 174.0f32;
    // Signature Muntin terracotta-amber & glacier accents (warm, tactile, non-AI-slop)
    let accent = rgba(0.88, 0.43, 0.23, 1.0);
    let accent_soft = rgba(0.88, 0.43, 0.23, 0.19);
    let card_bg = if palette.is_dark {
        rgba(1.0, 1.0, 1.0, 0.052)
    } else {
        rgba(0.08, 0.12, 0.20, 0.045)
    };
    let card_hover = if palette.is_dark {
        rgba(1.0, 1.0, 1.0, 0.095)
    } else {
        rgba(0.08, 0.12, 0.20, 0.085)
    };

    rt.BeginDraw();
    rt.Clear(Some(&palette.surface_bg));

    // Sidebar backdrop + subtle 1px architectural divider
    brush.SetColor(&palette.header_bg);
    rt.FillRectangle(&rect_f(0.0, 0.0, sidebar_w, h), brush);
    brush.SetColor(&palette.border_subtle);
    rt.DrawLine(
        D2D_POINT_2F { x: sidebar_w, y: 0.0 },
        D2D_POINT_2F { x: sidebar_w, y: h },
        brush,
        1.0,
        None,
    );

    // Brand mark cluster in sidebar header
    brush.SetColor(&accent);
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect: rect_f(20.0, 23.0, 29.0, 39.0),
            radiusX: 3.0,
            radiusY: 3.0,
        },
        brush,
    );
    draw_text(
        rt,
        "Muntin",
        &inner.gfx.fmt_ui_bold,
        &rect_f(37.0, 18.0, sidebar_w - 12.0, 42.0),
        brush,
        palette.text_primary,
    );
    draw_text(
        rt,
        &format!("v{}  •  Native Win11", env!("CARGO_PKG_VERSION")),
        &inner.gfx.fmt_ui,
        &rect_f(20.0, 44.0, sidebar_w - 12.0, 62.0),
        brush,
        palette.text_secondary,
    );

    let tabs = [
        (Tab::Appearance, "Appearance"),
        (Tab::Desktop, "Desktop & Panes"),
        (Tab::Rules, "Rules & Formats"),
        (Tab::System, "Updates & Health"),
    ];
    for (idx, (t, label)) in tabs.iter().enumerate() {
        let top = 84.0 + idx as f32 * 42.0;
        let r = rect_f(12.0, top, sidebar_w - 12.0, top + 36.0);
        let zone_idx = inner.hit_zones.len();
        let is_hovered = inner.hovered_zone == Some(zone_idx);
        if inner.tab == *t || is_hovered {
            brush.SetColor(if inner.tab == *t {
                &palette.item_hover_bg
            } else {
                &card_bg
            });
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                brush,
            );
        }
        if inner.tab == *t {
            brush.SetColor(&accent);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect_f(r.left + 2.0, r.top + 8.0, r.left + 5.0, r.bottom - 8.0),
                    radiusX: 1.5,
                    radiusY: 1.5,
                },
                brush,
            );
        }
        draw_text(
            rt,
            label,
            &inner.gfx.fmt_ui,
            &rect_f(r.left + 14.0, r.top, r.right - 8.0, r.bottom),
            brush,
            palette.text_primary,
        );
        inner.hit_zones.push(HitZone {
            rect: r,
            action: HitAction::SelectTab(*t),
        });
    }

    let content_l = sidebar_w + 24.0;
    let content_r = w - 24.0;

    match inner.tab {
        Tab::Appearance => {
            draw_text(
                rt,
                "Glass & Material",
                &inner.gfx.fmt_ui_bold,
                &rect_f(content_l, 18.0, content_r, 44.0),
                brush,
                palette.text_primary,
            );

            // 4 Theme preset cards with live visual material swatches
            let card_w = (content_r - content_l - 12.0) / 2.0;
            for (i, preset) in ThemePreset::ALL.iter().enumerate() {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                let x = content_l + col * (card_w + 12.0);
                let y = 54.0 + row * 50.0;
                let r = rect_f(x, y, x + card_w, y + 42.0);
                let zone_idx = inner.hit_zones.len();
                let hovered = inner.hovered_zone == Some(zone_idx);
                let active = inner.cfg.appearance.theme == *preset;

                brush.SetColor(if active {
                    &accent_soft
                } else if hovered {
                    &card_hover
                } else {
                    &card_bg
                });
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: 9.0,
                        radiusY: 9.0,
                    },
                    brush,
                );
                brush.SetColor(if active { &accent } else { &palette.border_subtle });
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: 9.0,
                        radiusY: 9.0,
                    },
                    brush,
                    if active { 1.5 } else { 1.0 },
                    None,
                );

                // Tactile material swatch preview circle
                let sw_fill = match preset {
                    ThemePreset::ObsidianGlass => rgba(0.11, 0.13, 0.17, 1.0),
                    ThemePreset::FrostLight => rgba(0.95, 0.96, 0.98, 1.0),
                    ThemePreset::MicaAdaptive => rgba(0.32, 0.44, 0.62, 1.0),
                    ThemePreset::PaperMatte => rgba(0.20, 0.22, 0.26, 1.0),
                };
                let sw_center = D2D_POINT_2F {
                    x: r.left + 20.0,
                    y: (r.top + r.bottom) * 0.5,
                };
                brush.SetColor(&sw_fill);
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: sw_center,
                        radiusX: 7.5,
                        radiusY: 7.5,
                    },
                    brush,
                );
                brush.SetColor(&palette.border_subtle);
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: sw_center,
                        radiusX: 7.5,
                        radiusY: 7.5,
                    },
                    brush,
                    1.0,
                    None,
                );

                draw_text(
                    rt,
                    preset.display_name(),
                    &inner.gfx.fmt_ui,
                    &rect_f(r.left + 36.0, r.top, r.right - 10.0, r.bottom),
                    brush,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(SettingsEvent::SetTheme(*preset)),
                });
            }

            // Glass Opacity buttons
            draw_text(
                rt,
                &format!(
                    "Surface Opacity ({}%)",
                    (inner.cfg.appearance.opacity * 100.0).round() as i32
                ),
                &inner.gfx.fmt_ui,
                &rect_f(content_l, 160.0, content_r, 186.0),
                brush,
                palette.text_secondary,
            );
            let stops = [0.20f32, 0.45, 0.70, 0.90];
            let stop_w = (content_r - content_l - 24.0) / 4.0;
            for (i, &op) in stops.iter().enumerate() {
                let x = content_l + i as f32 * (stop_w + 8.0);
                let r = rect_f(x, 190.0, x + stop_w, 222.0);
                let active = (inner.cfg.appearance.opacity - op).abs() < 0.11;
                draw_pill_button(
                    rt,
                    brush,
                    &inner.gfx.fmt_badge,
                    r,
                    &format!("{}%", (op * 100.0) as i32),
                    active,
                    card_bg,
                    accent,
                    palette.border_subtle,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(SettingsEvent::SetOpacity(op)),
                });
            }

            // Icon Size selector
            draw_text(
                rt,
                "Icon Density",
                &inner.gfx.fmt_ui,
                &rect_f(content_l, 236.0, content_r, 260.0),
                brush,
                palette.text_secondary,
            );
            let sizes = [
                IconSizePreset::Compact,
                IconSizePreset::Standard,
                IconSizePreset::Large,
            ];
            let sz_w = (content_r - content_l - 16.0) / 3.0;
            for (i, sz) in sizes.iter().enumerate() {
                let x = content_l + i as f32 * (sz_w + 8.0);
                let r = rect_f(x, 264.0, x + sz_w, 298.0);
                let active = inner.cfg.appearance.icon_size == *sz;
                draw_pill_button(
                    rt,
                    brush,
                    &inner.gfx.fmt_badge,
                    r,
                    sz.display_name(),
                    active,
                    card_bg,
                    accent,
                    palette.border_subtle,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(SettingsEvent::SetIconSize(*sz)),
                });
            }

            // Behavior switches
            let toggles = [
                (
                    "Chameleon Mode (Fade Panes When Not Hovered)",
                    inner.cfg.appearance.chameleon_idle_fade,
                    SettingsEvent::ToggleChameleon,
                ),
                (
                    "Smooth 80fps Roll-Up Animations",
                    inner.cfg.appearance.smooth_animations,
                    SettingsEvent::ToggleAnimations,
                ),
                (
                    "Magnetic Grid & Sibling Edge Snap",
                    inner.cfg.appearance.snap_to_grid,
                    SettingsEvent::ToggleSnapToGrid,
                ),
                (
                    "Hover to Unfurl Rolled-Up Panes",
                    inner.cfg.appearance.roll_up_on_hover,
                    SettingsEvent::ToggleRollUpOnHover,
                ),
                (
                    "Show Item Count Pill in Header",
                    inner.cfg.appearance.show_item_counts,
                    SettingsEvent::ToggleItemCounts,
                ),
            ];
            for (i, (label, on, ev)) in toggles.into_iter().enumerate() {
                let y = 308.0 + i as f32 * 40.0;
                let r = rect_f(content_l, y, content_r, y + 34.0);
                draw_toggle_row(
                    rt,
                    brush,
                    &inner.gfx.fmt_ui,
                    &inner.gfx.fmt_badge,
                    r,
                    label,
                    on,
                    card_bg,
                    accent,
                    palette.text_primary,
                    palette.text_secondary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(ev),
                });
            }
        }

        Tab::Desktop => {
            draw_text(
                rt,
                "Desktop & Workspace",
                &inner.gfx.fmt_ui_bold,
                &rect_f(content_l, 18.0, content_r, 44.0),
                brush,
                palette.text_primary,
            );

            let toggles = [
                (
                    "Keep Desktop Clean (Hide Raw Windows Desktop Icons)",
                    inner.cfg.behavior.hide_native_desktop_icons,
                    SettingsEvent::ToggleHideNativeIcons,
                ),
                (
                    "Send New Desktop Items & Apps to \"New Items\" Pane",
                    inner.cfg.behavior.route_new_to_inbox,
                    SettingsEvent::ToggleRouteNewToInbox,
                ),
                (
                    "Double-Click Empty Desktop to Quick-Hide Panes",
                    inner.cfg.behavior.double_click_desktop_quick_hide,
                    SettingsEvent::ToggleDoubleClickHide,
                ),
                (
                    "Show Floating Desktop Page Switcher Bar",
                    inner.cfg.appearance.show_page_bar,
                    SettingsEvent::TogglePageBar,
                ),
            ];

            for (i, (label, on, ev)) in toggles.into_iter().enumerate() {
                let y = 50.0 + i as f32 * 40.0;
                let r = rect_f(content_l, y, content_r, y + 35.0);
                draw_toggle_row(
                    rt,
                    brush,
                    &inner.gfx.fmt_ui,
                    &inner.gfx.fmt_badge,
                    r,
                    label,
                    on,
                    card_bg,
                    accent,
                    palette.text_primary,
                    palette.text_secondary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(ev),
                });
            }

            // Native Windows Startup action row (zero registry hacks — Store & Defender clean)
            let startup_y = 50.0 + 4.0 * 40.0;
            let startup_r = rect_f(content_l, startup_y, content_r, startup_y + 36.0);
            brush.SetColor(&card_bg);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: startup_r,
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                brush,
            );
            draw_text(
                rt,
                if is_store_managed_updates() {
                    "Start with Windows (Windows Startup Apps)"
                } else {
                    "Start with Windows (Open Startup Folder)"
                },
                &inner.gfx.fmt_ui,
                &rect_f(
                    startup_r.left + 14.0,
                    startup_r.top,
                    startup_r.right - 96.0,
                    startup_r.bottom,
                ),
                brush,
                palette.text_primary,
            );
            let open_btn = rect_f(
                startup_r.right - 88.0,
                startup_r.top + 6.0,
                startup_r.right - 10.0,
                startup_r.bottom - 6.0,
            );
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                open_btn,
                "Open",
                false,
                card_hover,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: startup_r,
                action: HitAction::Event(SettingsEvent::OpenStartupSettings),
            });

            draw_text(
                rt,
                "Quick Actions",
                &inner.gfx.fmt_ui,
                &rect_f(content_l, 254.0, content_r, 278.0),
                brush,
                palette.text_secondary,
            );
            let bw = (content_r - content_l - 16.0) / 3.0;
            let actions = [
                ("+ New Pane", SettingsEvent::NewPane),
                ("+ Folder Portal", SettingsEvent::NewFolderPortal),
                ("Save Snapshot", SettingsEvent::SaveSnapshot),
            ];
            for (i, (lbl, ev)) in actions.into_iter().enumerate() {
                let x = content_l + i as f32 * (bw + 8.0);
                let r = rect_f(x, 284.0, x + bw, 322.0);
                draw_pill_button(
                    rt,
                    brush,
                    &inner.gfx.fmt_badge,
                    r,
                    lbl,
                    i == 0,
                    card_bg,
                    accent,
                    palette.border_subtle,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(ev),
                });
            }

            // Hotkey cheat-sheet card
            let hk_card = rect_f(content_l, 344.0, content_r, 496.0);
            brush.SetColor(&card_bg);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: hk_card,
                    radiusX: 10.0,
                    radiusY: 10.0,
                },
                brush,
            );
            let shortcuts = [
                "Keyboard Shortcuts",
                "Ctrl + Alt + Space     Peek Panes temporarily above open windows",
                "Ctrl + Alt + F         Open Instant Spotlight Quick-Search",
                "Ctrl + Alt + H         Quick-Hide or restore all Panes",
                "Ctrl + Alt + Left/Right  Switch Desktop Pages (Main / Work / Focus)",
            ];
            for (i, line) in shortcuts.iter().enumerate() {
                let y = hk_card.top + 12.0 + i as f32 * 26.0;
                draw_text(
                    rt,
                    line,
                    if i == 0 {
                        &inner.gfx.fmt_ui_bold
                    } else {
                        &inner.gfx.fmt_ui
                    },
                    &rect_f(hk_card.left + 14.0, y, hk_card.right - 14.0, y + 24.0),
                    brush,
                    if i == 0 {
                        palette.text_primary
                    } else {
                        palette.text_secondary
                    },
                );
            }
        }

        Tab::Rules => {
            draw_text(
                rt,
                "Smart Format Panes & Rules",
                &inner.gfx.fmt_ui_bold,
                &rect_f(content_l, 18.0, content_r, 44.0),
                brush,
                palette.text_primary,
            );
            draw_text(
                rt,
                "Create 1-click Smart Panes by file type (auto-collects matching Desktop files):",
                &inner.gfx.fmt_badge,
                &rect_f(content_l, 44.0, content_r, 64.0),
                brush,
                palette.text_secondary,
            );

            let smart_presets: [(&str, FormatPreset); 6] = [
                ("+ PDFs", FormatPreset::PdfsOnly),
                ("+ Images", FormatPreset::Images),
                ("+ Folders", FormatPreset::FoldersOnly),
                ("+ Docs", FormatPreset::Documents),
                ("+ Code", FormatPreset::Code),
                ("+ Archives", FormatPreset::ArchivesAndInstallers),
            ];
            let pw = (content_r - content_l - 16.0) / 3.0;
            for (i, (lbl, preset)) in smart_presets.into_iter().enumerate() {
                let col = (i % 3) as f32;
                let row = (i / 3) as f32;
                let x = content_l + col * (pw + 8.0);
                let y = 70.0 + row * 38.0;
                let r = rect_f(x, y, x + pw, y + 32.0);
                draw_pill_button(
                    rt,
                    brush,
                    &inner.gfx.fmt_badge,
                    r,
                    lbl,
                    i == 0,
                    card_bg,
                    accent,
                    palette.border_subtle,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: r,
                    action: HitAction::Event(SettingsEvent::NewSmartPane(preset)),
                });
            }

            draw_text(
                rt,
                "Active Panes & Portals (Click Edit to rename or set custom formats)",
                &inner.gfx.fmt_badge,
                &rect_f(content_l, 154.0, content_r, 174.0),
                brush,
                palette.text_secondary,
            );

            let editable_panes: Vec<_> = inner
                .cfg
                .panes
                .iter()
                .filter(|p| p.kind != PaneKind::DesktopPin)
                .take(6)
                .collect();
            for (i, pane) in editable_panes.iter().enumerate() {
                let y = 178.0 + i as f32 * 44.0;
                let row_r = rect_f(content_l, y, content_r, y + 38.0);
                brush.SetColor(&card_bg);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: row_r,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    },
                    brush,
                );
                let (ar, ag, ab) = pane.accent.rgb();
                brush.SetColor(&rgba(ar, ag, ab, 0.95));
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: row_r.left + 14.0,
                            y: (row_r.top + row_r.bottom) * 0.5,
                        },
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    brush,
                );
                let summary = format!("{}  —  {}", pane.title, pane.filter.summary_text());
                draw_text(
                    rt,
                    &summary,
                    &inner.gfx.fmt_ui,
                    &rect_f(row_r.left + 26.0, row_r.top, row_r.right - 76.0, row_r.bottom),
                    brush,
                    palette.text_primary,
                );
                let edit_btn = rect_f(
                    row_r.right - 68.0,
                    row_r.top + 6.0,
                    row_r.right - 8.0,
                    row_r.bottom - 6.0,
                );
                draw_pill_button(
                    rt,
                    brush,
                    &inner.gfx.fmt_badge,
                    edit_btn,
                    "Edit",
                    pane.filter.is_active(),
                    card_hover,
                    accent,
                    palette.border_subtle,
                    palette.text_primary,
                );
                inner.hit_zones.push(HitZone {
                    rect: row_r,
                    action: HitAction::Event(SettingsEvent::EditPaneRules(pane.id.clone())),
                });
            }

            // Bottom organization actions
            let act_y = 456.0;
            let half_w = (content_r - content_l - 10.0) * 0.5;
            let reorg_r = rect_f(content_l, act_y, content_l + half_w, act_y + 38.0);
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                reorg_r,
                "Re-Organize Desktop Now",
                true,
                card_bg,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: reorg_r,
                action: HitAction::Event(SettingsEvent::ReorganizeDesktop),
            });

            let tidy_r = rect_f(content_l + half_w + 10.0, act_y, content_r, act_y + 38.0);
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                tidy_r,
                "Tidy Grid Layout",
                false,
                card_bg,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: tidy_r,
                action: HitAction::Event(SettingsEvent::TidyLayout),
            });
        }

        Tab::System => {
            draw_text(
                rt,
                "Updates & Live Footprint",
                &inner.gfx.fmt_ui_bold,
                &rect_f(content_l, 18.0, content_r, 44.0),
                brush,
                palette.text_primary,
            );

            // Updates card
            let upd_card = rect_f(content_l, 56.0, content_r, 184.0);
            brush.SetColor(&card_bg);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: upd_card,
                    radiusX: 10.0,
                    radiusY: 10.0,
                },
                brush,
            );
            let mode_str = if is_store_managed_updates() {
                "Distribution: Microsoft Store (MSIX Packaged)"
            } else {
                "Distribution: Standalone Portable Binary (HTTPS Release Checker)"
            };
            draw_text(
                rt,
                mode_str,
                &inner.gfx.fmt_ui,
                &rect_f(upd_card.left + 14.0, upd_card.top + 12.0, upd_card.right - 14.0, upd_card.top + 38.0),
                brush,
                palette.text_primary,
            );
            draw_text(
                rt,
                &inner.update_status,
                &inner.gfx.fmt_ui,
                &rect_f(upd_card.left + 14.0, upd_card.top + 42.0, upd_card.right - 14.0, upd_card.top + 74.0),
                brush,
                palette.text_secondary,
            );
            let upd_btn = rect_f(upd_card.left + 14.0, upd_card.top + 82.0, upd_card.left + 210.0, upd_card.top + 116.0);
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                upd_btn,
                if is_store_managed_updates() {
                    "Open Microsoft Store Updates"
                } else {
                    "Check for Updates Now"
                },
                true,
                card_bg,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: upd_btn,
                action: HitAction::Event(SettingsEvent::CheckUpdates),
            });

            if let Some(ref ver) = inner.pending_update_version {
                if !is_store_managed_updates() {
                    let inst_btn = rect_f(
                        upd_card.left + 224.0,
                        upd_card.top + 82.0,
                        upd_card.right - 14.0,
                        upd_card.top + 116.0,
                    );
                    draw_pill_button(
                        rt,
                        brush,
                        &inner.gfx.fmt_badge,
                        inst_btn,
                        &format!("Download v{ver} on GitHub"),
                        true,
                        card_bg,
                        rgba(0.38, 0.76, 0.58, 1.0),
                        palette.border_subtle,
                        palette.text_primary,
                    );
                    inner.hit_zones.push(HitZone {
                        rect: inst_btn,
                        action: HitAction::Event(SettingsEvent::OpenUpdateRelease),
                    });
                }
            }

            // Live Performance & Zero-Leak Diagnostics card
            let diag = collect_diagnostics();
            let ram_mb = diag.working_set_kb as f64 / 1024.0;
            let perf_card = rect_f(content_l, 200.0, content_r, 404.0);
            brush.SetColor(&card_bg);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: perf_card,
                    radiusX: 10.0,
                    radiusY: 10.0,
                },
                brush,
            );
            let lines = [
                "Live Resource Hygiene (Zero-Leak Native Engine)".to_string(),
                format!("Working Set Memory:     {ram_mb:.1} MB"),
                format!("GDI Handles Active:     {} (RAII guarded)", diag.gdi_objects),
                format!("USER Handles Active:    {}", diag.user_objects),
                format!("LRU Icon Cache Entries: {} / 256 max", inner.icon_cache_count),
                format!(
                    "Active Panes / Snapshots: {} Panes, {} Snapshots",
                    inner.cfg.panes.len(),
                    inner.cfg.snapshots.len()
                ),
                "Explorer DLL Injection: None (100% Store-Safe Win32)".to_string(),
            ];
            for (i, line) in lines.iter().enumerate() {
                let y = perf_card.top + 12.0 + i as f32 * 26.0;
                draw_text(
                    rt,
                    line,
                    if i == 0 {
                        &inner.gfx.fmt_ui_bold
                    } else {
                        &inner.gfx.fmt_ui
                    },
                    &rect_f(perf_card.left + 14.0, y, perf_card.right - 14.0, y + 24.0),
                    brush,
                    if i == 0 {
                        palette.text_primary
                    } else {
                        palette.text_secondary
                    },
                );
            }

            // 1-Click Portable Layout Backup (.json)
            draw_text(
                rt,
                "Layout Backup & Restore",
                &inner.gfx.fmt_ui,
                &rect_f(content_l, 416.0, content_r, 438.0),
                brush,
                palette.text_secondary,
            );
            let half_w = (content_r - content_l - 10.0) * 0.5;
            let exp_r = rect_f(content_l, 444.0, content_l + half_w, 482.0);
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                exp_r,
                "Export Layout Backup (.json)",
                true,
                card_bg,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: exp_r,
                action: HitAction::Event(SettingsEvent::ExportBackup),
            });

            let imp_r = rect_f(content_l + half_w + 10.0, 444.0, content_r, 482.0);
            draw_pill_button(
                rt,
                brush,
                &inner.gfx.fmt_badge,
                imp_r,
                "Import Layout Backup (.json)",
                false,
                card_bg,
                accent,
                palette.border_subtle,
                palette.text_primary,
            );
            inner.hit_zones.push(HitZone {
                rect: imp_r,
                action: HitAction::Event(SettingsEvent::ImportBackup),
            });
        }
    }

    if rt.EndDraw(None, None).is_err() {
        inner.target = None;
        inner.brush = None;
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_pill_button(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    fmt: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,
    rect: D2D_RECT_F,
    label: &str,
    active: bool,
    bg: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    border: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    text_color: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
) {
    let fill = if active {
        rgba(accent.r, accent.g, accent.b, 0.24)
    } else {
        bg
    };
    brush.SetColor(&fill);
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect,
            radiusX: 7.0,
            radiusY: 7.0,
        },
        brush,
    );
    brush.SetColor(if active { &accent } else { &border });
    rt.DrawRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect,
            radiusX: 7.0,
            radiusY: 7.0,
        },
        brush,
        if active { 1.4 } else { 1.0 },
        None,
    );
    draw_text(rt, label, fmt, &rect, brush, text_color);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_toggle_row(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    fmt_label: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,
    _fmt_badge: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,
    rect: D2D_RECT_F,
    label: &str,
    on: bool,
    card_bg: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    text_primary: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    text_secondary: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
) {
    brush.SetColor(&card_bg);
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect,
            radiusX: 8.0,
            radiusY: 8.0,
        },
        brush,
    );
    draw_text(
        rt,
        label,
        fmt_label,
        &rect_f(rect.left + 14.0, rect.top, rect.right - 68.0, rect.bottom),
        brush,
        text_primary,
    );

    // True Windows 11 Fluent pill toggle switch with sliding circular knob
    let cy = (rect.top + rect.bottom) * 0.5;
    let track = rect_f(rect.right - 52.0, cy - 10.5, rect.right - 14.0, cy + 10.5);
    let track_rr = D2D1_ROUNDED_RECT {
        rect: track,
        radiusX: 10.5,
        radiusY: 10.5,
    };
    if on {
        brush.SetColor(&accent);
        rt.FillRoundedRectangle(&track_rr, brush);
        let knob = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: track.right - 10.5,
                y: cy,
            },
            radiusX: 6.5,
            radiusY: 6.5,
        };
        brush.SetColor(&rgba(0.99, 0.99, 1.0, 0.98));
        rt.FillEllipse(&knob, brush);
    } else {
        brush.SetColor(&rgba(0.5, 0.54, 0.62, 0.14));
        rt.FillRoundedRectangle(&track_rr, brush);
        brush.SetColor(&text_secondary);
        rt.DrawRoundedRectangle(&track_rr, brush, 1.2, None);
        let knob = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: track.left + 10.5,
                y: cy,
            },
            radiusX: 5.5,
            radiusY: 5.5,
        };
        brush.SetColor(&text_secondary);
        rt.FillEllipse(&knob, brush);
    }
}
