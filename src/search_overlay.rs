//! Instant Spotlight Quick-Search glass pill (`Ctrl+Alt+F`).
//! Searches across every Pane & Folder Portal with zero latency and launches on Enter.

use crate::desktop::{primary_work_area, safe_open_item, to_wide};
use crate::error::Result;
use crate::model::{AccentTint, AppConfig};
use crate::renderer::{draw_text, rect_f, GraphicsContext};
use crate::rules::fuzzy_score;
use crate::theme::{apply_dwm_glass, resolve_palette, rgba};
use std::rc::Rc;
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_USERDATA, HMENU, HWND_TOPMOST, IDC_ARROW, SWP_SHOWWINDOW, SW_HIDE,
    WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCCALCSIZE, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const SEARCH_CLASS: &str = "MuntinSpotlightOverlay";
const OVERLAY_W: i32 = 540;
const OVERLAY_H: i32 = 340;
const ROW_H: f32 = 38.0;
const INPUT_H: f32 = 52.0;

#[derive(Debug, Clone)]
pub struct SearchEntry {
    pub display_name: String,
    pub pane_title: String,
    pub path: String,
}

struct SearchInner {
    hwnd: HWND,
    gfx: Rc<GraphicsContext>,
    target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    theme: crate::model::ThemePreset,
    opacity: f32,
    all_entries: Vec<SearchEntry>,
    matches: Vec<SearchEntry>,
    query: String,
    selected: usize,
    visible: bool,
}

pub struct SearchOverlay {
    hwnd: HWND,
    inner_ptr: *mut SearchInner,
}

