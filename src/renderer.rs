//! Hardware-accelerated Direct2D + DirectWrite renderer for Muntin glass Panes.
//! Shared device-independent factories (`D2D1Factory`, `DWriteFactory`) live once per process;
//! each Pane holds only a lightweight `ID2D1HwndRenderTarget` and bounded `ID2D1Bitmap` cache.

use crate::error::Result;
use crate::icon_cache::{extract_shell_icon_bgra, IconBitmapData, IconCache, ICON_PIXEL_SIZE};
use crate::model::{
    AppearanceSettings, PaneKind, PaneModel, HEADER_HEIGHT_DIP, TAB_STRIP_HEIGHT_DIP,
};
use crate::theme::{resolve_palette, rgba, ThemePalette};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

/// Process-wide device-independent Direct2D, Direct3D11, DirectComposition & DirectWrite factories.
pub struct GraphicsContext {
    pub d2d: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub dxgi_device: IDXGIDevice,
    pub dxgi_factory: IDXGIFactory2,
    pub dcomp_device: IDCompositionDevice,
    pub fmt_title: IDWriteTextFormat,
    pub fmt_badge: IDWriteTextFormat,
    pub fmt_item: IDWriteTextFormat,
    pub fmt_empty: IDWriteTextFormat,
    pub fmt_ui: IDWriteTextFormat,
    pub fmt_ui_bold: IDWriteTextFormat,
}

