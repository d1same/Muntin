//! Native Win32 glass Pane window:
//! - Frameless hardware-rounded DWM Acrylic/Mica window (`WS_POPUP | WS_EX_TOOLWINDOW`)
//! - Desktop-layer Z-order pinning (`HWND_BOTTOM`) + Instant Peek elevation (`HWND_TOPMOST`)
//! - Smooth cubic ease-out Roll-Up / Hover-Unfurl animation (0% CPU when idle!)
//! - Magnetic snap-to-grid & sibling alignment on move/resize
//! - Drag-and-Drop (`WM_DROPFILES`), scrolling, inline type-to-filter, and native context menus

use crate::desktop::to_wide;
use crate::error::Result;
use crate::icon_cache::IconCache;
use crate::model::{
    AccentTint, AppearanceSettings, FormatPreset, PaneKind, PaneModel, SortOrder,
    DESKTOP_PIN_HEIGHT, DESKTOP_PIN_WIDTH, HEADER_HEIGHT_DIP, MAX_PANE_HEIGHT, MAX_PANE_WIDTH,
    MAX_TABS_PER_PANE, MIN_PANE_HEIGHT, MIN_PANE_WIDTH, NEW_ITEMS_PANE_TITLE,
    RECYCLE_BIN_VIRTUAL_PATH,
};
use crate::renderer::{
    rect_f, rects_intersect, GraphicsContext, HeaderButton, PaneLayoutMetrics, PaneRenderState,
    PaneRenderer,
};
use crate::rules::is_safe_user_path;
use crate::theme::{apply_desktop_pin_dwm_chrome, apply_pane_dwm_chrome, resolve_palette};
use crate::win_raii::OwnedHmenu;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Once;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
const WM_NCMOUSELEAVE: u32 = 0x02A2;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT,
    TRACKMOUSEEVENT, VK_CONTROL, VK_DELETE, VK_F2, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, RegisterClassExW,
    SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu,
    CS_DBLCLKS, GWLP_USERDATA, HMENU, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
    HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_BOTTOM, HWND_TOPMOST, IDC_ARROW,
    IDC_SIZEALL, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MINMAXINFO, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
    WINDOWPOS, WM_CAPTURECHANGED, WM_CHAR, WM_CONTEXTMENU, WM_DESTROY, WM_DROPFILES, WM_ERASEBKGND,
    WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCMOUSEMOVE, WM_PAINT,
    WM_RBUTTONUP, WM_SIZE,
    WM_SYSCOMMAND, WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_ACCEPTFILES, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};

const PANE_CLASS_NAME: &str = "MuntinGlassPaneWindow";
const ANIM_TIMER_ID: usize = 101;
const ANIM_INTERVAL_MS: u32 = 12; // ~83Hz smooth animation while moving, killed immediately at rest

// Context menu command IDs
const CMD_OPEN_ITEM: u32 = 1001;
const CMD_REVEAL_ITEM: u32 = 1002;
const CMD_PIN_ITEM: u32 = 1003;
const CMD_REMOVE_ITEM: u32 = 1004;
const CMD_PROPS_ITEM: u32 = 1005;
const CMD_PLACE_ON_DESKTOP: u32 = 1006;
const CMD_RETURN_TO_PANE: u32 = 1007;
const CMD_RECYCLE_ITEM: u32 = 1008;
const CMD_EMPTY_RECYCLE_BIN: u32 = 1009;
const CMD_CLEAR_SELECTION: u32 = 1010;
const CMD_COPY_ITEMS: u32 = 1011;
const CMD_RENAME_FILE: u32 = 1012;

const CMD_TOGGLE_ROLLUP: u32 = 2001;
const CMD_TOGGLE_LOCK: u32 = 2002;
const CMD_ADD_FILES: u32 = 2003;
const CMD_SORT_KIND: u32 = 2004;
const CMD_SORT_NAME: u32 = 2005;
const CMD_SORT_MANUAL: u32 = 2006;
const CMD_SORT_EXT: u32 = 2010;
const CMD_SORT_DATE: u32 = 2011;
const CMD_OPEN_PORTAL_DIR: u32 = 2007;
const CMD_DELETE_PANE: u32 = 2008;
const CMD_EDIT_PANE: u32 = 2009;
const CMD_TOGGLE_AUTO_COLLECT: u32 = 2012;
const CMD_TOGGLE_AUTOHIDE_TITLE: u32 = 2013;
const CMD_ADD_TAB_VIRTUAL: u32 = 2014;
const CMD_ADD_TAB_PORTAL: u32 = 2015;
const CMD_CLOSE_ACTIVE_TAB: u32 = 2016;
const CMD_OPACITY_DEFAULT: u32 = 2020;
const CMD_OPACITY_20: u32 = 2021;
const CMD_OPACITY_45: u32 = 2022;
const CMD_OPACITY_70: u32 = 2023;
const CMD_OPACITY_90: u32 = 2024;
const CMD_ACCENT_BASE: u32 = 2100;
const CMD_FORMAT_PRESET_BASE: u32 = 2200;
const CMD_MOVE_TO_PANE_BASE: u32 = 2300;
const CMD_MERGE_PANE_TAB_BASE: u32 = 2400;

