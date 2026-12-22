//! Lightweight DirectComposition floating Desktop Page switcher pill.
//! Sits subtly at the bottom-center of the desktop layer (`HWND_BOTTOM`), shares the single
//! process-wide `GraphicsContext`, uses 0 timers, and releases GPU surfaces whenever hidden.

use crate::desktop::{primary_work_area, to_wide};
use crate::error::Result;
use crate::model::{AccentTint, AppConfig, AppearanceSettings};
use crate::renderer::{draw_text, point_in_rect, rect_f, GraphicsContext};
use crate::theme::{apply_desktop_pin_dwm_chrome, resolve_palette, rgba};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectComposition::{IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISurface, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_USERDATA, HMENU,
    HWND_BOTTOM, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WINDOWPOS, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCALCSIZE, WM_PAINT, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

const PAGE_BAR_CLASS: &str = "MuntinDesktopPageBar";
const BAR_H: i32 = 34;
const PILL_W: f32 = 82.0;
const PILL_GAP: f32 = 6.0;
const BAR_PAD: f32 = 8.0;

struct PageBarInner {
    hwnd: HWND,
    gfx: Rc<GraphicsContext>,
    pages: Vec<String>,
    active_page: usize,
    appearance: AppearanceSettings,
    width: u32,
    height: u32,
    visible: bool,
    peek_active: bool,
    hovered_idx: Option<usize>,
    bar_hovered: bool,
    mouse_tracking: bool,
    on_select: Rc<RefCell<Vec<usize>>>,
    target: Option<ID2D1DeviceContext>,
    swap_chain: Option<IDXGISwapChain1>,
    dcomp_target: Option<IDCompositionTarget>,
    dcomp_visual: Option<IDCompositionVisual>,
    brush: Option<ID2D1SolidColorBrush>,
}

pub struct PageBarWindow {
    hwnd: HWND,
    inner_ptr: *mut PageBarInner,
}

impl PageBarWindow {
    fn register_class() -> Result<()> {
        static ONCE: Once = Once::new();
        let mut err = None;
        ONCE.call_once(|| {
            let cls = to_wide(PAGE_BAR_CLASS);
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(page_bar_wnd_proc),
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

    pub fn create(
        gfx: Rc<GraphicsContext>,
        cfg: &AppConfig,
        on_select: Rc<RefCell<Vec<usize>>>,
    ) -> Result<Self> {
        Self::register_class()?;
        let cls = to_wide(PAGE_BAR_CLASS);
        let title = to_wide("Muntin Desktop Pages");
        let bar_w = compute_bar_width(cfg.pages.len());
        let (x, y) = compute_bar_position(bar_w);

        let inner = Box::new(PageBarInner {
            hwnd: HWND::default(),
            gfx,
            pages: cfg.pages.clone(),
            active_page: cfg.active_page,
            appearance: cfg.appearance.clone(),
            width: bar_w as u32,
            height: BAR_H as u32,
            visible: false,
            peek_active: false,
            hovered_idx: None,
            bar_hovered: false,
            mouse_tracking: false,
            on_select,
            target: None,
            swap_chain: None,
            dcomp_target: None,
            dcomp_visual: None,
            brush: None,
        });
        let inner_ptr = Box::into_raw(inner);

        let hwnd = unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                x,
                y,
                bar_w,
                BAR_H,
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
            apply_desktop_pin_dwm_chrome(hwnd);
        }

        let bar = Self { hwnd, inner_ptr };
        bar.sync(cfg, false);
        Ok(bar)
    }

    pub fn sync(&self, cfg: &AppConfig, peek_active: bool) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            inner.pages = cfg.pages.clone();
            inner.active_page = cfg.active_page.min(cfg.pages.len().saturating_sub(1));
            inner.appearance = cfg.appearance.clone();
            inner.peek_active = peek_active;

            let should_show =
                cfg.appearance.show_page_bar && !cfg.panes_hidden && cfg.pages.len() > 1;
            let bar_w = compute_bar_width(cfg.pages.len());
            let (x, y) = compute_bar_position(bar_w);
            if inner.width != bar_w as u32 {
                inner.width = bar_w as u32;
                discard_gpu(inner);
            }

            if should_show {
                inner.visible = true;
                let z = if peek_active {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                };
                let _ = SetWindowPos(self.hwnd, z, x, y, bar_w, BAR_H, SWP_NOACTIVATE);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(self.hwnd, None, false);
            } else {
                inner.visible = false;
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                discard_gpu(inner);
            }
        }
    }

    pub fn ensure_desktop_zorder(&self) {
        unsafe {
            let inner = &*self.inner_ptr;
            if inner.visible && !inner.peek_active {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

impl Drop for PageBarWindow {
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

fn compute_bar_width(page_count: usize) -> i32 {
    let n = page_count.clamp(1, 8) as f32;
    let w = BAR_PAD * 2.0 + n * PILL_W + (n - 1.0) * PILL_GAP;
    (w.ceil() as i32).clamp(160, 720)
}

fn compute_bar_position(bar_w: i32) -> (i32, i32) {
    let (wx, wy, ww, wh) = primary_work_area();
    let x = wx + (ww - bar_w) / 2;
    let y = wy + wh - BAR_H - 12;
    (x, y)
}

fn pill_rect(idx: usize, total: usize, width: f32) -> D2D_RECT_F {
    let n = total.max(1) as f32;
    let usable = (width - BAR_PAD * 2.0 - PILL_GAP * (n - 1.0)).max(24.0);
    let pw = (usable / n).min(PILL_W);
    let total_w = pw * n + PILL_GAP * (n - 1.0);
    let start_x = ((width - total_w) * 0.5).max(BAR_PAD);
    let left = start_x + idx as f32 * (pw + PILL_GAP);
    rect_f(left, 5.0, left + pw, BAR_H as f32 - 5.0)
}

fn discard_gpu(inner: &mut PageBarInner) {
    inner.brush = None;
    inner.target = None;
    inner.swap_chain = None;
    inner.dcomp_visual = None;
    inner.dcomp_target = None;
}

unsafe fn ensure_gpu(inner: &mut PageBarInner) -> Result<()> {
    if inner.target.is_some() && inner.swap_chain.is_some() && inner.brush.is_some() {
        return Ok(());
    }
    let dc = inner
        .gfx
        .d2d_device
        .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: inner.width.max(1),
        Height: inner.height.max(1),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
    };
    let swap_chain = inner
        .gfx
        .dxgi_factory
        .CreateSwapChainForComposition(&inner.gfx.dxgi_device, &desc, None)?;
    let dcomp_target = inner.gfx.dcomp_device.CreateTargetForHwnd(inner.hwnd, true)?;
    let dcomp_visual = inner.gfx.dcomp_device.CreateVisual()?;
    dcomp_visual.SetContent(&swap_chain)?;
    dcomp_target.SetRoot(&dcomp_visual)?;
    inner.gfx.dcomp_device.Commit()?;

    let back_buf: IDXGISurface = swap_chain.GetBuffer(0)?;
    let bmp_props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    let target_bmp: ID2D1Bitmap1 = dc.CreateBitmapFromDxgiSurface(&back_buf, Some(&bmp_props))?;
    dc.SetTarget(&target_bmp);
    dc.SetDpi(96.0, 96.0);
    let brush = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;

    inner.target = Some(dc);
    inner.swap_chain = Some(swap_chain);
    inner.dcomp_target = Some(dcomp_target);
    inner.dcomp_visual = Some(dcomp_visual);
    inner.brush = Some(brush);
    Ok(())
}

unsafe fn render_page_bar(inner: &mut PageBarInner) {
    if !inner.visible || ensure_gpu(inner).is_err() {
        return;
    }
    let (Some(ref rt), Some(ref brush), Some(ref swap_chain)) =
        (&inner.target, &inner.brush, &inner.swap_chain)
    else {
        return;
    };

    let base_op = inner.appearance.opacity.clamp(0.35, 0.90);
    let eff_op = if inner.appearance.chameleon_idle_fade && !inner.bar_hovered && !inner.peek_active
    {
        0.24
    } else {
        base_op
    };
    let palette = resolve_palette(inner.appearance.theme, eff_op, AccentTint::Amber);
    let w = inner.width as f32;
    let h = inner.height as f32;

    rt.BeginDraw();
    rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

    let shell = D2D1_ROUNDED_RECT {
        rect: rect_f(0.5, 0.5, w - 0.5, h - 0.5),
        radiusX: (h - 1.0) * 0.5,
        radiusY: (h - 1.0) * 0.5,
    };
    brush.SetColor(&palette.surface_bg);
    rt.FillRoundedRectangle(&shell, brush);
    brush.SetColor(&palette.border_subtle);
    rt.DrawRoundedRectangle(&shell, brush, 1.0, None);

    let accent = rgba(0.88, 0.43, 0.23, 0.96);
    let accent_fill = rgba(0.88, 0.43, 0.23, 0.28);

    for (idx, name) in inner.pages.iter().enumerate() {
        let pr = pill_rect(idx, inner.pages.len(), w);
        let active = idx == inner.active_page;
        let hovered = inner.hovered_idx == Some(idx);

        if active || hovered {
            brush.SetColor(if active {
                &accent_fill
            } else {
                &palette.item_hover_bg
            });
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: pr,
                    radiusX: 11.0,
                    radiusY: 11.0,
                },
                brush,
            );
            if active {
                brush.SetColor(&accent);
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pr,
                        radiusX: 11.0,
                        radiusY: 11.0,
                    },
                    brush,
                    1.15,
                    None,
                );
            }
        }

        draw_text(
            rt,
            name,
            &inner.gfx.fmt_badge,
            &pr,
            brush,
            if active {
                palette.text_primary
            } else {
                palette.text_secondary
            },
        );
    }

    let end_res = rt.EndDraw(None, None);
    let present_res = swap_chain.Present(1, DXGI_PRESENT(0));
    if let Err(e) = end_res {
        if e.code() == D2DERR_RECREATE_TARGET {
            discard_gpu(inner);
        }
    } else if present_res.is_err() {
        discard_gpu(inner);
    }
}

unsafe extern "system" fn page_bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PageBarInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;

    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),

        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0
                && (lparam.0 as usize).is_multiple_of(std::mem::align_of::<WINDOWPOS>())
            {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                wp.hwndInsertAfter = if inner.peek_active {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                };
            }
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            if !inner.mouse_tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                inner.mouse_tracking = true;
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let next_hover = (0..inner.pages.len())
                .find(|&i| point_in_rect(x, y, pill_rect(i, inner.pages.len(), inner.width as f32)));
            if !inner.bar_hovered || next_hover != inner.hovered_idx {
                inner.bar_hovered = true;
                inner.hovered_idx = next_hover;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            inner.mouse_tracking = false;
            inner.bar_hovered = false;
            inner.hovered_idx = None;
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            for i in 0..inner.pages.len() {
                if point_in_rect(x, y, pill_rect(i, inner.pages.len(), inner.width as f32)) {
                    if i != inner.active_page {
                        inner.on_select.borrow_mut().push(i);
                    }
                    break;
                }
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let len = inner.pages.len().max(1);
            if len > 1 && delta != 0 {
                let next = if delta > 0 {
                    if inner.active_page == 0 {
                        len - 1
                    } else {
                        inner.active_page - 1
                    }
                } else {
                    (inner.active_page + 1) % len
                };
                inner.on_select.borrow_mut().push(next);
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            render_page_bar(inner);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