impl GraphicsContext {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let feature_levels = [
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];
            let mut d3d_opt: Option<ID3D11Device> = None;
            let hw = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_opt),
                None,
                None,
            );
            if hw.is_err() || d3d_opt.is_none() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_opt),
                    None,
                    None,
                )?;
            }
            let d3d_device = d3d_opt.ok_or_else(|| {
                crate::error::MuntinError::Validation("Failed to initialize D3D11 device".into())
            })?;
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;
            let d2d_device = d2d.CreateDevice(&dxgi_device)?;
            let dxgi_factory: IDXGIFactory2 = dxgi_device.GetAdapter()?.GetParent()?;
            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;

            let fmt_title = make_text_format(
                &dwrite,
                "Segoe UI Variable Display",
                13.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_badge = make_text_format(
                &dwrite,
                "Segoe UI Variable Text",
                11.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_item = make_text_format(
                &dwrite,
                "Segoe UI Variable Text",
                11.5,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
            let fmt_empty = make_text_format(
                &dwrite,
                "Segoe UI Variable Text",
                12.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_ui = make_text_format(
                &dwrite,
                "Segoe UI Variable Text",
                13.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_ui_bold = make_text_format(
                &dwrite,
                "Segoe UI Variable Display",
                15.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;

            Ok(Self {
                d2d,
                d2d_device,
                dxgi_device,
                dxgi_factory,
                dcomp_device,
                fmt_title,
                fmt_badge,
                fmt_item,
                fmt_empty,
                fmt_ui,
                fmt_ui_bold,
            })
        }
    }

    pub fn create_hwnd_target(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<ID2D1HwndRenderTarget> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: width.max(1),
                height: height.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let target = unsafe { self.d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props)? };
        Ok(target)
    }
}

unsafe fn make_text_format(
    dwrite: &IDWriteFactory,
    font_family: &str,
    size_dip: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    para: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: bool,
) -> Result<IDWriteTextFormat> {
    let mut family_w: Vec<u16> = font_family.encode_utf16().collect();
    family_w.push(0);
    let mut locale_w: Vec<u16> = "en-US".encode_utf16().collect();
    locale_w.push(0);

    let fmt = dwrite.CreateTextFormat(
        PCWSTR(family_w.as_ptr()),
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size_dip,
        PCWSTR(locale_w.as_ptr()),
    )?;
    fmt.SetTextAlignment(align)?;
    fmt.SetParagraphAlignment(para)?;
    fmt.SetWordWrapping(if wrap {
        DWRITE_WORD_WRAPPING_WRAP
    } else {
        DWRITE_WORD_WRAPPING_NO_WRAP
    })?;
    let trimming = DWRITE_TRIMMING {
        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        delimiter: 0,
        delimiterCount: 0,
    };
    let ellipsis = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
    fmt.SetTrimming(&trimming, &ellipsis)?;
    Ok(fmt)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderButton {
    None,
    RollUp,
    AddItem,
    Menu,
}

#[derive(Debug, Clone, Copy)]
pub struct PaneLayoutMetrics {
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub icon_sz: f32,
    pub header_h: f32,
    pub tab_strip_top: f32,
    pub tab_strip_h: f32,
    pub grid_left: f32,
    pub grid_top: f32,
    pub content_height: f32,
    pub max_scroll: f32,
    pub btn_rollup: D2D_RECT_F,
    pub btn_add: D2D_RECT_F,
    pub btn_menu: D2D_RECT_F,
}

impl PaneLayoutMetrics {
    pub fn compute(
        width: f32,
        height: f32,
        item_count: usize,
        appearance: &AppearanceSettings,
        has_tabs: bool,
        show_header: bool,
    ) -> Self {
        let cell_w = appearance.icon_size.cell_width_dip();
        let cell_h = appearance.icon_size.cell_height_dip();
        let icon_sz = appearance.icon_size.icon_dip();
        let pad_x = 12.0f32;
        let usable_w = (width - pad_x * 2.0 - 6.0).max(cell_w);
        let cols = ((usable_w / cell_w).floor() as usize).max(1);
        let total_grid_w = cols as f32 * cell_w;
        let grid_left = ((width - 6.0 - total_grid_w) * 0.5).max(pad_x);
        let header_h = if show_header { HEADER_HEIGHT_DIP } else { 0.0 };
        let tab_strip_top = header_h;
        let tab_strip_h = if has_tabs { TAB_STRIP_HEIGHT_DIP } else { 0.0 };
        let grid_top = header_h + tab_strip_h + 8.0;

        let rows = if item_count == 0 {
            0
        } else {
            item_count.div_ceil(cols)
        };
        let content_height = rows as f32 * cell_h + 16.0;
        let viewport_h = (height - grid_top).max(1.0);
        let max_scroll = (content_height - viewport_h).max(0.0);

        let btn_y = (HEADER_HEIGHT_DIP - 24.0) * 0.5;
        let btn_menu = rect_f(width - 32.0, btn_y, width - 8.0, btn_y + 24.0);
        let btn_add = rect_f(width - 58.0, btn_y, width - 34.0, btn_y + 24.0);
        let btn_rollup = rect_f(width - 84.0, btn_y, width - 60.0, btn_y + 24.0);

        Self {
            cols,
            cell_w,
            cell_h,
            icon_sz,
            header_h,
            tab_strip_top,
            tab_strip_h,
            grid_left,
            grid_top,
            content_height,
            max_scroll,
            btn_rollup,
            btn_add,
            btn_menu,
        }
    }

    pub fn tab_rect(&self, tab_idx: usize, tab_count: usize, width: f32) -> D2D_RECT_F {
        let n = tab_count.max(1) as f32;
        let pad = 10.0f32;
        let gap = 5.0f32;
        let usable = (width - pad * 2.0 - gap * (n - 1.0)).max(24.0);
        let tw = (usable / n).min(120.0);
        let left = pad + tab_idx as f32 * (tw + gap);
        rect_f(
            left,
            self.tab_strip_top + 3.0,
            left + tw,
            self.tab_strip_top + self.tab_strip_h - 3.0,
        )
    }

    pub fn hit_test_tab(&self, x: f32, y: f32, tab_count: usize, width: f32) -> Option<usize> {
        if self.tab_strip_h <= 0.0 || tab_count <= 1 {
            return None;
        }
        if y < self.tab_strip_top || y > self.tab_strip_top + self.tab_strip_h {
            return None;
        }
        (0..tab_count).find(|&i| point_in_rect(x, y, self.tab_rect(i, tab_count, width)))
    }

    pub fn item_rect(&self, visible_idx: usize, scroll_y: f32) -> D2D_RECT_F {
        let col = visible_idx % self.cols;
        let row = visible_idx / self.cols;
        let x = self.grid_left + col as f32 * self.cell_w;
        let y = self.grid_top + row as f32 * self.cell_h - scroll_y;
        rect_f(x + 2.0, y + 2.0, x + self.cell_w - 2.0, y + self.cell_h - 2.0)
    }

    pub fn hit_test_header_button(&self, x: f32, y: f32) -> HeaderButton {
        if self.header_h <= 0.0 {
            return HeaderButton::None;
        }
        if point_in_rect(x, y, self.btn_menu) {
            HeaderButton::Menu
        } else if point_in_rect(x, y, self.btn_add) {
            HeaderButton::AddItem
        } else if point_in_rect(x, y, self.btn_rollup) {
            HeaderButton::RollUp
        } else {
            HeaderButton::None
        }
    }

    pub fn hit_test_item(&self, x: f32, y: f32, item_count: usize, scroll_y: f32) -> Option<usize> {
        if y < self.grid_top || x < self.grid_left {
            return None;
        }
        let col = ((x - self.grid_left) / self.cell_w).floor() as isize;
        let row = ((y - self.grid_top + scroll_y) / self.cell_h).floor() as isize;
        if col < 0 || row < 0 || (col as usize) >= self.cols {
            return None;
        }
        let idx = (row as usize) * self.cols + (col as usize);
        if idx < item_count {
            Some(idx)
        } else {
            None
        }
    }
}

pub struct PaneRenderState<'a> {
    pub pane: &'a PaneModel,
    pub appearance: &'a AppearanceSettings,
    pub hovered_item: Option<usize>,
    pub selected_paths: &'a HashSet<String>,
    pub marquee_rect: Option<D2D_RECT_F>,
    pub hovered_header_btn: HeaderButton,
    pub header_hovered: bool,
    pub pane_hovered: bool,
    pub drag_over: bool,
    pub dragging_item_count: usize,
    pub scroll_y: f32,
    pub filter_text: &'a str,
    pub visually_rolled: bool,
    pub peek_active: bool,
}

/// Per-Pane hardware DirectComposition + Direct2D device context with true per-pixel alpha glass.
pub struct PaneRenderer {
    target: Option<ID2D1DeviceContext>,
    swap_chain: Option<IDXGISwapChain1>,
    dcomp_target: Option<IDCompositionTarget>,
    dcomp_visual: Option<IDCompositionVisual>,
    brush: Option<ID2D1SolidColorBrush>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    width: u32,
    height: u32,
}

impl PaneRenderer {
    pub fn new() -> Self {
        Self {
            target: None,
            swap_chain: None,
            dcomp_target: None,
            dcomp_visual: None,
            brush: None,
            bitmaps: HashMap::new(),
            width: 1,
            height: 1,
        }
    }

    pub fn discard_resources(&mut self) {
        if let Some(ref dc) = self.target {
            unsafe { dc.SetTarget(None) };
        }
        self.bitmaps.clear();
        self.brush = None;
        self.dcomp_visual = None;
        self.dcomp_target = None;
        self.swap_chain = None;
        self.target = None;
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let new_w = width.max(1);
        let new_h = height.max(1);
        if self.width == new_w && self.height == new_h {
            return;
        }
        self.width = new_w;
        self.height = new_h;
        if let (Some(ref dc), Some(ref sc)) = (&self.target, &self.swap_chain) {
            unsafe {
                dc.SetTarget(None);
                if sc
                    .ResizeBuffers(
                        0,
                        self.width,
                        self.height,
                        DXGI_FORMAT_UNKNOWN,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )
                    .is_ok()
                {
                    if let Ok(bmp) = create_swapchain_target_bitmap(dc, sc) {
                        dc.SetTarget(&bmp);
                    }
                } else {
                    self.discard_resources();
                }
            }
        }
    }

    pub fn ensure_target(&mut self, gfx: &GraphicsContext, hwnd: HWND) -> Result<()> {
        if self.target.is_none() {
            unsafe {
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: self.width.max(1),
                    Height: self.height.max(1),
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
                let sc = gfx.dxgi_factory.CreateSwapChainForComposition(
                    &gfx.dxgi_device,
                    &desc,
                    None,
                )?;
                let dc = gfx
                    .d2d_device
                    .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
                dc.SetDpi(96.0, 96.0);
                let target_bmp = create_swapchain_target_bitmap(&dc, &sc)?;
                dc.SetTarget(&target_bmp);

                let dcomp_target = gfx.dcomp_device.CreateTargetForHwnd(hwnd, true)?;
                let dcomp_visual = gfx.dcomp_device.CreateVisual()?;
                dcomp_visual.SetContent(&sc)?;
                dcomp_target.SetRoot(&dcomp_visual)?;
                gfx.dcomp_device.Commit()?;

                let brush = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;
                self.target = Some(dc);
                self.swap_chain = Some(sc);
                self.dcomp_target = Some(dcomp_target);
                self.dcomp_visual = Some(dcomp_visual);
                self.brush = Some(brush);
            }
        }
        Ok(())
    }

    pub fn render(
        &mut self,
        gfx: &GraphicsContext,
        hwnd: HWND,
        state: &PaneRenderState<'_>,
        icon_cache: &RefCell<IconCache>,
    ) -> Result<()> {
        self.ensure_target(gfx, hwnd)?;

        // Apply active-tab format/folder/keyword filter + inline type-to-filter BEFORE COM icon extraction
        let active_items = state.pane.active_items();
        let active_filter = state.pane.active_filter();
        let q_lower = state.filter_text.to_ascii_lowercase();
        let filtered: Vec<crate::model::PaneItem> = active_items
            .iter()
            .filter(|item| active_filter.matches_item(item))
            .filter(|item| {
                q_lower.is_empty() || item.display_name.to_ascii_lowercase().contains(&q_lower)
            })
            .cloned()
            .collect();

        // Prune stale Direct2D bitmaps across all tabs so VRAM/RAM stays minimal when items are removed.
        let active_keys: HashSet<String> = state
            .pane
            .all_items()
            .map(|i| i.path.to_ascii_lowercase())
            .collect();
        self.bitmaps.retain(|k, _| active_keys.contains(k));

        // Chameleon idle fade + per-Pane custom opacity override
        let base_opacity = state
            .pane
            .custom_opacity
            .unwrap_or(state.appearance.opacity);
        let effective_opacity = if state.appearance.chameleon_idle_fade
            && !state.pane_hovered
            && !state.peek_active
            && !state.drag_over
            && state.dragging_item_count == 0
        {
            base_opacity.min(0.22)
        } else {
            base_opacity
        };
        let show_header = !state.pane.auto_hide_titlebar
            || state.pane_hovered
            || state.peek_active
            || state.pane.rolled_up
            || state.dragging_item_count > 0;

        let palette = resolve_palette(
            state.appearance.theme,
            effective_opacity,
            state.pane.accent,
        );
        let w = self.width as f32;
        let h = self.height as f32;
        let metrics = PaneLayoutMetrics::compute(
            w,
            h,
            filtered.len(),
            state.appearance,
            state.pane.has_tabs(),
            show_header,
        );

        // Preload visible icons into Direct2D bitmaps before BeginDraw.
        // Never hold `icon_cache.borrow_mut()` across COM shell extraction (STA COM can re-enter WM_PAINT).
        if state.pane.kind == PaneKind::DesktopPin {
            if let Some(item) = state.pane.items.first() {
                let key = item.path.to_ascii_lowercase();
                if !self.bitmaps.contains_key(&key) {
                    let cached = icon_cache
                        .try_borrow_mut()
                        .ok()
                        .and_then(|mut c| c.get_cached(&item.path));
                    let data = match cached {
                        Some(d) => Some(d),
                        None => {
                            let extracted =
                                extract_shell_icon_bgra(&item.path, ICON_PIXEL_SIZE).map(Arc::new);
                            if let Some(ref arc) = extracted {
                                if let Ok(mut c) = icon_cache.try_borrow_mut() {
                                    c.insert(&item.path, Arc::clone(arc));
                                }
                            }
                            extracted
                        }
                    };
                    if let (Some(ref rt), Some(d)) = (&self.target, data) {
                        if let Some(bmp) = create_d2d_bitmap(rt, &d) {
                            self.bitmaps.insert(key, bmp);
                        }
                    }
                }
            }
        } else if !state.visually_rolled && h > HEADER_HEIGHT_DIP + 16.0 {
            let mut missing_paths: Vec<(String, String)> = Vec::new();
            for (vis_idx, item) in filtered.iter().enumerate() {
                let r = metrics.item_rect(vis_idx, state.scroll_y);
                if r.bottom < HEADER_HEIGHT_DIP || r.top > h {
                    continue;
                }
                let key = item.path.to_ascii_lowercase();
                if !self.bitmaps.contains_key(&key) {
                    missing_paths.push((key, item.path.clone()));
                }
            }

            if !missing_paths.is_empty() {
                let mut ready: Vec<(String, Arc<IconBitmapData>)> = Vec::new();
                for (key, path) in missing_paths {
                    let cached = icon_cache
                        .try_borrow_mut()
                        .ok()
                        .and_then(|mut c| c.get_cached(&path));
                    let data = match cached {
                        Some(d) => Some(d),
                        None => {
                            let extracted = extract_shell_icon_bgra(&path, ICON_PIXEL_SIZE).map(Arc::new);
                            if let Some(ref arc) = extracted {
                                if let Ok(mut c) = icon_cache.try_borrow_mut() {
                                    c.insert(&path, Arc::clone(arc));
                                }
                            }
                            extracted
                        }
                    };
                    if let Some(d) = data {
                        ready.push((key, d));
                    }
                }
                if let Some(ref rt) = self.target {
                    for (key, data) in ready {
                        if let std::collections::hash_map::Entry::Vacant(e) =
                            self.bitmaps.entry(key)
                        {
                            if let Some(bmp) = create_d2d_bitmap(rt, &data) {
                                e.insert(bmp);
                            }
                        }
                    }
                }
            }
        }

        let Some(ref rt) = self.target else {
            return Ok(());
        };
        let Some(ref brush) = self.brush else {
            return Ok(());
        };

        unsafe {
            rt.BeginDraw();

            if state.pane.kind == PaneKind::DesktopPin {
                // 100% transparent frameless desktop icon surface — zero box or header bar.
                rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
                if let Some(item) = state.pane.items.first() {
                    if state.hovered_item.is_some() || state.peek_active {
                        let card = rect_f(3.0, 3.0, (w - 3.0).max(4.0), (h - 3.0).max(4.0));
                        brush.SetColor(&rgba(0.08, 0.10, 0.14, 0.42));
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: card,
                                radiusX: 10.0,
                                radiusY: 10.0,
                            },
                            brush,
                        );
                        brush.SetColor(&rgba(1.0, 1.0, 1.0, 0.24));
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: card,
                                radiusX: 10.0,
                                radiusY: 10.0,
                            },
                            brush,
                            1.0,
                            None,
                        );
                    }
                    let icon_sz = 44.0f32;
                    let icon_left = ((w - icon_sz) * 0.5).max(4.0);
                    let icon_top = 10.0f32;
                    let icon_rect = rect_f(icon_left, icon_top, icon_left + icon_sz, icon_top + icon_sz);
                    let key = item.path.to_ascii_lowercase();
                    if let Some(bmp) = self.bitmaps.get(&key) {
                        ID2D1RenderTarget::DrawBitmap(
                            rt,
                            bmp,
                            Some(&icon_rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    // High-contrast label with soft dark drop shadow for legibility on any wallpaper
                    let label_rect = rect_f(4.0, icon_top + icon_sz + 4.0, (w - 4.0).max(8.0), (h - 4.0).max(16.0));
                    let shadow_rect = rect_f(
                        label_rect.left + 1.0,
                        label_rect.top + 1.0,
                        label_rect.right + 1.0,
                        label_rect.bottom + 1.0,
                    );
                    draw_text(
                        rt,
                        &item.display_name,
                        &gfx.fmt_item,
                        &shadow_rect,
                        brush,
                        rgba(0.0, 0.0, 0.0, 0.82),
                    );
                    draw_text(
                        rt,
                        &item.display_name,
                        &gfx.fmt_item,
                        &label_rect,
                        brush,
                        rgba(0.98, 0.99, 1.0, 0.98),
                    );
                }

                let hr = rt.EndDraw(None, None);
                if let Err(e) = hr {
                    if e.code() == D2DERR_RECREATE_TARGET {
                        self.discard_resources();
                    } else {
                        return Err(e.into());
                    }
                } else if let Some(ref sc) = self.swap_chain {
                    let _ = sc.Present(0, DXGI_PRESENT(0));
                }
                return Ok(());
            }

            rt.Clear(Some(&palette.surface_bg));

            let (ar, ag, ab) = state.pane.accent.rgb();

            if show_header {
                // Header translucent band
                let header_rect = rect_f(0.0, 0.0, w, HEADER_HEIGHT_DIP.min(h));
                brush.SetColor(&palette.header_bg);
                rt.FillRectangle(&header_rect, brush);

                // Hairline divider beneath header when expanded
                if h > HEADER_HEIGHT_DIP + 6.0 {
                    brush.SetColor(&palette.border_subtle);
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: 10.0,
                            y: HEADER_HEIGHT_DIP,
                        },
                        D2D_POINT_2F {
                            x: (w - 10.0).max(10.0),
                            y: HEADER_HEIGHT_DIP,
                        },
                        brush,
                        1.0,
                        None,
                    );
                }

                // Subtle architectural accent dot on the left of the title
                let dot_color = rgba(ar, ag, ab, 0.95);
                brush.SetColor(&dot_color);
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: 16.0,
                            y: HEADER_HEIGHT_DIP * 0.5,
                        },
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    brush,
                );

                // Title text (active tab title, plus Portal/Lock/Drag indicators)
                let mut title_str = if state.dragging_item_count > 0 {
                    format!("Drop {} item(s) onto a Pane or Desktop", state.dragging_item_count)
                } else {
                    let mut s = state.pane.active_title().to_string();
                    if state.pane.active_kind() == PaneKind::FolderPortal {
                        s.push_str("  •  Portal");
                    }
                    if state.pane.locked {
                        s.push_str("  [Locked]");
                    }
                    s
                };
                if title_str.len() > 64 {
                    title_str.truncate(64);
                }
                let filter_badge = active_filter.badge_label();
                let sel_count = state.selected_paths.len();
                let count_pill_w = if state.appearance.show_item_counts && w > 190.0 {
                    if sel_count > 1 { 46.0 } else { 28.0 }
                } else {
                    0.0
                };
                let filter_pill_w = if filter_badge.is_some() && w > 240.0 {
                    58.0
                } else {
                    0.0
                };
                let pills_total_w =
                    count_pill_w + if filter_pill_w > 0.0 { filter_pill_w + 6.0 } else { 0.0 };
                let title_right = (w - 92.0 - pills_total_w).max(48.0);
                let title_rect = rect_f(28.0, 0.0, title_right, HEADER_HEIGHT_DIP);
                draw_text(
                    rt,
                    &title_str,
                    &gfx.fmt_title,
                    &title_rect,
                    brush,
                    palette.text_primary,
                );

                // Format filter pill (left of item count pill)
                if let Some(ref badge) = filter_badge {
                    if filter_pill_w > 0.0 {
                        let right_edge =
                            w - 88.0 - if count_pill_w > 0.0 { count_pill_w + 6.0 } else { 0.0 };
                        let badge_rect = rect_f(
                            right_edge - filter_pill_w,
                            9.0,
                            right_edge,
                            HEADER_HEIGHT_DIP - 9.0,
                        );
                        brush.SetColor(&rgba(ar, ag, ab, 0.24));
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: badge_rect,
                                radiusX: 9.0,
                                radiusY: 9.0,
                            },
                            brush,
                        );
                        brush.SetColor(&rgba(ar, ag, ab, 0.55));
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: badge_rect,
                                radiusX: 9.0,
                                radiusY: 9.0,
                            },
                            brush,
                            0.9,
                            None,
                        );
                        draw_text(
                            rt,
                            badge,
                            &gfx.fmt_badge,
                            &badge_rect,
                            brush,
                            palette.text_primary,
                        );
                    }
                }

                // Item count (or active multi-selection count) pill
                if count_pill_w > 0.0 {
                    let count_text = if sel_count > 1 {
                        format!("{sel_count} sel")
                    } else {
                        format!("{}", filtered.len())
                    };
                    let pill_rect =
                        rect_f(w - 88.0 - count_pill_w, 9.0, w - 88.0, HEADER_HEIGHT_DIP - 9.0);
                    brush.SetColor(if sel_count > 1 {
                        &rgba(ar, ag, ab, 0.28)
                    } else {
                        &palette.pill_bg
                    });
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: pill_rect,
                            radiusX: 9.0,
                            radiusY: 9.0,
                        },
                        brush,
                    );
                    draw_text(
                        rt,
                        &count_text,
                        &gfx.fmt_badge,
                        &pill_rect,
                        brush,
                        if sel_count > 1 {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        },
                    );
                }

                // Quiet crisp vector header buttons (Roll-up chevron, + Add, ⋯ Menu)
                let chrome_alpha =
                    if state.header_hovered || state.hovered_header_btn != HeaderButton::None {
                        0.94
                    } else {
                        0.56
                    };
                draw_header_vector_btn(
                    rt,
                    brush,
                    metrics.btn_rollup,
                    if state.pane.rolled_up {
                        HeaderIcon::ChevronRight
                    } else {
                        HeaderIcon::ChevronDown
                    },
                    state.hovered_header_btn == HeaderButton::RollUp,
                    &palette,
                    chrome_alpha,
                );
                draw_header_vector_btn(
                    rt,
                    brush,
                    metrics.btn_add,
                    HeaderIcon::Plus,
                    state.hovered_header_btn == HeaderButton::AddItem,
                    &palette,
                    chrome_alpha,
                );
                draw_header_vector_btn(
                    rt,
                    brush,
                    metrics.btn_menu,
                    HeaderIcon::Dots,
                    state.hovered_header_btn == HeaderButton::Menu,
                    &palette,
                    chrome_alpha,
                );
            }

            // Tab Strip (rendered cleanly when Pane has 2+ tabs and isn't rolled up)
            let top_chrome = metrics.header_h + metrics.tab_strip_h;
            if state.pane.has_tabs() && !state.visually_rolled && h > top_chrome + 8.0 {
                let tab_count = state.pane.tab_count();
                for t_idx in 0..tab_count {
                    let tr = metrics.tab_rect(t_idx, tab_count, w);
                    let is_active = t_idx == state.pane.active_tab;
                    let rr = D2D1_ROUNDED_RECT {
                        rect: tr,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    brush.SetColor(if is_active {
                        &rgba(ar, ag, ab, 0.28)
                    } else {
                        &palette.pill_bg
                    });
                    rt.FillRoundedRectangle(&rr, brush);
                    if is_active {
                        brush.SetColor(&rgba(ar, ag, ab, 0.72));
                        rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
                    }
                    draw_text(
                        rt,
                        state.pane.tab_title(t_idx),
                        &gfx.fmt_badge,
                        &tr,
                        brush,
                        if is_active {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        },
                    );
                }
            }

            // Inline type-to-filter chip if active
            if !state.filter_text.is_empty() && h > top_chrome + 24.0 {
                let chip = rect_f(12.0, top_chrome + 4.0, (w - 12.0).max(60.0), top_chrome + 24.0);
                brush.SetColor(&rgba(ar, ag, ab, 0.22));
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chip,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    },
                    brush,
                );
                let label = format!("Filter: {}   (Esc to clear)", state.filter_text);
                draw_text(rt, &label, &gfx.fmt_badge, &chip, brush, palette.text_primary);
            }

            // Body content (clipped below header & tab strip)
            if !state.visually_rolled && h > top_chrome + 16.0 {
                let clip_top = if state.filter_text.is_empty() {
                    top_chrome + 2.0
                } else {
                    top_chrome + 26.0
                };
                let body_clip = rect_f(0.0, clip_top, w, h);
                rt.PushAxisAlignedClip(
                    &body_clip,
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );

                if filtered.is_empty() {
                    let empty_msg = if !state.filter_text.is_empty() {
                        "No matching items"
                    } else if active_filter.is_active() {
                        "No matching file types yet — right-click header to edit filter"
                    } else if state.pane.active_kind() == PaneKind::FolderPortal {
                        "Folder is empty — drop files here"
                    } else {
                        "Drop files, folders, or shortcuts here"
                    };
                    let empty_box = rect_f(18.0, clip_top + 12.0, (w - 18.0).max(40.0), (h - 14.0).max(clip_top + 40.0));
                    brush.SetColor(&palette.border_subtle);
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: empty_box,
                            radiusX: 10.0,
                            radiusY: 10.0,
                        },
                        brush,
                        1.0,
                        None,
                    );
                    draw_text(
                        rt,
                        empty_msg,
                        &gfx.fmt_empty,
                        &empty_box,
                        brush,
                        palette.text_secondary,
                    );
                } else {
                    for (vis_idx, item) in filtered.iter().enumerate() {
                        let cell = metrics.item_rect(vis_idx, state.scroll_y);
                        if cell.bottom < clip_top || cell.top > h {
                            continue;
                        }

                        let key_lower = item.path.to_ascii_lowercase();
                        let is_selected = state.selected_paths.contains(&key_lower);
                        if is_selected {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: cell,
                                radiusX: 8.0,
                                radiusY: 8.0,
                            };
                            brush.SetColor(&rgba(ar, ag, ab, 0.25));
                            rt.FillRoundedRectangle(&rr, brush);
                            brush.SetColor(&rgba(ar, ag, ab, 0.85));
                            rt.DrawRoundedRectangle(&rr, brush, 1.35, None);
                        } else if state.hovered_item == Some(vis_idx) {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: cell,
                                radiusX: 8.0,
                                radiusY: 8.0,
                            };
                            brush.SetColor(&palette.item_hover_bg);
                            rt.FillRoundedRectangle(&rr, brush);
                            brush.SetColor(&palette.item_hover_border);
                            rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
                        }

                        // Draw icon centered in upper portion of cell
                        let icon_x = cell.left + ((cell.right - cell.left) - metrics.icon_sz) * 0.5;
                        let icon_y = cell.top + 6.0;
                        let icon_rect = rect_f(
                            icon_x,
                            icon_y,
                            icon_x + metrics.icon_sz,
                            icon_y + metrics.icon_sz,
                        );
                        let key = item.path.to_ascii_lowercase();
                        if let Some(bmp) = self.bitmaps.get(&key) {
                            ID2D1RenderTarget::DrawBitmap(
                                rt,
                                bmp,
                                Some(&icon_rect),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        } else {
                            // Clean vector fallback icon tile (never blank!)
                            brush.SetColor(&rgba(ar, ag, ab, 0.28));
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: icon_rect,
                                    radiusX: 8.0,
                                    radiusY: 8.0,
                                },
                                brush,
                            );
                            let glyph = if item.is_dir { "DIR" } else { "FILE" };
                            draw_text(
                                rt,
                                glyph,
                                &gfx.fmt_badge,
                                &icon_rect,
                                brush,
                                palette.text_primary,
                            );
                        }

                        // Label with soft contrast shadow for readability over any wallpaper
                        let label_rect = rect_f(
                            cell.left + 3.0,
                            icon_rect.bottom + 4.0,
                            cell.right - 3.0,
                            cell.bottom - 2.0,
                        );
                        if palette.is_dark {
                            let shadow_rect = rect_f(
                                label_rect.left,
                                label_rect.top + 1.0,
                                label_rect.right,
                                label_rect.bottom + 1.0,
                            );
                            draw_text(
                                rt,
                                &item.display_name,
                                &gfx.fmt_item,
                                &shadow_rect,
                                brush,
                                palette.text_shadow,
                            );
                        }
                        draw_text(
                            rt,
                            &item.display_name,
                            &gfx.fmt_item,
                            &label_rect,
                            brush,
                            palette.text_primary,
                        );
                    }
                }

                // Subtle thin scrollbar thumb if scrollable
                if metrics.max_scroll > 1.0 {
                    let track_top = clip_top + 6.0;
                    let track_h = (h - track_top - 8.0).max(20.0);
                    let ratio = (track_h / metrics.content_height).clamp(0.16, 0.85);
                    let thumb_h = (track_h * ratio).max(24.0);
                    let progress = (state.scroll_y / metrics.max_scroll).clamp(0.0, 1.0);
                    let thumb_y = track_top + (track_h - thumb_h) * progress;
                    let thumb_rect = rect_f(w - 6.5, thumb_y, w - 2.5, thumb_y + thumb_h);
                    brush.SetColor(&palette.scrollbar_thumb);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: thumb_rect,
                            radiusX: 2.0,
                            radiusY: 2.0,
                        },
                        brush,
                    );
                }

                // Explorer-style translucent rubber-band marquee selection rectangle
                if let Some(mr) = state.marquee_rect {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: mr,
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    brush.SetColor(&rgba(ar, ag, ab, 0.18));
                    rt.FillRoundedRectangle(&rr, brush);
                    brush.SetColor(&rgba(ar, ag, ab, 0.85));
                    rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
                }

                rt.PopAxisAlignedClip();
            }

            // Active drag-over or Peek luminous accent border ring
            if state.drag_over || state.peek_active {
                brush.SetColor(&palette.drop_ring);
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect_f(1.5, 1.5, (w - 1.5).max(2.0), (h - 1.5).max(2.0)),
                        radiusX: 8.0,
                        radiusY: 8.0,
                    },
                    brush,
                    if state.drag_over { 2.0 } else { 1.25 },
                    None,
                );
            }

            let hr = rt.EndDraw(None, None);
            if let Err(e) = hr {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.discard_resources();
                } else {
                    return Err(e.into());
                }
            } else if let Some(ref sc) = self.swap_chain {
                let _ = sc.Present(0, DXGI_PRESENT(0));
            }
        }
        Ok(())
    }
}