#[derive(Debug, Clone)]
pub enum PaneAction {
    OpenItem { path: String },
    RevealItem { path: String },
    ShowProperties { path: String },
    TogglePinItem { pane_id: String, path: String },
    PlaceOnDesktop { pane_id: String, path: String },
    ReturnPinToPane { pane_id: String },
    RecycleItems { pane_id: String, paths: Vec<String> },
    EmptyRecycleBin,
    RemoveItem { pane_id: String, path: String },
    RemoveItems { pane_id: String, paths: Vec<String> },
    MoveItemsToPane {
        src_pane_id: String,
        dst_pane_id: String,
        paths: Vec<String>,
    },
    ItemsDraggedToScreen {
        src_pane_id: String,
        paths: Vec<String>,
        screen_x: i32,
        screen_y: i32,
    },
    CopyItems { paths: Vec<String> },
    RenameFileOnDisk { path: String },
    SelectTab { pane_id: String, tab_idx: usize },
    AddVirtualTab { pane_id: String },
    AddPortalTab { pane_id: String },
    MergePaneAsTab { dst_pane_id: String, src_pane_id: String },
    CloseActiveTab { pane_id: String },
    SetCustomOpacity { pane_id: String, opacity: Option<f32> },
    ToggleAutoHideTitlebar { pane_id: String },
    FilesDropped { pane_id: String, paths: Vec<String> },
    MovedOrResized {
        pane_id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    ToggleRollUp { pane_id: String },
    ToggleLock { pane_id: String },
    SetAccent { pane_id: String, accent: AccentTint },
    SetSortOrder { pane_id: String, order: SortOrder },
    ApplyFormatPreset { pane_id: String, preset: FormatPreset },
    ToggleAutoCollect { pane_id: String },
    EditPaneRules { pane_id: String },
    RequestAddFiles { pane_id: String },
    OpenPortalFolder { pane_id: String },
    DeletePane { pane_id: String },
}

pub type SnapBoundsFn = Rc<dyn Fn(&str, i32, i32, i32, i32) -> (i32, i32)>;
/// Shared live snapshot of `(pane_id, title)` for all `VirtualGroup` Panes (used for Move-to-Pane submenus).
pub type PaneListRef = Rc<RefCell<Vec<(String, String)>>>;

struct AnimState {
    start_h: f32,
    target_h: f32,
    started: Instant,
    duration_sec: f32,
}

struct PaneWindowInner {
    hwnd: HWND,
    model: PaneModel,
    appearance: AppearanceSettings,
    renderer: PaneRenderer,
    gfx: Rc<GraphicsContext>,
    icon_cache: Rc<RefCell<IconCache>>,
    on_action: Rc<RefCell<Vec<PaneAction>>>,
    snap_fn: SnapBoundsFn,
    pane_list: PaneListRef,
    hovered_item: Option<usize>,
    selected_paths: HashSet<String>,
    selection_anchor: Option<usize>,
    marquee_origin: Option<(f32, f32)>,
    marquee_current: Option<(f32, f32)>,
    marquee_active: bool,
    marquee_base_selection: HashSet<String>,
    item_drag_origin: Option<(f32, f32)>,
    item_drag_active: bool,
    item_drag_paths: Vec<String>,
    hovered_header_btn: HeaderButton,
    header_hovered: bool,
    pane_hovered: bool,
    mouse_tracking: bool,
    hover_unfurled: bool,
    drag_over: bool,
    scroll_y: f32,
    filter_text: String,
    peek_active: bool,
    painting: bool,
    pin_drag_origin: Option<(i32, i32)>,
    anim: Option<AnimState>,
}

pub struct PaneWindow {
    hwnd: HWND,
    inner_ptr: *mut PaneWindowInner,
}

impl PaneWindow {
    pub fn register_class() -> Result<()> {
        static REGISTER_ONCE: Once = Once::new();
        let mut init_err: Option<windows::core::Error> = None;
        REGISTER_ONCE.call_once(|| {
            let class_w = to_wide(PANE_CLASS_NAME);
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(pane_wnd_proc),
                    hInstance: hinst,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: PCWSTR(class_w.as_ptr()),
                    ..Default::default()
                };
                if RegisterClassExW(&wc) == 0 {
                    init_err = Some(windows::core::Error::from_win32());
                }
            }
        });
        if let Some(e) = init_err {
            return Err(e.into());
        }
        Ok(())
    }

    pub fn create(
        model: PaneModel,
        appearance: AppearanceSettings,
        gfx: Rc<GraphicsContext>,
        icon_cache: Rc<RefCell<IconCache>>,
        action_queue: Rc<RefCell<Vec<PaneAction>>>,
        snap_fn: SnapBoundsFn,
        pane_list: PaneListRef,
    ) -> Result<Self> {
        Self::register_class()?;

        let initial_h = if model.rolled_up {
            HEADER_HEIGHT_DIP as i32
        } else {
            model.height
        };
        let class_w = to_wide(PANE_CLASS_NAME);
        let title_w = to_wide(&model.title);

        let inner = Box::new(PaneWindowInner {
            hwnd: HWND::default(),
            model: model.clone(),
            appearance: appearance.clone(),
            renderer: PaneRenderer::new(),
            gfx,
            icon_cache,
            on_action: action_queue,
            snap_fn,
            pane_list,
            hovered_item: None,
            selected_paths: HashSet::new(),
            selection_anchor: None,
            marquee_origin: None,
            marquee_current: None,
            marquee_active: false,
            marquee_base_selection: HashSet::new(),
            item_drag_origin: None,
            item_drag_active: false,
            item_drag_paths: Vec::new(),
            hovered_header_btn: HeaderButton::None,
            header_hovered: false,
            pane_hovered: false,
            mouse_tracking: false,
            hover_unfurled: false,
            drag_over: false,
            scroll_y: 0.0,
            filter_text: String::new(),
            peek_active: false,
            painting: false,
            pin_drag_origin: None,
            anim: None,
        });
        let inner_ptr = Box::into_raw(inner);

        let is_pin = model.kind == PaneKind::DesktopPin;
        let ex_style = if is_pin {
            WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP
        } else {
            WS_EX_TOOLWINDOW | WS_EX_ACCEPTFILES | WS_EX_NOREDIRECTIONBITMAP
        };
        let style = if is_pin {
            WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS
        } else {
            WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN | WS_CLIPSIBLINGS
        };

        let hwnd = unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            CreateWindowExW(
                ex_style,
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                style,
                model.x,
                model.y,
                model.width,
                initial_h,
                HWND::default(),
                HMENU::default(),
                hinst,
                None,
            )
        };

        let hwnd = match hwnd {
            Ok(h) => h,
            Err(e) => {
                unsafe {
                    drop(Box::from_raw(inner_ptr));
                }
                return Err(e.into());
            }
        };

        unsafe {
            (*inner_ptr).hwnd = hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, inner_ptr as isize);
            if !is_pin {
                DragAcceptFiles(hwnd, true);
                let palette = resolve_palette(appearance.theme, appearance.opacity, model.accent);
                apply_pane_dwm_chrome(hwnd, &palette);
            } else {
                apply_desktop_pin_dwm_chrome(hwnd);
            }
            (*inner_ptr)
                .renderer
                .resize(model.width.max(1) as u32, initial_h.max(1) as u32);
            let _ = SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                model.x,
                model.y,
                model.width,
                initial_h,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(hwnd, None, false);
        }

        Ok(Self { hwnd, inner_ptr })
    }

    pub fn pane_id(&self) -> String {
        unsafe { (*self.inner_ptr).model.id.clone() }
    }

    pub fn sync_model(&self, model: &PaneModel, appearance: &AppearanceSettings) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            let theme_changed = inner.appearance.theme != appearance.theme
                || (inner.appearance.opacity - appearance.opacity).abs() > 0.005
                || inner.model.accent != model.accent;
            let roll_changed = inner.model.rolled_up != model.rolled_up;
            let geom_changed = inner.model.x != model.x
                || inner.model.y != model.y
                || inner.model.width != model.width
                || inner.model.height != model.height;
            let tab_changed = inner.model.active_tab != model.active_tab;

            inner.model = model.clone();
            inner.appearance = appearance.clone();
            if tab_changed {
                inner.scroll_y = 0.0;
                inner.hovered_item = None;
                inner.selection_anchor = None;
            }
            let valid_keys: HashSet<String> = model
                .active_items()
                .iter()
                .map(|i| i.path.to_ascii_lowercase())
                .collect();
            inner.selected_paths.retain(|k| valid_keys.contains(k));

            if theme_changed && model.kind != PaneKind::DesktopPin {
                let palette = resolve_palette(appearance.theme, appearance.opacity, model.accent);
                apply_pane_dwm_chrome(self.hwnd, &palette);
            }

            if roll_changed {
                inner.hover_unfurled = false;
                let target_h = if model.rolled_up {
                    HEADER_HEIGHT_DIP
                } else {
                    model.height as f32
                };
                start_height_animation(inner, target_h);
            } else if geom_changed {
                let h = if model.rolled_up && !inner.hover_unfurled {
                    HEADER_HEIGHT_DIP as i32
                } else {
                    model.height
                };
                let z = if inner.peek_active {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                };
                let _ = SetWindowPos(self.hwnd, z, model.x, model.y, model.width, h, SWP_NOACTIVATE);
            }
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            if visible {
                let z = if inner.peek_active {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                };
                let _ = SetWindowPos(
                    self.hwnd,
                    z,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(self.hwnd, None, false);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                // Release GPU bitmaps while hidden to minimize memory footprint
                inner.renderer.discard_resources();
            }
        }
    }

    pub fn set_peek(&self, peek: bool) {
        unsafe {
            let inner = &mut *self.inner_ptr;
            inner.peek_active = peek;
            let z = if peek { HWND_TOPMOST } else { HWND_BOTTOM };
            let _ = SetWindowPos(
                self.hwnd,
                z,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn ensure_desktop_zorder(&self) {
        unsafe {
            let inner = &*self.inner_ptr;
            if !inner.peek_active {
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

impl Drop for PaneWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = KillTimer(self.hwnd, ANIM_TIMER_ID);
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

fn show_header_now(inner: &PaneWindowInner) -> bool {
    !inner.model.auto_hide_titlebar
        || inner.pane_hovered
        || inner.peek_active
        || inner.model.rolled_up
        || inner.item_drag_active
}

fn start_height_animation(inner: &mut PaneWindowInner, target_h: f32) {
    let mut rc = RECT::default();
    let cur_h = unsafe {
        if GetWindowRect(inner.hwnd, &mut rc).is_ok() {
            (rc.bottom - rc.top) as f32
        } else {
            inner.model.height as f32
        }
    };

    if !inner.appearance.smooth_animations || (cur_h - target_h).abs() < 2.0 {
        inner.anim = None;
        unsafe {
            let _ = KillTimer(inner.hwnd, ANIM_TIMER_ID);
            let _ = SetWindowPos(
                inner.hwnd,
                HWND::default(),
                0,
                0,
                inner.model.width,
                target_h.round() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        return;
    }

    inner.anim = Some(AnimState {
        start_h: cur_h,
        target_h,
        started: Instant::now(),
        duration_sec: 0.17,
    });
    unsafe {
        let _ = SetTimer(inner.hwnd, ANIM_TIMER_ID, ANIM_INTERVAL_MS, None);
    }
}

unsafe extern "system" fn pane_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PaneWindowInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;

    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),

        WM_GETMINMAXINFO => {
            if lparam.0 != 0
                && (lparam.0 as usize).is_multiple_of(std::mem::align_of::<MINMAXINFO>())
            {
                let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                if inner.model.kind == PaneKind::DesktopPin {
                    mmi.ptMinTrackSize.x = DESKTOP_PIN_WIDTH;
                    mmi.ptMinTrackSize.y = DESKTOP_PIN_HEIGHT;
                    mmi.ptMaxTrackSize.x = DESKTOP_PIN_WIDTH;
                    mmi.ptMaxTrackSize.y = DESKTOP_PIN_HEIGHT;
                } else {
                    mmi.ptMinTrackSize.x = MIN_PANE_WIDTH;
                    mmi.ptMinTrackSize.y = if inner.model.rolled_up {
                        HEADER_HEIGHT_DIP as i32
                    } else {
                        MIN_PANE_HEIGHT
                    };
                    mmi.ptMaxTrackSize.x = MAX_PANE_WIDTH;
                    mmi.ptMaxTrackSize.y = MAX_PANE_HEIGHT;
                }
            }
            LRESULT(0)
        }

        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0
                && (lparam.0 as usize).is_multiple_of(std::mem::align_of::<WINDOWPOS>())
            {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                if inner.peek_active {
                    wp.hwndInsertAfter = HWND_TOPMOST;
                } else {
                    wp.hwndInsertAfter = HWND_BOTTOM;
                }
            }
            LRESULT(0)
        }

        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            inner.renderer.resize(w, h);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }

        WM_NCHITTEST => {
            if inner.model.kind == PaneKind::DesktopPin {
                return LRESULT(HTCLIENT as isize);
            }
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let lx = sx - rc.left;
            let ly = sy - rc.top;
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;

            if !inner.model.locked {
                let border = 7;
                let left = lx < border;
                let right = lx >= w - border;
                let top = ly < border;
                let bottom = ly >= h - border && !inner.model.rolled_up;

                if top && left {
                    return LRESULT(HTTOPLEFT as isize);
                }
                if top && right {
                    return LRESULT(HTTOPRIGHT as isize);
                }
                if bottom && left {
                    return LRESULT(HTBOTTOMLEFT as isize);
                }
                if bottom && right {
                    return LRESULT(HTBOTTOMRIGHT as isize);
                }
                if left {
                    return LRESULT(HTLEFT as isize);
                }
                if right {
                    return LRESULT(HTRIGHT as isize);
                }
                if top {
                    return LRESULT(HTTOP as isize);
                }
                if bottom {
                    return LRESULT(HTBOTTOM as isize);
                }
            }

            // Header bar drags the Pane unless hovering one of the header buttons
            let show_hdr = show_header_now(inner);
            if show_hdr && (ly as f32) < HEADER_HEIGHT_DIP {
                let metrics = PaneLayoutMetrics::compute(
                    w as f32,
                    h as f32,
                    inner.model.active_items().len(),
                    &inner.appearance,
                    inner.model.has_tabs(),
                    show_hdr,
                );
                if metrics.hit_test_header_button(lx as f32, ly as f32) == HeaderButton::None
                    && !inner.model.locked
                {
                    return LRESULT(HTCAPTION as isize);
                }
            }

            LRESULT(HTCLIENT as isize)
        }

        WM_NCMOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            if !inner.pane_hovered || !inner.header_hovered {
                inner.pane_hovered = true;
                inner.header_hovered = true;
                let _ = InvalidateRect(hwnd, None, false);
            }
            if inner.model.rolled_up && inner.appearance.roll_up_on_hover && !inner.hover_unfurled {
                inner.hover_unfurled = true;
                start_height_animation(inner, inner.model.height as f32);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let (w, h) = if inner.model.kind == PaneKind::DesktopPin {
                    (DESKTOP_PIN_WIDTH, DESKTOP_PIN_HEIGHT)
                } else {
                    let pw = (rc.right - rc.left).clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH);
                    let ph = if inner.model.rolled_up && !inner.hover_unfurled {
                        inner.model.height
                    } else {
                        (rc.bottom - rc.top).clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT)
                    };
                    (pw, ph)
                };
                let (sx, sy) = (inner.snap_fn)(&inner.model.id, rc.left, rc.top, w, h);
                if sx != rc.left || sy != rc.top {
                    let cur_h = rc.bottom - rc.top;
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        sx,
                        sy,
                        w,
                        cur_h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                inner.model.x = sx;
                inner.model.y = sy;
                inner.model.width = w;
                inner.model.height = h;
                inner.on_action.borrow_mut().push(PaneAction::MovedOrResized {
                    pane_id: inner.model.id.clone(),
                    x: sx,
                    y: sy,
                    width: w,
                    height: h,
                });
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

            let mut need_repaint = false;
            if !inner.pane_hovered {
                inner.pane_hovered = true;
                need_repaint = true;
            }

            // Hover-unfurl when rolled up!
            if inner.model.rolled_up && inner.appearance.roll_up_on_hover && !inner.hover_unfurled {
                inner.hover_unfurled = true;
                start_height_animation(inner, inner.model.height as f32);
            }

            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

            if inner.model.kind == PaneKind::DesktopPin {
                if let Some((ox, oy)) = inner.pin_drag_origin {
                    let left_down = (wparam.0 & 1) != 0;
                    if left_down && ((x as i32 - ox).abs() > 5 || (y as i32 - oy).abs() > 5) {
                        inner.pin_drag_origin = None;
                        let _ = ReleaseCapture();
                        let _ = SendMessageW(
                            hwnd,
                            WM_NCLBUTTONDOWN,
                            WPARAM(HTCAPTION as usize),
                            LPARAM(0),
                        );
                        return LRESULT(0);
                    } else if !left_down {
                        inner.pin_drag_origin = None;
                    }
                }
                if inner.hovered_item != Some(0) || need_repaint {
                    inner.hovered_item = Some(0);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }

            // Cross-Pane / Desktop-Pin drag-to-move for selected item(s)
            if let Some((ox, oy)) = inner.item_drag_origin {
                let left_down = (wparam.0 & 1) != 0;
                if !left_down {
                    inner.item_drag_origin = None;
                    inner.item_drag_active = false;
                    inner.item_drag_paths.clear();
                    let _ = ReleaseCapture();
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                if !inner.item_drag_active && ((x - ox).abs() > 6.0 || (y - oy).abs() > 6.0) {
                    inner.item_drag_active = true;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                if inner.item_drag_active {
                    if let Ok(cur) = LoadCursorW(None, IDC_SIZEALL) {
                        SetCursor(cur);
                    }
                    return LRESULT(0);
                }
            }

            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let indices = filtered_indices(inner);
            let count = indices.len();
            let show_hdr = show_header_now(inner);
            let metrics = PaneLayoutMetrics::compute(
                cr.right as f32,
                cr.bottom as f32,
                count,
                &inner.appearance,
                inner.model.has_tabs(),
                show_hdr,
            );

            // Explorer-style rubber-band marquee drag-selection inside Pane/Portal body
            if let Some((ox, oy)) = inner.marquee_origin {
                let left_down = (wparam.0 & 1) != 0;
                if !left_down {
                    inner.marquee_origin = None;
                    inner.marquee_current = None;
                    inner.marquee_active = false;
                    inner.marquee_base_selection.clear();
                    let _ = ReleaseCapture();
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                if !inner.marquee_active && ((x - ox).abs() > 5.0 || (y - oy).abs() > 5.0) {
                    inner.marquee_active = true;
                }
                if inner.marquee_active {
                    let clip_top = if inner.filter_text.is_empty() {
                        metrics.grid_top - 4.0
                    } else {
                        metrics.grid_top + 20.0
                    };
                    let cx = x.clamp(0.0, (cr.right as f32).max(1.0));
                    let cy = y.clamp(clip_top, (cr.bottom as f32).max(clip_top + 1.0));
                    inner.marquee_current = Some((cx, cy));
                    let sel_rect = normalize_marquee_rect((ox, oy), (cx, cy));
                    inner.selected_paths = inner.marquee_base_selection.clone();
                    let active_items = inner.model.active_items();
                    for (vis_idx, &real_idx) in indices.iter().enumerate() {
                        let cell = metrics.item_rect(vis_idx, inner.scroll_y);
                        if rects_intersect(sel_rect, cell) {
                            if let Some(it) = active_items.get(real_idx) {
                                inner.selected_paths.insert(it.path.to_ascii_lowercase());
                            }
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
            }

            let new_header_hovered = show_hdr && y < HEADER_HEIGHT_DIP;
            let new_btn = metrics.hit_test_header_button(x, y);
            let new_item = if inner.model.rolled_up && !inner.hover_unfurled {
                None
            } else {
                metrics.hit_test_item(x, y, count, inner.scroll_y)
            };

            if need_repaint
                || new_header_hovered != inner.header_hovered
                || new_btn != inner.hovered_header_btn
                || new_item != inner.hovered_item
            {
                inner.header_hovered = new_header_hovered;
                inner.hovered_header_btn = new_btn;
                inner.hovered_item = new_item;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
            inner.mouse_tracking = false;
            inner.header_hovered = false;
            inner.hovered_header_btn = HeaderButton::None;
            inner.hovered_item = None;
            inner.pin_drag_origin = None;

            let mut pt = POINT::default();
            let mut rc = RECT::default();
            let inside = GetCursorPos(&mut pt).is_ok()
                && GetWindowRect(hwnd, &mut rc).is_ok()
                && pt.x >= rc.left
                && pt.x <= rc.right
                && pt.y >= rc.top
                && pt.y <= rc.bottom;
            if !inside {
                inner.pane_hovered = false;
                if inner.model.rolled_up && inner.hover_unfurled {
                    inner.hover_unfurled = false;
                    start_height_animation(inner, HEADER_HEIGHT_DIP);
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }

        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if inner.model.kind == PaneKind::DesktopPin {
                inner.pin_drag_origin = Some((x as i32, y as i32));
                return LRESULT(0);
            }
            let _ = SetFocus(hwnd);
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let indices = filtered_indices(inner);
            let show_hdr = show_header_now(inner);
            let metrics = PaneLayoutMetrics::compute(
                cr.right as f32,
                cr.bottom as f32,
                indices.len(),
                &inner.appearance,
                inner.model.has_tabs(),
                show_hdr,
            );
            match metrics.hit_test_header_button(x, y) {
                HeaderButton::RollUp => {
                    inner.on_action.borrow_mut().push(PaneAction::ToggleRollUp {
                        pane_id: inner.model.id.clone(),
                    });
                }
                HeaderButton::AddItem => {
                    inner
                        .on_action
                        .borrow_mut()
                        .push(PaneAction::RequestAddFiles {
                            pane_id: inner.model.id.clone(),
                        });
                }
                HeaderButton::Menu => {
                    show_header_context_menu(hwnd, inner);
                }
                HeaderButton::None => {
                    // Check clickable Tab Strip pills first
                    if let Some(tab_idx) =
                        metrics.hit_test_tab(x, y, inner.model.tab_count(), cr.right as f32)
                    {
                        if tab_idx != inner.model.active_tab {
                            inner.on_action.borrow_mut().push(PaneAction::SelectTab {
                                pane_id: inner.model.id.clone(),
                                tab_idx,
                            });
                        }
                        return LRESULT(0);
                    }

                    if y >= metrics.grid_top - 4.0 {
                        let ctrl_down = GetKeyState(VK_CONTROL.0 as i32) < 0;
                        let shift_down = GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let alt_down = GetKeyState(VK_MENU.0 as i32) < 0;
                        let hit_vis =
                            metrics.hit_test_item(x, y, indices.len(), inner.scroll_y);

                        if let Some(vis_idx) = hit_vis {
                            let active_items = inner.model.active_items();
                            if let Some(&real_idx) = indices.get(vis_idx) {
                                if let Some(item) = active_items.get(real_idx) {
                                    let key = item.path.to_ascii_lowercase();
                                    if shift_down {
                                        let anchor = inner.selection_anchor.unwrap_or(vis_idx);
                                        if !ctrl_down {
                                            inner.selected_paths.clear();
                                        }
                                        let (lo, hi) = if anchor <= vis_idx {
                                            (anchor, vis_idx)
                                        } else {
                                            (vis_idx, anchor)
                                        };
                                        for &r_idx in &indices[lo..=hi] {
                                            if let Some(it) = active_items.get(r_idx) {
                                                inner
                                                    .selected_paths
                                                    .insert(it.path.to_ascii_lowercase());
                                            }
                                        }
                                    } else if ctrl_down {
                                        if !inner.selected_paths.remove(&key) {
                                            inner.selected_paths.insert(key);
                                        }
                                        inner.selection_anchor = Some(vis_idx);
                                    } else if !inner.selected_paths.contains(&key) {
                                        inner.selected_paths.clear();
                                        inner.selected_paths.insert(key);
                                        inner.selection_anchor = Some(vis_idx);
                                    }

                                    // Arm cross-Pane / Desktop-Pin drag unless Alt is held (Alt forces marquee)
                                    if !alt_down {
                                        let drag_paths = collect_selected_paths(inner);
                                        if !drag_paths.is_empty() {
                                            inner.item_drag_origin = Some((x, y));
                                            inner.item_drag_active = false;
                                            inner.item_drag_paths = drag_paths;
                                            let _ = SetCapture(hwnd);
                                        }
                                    } else {
                                        inner.marquee_origin = Some((x, y));
                                        inner.marquee_current = Some((x, y));
                                        inner.marquee_active = false;
                                        inner.marquee_base_selection = if ctrl_down {
                                            inner.selected_paths.clone()
                                        } else {
                                            HashSet::new()
                                        };
                                        let _ = SetCapture(hwnd);
                                    }
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        } else {
                            // Drag starting on empty space draws Explorer-style marquee box
                            if !ctrl_down && !shift_down && !inner.selected_paths.is_empty() {
                                inner.selected_paths.clear();
                                inner.selection_anchor = None;
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            inner.marquee_origin = Some((x, y));
                            inner.marquee_current = Some((x, y));
                            inner.marquee_active = false;
                            inner.marquee_base_selection = if ctrl_down {
                                inner.selected_paths.clone()
                            } else {
                                HashSet::new()
                            };
                            let _ = SetCapture(hwnd);
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            inner.pin_drag_origin = None;
            if inner.item_drag_origin.is_some() {
                let was_drag = inner.item_drag_active;
                let drag_paths = std::mem::take(&mut inner.item_drag_paths);
                inner.item_drag_origin = None;
                inner.item_drag_active = false;
                let _ = ReleaseCapture();
                if was_drag && !drag_paths.is_empty() {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        inner
                            .on_action
                            .borrow_mut()
                            .push(PaneAction::ItemsDraggedToScreen {
                                src_pane_id: inner.model.id.clone(),
                                paths: drag_paths,
                                screen_x: pt.x,
                                screen_y: pt.y,
                            });
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            let was_marquee = inner.marquee_active;
            if inner.marquee_origin.is_some() {
                inner.marquee_origin = None;
                inner.marquee_current = None;
                inner.marquee_active = false;
                inner.marquee_base_selection.clear();
                let _ = ReleaseCapture();
                if was_marquee {
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
            }
            // Single click on an item launches cleanly in Peek mode, double-click launches normally
            if inner.peek_active {
                if inner.model.kind == PaneKind::DesktopPin {
                    if let Some(item) = inner.model.items.first() {
                        inner.on_action.borrow_mut().push(PaneAction::OpenItem {
                            path: item.path.clone(),
                        });
                    }
                    return LRESULT(0);
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                if let Some(path) = hit_test_filtered_path(hwnd, inner, x, y) {
                    inner
                        .on_action
                        .borrow_mut()
                        .push(PaneAction::OpenItem { path });
                }
            }
            LRESULT(0)
        }

        WM_CAPTURECHANGED => {
            let mut dirty = false;
            if inner.marquee_origin.is_some() || inner.marquee_active {
                inner.marquee_origin = None;
                inner.marquee_current = None;
                inner.marquee_active = false;
                inner.marquee_base_selection.clear();
                dirty = true;
            }
            if inner.item_drag_origin.is_some() || inner.item_drag_active {
                inner.item_drag_origin = None;
                inner.item_drag_active = false;
                inner.item_drag_paths.clear();
                dirty = true;
            }
            if dirty {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }

        WM_LBUTTONDBLCLK => {
            inner.pin_drag_origin = None;
            if inner.model.kind == PaneKind::DesktopPin {
                if let Some(item) = inner.model.items.first() {
                    inner.on_action.borrow_mut().push(PaneAction::OpenItem {
                        path: item.path.clone(),
                    });
                }
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let show_hdr = show_header_now(inner);
            if show_hdr && y < HEADER_HEIGHT_DIP {
                inner.on_action.borrow_mut().push(PaneAction::ToggleRollUp {
                    pane_id: inner.model.id.clone(),
                });
            } else if let Some(path) = hit_test_filtered_path(hwnd, inner, x, y) {
                inner
                    .on_action
                    .borrow_mut()
                    .push(PaneAction::OpenItem { path });
            }
            LRESULT(0)
        }

        WM_RBUTTONUP | WM_CONTEXTMENU => {
            if inner.model.kind == PaneKind::DesktopPin {
                show_desktop_pin_context_menu(hwnd, inner);
                return LRESULT(0);
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let lx = (pt.x - rc.left) as f32;
            let ly = (pt.y - rc.top) as f32;

            if let Some(path) = hit_test_filtered_path(hwnd, inner, lx, ly) {
                let key = path.to_ascii_lowercase();
                if !inner.selected_paths.contains(&key) {
                    inner.selected_paths.clear();
                    inner.selected_paths.insert(key);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                if inner.selected_paths.len() > 1 {
                    show_multi_item_context_menu(hwnd, inner);
                } else {
                    show_item_context_menu(hwnd, inner, &path);
                }
                return LRESULT(0);
            }
            show_header_context_menu(hwnd, inner);
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let count = filtered_indices(inner).len();
            let metrics = PaneLayoutMetrics::compute(
                cr.right as f32,
                cr.bottom as f32,
                count,
                &inner.appearance,
                inner.model.has_tabs(),
                show_header_now(inner),
            );
            inner.scroll_y = (inner.scroll_y - (delta / 120.0) * 44.0).clamp(0.0, metrics.max_scroll);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }

        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32).unwrap_or('\0');
            if ch == '\x08' {
                inner.filter_text.pop();
                inner.scroll_y = 0.0;
                let _ = InvalidateRect(hwnd, None, false);
            } else if ch == '\x1b' {
                inner.filter_text.clear();
                let _ = InvalidateRect(hwnd, None, false);
            } else if !ch.is_control() && inner.filter_text.len() < 32 {
                inner.filter_text.push(ch);
                inner.scroll_y = 0.0;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            let ctrl_down = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if wparam.0 == 0x1B {
                if !inner.selected_paths.is_empty() || !inner.filter_text.is_empty() {
                    inner.selected_paths.clear();
                    inner.selection_anchor = None;
                    inner.filter_text.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else if ctrl_down && wparam.0 == b'A' as usize {
                inner.selected_paths.clear();
                let active_items = inner.model.active_items();
                for real_idx in filtered_indices(inner) {
                    if let Some(it) = active_items.get(real_idx) {
                        inner.selected_paths.insert(it.path.to_ascii_lowercase());
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
            } else if ctrl_down && wparam.0 == b'C' as usize && !inner.selected_paths.is_empty() {
                let paths: Vec<String> = collect_selected_paths(inner)
                    .into_iter()
                    .filter(|p| p != RECYCLE_BIN_VIRTUAL_PATH)
                    .collect();
                if !paths.is_empty() {
                    inner
                        .on_action
                        .borrow_mut()
                        .push(PaneAction::CopyItems { paths });
                }
            } else if wparam.0 == VK_F2.0 as usize && inner.selected_paths.len() == 1 {
                let paths = collect_selected_paths(inner);
                if let Some(path) = paths.into_iter().next() {
                    if path != RECYCLE_BIN_VIRTUAL_PATH {
                        inner
                            .on_action
                            .borrow_mut()
                            .push(PaneAction::RenameFileOnDisk { path });
                    }
                }
            } else if wparam.0 == VK_DELETE.0 as usize && !inner.selected_paths.is_empty() {
                let paths = collect_selected_paths(inner);
                if !paths.is_empty() {
                    inner.on_action.borrow_mut().push(PaneAction::RecycleItems {
                        pane_id: inner.model.id.clone(),
                        paths,
                    });
                }
            }
            LRESULT(0)
        }

        WM_DROPFILES => {
            if wparam.0 == 0 || inner.model.locked {
                return LRESULT(0);
            }
            let hdrop = HDROP(wparam.0 as *mut _);
            let raw_count = DragQueryFileW(hdrop, u32::MAX, None);
            if raw_count == 0 || raw_count == u32::MAX {
                return LRESULT(0);
            }
            let count = raw_count.min(128);
            let mut paths = Vec::with_capacity(count as usize);
            let mut buf = vec![0u16; 1024];
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, Some(&mut buf));
                if len > 0 && (len as usize) < buf.len() {
                    let s = String::from_utf16_lossy(&buf[..len as usize]);
                    if is_safe_user_path(&s) {
                        paths.push(s);
                    }
                }
            }
            DragFinish(hdrop);
            inner.drag_over = false;
            if !paths.is_empty() {
                inner.on_action.borrow_mut().push(PaneAction::FilesDropped {
                    pane_id: inner.model.id.clone(),
                    paths,
                });
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }

        WM_TIMER if wparam.0 == ANIM_TIMER_ID => {
            if let Some(ref anim) = inner.anim {
                let t = (anim.started.elapsed().as_secs_f32() / anim.duration_sec).clamp(0.0, 1.0);
                // Smooth cubic ease-out: 1 - (1 - t)^3
                let eased = 1.0 - (1.0 - t).powi(3);
                let next_h = (anim.start_h + (anim.target_h - anim.start_h) * eased).round() as i32;
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    0,
                    0,
                    inner.model.width,
                    next_h.max(HEADER_HEIGHT_DIP as i32),
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if t >= 1.0 {
                    inner.anim = None;
                    let _ = KillTimer(hwnd, ANIM_TIMER_ID);
                }
            } else {
                let _ = KillTimer(hwnd, ANIM_TIMER_ID);
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            if !inner.painting {
                inner.painting = true;
                let marquee_rect = if inner.marquee_active {
                    match (inner.marquee_origin, inner.marquee_current) {
                        (Some(o), Some(c)) => Some(normalize_marquee_rect(o, c)),
                        _ => None,
                    }
                } else {
                    None
                };
                let state = PaneRenderState {
                    pane: &inner.model,
                    appearance: &inner.appearance,
                    hovered_item: inner.hovered_item,
                    selected_paths: &inner.selected_paths,
                    marquee_rect,
                    hovered_header_btn: inner.hovered_header_btn,
                    header_hovered: inner.header_hovered,
                    pane_hovered: inner.pane_hovered,
                    drag_over: inner.drag_over,
                    dragging_item_count: if inner.item_drag_active {
                        inner.item_drag_paths.len()
                    } else {
                        0
                    },
                    scroll_y: inner.scroll_y,
                    filter_text: &inner.filter_text,
                    visually_rolled: inner.model.rolled_up
                        && !inner.hover_unfurled
                        && inner.anim.is_none(),
                    peek_active: inner.peek_active,
                };
                let _ = inner
                    .renderer
                    .render(&inner.gfx, hwnd, &state, &inner.icon_cache);
                inner.painting = false;
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        WM_SYSCOMMAND => {
            // Prevent accidental Alt+F4 closing a single Pane window
            if (wparam.0 & 0xFFF0) == 0xF060 {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        WM_DESTROY => {
            let _ = KillTimer(hwnd, ANIM_TIMER_ID);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn filtered_indices(inner: &PaneWindowInner) -> Vec<usize> {
    let q = inner.filter_text.to_ascii_lowercase();
    let filter = inner.model.active_filter();
    inner
        .model
        .active_items()
        .iter()
        .enumerate()
        .filter(|(_, item)| filter.matches_item(item))
        .filter(|(_, item)| q.is_empty() || item.display_name.to_ascii_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect()
}

unsafe fn hit_test_filtered_path(
    hwnd: HWND,
    inner: &PaneWindowInner,
    x: f32,
    y: f32,
) -> Option<String> {
    let mut cr = RECT::default();
    let _ = GetClientRect(hwnd, &mut cr);
    let indices = filtered_indices(inner);
    let metrics = PaneLayoutMetrics::compute(
        cr.right as f32,
        cr.bottom as f32,
        indices.len(),
        &inner.appearance,
        inner.model.has_tabs(),
        show_header_now(inner),
    );
    let vis_idx = metrics.hit_test_item(x, y, indices.len(), inner.scroll_y)?;
    let real_idx = *indices.get(vis_idx)?;
    inner
        .model
        .active_items()
        .get(real_idx)
        .map(|i| i.path.clone())
}

fn collect_selected_paths(inner: &PaneWindowInner) -> Vec<String> {
    inner
        .model
        .active_items()
        .iter()
        .filter(|i| inner.selected_paths.contains(&i.path.to_ascii_lowercase()))
        .map(|i| i.path.clone())
        .collect()
}

unsafe fn show_multi_item_context_menu(hwnd: HWND, inner: &mut PaneWindowInner) {
    let paths = collect_selected_paths(inner);
    if paths.is_empty() {
        return;
    }
    let real_paths: Vec<String> = paths
        .iter()
        .filter(|p| p.as_str() != RECYCLE_BIN_VIRTUAL_PATH)
        .cloned()
        .collect();
    let count = paths.len();

    let Ok(hmenu) = CreatePopupMenu() else {
        return;
    };
    let menu = OwnedHmenu(hmenu);

    let move_targets: Vec<(String, String)> = inner
        .pane_list
        .borrow()
        .iter()
        .filter(|(id, _)| id != &inner.model.id)
        .take(32)
        .cloned()
        .collect();

    append_item(menu.0, CMD_OPEN_ITEM, &format!("Open {count} Selected Items"));
    if !real_paths.is_empty() {
        append_item(
            menu.0,
            CMD_COPY_ITEMS,
            &format!("Copy {} File(s)  (Ctrl+C)", real_paths.len()),
        );
    }
    if !move_targets.is_empty() {
        if let Ok(sub) = CreatePopupMenu() {
            for (i, (_, title)) in move_targets.iter().enumerate() {
                append_item(sub, CMD_MOVE_TO_PANE_BASE + i as u32, title);
            }
            let lbl = to_wide(&format!("Move {count} Items to Pane"));
            let _ = AppendMenuW(menu.0, MF_POPUP, sub.0 as usize, PCWSTR(lbl.as_ptr()));
        }
    }
    if !real_paths.is_empty() {
        append_item(
            menu.0,
            CMD_RECYCLE_ITEM,
            &format!("Move {} Item(s) to Recycle Bin", real_paths.len()),
        );
    }
    if inner.model.active_kind() == PaneKind::VirtualGroup {
        let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu.0,
            CMD_REMOVE_ITEM,
            &format!("Remove {count} Items from Pane (Keeps Files)"),
        );
    }
    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
    append_item(menu.0, CMD_CLEAR_SELECTION, "Clear Selection");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu.0,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;

    match cmd {
        CMD_OPEN_ITEM => {
            let mut q = inner.on_action.borrow_mut();
            for p in paths.into_iter().take(16) {
                q.push(PaneAction::OpenItem { path: p });
            }
        }
        CMD_COPY_ITEMS => {
            if !real_paths.is_empty() {
                inner
                    .on_action
                    .borrow_mut()
                    .push(PaneAction::CopyItems { paths: real_paths });
            }
        }
        CMD_RECYCLE_ITEM => {
            if !real_paths.is_empty() {
                inner.on_action.borrow_mut().push(PaneAction::RecycleItems {
                    pane_id: inner.model.id.clone(),
                    paths: real_paths,
                });
            }
        }
        CMD_REMOVE_ITEM => {
            inner.on_action.borrow_mut().push(PaneAction::RemoveItems {
                pane_id: inner.model.id.clone(),
                paths,
            });
            inner.selected_paths.clear();
            let _ = InvalidateRect(hwnd, None, false);
        }
        CMD_CLEAR_SELECTION => {
            inner.selected_paths.clear();
            inner.selection_anchor = None;
            let _ = InvalidateRect(hwnd, None, false);
        }
        c if c >= CMD_MOVE_TO_PANE_BASE
            && ((c - CMD_MOVE_TO_PANE_BASE) as usize) < move_targets.len() =>
        {
            let dst_id = move_targets[(c - CMD_MOVE_TO_PANE_BASE) as usize].0.clone();
            inner.on_action.borrow_mut().push(PaneAction::MoveItemsToPane {
                src_pane_id: inner.model.id.clone(),
                dst_pane_id: dst_id,
                paths,
            });
            inner.selected_paths.clear();
            let _ = InvalidateRect(hwnd, None, false);
        }
        _ => {}
    }
}

unsafe fn show_item_context_menu(hwnd: HWND, inner: &mut PaneWindowInner, path: &str) {
    let Ok(hmenu) = CreatePopupMenu() else {
        return;
    };
    let menu = OwnedHmenu(hmenu);
    let is_recycle_bin = path == RECYCLE_BIN_VIRTUAL_PATH;
    let is_pinned = inner
        .model
        .active_items()
        .iter()
        .find(|i| i.path.eq_ignore_ascii_case(path))
        .map(|i| i.pinned)
        .unwrap_or(false);

    append_item(
        menu.0,
        CMD_OPEN_ITEM,
        if is_recycle_bin {
            "Open Recycle Bin"
        } else {
            "Open"
        },
    );
    if is_recycle_bin {
        append_item(menu.0, CMD_EMPTY_RECYCLE_BIN, "Empty Recycle Bin...");
    } else {
        append_item(menu.0, CMD_COPY_ITEMS, "Copy File  (Ctrl+C)");
        append_item(menu.0, CMD_RENAME_FILE, "Rename File...  (F2)");
        append_item(menu.0, CMD_REVEAL_ITEM, "Open File Location");
    }
    append_item(
        menu.0,
        CMD_PIN_ITEM,
        if is_pinned { "Unpin from Top" } else { "Pin to Top" },
    );
    let move_targets: Vec<(String, String)> = inner
        .pane_list
        .borrow()
        .iter()
        .filter(|(id, _)| id != &inner.model.id)
        .take(32)
        .cloned()
        .collect();

    append_item(
        menu.0,
        CMD_PLACE_ON_DESKTOP,
        "Place on Desktop (Outside Panes)",
    );
    if !move_targets.is_empty() {
        if let Ok(sub) = CreatePopupMenu() {
            for (i, (_, title)) in move_targets.iter().enumerate() {
                append_item(sub, CMD_MOVE_TO_PANE_BASE + i as u32, title);
            }
            let lbl = to_wide("Move to Pane");
            let _ = AppendMenuW(menu.0, MF_POPUP, sub.0 as usize, PCWSTR(lbl.as_ptr()));
        }
    }
    if !is_recycle_bin {
        let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(menu.0, CMD_RECYCLE_ITEM, "Move to Recycle Bin");
        append_item(menu.0, CMD_PROPS_ITEM, "Properties");
    }
    if inner.model.active_kind() == PaneKind::VirtualGroup {
        let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(menu.0, CMD_REMOVE_ITEM, "Remove from Pane (Keeps File)");
    }

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu.0,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;

    match cmd {
        CMD_OPEN_ITEM => inner.on_action.borrow_mut().push(PaneAction::OpenItem {
            path: path.to_string(),
        }),
        CMD_COPY_ITEMS => inner.on_action.borrow_mut().push(PaneAction::CopyItems {
            paths: vec![path.to_string()],
        }),
        CMD_RENAME_FILE => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::RenameFileOnDisk {
                path: path.to_string(),
            }),
        CMD_EMPTY_RECYCLE_BIN => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::EmptyRecycleBin),
        CMD_REVEAL_ITEM => inner.on_action.borrow_mut().push(PaneAction::RevealItem {
            path: path.to_string(),
        }),
        CMD_PIN_ITEM => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::TogglePinItem {
                pane_id: inner.model.id.clone(),
                path: path.to_string(),
            }),
        CMD_PLACE_ON_DESKTOP => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::PlaceOnDesktop {
                pane_id: inner.model.id.clone(),
                path: path.to_string(),
            }),
        CMD_RECYCLE_ITEM => inner.on_action.borrow_mut().push(PaneAction::RecycleItems {
            pane_id: inner.model.id.clone(),
            paths: vec![path.to_string()],
        }),
        CMD_PROPS_ITEM => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::ShowProperties {
                path: path.to_string(),
            }),
        CMD_REMOVE_ITEM => inner.on_action.borrow_mut().push(PaneAction::RemoveItem {
            pane_id: inner.model.id.clone(),
            path: path.to_string(),
        }),
        c if c >= CMD_MOVE_TO_PANE_BASE
            && ((c - CMD_MOVE_TO_PANE_BASE) as usize) < move_targets.len() =>
        {
            let dst_id = move_targets[(c - CMD_MOVE_TO_PANE_BASE) as usize].0.clone();
            inner.on_action.borrow_mut().push(PaneAction::MoveItemsToPane {
                src_pane_id: inner.model.id.clone(),
                dst_pane_id: dst_id,
                paths: vec![path.to_string()],
            });
        }
        _ => {}
    }
}

unsafe fn show_desktop_pin_context_menu(hwnd: HWND, inner: &mut PaneWindowInner) {
    let Some(item) = inner.model.items.first().cloned() else {
        return;
    };
    let Ok(hmenu) = CreatePopupMenu() else {
        return;
    };
    let menu = OwnedHmenu(hmenu);
    let is_recycle_bin = item.is_recycle_bin();

    append_item(
        menu.0,
        CMD_OPEN_ITEM,
        if is_recycle_bin {
            "Open Recycle Bin"
        } else {
            "Open"
        },
    );
    if is_recycle_bin {
        append_item(menu.0, CMD_EMPTY_RECYCLE_BIN, "Empty Recycle Bin...");
    }
    append_item(
        menu.0,
        CMD_RETURN_TO_PANE,
        &format!("Move Back to \"{NEW_ITEMS_PANE_TITLE}\" Pane"),
    );
    if !is_recycle_bin {
        append_item(menu.0, CMD_REVEAL_ITEM, "Open File Location");
        let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(menu.0, CMD_RECYCLE_ITEM, "Move to Recycle Bin");
        append_item(menu.0, CMD_PROPS_ITEM, "Properties");
    }
    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
    append_item(menu.0, CMD_DELETE_PANE, "Remove from Desktop (Keeps File)");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu.0,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;

    match cmd {
        CMD_OPEN_ITEM => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::OpenItem { path: item.path }),
        CMD_EMPTY_RECYCLE_BIN => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::EmptyRecycleBin),
        CMD_RETURN_TO_PANE => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::ReturnPinToPane {
                pane_id: inner.model.id.clone(),
            }),
        CMD_REVEAL_ITEM => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::RevealItem { path: item.path }),
        CMD_RECYCLE_ITEM => inner.on_action.borrow_mut().push(PaneAction::RecycleItems {
            pane_id: inner.model.id.clone(),
            paths: vec![item.path],
        }),
        CMD_PROPS_ITEM => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::ShowProperties { path: item.path }),
        CMD_DELETE_PANE => inner.on_action.borrow_mut().push(PaneAction::DeletePane {
            pane_id: inner.model.id.clone(),
        }),
        _ => {}
    }
}

unsafe fn show_header_context_menu(hwnd: HWND, inner: &mut PaneWindowInner) {
    let Ok(hmenu) = CreatePopupMenu() else {
        return;
    };
    let menu = OwnedHmenu(hmenu);
    let active_filter = inner.model.active_filter();
    let active_kind = inner.model.active_kind();
    let active_sort = inner.model.active_sort_order();

    append_item(menu.0, CMD_EDIT_PANE, "Rename & Edit Format Rules...");
    if let Ok(sub) = CreatePopupMenu() {
        for (i, preset) in FormatPreset::ALL.iter().enumerate() {
            let p_filter = preset.to_filter(false);
            let is_match = if *preset == FormatPreset::All {
                !active_filter.is_active()
            } else {
                active_filter.extensions == p_filter.extensions
                    && active_filter.include_folders == p_filter.include_folders
                    && active_filter.include_files == p_filter.include_files
                    && active_filter.name_contains.is_empty()
            };
            append_checked(
                sub,
                CMD_FORMAT_PRESET_BASE + i as u32,
                preset.display_name(),
                is_match,
            );
        }
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(sub, CMD_EDIT_PANE, "Custom Formats & Keyword...");
        let lbl = to_wide("Format Filter");
        let _ = AppendMenuW(menu.0, MF_POPUP, sub.0 as usize, PCWSTR(lbl.as_ptr()));
    }
    if active_kind == PaneKind::VirtualGroup && active_filter.is_active() {
        append_checked(
            menu.0,
            CMD_TOGGLE_AUTO_COLLECT,
            "Auto-Collect Matching Desktop Items",
            active_filter.auto_collect_desktop,
        );
    }

    // Tabs submenu (multi-tab Panes — 1 window, 1 swapchain, zero extra overhead)
    let merge_targets: Vec<(String, String)> = inner
        .pane_list
        .borrow()
        .iter()
        .filter(|(id, _)| id != &inner.model.id)
        .take(32)
        .cloned()
        .collect();
    if let Ok(tab_sub) = CreatePopupMenu() {
        if inner.model.tab_count() < MAX_TABS_PER_PANE {
            append_item(tab_sub, CMD_ADD_TAB_VIRTUAL, "+ Add New Virtual Tab");
            append_item(tab_sub, CMD_ADD_TAB_PORTAL, "+ Add Folder Portal Tab...");
            if !merge_targets.is_empty() {
                if let Ok(merge_sub) = CreatePopupMenu() {
                    for (i, (_, title)) in merge_targets.iter().enumerate() {
                        append_item(merge_sub, CMD_MERGE_PANE_TAB_BASE + i as u32, title);
                    }
                    let mlbl = to_wide("Merge Another Pane as Tab");
                    let _ = AppendMenuW(
                        tab_sub,
                        MF_POPUP,
                        merge_sub.0 as usize,
                        PCWSTR(mlbl.as_ptr()),
                    );
                }
            }
        }
        if inner.model.has_tabs() {
            let _ = AppendMenuW(tab_sub, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                tab_sub,
                CMD_CLOSE_ACTIVE_TAB,
                &format!("Close Tab \"{}\"", inner.model.active_title()),
            );
        }
        let lbl = to_wide("Tabs");
        let _ = AppendMenuW(menu.0, MF_POPUP, tab_sub.0 as usize, PCWSTR(lbl.as_ptr()));
    }

    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

    append_item(
        menu.0,
        CMD_TOGGLE_ROLLUP,
        if inner.model.rolled_up {
            "Unroll Pane"
        } else {
            "Roll Up Pane"
        },
    );
    append_checked(
        menu.0,
        CMD_TOGGLE_AUTOHIDE_TITLE,
        "Auto-Hide Title Bar (Show on Hover)",
        inner.model.auto_hide_titlebar,
    );
    if let Ok(op_sub) = CreatePopupMenu() {
        let cur = inner.model.custom_opacity;
        append_checked(op_sub, CMD_OPACITY_DEFAULT, "Global Default", cur.is_none());
        append_checked(
            op_sub,
            CMD_OPACITY_20,
            "20% (Ultra Glass)",
            cur.is_some_and(|v| (v - 0.20).abs() < 0.08),
        );
        append_checked(
            op_sub,
            CMD_OPACITY_45,
            "45% (Frosted)",
            cur.is_some_and(|v| (v - 0.45).abs() < 0.08),
        );
        append_checked(
            op_sub,
            CMD_OPACITY_70,
            "70% (Balanced)",
            cur.is_some_and(|v| (v - 0.70).abs() < 0.08),
        );
        append_checked(
            op_sub,
            CMD_OPACITY_90,
            "90% (Solid)",
            cur.is_some_and(|v| (v - 0.90).abs() < 0.08),
        );
        let lbl = to_wide("Pane Opacity");
        let _ = AppendMenuW(menu.0, MF_POPUP, op_sub.0 as usize, PCWSTR(lbl.as_ptr()));
    }
    append_checked(menu.0, CMD_TOGGLE_LOCK, "Lock Position & Size", inner.model.locked);
    append_item(menu.0, CMD_ADD_FILES, "Add File to Pane...");
    if active_kind == PaneKind::FolderPortal {
        append_item(menu.0, CMD_OPEN_PORTAL_DIR, "Open Portal Folder in Explorer");
    }
    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

    append_checked(
        menu.0,
        CMD_SORT_KIND,
        "Sort: Folders First",
        active_sort == SortOrder::KindThenName,
    );
    append_checked(
        menu.0,
        CMD_SORT_NAME,
        "Sort: Name (A-Z)",
        active_sort == SortOrder::NameAsc,
    );
    append_checked(
        menu.0,
        CMD_SORT_EXT,
        "Sort: File Format (.ext)",
        active_sort == SortOrder::ByExtension,
    );
    append_checked(
        menu.0,
        CMD_SORT_DATE,
        "Sort: Newest Modified",
        active_sort == SortOrder::DateModifiedDesc,
    );
    append_checked(
        menu.0,
        CMD_SORT_MANUAL,
        "Sort: Manual",
        active_sort == SortOrder::Manual,
    );
    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

    for (i, accent) in AccentTint::ALL.iter().enumerate() {
        append_checked(
            menu.0,
            CMD_ACCENT_BASE + i as u32,
            &format!("Accent: {}", accent.display_name()),
            inner.model.accent == *accent,
        );
    }

    let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
    append_item(menu.0, CMD_DELETE_PANE, "Delete Pane (Keeps Files on Disk)");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu.0,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;

    match cmd {
        CMD_EDIT_PANE => inner.on_action.borrow_mut().push(PaneAction::EditPaneRules {
            pane_id: inner.model.id.clone(),
        }),
        CMD_TOGGLE_AUTO_COLLECT => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::ToggleAutoCollect {
                pane_id: inner.model.id.clone(),
            }),
        CMD_ADD_TAB_VIRTUAL => inner.on_action.borrow_mut().push(PaneAction::AddVirtualTab {
            pane_id: inner.model.id.clone(),
        }),
        CMD_ADD_TAB_PORTAL => inner.on_action.borrow_mut().push(PaneAction::AddPortalTab {
            pane_id: inner.model.id.clone(),
        }),
        CMD_CLOSE_ACTIVE_TAB => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::CloseActiveTab {
                pane_id: inner.model.id.clone(),
            }),
        CMD_TOGGLE_AUTOHIDE_TITLE => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::ToggleAutoHideTitlebar {
                pane_id: inner.model.id.clone(),
            }),
        CMD_OPACITY_DEFAULT => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::SetCustomOpacity {
                pane_id: inner.model.id.clone(),
                opacity: None,
            }),
        CMD_OPACITY_20 => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::SetCustomOpacity {
                pane_id: inner.model.id.clone(),
                opacity: Some(0.20),
            }),
        CMD_OPACITY_45 => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::SetCustomOpacity {
                pane_id: inner.model.id.clone(),
                opacity: Some(0.45),
            }),
        CMD_OPACITY_70 => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::SetCustomOpacity {
                pane_id: inner.model.id.clone(),
                opacity: Some(0.70),
            }),
        CMD_OPACITY_90 => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::SetCustomOpacity {
                pane_id: inner.model.id.clone(),
                opacity: Some(0.90),
            }),
        CMD_TOGGLE_ROLLUP => inner.on_action.borrow_mut().push(PaneAction::ToggleRollUp {
            pane_id: inner.model.id.clone(),
        }),
        CMD_TOGGLE_LOCK => inner.on_action.borrow_mut().push(PaneAction::ToggleLock {
            pane_id: inner.model.id.clone(),
        }),
        CMD_ADD_FILES => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::RequestAddFiles {
                pane_id: inner.model.id.clone(),
            }),
        CMD_OPEN_PORTAL_DIR => inner
            .on_action
            .borrow_mut()
            .push(PaneAction::OpenPortalFolder {
                pane_id: inner.model.id.clone(),
            }),
        CMD_SORT_KIND => inner.on_action.borrow_mut().push(PaneAction::SetSortOrder {
            pane_id: inner.model.id.clone(),
            order: SortOrder::KindThenName,
        }),
        CMD_SORT_NAME => inner.on_action.borrow_mut().push(PaneAction::SetSortOrder {
            pane_id: inner.model.id.clone(),
            order: SortOrder::NameAsc,
        }),
        CMD_SORT_EXT => inner.on_action.borrow_mut().push(PaneAction::SetSortOrder {
            pane_id: inner.model.id.clone(),
            order: SortOrder::ByExtension,
        }),
        CMD_SORT_DATE => inner.on_action.borrow_mut().push(PaneAction::SetSortOrder {
            pane_id: inner.model.id.clone(),
            order: SortOrder::DateModifiedDesc,
        }),
        CMD_SORT_MANUAL => inner.on_action.borrow_mut().push(PaneAction::SetSortOrder {
            pane_id: inner.model.id.clone(),
            order: SortOrder::Manual,
        }),
        CMD_DELETE_PANE => inner.on_action.borrow_mut().push(PaneAction::DeletePane {
            pane_id: inner.model.id.clone(),
        }),
        c if c >= CMD_MERGE_PANE_TAB_BASE
            && ((c - CMD_MERGE_PANE_TAB_BASE) as usize) < merge_targets.len() =>
        {
            let src_id = merge_targets[(c - CMD_MERGE_PANE_TAB_BASE) as usize]
                .0
                .clone();
            inner
                .on_action
                .borrow_mut()
                .push(PaneAction::MergePaneAsTab {
                    dst_pane_id: inner.model.id.clone(),
                    src_pane_id: src_id,
                });
        }
        c if c >= CMD_FORMAT_PRESET_BASE
            && c < CMD_FORMAT_PRESET_BASE + FormatPreset::ALL.len() as u32 =>
        {
            let preset = FormatPreset::ALL[(c - CMD_FORMAT_PRESET_BASE) as usize];
            inner
                .on_action
                .borrow_mut()
                .push(PaneAction::ApplyFormatPreset {
                    pane_id: inner.model.id.clone(),
                    preset,
                });
        }
        c if c >= CMD_ACCENT_BASE && c < CMD_ACCENT_BASE + AccentTint::ALL.len() as u32 => {
            let accent = AccentTint::ALL[(c - CMD_ACCENT_BASE) as usize];
            inner.on_action.borrow_mut().push(PaneAction::SetAccent {
                pane_id: inner.model.id.clone(),
                accent,
            });
        }
        _ => {}
    }
}

fn normalize_marquee_rect(a: (f32, f32), b: (f32, f32)) -> D2D_RECT_F {
    rect_f(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

unsafe fn append_item(menu: HMENU, id: u32, label: &str) {
    let w = to_wide(label);
    let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
}

unsafe fn append_checked(menu: HMENU, id: u32, label: &str, checked: bool) {
    let w = to_wide(label);
    let flags = if checked {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marquee_rect_normalizes_reverse_drag_and_hits_overlapping_cells() {
        // Dragging bottom-right -> top-left normalizes cleanly
        let mr = normalize_marquee_rect((210.0, 180.0), (40.0, 60.0));
        assert_eq!(mr.left, 40.0);
        assert_eq!(mr.top, 60.0);
        assert_eq!(mr.right, 210.0);
        assert_eq!(mr.bottom, 180.0);

        let inside_cell = rect_f(50.0, 70.0, 120.0, 150.0);
        let partial_cell = rect_f(190.0, 160.0, 260.0, 240.0);
        let outside_cell = rect_f(220.0, 70.0, 300.0, 150.0);
        assert!(rects_intersect(mr, inside_cell));
        assert!(rects_intersect(mr, partial_cell));
        assert!(!rects_intersect(mr, outside_cell));
    }
}