impl SearchOverlay {
    fn register_class() -> Result<()> {
        static ONCE: Once = Once::new();
        let mut err = None;
        ONCE.call_once(|| {
            let cls = to_wide(SEARCH_CLASS);
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(search_wnd_proc),
                    hInstance: hinst,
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

    pub fn create(gfx: Rc<GraphicsContext>, cfg: &AppConfig) -> Result<Self> {
        Self::register_class()?;
        let cls = to_wide(SEARCH_CLASS);
        let title = to_wide("Muntin Quick Search");
        let (wx, wy, ww, wh) = primary_work_area();
        let x = wx + (ww - OVERLAY_W) / 2;
        let y = wy + (wh / 5);

        let inner = Box::new(SearchInner {
            hwnd: HWND::default(),
            gfx,
            target: None,
            brush: None,
            theme: cfg.appearance.theme,
            opacity: cfg.appearance.opacity,
            all_entries: Vec::new(),
            matches: Vec::new(),
            query: String::new(),
            selected: 0,
            visible: false,
        });
        let inner_ptr = Box::into_raw(inner);

        let hwnd = unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                x,
                y,
                OVERLAY_W,
                OVERLAY_H,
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
            let palette = resolve_palette(cfg.appearance.theme, 0.86, AccentTint::Glacier);
            apply_dwm_glass(hwnd, &palette);
        }

        Ok(Self { hwnd, inner_ptr })
    }

    pub fn toggle(&self, cfg: &AppConfig) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            if inner.visible {
                hide_overlay(inner);
                return;
            }
            inner.theme = cfg.appearance.theme;
            inner.opacity = cfg.appearance.opacity;
            let palette = resolve_palette(inner.theme, 0.88, AccentTint::Glacier);
            apply_dwm_glass(self.hwnd, &palette);

            inner.all_entries.clear();
            for pane in &cfg.panes {
                for item in &pane.items {
                    inner.all_entries.push(SearchEntry {
                        display_name: item.display_name.clone(),
                        pane_title: pane.title.clone(),
                        path: item.path.clone(),
                    });
                }
                for tab in &pane.extra_tabs {
                    let badge = format!("{} · {}", pane.title, tab.title);
                    for item in &tab.items {
                        inner.all_entries.push(SearchEntry {
                            display_name: item.display_name.clone(),
                            pane_title: badge.clone(),
                            path: item.path.clone(),
                        });
                    }
                }
            }
            inner.query.clear();
            inner.selected = 0;
            refilter(inner);

            let (wx, wy, ww, wh) = primary_work_area();
            let x = wx + (ww - OVERLAY_W) / 2;
            let y = wy + (wh / 5);
            inner.visible = true;
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                OVERLAY_W,
                OVERLAY_H,
                SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

impl Drop for SearchOverlay {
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

fn refilter(inner: &mut SearchInner) {
    let mut scored: Vec<(i32, SearchEntry)> = inner
        .all_entries
        .iter()
        .filter_map(|e| {
            let s1 = fuzzy_score(&inner.query, &e.display_name);
            let s2 = fuzzy_score(&inner.query, &e.pane_title).map(|v| v / 2);
            let best = match (s1, s2) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }?;
            Some((best, e.clone()))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.display_name.cmp(&b.1.display_name))
    });
    inner.matches = scored.into_iter().take(7).map(|(_, e)| e).collect();
    if inner.selected >= inner.matches.len() {
        inner.selected = 0;
    }
}

unsafe fn hide_overlay(inner: &mut SearchInner) {
    inner.visible = false;
    inner.query.clear();
    inner.matches.clear();
    inner.all_entries.clear();
    inner.selected = 0;
    inner.target = None;
    inner.brush = None;
    let _ = ShowWindow(inner.hwnd, SW_HIDE);
}

unsafe extern "system" fn search_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SearchInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;

    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),

        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 && inner.visible {
                hide_overlay(inner);
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            if !inner.visible {
                return LRESULT(0);
            }
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                hide_overlay(inner);
            } else if vk == VK_DOWN.0 && !inner.matches.is_empty() {
                inner.selected = (inner.selected + 1) % inner.matches.len();
                let _ = InvalidateRect(hwnd, None, false);
            } else if vk == VK_UP.0 && !inner.matches.is_empty() {
                inner.selected = if inner.selected == 0 {
                    inner.matches.len() - 1
                } else {
                    inner.selected - 1
                };
                let _ = InvalidateRect(hwnd, None, false);
            } else if vk == VK_RETURN.0 {
                if let Some(item) = inner.matches.get(inner.selected).cloned() {
                    hide_overlay(inner);
                    let _ = safe_open_item(&item.path);
                }
            }
            LRESULT(0)
        }

        WM_CHAR => {
            if !inner.visible {
                return LRESULT(0);
            }
            let ch = char::from_u32(wparam.0 as u32).unwrap_or('\0');
            if ch == '\x08' {
                inner.query.pop();
                refilter(inner);
                let _ = InvalidateRect(hwnd, None, false);
            } else if !ch.is_control() && inner.query.len() < 64 {
                inner.query.push(ch);
                refilter(inner);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if y >= INPUT_H + 8.0 {
                let idx = ((y - INPUT_H - 8.0) / ROW_H).floor() as usize;
                if idx < inner.matches.len() && idx != inner.selected {
                    inner.selected = idx;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            if !inner.visible {
                return LRESULT(0);
            }
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if y >= INPUT_H + 8.0 {
                let idx = ((y - INPUT_H - 8.0) / ROW_H).floor() as usize;
                if let Some(item) = inner.matches.get(idx).cloned() {
                    hide_overlay(inner);
                    let _ = safe_open_item(&item.path);
                }
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            render_search(inner);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn render_search(inner: &mut SearchInner) {
    if inner.target.is_none() {
        if let Ok(rt) = inner
            .gfx
            .create_hwnd_target(inner.hwnd, OVERLAY_W as u32, OVERLAY_H as u32)
        {
            if let Ok(brush) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None) {
                inner.target = Some(rt);
                inner.brush = Some(brush);
            }
        }
    }
    let (Some(ref rt), Some(ref brush)) = (&inner.target, &inner.brush) else {
        return;
    };

    let palette = resolve_palette(inner.theme, 0.88, AccentTint::Glacier);
    let w = OVERLAY_W as f32;
    let h = OVERLAY_H as f32;

    rt.BeginDraw();
    rt.Clear(Some(&palette.surface_bg));

    // Top search bar surface with crisp vector magnifier icon
    brush.SetColor(&palette.header_bg);
    rt.FillRectangle(&rect_f(0.0, 0.0, w, INPUT_H), brush);

    // Vector magnifier ring + handle
    brush.SetColor(&palette.text_secondary);
    rt.DrawEllipse(
        &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
            point: windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: 25.0, y: 24.5 },
            radiusX: 6.5,
            radiusY: 6.5,
        },
        brush,
        1.6,
        None,
    );
    rt.DrawLine(
        windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: 30.0, y: 29.5 },
        windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: 34.5, y: 34.0 },
        brush,
        1.7,
        None,
    );

    let prompt = if inner.query.is_empty() {
        "Search Panes, apps, folders, and portals..."
    } else {
        &inner.query
    };
    let color = if inner.query.is_empty() {
        palette.text_secondary
    } else {
        palette.text_primary
    };
    draw_text(
        rt,
        prompt,
        &inner.gfx.fmt_ui_bold,
        &rect_f(44.0, 0.0, w - 76.0, INPUT_H),
        brush,
        color,
    );
    let esc_pill = rect_f(w - 58.0, 14.0, w - 16.0, INPUT_H - 14.0);
    brush.SetColor(&palette.pill_bg);
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect: esc_pill,
            radiusX: 6.0,
            radiusY: 6.0,
        },
        brush,
    );
    draw_text(
        rt,
        "ESC",
        &inner.gfx.fmt_badge,
        &esc_pill,
        brush,
        palette.text_secondary,
    );

    brush.SetColor(&palette.border_subtle);
    rt.DrawLine(
        windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: 12.0, y: INPUT_H },
        windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
            x: w - 12.0,
            y: INPUT_H,
        },
        brush,
        1.0,
        None,
    );

    if inner.matches.is_empty() {
        draw_text(
            rt,
            "No matching items across your Panes",
            &inner.gfx.fmt_empty,
            &rect_f(20.0, INPUT_H + 20.0, w - 20.0, h - 20.0),
            brush,
            palette.text_secondary,
        );
    } else {
        let accent = rgba(0.88, 0.43, 0.23, 0.95); // Warm Muntin terracotta accent
        for (idx, entry) in inner.matches.iter().enumerate() {
            let top = INPUT_H + 8.0 + idx as f32 * ROW_H;
            let row_rect = rect_f(10.0, top, w - 10.0, top + ROW_H - 4.0);
            if idx == inner.selected {
                brush.SetColor(&palette.item_hover_bg);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: row_rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    },
                    brush,
                );
                brush.SetColor(&accent);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect_f(row_rect.left + 3.0, row_rect.top + 7.0, row_rect.left + 6.0, row_rect.bottom - 7.0),
                        radiusX: 1.5,
                        radiusY: 1.5,
                    },
                    brush,
                );
            }

            draw_text(
                rt,
                &entry.display_name,
                &inner.gfx.fmt_ui,
                &rect_f(24.0, top, w - 166.0, top + ROW_H - 4.0),
                brush,
                palette.text_primary,
            );
            let badge_rect = rect_f(w - 156.0, top + 6.0, w - 22.0, top + ROW_H - 10.0);
            brush.SetColor(&palette.pill_bg);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: badge_rect,
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                brush,
            );
            draw_text(
                rt,
                &entry.pane_title,
                &inner.gfx.fmt_badge,
                &badge_rect,
                brush,
                palette.text_secondary,
            );
        }
    }

    if rt.EndDraw(None, None).is_err() {
        inner.target = None;
        inner.brush = None;
    }
}

#[allow(dead_code)]
fn _unused_rect(_r: RECT) {}