unsafe fn create_swapchain_target_bitmap(
    dc: &ID2D1DeviceContext,
    sc: &IDXGISwapChain1,
) -> Result<ID2D1Bitmap1> {
    let surface: IDXGISurface = sc.GetBuffer(0)?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let bmp = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
    Ok(bmp)
}

#[derive(Clone, Copy)]
enum HeaderIcon {
    ChevronDown,
    ChevronRight,
    Plus,
    Dots,
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_header_vector_btn(
    rt: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: D2D_RECT_F,
    icon: HeaderIcon,
    hovered: bool,
    palette: &ThemePalette,
    alpha_scale: f32,
) {
    if hovered {
        brush.SetColor(&palette.item_hover_bg);
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect,
                radiusX: 6.0,
                radiusY: 6.0,
            },
            brush,
        );
    }
    let mut color = palette.text_primary;
    color.a *= alpha_scale;
    brush.SetColor(&color);

    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;

    match icon {
        HeaderIcon::ChevronDown => {
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 4.0, y: cy - 1.8 },
                D2D_POINT_2F { x: cx, y: cy + 2.2 },
                brush,
                1.45,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx, y: cy + 2.2 },
                D2D_POINT_2F { x: cx + 4.0, y: cy - 1.8 },
                brush,
                1.45,
                None,
            );
        }
        HeaderIcon::ChevronRight => {
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 1.8, y: cy - 4.0 },
                D2D_POINT_2F { x: cx + 2.2, y: cy },
                brush,
                1.45,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + 2.2, y: cy },
                D2D_POINT_2F { x: cx - 1.8, y: cy + 4.0 },
                brush,
                1.45,
                None,
            );
        }
        HeaderIcon::Plus => {
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 4.5, y: cy },
                D2D_POINT_2F { x: cx + 4.5, y: cy },
                brush,
                1.45,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx, y: cy - 4.5 },
                D2D_POINT_2F { x: cx, y: cy + 4.5 },
                brush,
                1.45,
                None,
            );
        }
        HeaderIcon::Dots => {
            for dx in [-4.5f32, 0.0, 4.5] {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx + dx, y: cy },
                        radiusX: 1.25,
                        radiusY: 1.25,
                    },
                    brush,
                );
            }
        }
    }
}

pub unsafe fn draw_text(
    rt: &ID2D1RenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
    color: D2D1_COLOR_F,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    brush.SetColor(&color);
    rt.DrawText(
        &wide,
        fmt,
        rect,
        brush,
        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
    );
}

fn create_d2d_bitmap(rt: &ID2D1RenderTarget, data: &IconBitmapData) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: data.width,
                height: data.height,
            },
            Some(data.bgra.as_ptr() as *const _),
            data.width * 4,
            &props,
        )
        .ok()
    }
}

#[inline]
pub const fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[inline]
pub fn point_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
pub fn rects_intersect(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}
