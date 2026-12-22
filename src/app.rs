//! Central application controller for Muntin.
//! Event-driven architecture (zero polling timers at rest): every action, file watcher event,
//! hotkey, tray menu command, and async update check wakes the controller via Win32 messages.

use crate::config::{ConfigStore, MAX_ITEMS_PER_PANE, MAX_PANES};
use crate::desktop::{
    are_native_desktop_icons_visible, collect_diagnostics, copy_paths_to_clipboard,
    empty_recycle_bin, is_desktop_shell_hwnd, monitor_topology_signature, pick_file_dialog,
    pick_folder_dialog, pick_open_json_dialog, pick_save_json_dialog, primary_work_area,
    safe_open_item, safe_open_store_updates_url, safe_recycle_items, safe_rename_file_on_disk,
    safe_reveal_in_explorer, safe_show_properties, set_native_desktop_icons_visible, to_wide,
    trim_working_set,
};
use crate::error::Result;
use crate::icon_cache::IconCache;
use crate::installer::open_windows_startup_settings;
use crate::model::{
    AccentTint, AppConfig, FormatPreset, LayoutSnapshot, PaneBounds, PaneItem, PaneKind, PaneModel,
    PaneTab, DESKTOP_PIN_HEIGHT, DESKTOP_PIN_WIDTH, HEADER_HEIGHT_DIP, MAX_PANE_HEIGHT,
    MAX_PANE_WIDTH, MAX_TABS_PER_PANE, MIN_PANE_HEIGHT, MIN_PANE_WIDTH, RECYCLE_BIN_VIRTUAL_PATH,
};
use crate::page_bar::PageBarWindow;
use crate::pane_editor::{show_pane_editor_dialog, show_rename_item_dialog};
use crate::pane_window::{PaneAction, PaneListRef, PaneWindow, SnapBoundsFn};
use crate::renderer::GraphicsContext;
use crate::rules::{
    auto_tidy_active_page, build_starter_panes, desktop_directories, ensure_new_items_pane,
    friendly_display_name, has_reparse_ancestor, is_reparse_point, is_safe_user_path,
    refresh_portal_pane, reorganize_panes_by_smart_filters, route_new_desktop_items,
    scan_directory_items, snap_pane_position, sort_items,
};
use crate::search_overlay::SearchOverlay;
use crate::settings_window::{SettingsEvent, SettingsWindow};
use crate::tray::{
    TrayIcon, TRAY_CMD_CHECK_UPDATES, TRAY_CMD_EXPORT_BACKUP, TRAY_CMD_IMPORT_BACKUP,
    TRAY_CMD_NEW_PANE, TRAY_CMD_NEW_PORTAL, TRAY_CMD_OPEN_RECYCLE_BIN, TRAY_CMD_PAGE_BASE,
    TRAY_CMD_PEEK, TRAY_CMD_QUIT, TRAY_CMD_REIMPORT_DESKTOP, TRAY_CMD_REORGANIZE,
    TRAY_CMD_RESTORE_SNAPSHOT, TRAY_CMD_SAVE_SNAPSHOT, TRAY_CMD_SEARCH, TRAY_CMD_SETTINGS,
    TRAY_CMD_TIDY_LAYOUT, TRAY_CMD_TOGGLE_HIDE_PANES, TRAY_CMD_TOGGLE_NATIVE_ICONS,
    WM_TRAY_CALLBACK,
};
use crate::updater::{
    check_for_updates, is_store_managed_updates, UpdateCheckOutcome, UpdateInfo,
};
use crate::watcher::{DirectoryWatcherPool, WatchEvent};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, VK_LEFT, VK_RIGHT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SetWindowLongPtrW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WindowFromPoint,
    GWLP_USERDATA, HC_ACTION, HHOOK, HMENU, MSG, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_APP,
    WM_DISPLAYCHANGE, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_RBUTTONUP, WNDCLASSEXW,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};

const CONTROLLER_CLASS: &str = "MuntinControllerHiddenWindow";
const WAKEUP_MSG_NAME: &str = "Muntin_SingleInstance_Wakeup_v1";

const WM_APP_DRAIN: u32 = WM_APP + 20;
const WM_APP_WATCH: u32 = WM_APP + 21;
const WM_APP_UPDATE_RESULT: u32 = WM_APP + 22;
const WM_APP_DESKTOP_DBLCLICK: u32 = WM_APP + 23;

const HK_PEEK: i32 = 1;
const HK_SEARCH: i32 = 2;
const HK_QUICK_HIDE: i32 = 3;
const HK_PAGE_PREV: i32 = 4;
const HK_PAGE_NEXT: i32 = 5;

const MAX_PORTAL_DROP_COPY_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB safety cap per dropped file

static CONTROLLER_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);
static APP_MSG_TOKEN: AtomicUsize = AtomicUsize::new(0);
static LAST_DESKTOP_CLICK_MS: AtomicU64 = AtomicU64::new(0);
static LAST_DESKTOP_CLICK_XY: AtomicU64 = AtomicU64::new(0);

fn init_app_msg_token() -> usize {
    let token = (Uuid::new_v4().as_u128() as usize) | 1;
    APP_MSG_TOKEN.store(token, Ordering::SeqCst);
    token
}

fn app_msg_token() -> usize {
    APP_MSG_TOKEN.load(Ordering::Relaxed)
}

pub fn wakeup_message_id() -> u32 {
    let w = to_wide(WAKEUP_MSG_NAME);
    unsafe { RegisterWindowMessageW(PCWSTR(w.as_ptr())) }
}

pub struct MuntinApp {
    controller_hwnd: HWND,
    state_ptr: *mut AppState,
}

enum UpdateThreadMsg {
    Status(String),
    #[cfg(feature = "standalone-updater")]
    Available(UpdateInfo),
}

struct AppState {
    controller_hwnd: HWND,
    wakeup_msg: u32,
    store: ConfigStore,
    cfg: AppConfig,
    gfx: Rc<GraphicsContext>,
    icon_cache: Rc<RefCell<IconCache>>,
    pane_actions: Rc<RefCell<Vec<PaneAction>>>,
    pane_list: PaneListRef,
    settings_events: Rc<RefCell<Vec<SettingsEvent>>>,
    page_bar_events: Rc<RefCell<Vec<usize>>>,
    panes: HashMap<String, PaneWindow>,
    page_bar: PageBarWindow,
    tray: Option<TrayIcon>,
    search: SearchOverlay,
    settings: SettingsWindow,
    watchers: DirectoryWatcherPool,
    watch_tx: Sender<WatchEvent>,
    watch_rx: Receiver<WatchEvent>,
    update_rx: Receiver<UpdateThreadMsg>,
    update_tx: Sender<UpdateThreadMsg>,
    pending_update: Option<UpdateInfo>,
    peek_active: bool,
    mouse_hook: Option<HHOOK>,
    last_monitor_sig: String,
    dirty_config: bool,
    headless_smoke: bool,
    hid_native_icons_this_session: bool,
}

impl MuntinApp {
    pub fn start(store: ConfigStore, headless_smoke: bool) -> Result<Self> {
        register_controller_class()?;

        let mut cfg = store.load().unwrap_or_default();
        let work_area = primary_work_area();
        if !cfg.first_run_completed && cfg.panes.is_empty() {
            let (wx, wy, ww, wh) = work_area;
            cfg.panes = build_starter_panes(&cfg, wx, wy, ww, wh);
            cfg.first_run_completed = true;
            let _ = store.save(&cfg);
        } else {
            for pane in &mut cfg.panes {
                if pane.kind == PaneKind::FolderPortal
                    || pane.extra_tabs.iter().any(|t| t.kind == PaneKind::FolderPortal)
                {
                    refresh_portal_pane(pane);
                }
            }
            let routed = route_new_desktop_items(&mut cfg, work_area);
            if !routed.is_empty() {
                let _ = store.save(&cfg);
            }
        }

        let gfx = Rc::new(GraphicsContext::new()?);
        let icon_cache = Rc::new(RefCell::new(IconCache::new()));
        let pane_actions = Rc::new(RefCell::new(Vec::new()));
        let pane_list: PaneListRef = Rc::new(RefCell::new(Vec::new()));
        let settings_events = Rc::new(RefCell::new(Vec::new()));
        let page_bar_events = Rc::new(RefCell::new(Vec::new()));

        let cls = to_wide(CONTROLLER_CLASS);
        let title = to_wide("Muntin Controller");
        let controller_hwnd = unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND::default(),
                HMENU::default(),
                hinst,
                None,
            )?
        };

        CONTROLLER_HWND_GLOBAL.store(controller_hwnd.0 as isize, Ordering::SeqCst);
        let _ = init_app_msg_token();

        let tray = if headless_smoke {
            None
        } else {
            Some(TrayIcon::new(controller_hwnd)?)
        };
        let search = SearchOverlay::create(Rc::clone(&gfx), &cfg)?;
        let settings = SettingsWindow::create(Rc::clone(&gfx), &cfg, Rc::clone(&settings_events))?;
        let page_bar = PageBarWindow::create(Rc::clone(&gfx), &cfg, Rc::clone(&page_bar_events))?;

        let (watch_tx, watch_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();

        let state = Box::new(AppState {
            controller_hwnd,
            wakeup_msg: wakeup_message_id(),
            store,
            cfg,
            gfx,
            icon_cache,
            pane_actions,
            pane_list,
            settings_events,
            page_bar_events,
            panes: HashMap::new(),
            page_bar,
            tray,
            search,
            settings,
            watchers: DirectoryWatcherPool::new(),
            watch_tx,
            watch_rx,
            update_rx,
            update_tx,
            pending_update: None,
            peek_active: false,
            mouse_hook: None,
            last_monitor_sig: monitor_topology_signature(),
            dirty_config: false,
            headless_smoke,
            hid_native_icons_this_session: false,
        });
        let state_ptr = Box::into_raw(state);

        unsafe {
            SetWindowLongPtrW(controller_hwnd, GWLP_USERDATA, state_ptr as isize);
            let st = &mut *state_ptr;
            rebuild_all_panes(st);
            if !headless_smoke {
                register_hotkeys(controller_hwnd);
                sync_mouse_hook(st);
                rebuild_watchers(st);
                if st.cfg.behavior.hide_native_desktop_icons
                    && set_native_desktop_icons_visible(false)
                {
                    st.hid_native_icons_this_session = true;
                }
            }
        }

        Ok(Self {
            controller_hwnd,
            state_ptr,
        })
    }

    pub fn run_event_loop(&self) {
        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, HWND::default(), 0, 0).into() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                // Drain queued UI events immediately after dispatching any message (zero polling!)
                let st = &mut *self.state_ptr;
                drain_pending_actions(st);
            }
        }
    }

    /// Runs a deterministic live GUI + Direct2D render + hide/show + memory/handle hygiene verification.
    pub fn run_smoke_verification(&self) -> Result<()> {
        unsafe {
            let st = &mut *self.state_ptr;

            // Warmup pass: initialize Direct2D targets, DirectWrite fonts, and shell icon cache once
            st.settings.show(&st.cfg, st.icon_cache.borrow().len());
            pump_messages_briefly();
            let after_warmup = collect_diagnostics();

            // Exercise 10 full theme-switch + hide/show + Peek + repaint cycles to detect any monotonic leak
            for cycle in 0..10 {
                let theme = crate::model::ThemePreset::ALL[cycle % 4];
                st.cfg.appearance.theme = theme;
                for win in st.panes.values() {
                    if let Some(model) = st.cfg.panes.iter().find(|p| p.id == win.pane_id()) {
                        win.sync_model(model, &st.cfg.appearance);
                    }
                    win.set_visible(false);
                    win.set_visible(true);
                }
                st.page_bar.sync(&st.cfg, false);
                st.settings.refresh(&st.cfg, st.icon_cache.borrow().len());
                pump_messages_briefly();
            }

            // Exercise Peek mode on & off
            for win in st.panes.values() {
                win.set_peek(true);
            }
            pump_messages_briefly();
            for win in st.panes.values() {
                win.set_peek(false);
            }
            pump_messages_briefly();

            // Persist config cleanly
            st.store.save(&st.cfg)?;
            trim_working_set();
            let after_cycles = collect_diagnostics();

            let ram_mb = after_cycles.working_set_kb as f64 / 1024.0;
            println!(
                "SMOKE_OK panes={} ram_mb={:.2} gdi_warmup={} gdi_after_10_cycles={} user_warmup={} user_after_10_cycles={} cached_icons={}",
                st.panes.len(),
                ram_mb,
                after_warmup.gdi_objects,
                after_cycles.gdi_objects,
                after_warmup.user_objects,
                after_cycles.user_objects,
                st.icon_cache.borrow().len()
            );

            // Zero monotonic GDI or USER handle growth allowed across 10 full render/theme/hide-show cycles
            if after_cycles.gdi_objects > after_warmup.gdi_objects.saturating_add(4) {
                return Err(crate::error::MuntinError::Validation(format!(
                    "GDI handle leak across 10 cycles: {} -> {}",
                    after_warmup.gdi_objects, after_cycles.gdi_objects
                )));
            }
            if after_cycles.user_objects > after_warmup.user_objects.saturating_add(4) {
                return Err(crate::error::MuntinError::Validation(format!(
                    "USER handle leak across 10 cycles: {} -> {}",
                    after_warmup.user_objects, after_cycles.user_objects
                )));
            }
        }
        Ok(())
    }
}

impl Drop for MuntinApp {
    fn drop(&mut self) {
        unsafe {
            if !self.state_ptr.is_null() {
                let st = &mut *self.state_ptr;
                if let Some(hook) = st.mouse_hook.take() {
                    let _ = UnhookWindowsHookEx(hook);
                }
                unregister_hotkeys(self.controller_hwnd);
                st.watchers.stop_all();
                if !st.headless_smoke && st.hid_native_icons_this_session {
                    let _ = set_native_desktop_icons_visible(true);
                }
                if st.dirty_config {
                    let _ = st.store.save(&st.cfg);
                }
                st.panes.clear();
                SetWindowLongPtrW(self.controller_hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.controller_hwnd);
                drop(Box::from_raw(self.state_ptr));
                self.state_ptr = std::ptr::null_mut();
            }
            CONTROLLER_HWND_GLOBAL.store(0, Ordering::SeqCst);
        }
    }
}

fn register_controller_class() -> Result<()> {
    static ONCE: Once = Once::new();
    let mut err = None;
    ONCE.call_once(|| {
        let cls = to_wide(CONTROLLER_CLASS);
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(controller_wnd_proc),
                hInstance: hinst,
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

unsafe fn pump_messages_briefly() {
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE};
    let mut msg = MSG::default();
    for _ in 0..64 {
        if PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        } else {
            break;
        }
    }
}

unsafe fn register_hotkeys(hwnd: HWND) {
    let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
    let _ = RegisterHotKey(hwnd, HK_PEEK, mods, VK_SPACE.0 as u32);
    let _ = RegisterHotKey(hwnd, HK_SEARCH, mods, b'F' as u32);
    let _ = RegisterHotKey(hwnd, HK_QUICK_HIDE, mods, b'H' as u32);
    let _ = RegisterHotKey(hwnd, HK_PAGE_PREV, mods, VK_LEFT.0 as u32);
    let _ = RegisterHotKey(hwnd, HK_PAGE_NEXT, mods, VK_RIGHT.0 as u32);
}

unsafe fn unregister_hotkeys(hwnd: HWND) {
    for id in [HK_PEEK, HK_SEARCH, HK_QUICK_HIDE, HK_PAGE_PREV, HK_PAGE_NEXT] {
        let _ = UnregisterHotKey(hwnd, id);
    }
}

unsafe fn sync_mouse_hook(st: &mut AppState) {
    if st.cfg.behavior.double_click_desktop_quick_hide {
        if st.mouse_hook.is_none() {
            if let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0) {
                st.mouse_hook = Some(hook);
            }
        }
    } else if let Some(hook) = st.mouse_hook.take() {
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Ultra-lightweight in-process low-level mouse hook (zero DLL injection).
/// Only fires when the user enables "Double-click empty desktop to quick-hide Panes".
unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32
        && wparam.0 as u32 == WM_LBUTTONDOWN
        && lparam.0 != 0
        && (lparam.0 as usize).is_multiple_of(std::mem::align_of::<MSLLHOOKSTRUCT>())
    {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let target = WindowFromPoint(POINT {
            x: ms.pt.x,
            y: ms.pt.y,
        });
        if is_desktop_shell_hwnd(target) {
            let now = ms.time;
            let prev_raw = LAST_DESKTOP_CLICK_MS.swap(now as u64 | (1u64 << 32), Ordering::Relaxed);
            let had_prev = (prev_raw >> 32) != 0;
            let prev_time = prev_raw as u32;
            let packed_xy = ((ms.pt.x as u32 as u64) << 32) | (ms.pt.y as u32 as u64);
            let prev_xy = LAST_DESKTOP_CLICK_XY.swap(packed_xy, Ordering::Relaxed);

            let prev_x = (prev_xy >> 32) as u32 as i32;
            let prev_y = (prev_xy & 0xFFFF_FFFF) as u32 as i32;
            let dbl_ms = GetDoubleClickTime();
            if had_prev
                && now.wrapping_sub(prev_time) <= dbl_ms
                && ms.pt.x.abs_diff(prev_x) <= 6
                && ms.pt.y.abs_diff(prev_y) <= 6
            {
                LAST_DESKTOP_CLICK_MS.store(0, Ordering::Relaxed);
                let ctrl = CONTROLLER_HWND_GLOBAL.load(Ordering::Relaxed);
                if ctrl != 0 {
                    let _ = PostMessageW(
                        HWND(ctrl as *mut _),
                        WM_APP_DESKTOP_DBLCLICK,
                        WPARAM(app_msg_token()),
                        LPARAM(0),
                    );
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe fn rebuild_watchers(st: &mut AppState) {
    st.watchers.stop_all();
    let ctrl_raw = st.controller_hwnd.0 as usize;

    let wrap_tx = |tx: Sender<WatchEvent>, ctrl: usize| -> Sender<WatchEvent> {
        let (inner_tx, inner_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("muntin-watch-notify".into())
            .spawn(move || {
                while let Ok(ev) = inner_rx.recv() {
                    if tx.send(ev).is_err() {
                        break;
                    }
                    let _ = PostMessageW(
                        HWND(ctrl as *mut _),
                        WM_APP_WATCH,
                        WPARAM(app_msg_token()),
                        LPARAM(0),
                    );
                }
            })
            .ok();
        inner_tx
    };

    let notify_tx = wrap_tx(st.watch_tx.clone(), ctrl_raw);
    for dir in desktop_directories() {
        st.watchers
            .watch(dir, WatchEvent::DesktopChanged, notify_tx.clone());
    }
    for pane in &st.cfg.panes {
        if pane.kind == PaneKind::FolderPortal {
            if let Some(ref path) = pane.portal_path {
                st.watchers.watch(
                    Path::new(path).to_path_buf(),
                    WatchEvent::PortalChanged {
                        pane_id: pane.id.clone(),
                    },
                    notify_tx.clone(),
                );
            }
        }
        for tab in &pane.extra_tabs {
            if tab.kind == PaneKind::FolderPortal {
                if let Some(ref path) = tab.portal_path {
                    st.watchers.watch(
                        Path::new(path).to_path_buf(),
                        WatchEvent::PortalChanged {
                            pane_id: pane.id.clone(),
                        },
                        notify_tx.clone(),
                    );
                }
            }
        }
    }
}

fn refresh_pane_list_snapshot(st: &AppState) {
    let mut list = st.pane_list.borrow_mut();
    list.clear();
    for p in &st.cfg.panes {
        if p.kind == PaneKind::VirtualGroup {
            list.push((p.id.clone(), p.title.clone()));
        }
    }
}

unsafe fn rebuild_all_panes(st: &mut AppState) {
    st.panes.clear();
    refresh_pane_list_snapshot(st);
    let panes_snapshot = st.cfg.panes.clone();
    let snap_shared = build_snap_closure(&st.cfg);

    for pane in panes_snapshot {
        if let Ok(win) = PaneWindow::create(
            pane.clone(),
            st.cfg.appearance.clone(),
            Rc::clone(&st.gfx),
            Rc::clone(&st.icon_cache),
            Rc::clone(&st.pane_actions),
            Rc::clone(&snap_shared),
            Rc::clone(&st.pane_list),
        ) {
            let show = !st.cfg.panes_hidden && pane.page == st.cfg.active_page;
            win.set_visible(show);
            st.panes.insert(pane.id.clone(), win);
        }
    }
}

fn build_snap_closure(cfg: &AppConfig) -> SnapBoundsFn {
    let enable_snap = cfg.appearance.snap_to_grid;
    let sibling_list: Vec<(String, i32, i32, i32, i32)> = cfg
        .panes
        .iter()
        .filter(|p| p.page == cfg.active_page)
        .map(|p| (p.id.clone(), p.x, p.y, p.width, p.height))
        .collect();
    Rc::new(move |id, x, y, w, h| {
        let sibs: Vec<(i32, i32, i32, i32)> = sibling_list
            .iter()
            .filter(|(sid, _, _, _, _)| sid != id)
            .map(|(_, sx, sy, sw, sh)| (*sx, *sy, *sw, *sh))
            .collect();
        snap_pane_position(x, y, w, h, &sibs, primary_work_area(), enable_snap)
    })
}

unsafe fn sync_pane_visibility(st: &mut AppState) {
    for pane in &st.cfg.panes {
        if let Some(win) = st.panes.get(&pane.id) {
            let show = !st.cfg.panes_hidden && pane.page == st.cfg.active_page;
            win.set_visible(show);
            if show {
                win.set_peek(st.peek_active);
            }
        }
    }
    st.page_bar.sync(&st.cfg, st.peek_active);
    if st.cfg.panes_hidden {
        trim_working_set();
    }
}

unsafe fn save_config_now(st: &mut AppState) {
    st.dirty_config = false;
    refresh_pane_list_snapshot(st);
    let _ = st.store.save(&st.cfg);
    st.settings
        .refresh(&st.cfg, st.icon_cache.borrow().len());
}

unsafe fn trigger_update_check(st: &mut AppState) {
    if is_store_managed_updates() {
        st.settings
            .set_update_status("Opening Microsoft Store Updates...".to_string(), None);
        let _ = safe_open_store_updates_url("ms-windows-store://downloadsandupdates");
        return;
    }

    st.pending_update = None;
    st.settings
        .set_update_status("Checking GitHub Releases securely over TLS...".to_string(), None);
    let tx = st.update_tx.clone();
    let ctrl_raw = st.controller_hwnd.0 as usize;

    let _ = std::thread::Builder::new()
        .name("muntin-updater".into())
        .spawn(move || {
            let msg = match check_for_updates() {
                Ok(UpdateCheckOutcome::StoreManaged) => {
                    UpdateThreadMsg::Status("Managed automatically by Microsoft Store.".to_string())
                }
                #[cfg(feature = "standalone-updater")]
                Ok(UpdateCheckOutcome::UpToDate { current }) => {
                    UpdateThreadMsg::Status(format!("You are up to date (v{current})."))
                }
                #[cfg(feature = "standalone-updater")]
                Ok(UpdateCheckOutcome::Available(info)) => UpdateThreadMsg::Available(info),
                Err(e) => UpdateThreadMsg::Status(format!("Update check: {e}")),
            };
            let _ = tx.send(msg);
            let _ = PostMessageW(
                HWND(ctrl_raw as *mut _),
                WM_APP_UPDATE_RESULT,
                WPARAM(app_msg_token()),
                LPARAM(0),
            );
        });
}

unsafe fn open_pending_update_release(st: &mut AppState) {
    if is_store_managed_updates() {
        return;
    }
    let Some(info) = st.pending_update.clone() else {
        return;
    };
    st.settings.set_update_status(
        format!(
            "Opening official GitHub release page for v{}...",
            info.latest_version
        ),
        Some(info.latest_version.clone()),
    );
    let _ = safe_open_store_updates_url(&info.release_page_url);
}

unsafe fn save_snapshot(st: &mut AppState, name: String) {
    let sig = monitor_topology_signature();
    let mut bounds = HashMap::new();
    for pane in &st.cfg.panes {
        bounds.insert(
            pane.id.clone(),
            PaneBounds {
                x: pane.x,
                y: pane.y,
                width: pane.width,
                height: pane.height,
                rolled_up: pane.rolled_up,
            },
        );
    }
    let created_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    st.cfg.snapshots.retain(|s| s.name != name);
    st.cfg.snapshots.push(LayoutSnapshot {
        name,
        monitor_signature: sig,
        created_unix,
        bounds,
    });
    save_config_now(st);
}

unsafe fn restore_snapshot_by_sig_or_latest(st: &mut AppState, sig: Option<&str>) {
    let snap = if let Some(target_sig) = sig {
        st.cfg
            .snapshots
            .iter()
            .rev()
            .find(|s| s.monitor_signature == target_sig)
            .cloned()
    } else {
        st.cfg.snapshots.last().cloned()
    };

    let Some(snap) = snap else {
        return;
    };

    for pane in &mut st.cfg.panes {
        if let Some(b) = snap.bounds.get(&pane.id) {
            pane.x = b.x.clamp(-16384, 16384);
            pane.y = b.y.clamp(-16384, 16384);
            if pane.kind == PaneKind::DesktopPin {
                pane.width = DESKTOP_PIN_WIDTH;
                pane.height = DESKTOP_PIN_HEIGHT;
                pane.rolled_up = false;
            } else {
                pane.width = b.width.clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH);
                pane.height = b.height.clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT);
                pane.rolled_up = b.rolled_up;
            }
            if let Some(win) = st.panes.get(&pane.id) {
                win.sync_model(pane, &st.cfg.appearance);
            }
        }
    }
    save_config_now(st);
}

unsafe fn create_new_pane(st: &mut AppState) {
    let (wx, wy, _, _) = primary_work_area();
    let offset = (st.cfg.panes.len() as i32 % 6) * 28;
    let mut pane = PaneModel::new_virtual(
        format!("Pane {}", st.cfg.panes.len() + 1),
        wx + 48 + offset,
        wy + 48 + offset,
        348,
        252,
    );
    pane.page = st.cfg.active_page;
    pane.accent = AccentTint::ALL[st.cfg.panes.len() % AccentTint::ALL.len()];
    let id = pane.id.clone();
    st.cfg.panes.push(pane.clone());
    let snap = build_snap_closure(&st.cfg);
    if let Ok(win) = PaneWindow::create(
        pane,
        st.cfg.appearance.clone(),
        Rc::clone(&st.gfx),
        Rc::clone(&st.icon_cache),
        Rc::clone(&st.pane_actions),
        snap,
        Rc::clone(&st.pane_list),
    ) {
        st.panes.insert(id, win);
    }
    st.cfg.panes_hidden = false;
    sync_pane_visibility(st);
    save_config_now(st);
}

unsafe fn create_smart_pane(st: &mut AppState, preset: FormatPreset) {
    if st.cfg.panes.len() >= MAX_PANES {
        return;
    }
    let work_area = primary_work_area();
    let (wx, wy, _, _) = work_area;
    let offset = (st.cfg.panes.len() as i32 % 6) * 28;
    let mut pane = PaneModel::new_virtual(
        preset.default_pane_title(),
        wx + 48 + offset,
        wy + 48 + offset,
        360,
        264,
    );
    pane.page = st.cfg.active_page;
    pane.accent = preset.default_accent();
    pane.filter = preset.to_filter(preset != FormatPreset::All);
    let new_id = pane.id.clone();
    st.cfg.panes.push(pane);

    let mut touched = reorganize_panes_by_smart_filters(&mut st.cfg, work_area);
    if !touched.contains(&new_id) {
        touched.push(new_id);
    }
    st.cfg.panes_hidden = false;
    sync_or_spawn_panes(st, &touched);
    save_config_now(st);
}

unsafe fn edit_pane_rules_for_id(st: &mut AppState, pane_id: &str) {
    let Some(pane_snapshot) = st.cfg.panes.iter().find(|p| p.id == pane_id).cloned() else {
        return;
    };
    let Some(edited) = show_pane_editor_dialog(st.controller_hwnd, &pane_snapshot) else {
        return;
    };
    let mut run_smart_reorg = false;
    if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
        pane.set_active_title(edited.title);
        *pane.active_filter_mut() = edited.filter;
        if pane.active_kind() == PaneKind::FolderPortal {
            refresh_portal_pane(pane);
        } else if pane.active_kind() == PaneKind::VirtualGroup
            && pane.active_filter().auto_collect_desktop
            && pane.active_filter().is_active()
        {
            run_smart_reorg = true;
        }
        if let Some(win) = st.panes.get(pane_id) {
            win.sync_model(pane, &st.cfg.appearance);
        }
    }
    if run_smart_reorg {
        let touched = reorganize_panes_by_smart_filters(&mut st.cfg, primary_work_area());
        sync_or_spawn_panes(st, &touched);
    }
    save_config_now(st);
}

unsafe fn create_new_folder_portal(st: &mut AppState) {
    let Some(folder) = pick_folder_dialog(st.controller_hwnd, "Choose a folder for your live Portal") else {
        return;
    };
    let title = friendly_display_name(Path::new(&folder));
    let (wx, wy, _, _) = primary_work_area();
    let offset = (st.cfg.panes.len() as i32 % 6) * 28;
    let mut pane = PaneModel::new_portal(
        title,
        folder.clone(),
        wx + 72 + offset,
        wy + 72 + offset,
        372,
        276,
    );
    pane.page = st.cfg.active_page;
    pane.items = scan_directory_items(Path::new(&folder), 256);
    let id = pane.id.clone();
    st.cfg.panes.push(pane.clone());
    let snap = build_snap_closure(&st.cfg);
    if let Ok(win) = PaneWindow::create(
        pane,
        st.cfg.appearance.clone(),
        Rc::clone(&st.gfx),
        Rc::clone(&st.icon_cache),
        Rc::clone(&st.pane_actions),
        snap,
        Rc::clone(&st.pane_list),
    ) {
        st.panes.insert(id, win);
    }
    st.cfg.panes_hidden = false;
    sync_pane_visibility(st);
    rebuild_watchers(st);
    save_config_now(st);
}

unsafe fn drain_pending_actions(st: &mut AppState) {
    let actions: Vec<PaneAction> = st.pane_actions.borrow_mut().drain(..).collect();
    let mut changed = false;

    for action in actions {
        match action {
            PaneAction::OpenItem { path } => {
                if st.peek_active {
                    st.peek_active = false;
                    sync_pane_visibility(st);
                }
                let _ = safe_open_item(&path);
            }
            PaneAction::RevealItem { path } => {
                let _ = safe_reveal_in_explorer(&path);
            }
            PaneAction::ShowProperties { path } => {
                let _ = safe_show_properties(&path);
            }
            PaneAction::TogglePinItem { pane_id, path } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if let Some(item) = pane
                        .active_items_mut()
                        .iter_mut()
                        .find(|i| i.path.eq_ignore_ascii_case(&path))
                    {
                        item.pinned = !item.pinned;
                    }
                    let order = pane.active_sort_order();
                    sort_items(pane.active_items_mut(), order);
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::PlaceOnDesktop { pane_id, path } => {
                let already_pinned = st.cfg.panes.iter().any(|p| {
                    p.kind == PaneKind::DesktopPin
                        && p.items.iter().any(|i| i.path.eq_ignore_ascii_case(&path))
                });
                let picked_item = st
                    .cfg
                    .panes
                    .iter()
                    .find(|p| p.id == pane_id)
                    .and_then(|p| {
                        p.active_items()
                            .iter()
                            .find(|i| i.path.eq_ignore_ascii_case(&path))
                            .cloned()
                    });
                if let Some(item) = picked_item {
                    if let Some(src_pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                        if src_pane.active_kind() == PaneKind::VirtualGroup {
                            src_pane
                                .active_items_mut()
                                .retain(|i| !i.path.eq_ignore_ascii_case(&path));
                            if let Some(win) = st.panes.get(&pane_id) {
                                win.sync_model(src_pane, &st.cfg.appearance);
                            }
                            changed = true;
                        }
                    }
                    if !already_pinned && st.cfg.panes.len() < MAX_PANES {
                        let (wx, wy, ww, wh) = primary_work_area();
                        let pin_count = st
                            .cfg
                            .panes
                            .iter()
                            .filter(|p| {
                                p.kind == PaneKind::DesktopPin && p.page == st.cfg.active_page
                            })
                            .count() as i32;
                        let rows_per_col = ((wh - 48) / (DESKTOP_PIN_HEIGHT + 12)).max(1);
                        let col = pin_count / rows_per_col;
                        let row = pin_count % rows_per_col;
                        let x = (wx + ww - DESKTOP_PIN_WIDTH - 24 - col * (DESKTOP_PIN_WIDTH + 12))
                            .max(wx + 12);
                        let y = wy + 24 + row * (DESKTOP_PIN_HEIGHT + 12);

                        let mut pin_pane = PaneModel::new_desktop_pin(item, x, y);
                        pin_pane.page = st.cfg.active_page;
                        let new_id = pin_pane.id.clone();
                        st.cfg.panes.push(pin_pane);
                        sync_or_spawn_panes(st, &[new_id]);
                        changed = true;
                    }
                }
            }
            PaneAction::ReturnPinToPane { pane_id } => {
                let pin_item = st
                    .cfg
                    .panes
                    .iter()
                    .find(|p| p.id == pane_id && p.kind == PaneKind::DesktopPin)
                    .and_then(|p| p.items.first().cloned());
                if let Some(item) = pin_item {
                    st.panes.remove(&pane_id);
                    st.cfg.panes.retain(|p| p.id != pane_id);
                    if let Some(idx) = ensure_new_items_pane(&mut st.cfg, primary_work_area()) {
                        let target_id = {
                            let target = &mut st.cfg.panes[idx];
                            if !target
                                .items
                                .iter()
                                .any(|i| i.path.eq_ignore_ascii_case(&item.path))
                                && target.items.len() < MAX_ITEMS_PER_PANE
                            {
                                target.items.push(item);
                                sort_items(&mut target.items, target.sort_order);
                            }
                            target.id.clone()
                        };
                        sync_or_spawn_panes(st, &[target_id]);
                    }
                    changed = true;
                }
            }
            PaneAction::EmptyRecycleBin => {
                let _ = empty_recycle_bin(st.controller_hwnd);
            }
            PaneAction::RecycleItems { pane_id, paths } => {
                if let Ok(true) = safe_recycle_items(st.controller_hwnd, &paths) {
                    if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                        if pane.kind == PaneKind::DesktopPin {
                            let gone = pane
                                .items
                                .first()
                                .map(|i| !i.is_recycle_bin() && !Path::new(&i.path).exists())
                                .unwrap_or(true);
                            if gone {
                                st.panes.remove(&pane_id);
                                st.cfg.panes.retain(|p| p.id != pane_id);
                                changed = true;
                            }
                        } else {
                            if pane.kind == PaneKind::VirtualGroup {
                                pane.items.retain(|i| {
                                    i.is_recycle_bin() || Path::new(&i.path).exists()
                                });
                            }
                            for tab in &mut pane.extra_tabs {
                                if tab.kind == PaneKind::VirtualGroup {
                                    tab.items.retain(|i| {
                                        i.is_recycle_bin() || Path::new(&i.path).exists()
                                    });
                                }
                            }
                            refresh_portal_pane(pane);
                            if let Some(win) = st.panes.get(&pane_id) {
                                win.sync_model(pane, &st.cfg.appearance);
                            }
                            changed = true;
                        }
                    }
                }
            }
            PaneAction::RemoveItem { pane_id, path } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.active_kind() == PaneKind::VirtualGroup {
                        pane.active_items_mut()
                            .retain(|i| !i.path.eq_ignore_ascii_case(&path));
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        changed = true;
                    }
                }
            }
            PaneAction::RemoveItems { pane_id, paths } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.active_kind() == PaneKind::VirtualGroup {
                        pane.active_items_mut().retain(|i| {
                            !paths.iter().any(|p| p.eq_ignore_ascii_case(&i.path))
                        });
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        changed = true;
                    }
                }
            }
            PaneAction::FilesDropped { pane_id, paths } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.active_kind() == PaneKind::VirtualGroup {
                        let order = pane.active_sort_order();
                        let items = pane.active_items_mut();
                        for p in paths {
                            if items.len() >= MAX_ITEMS_PER_PANE {
                                break;
                            }
                            if !is_safe_user_path(&p) || has_reparse_ancestor(Path::new(&p)) {
                                continue;
                            }
                            if items.iter().any(|i| i.path.eq_ignore_ascii_case(&p)) {
                                continue;
                            }
                            let path_obj = Path::new(&p);
                            let display_name = friendly_display_name(path_obj);
                            let is_dir = path_obj.is_dir();
                            items.push(PaneItem {
                                display_name,
                                path: p,
                                is_dir,
                                pinned: false,
                            });
                        }
                        sort_items(items, order);
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        changed = true;
                    } else if let Some(portal_dir) = pane.active_portal_path().map(str::to_string) {
                        let portal_p = Path::new(&portal_dir);
                        if is_safe_user_path(&portal_dir) && !has_reparse_ancestor(portal_p) {
                            for src in paths {
                                let _ = safe_copy_dropped_file_into_portal(&src, portal_p);
                            }
                        }
                        refresh_portal_pane(pane);
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                    }
                }
            }
            PaneAction::MovedOrResized {
                pane_id,
                x,
                y,
                width,
                height,
            } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.x = x;
                    pane.y = y;
                    pane.width = width;
                    pane.height = height;
                    changed = true;
                }
            }
            PaneAction::ToggleRollUp { pane_id } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.rolled_up = !pane.rolled_up;
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::ToggleLock { pane_id } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.locked = !pane.locked;
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::SetAccent { pane_id, accent } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.accent = accent;
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::SetSortOrder { pane_id, order } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.set_active_sort_order(order);
                    sort_items(pane.active_items_mut(), order);
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::RequestAddFiles { pane_id } => {
                if let Some(path) = pick_file_dialog(st.controller_hwnd, "Add file or shortcut to Pane") {
                    st.pane_actions.borrow_mut().push(PaneAction::FilesDropped {
                        pane_id,
                        paths: vec![path],
                    });
                }
            }
            PaneAction::OpenPortalFolder { pane_id } => {
                if let Some(pane) = st.cfg.panes.iter().find(|p| p.id == pane_id) {
                    if let Some(dir) = pane.active_portal_path() {
                        let _ = safe_open_item(dir);
                    }
                }
            }
            PaneAction::MoveItemsToPane {
                src_pane_id,
                dst_pane_id,
                paths,
            } => {
                if move_items_between_panes(st, &src_pane_id, &dst_pane_id, &paths) {
                    changed = true;
                }
            }
            PaneAction::ItemsDraggedToScreen {
                src_pane_id,
                paths,
                screen_x,
                screen_y,
            } => {
                // Hit-test visible active-page Panes at drop coordinates
                let target_pane_id = st
                    .cfg
                    .panes
                    .iter()
                    .rev()
                    .find(|p| {
                        p.page == st.cfg.active_page
                            && p.kind != PaneKind::DesktopPin
                            && screen_x >= p.x
                            && screen_x <= p.x + p.width
                            && screen_y >= p.y
                            && screen_y
                                <= p.y
                                    + if p.rolled_up {
                                        HEADER_HEIGHT_DIP as i32
                                    } else {
                                        p.height
                                    }
                    })
                    .map(|p| p.id.clone());

                match target_pane_id {
                    Some(dst_id) if dst_id == src_pane_id => {
                        // Dropped back inside the same Pane: keep as-is
                    }
                    Some(dst_id) => {
                        if move_items_between_panes(st, &src_pane_id, &dst_id, &paths) {
                            changed = true;
                        }
                    }
                    None => {
                        // Dropped onto bare desktop wallpaper -> spawn frameless Desktop Pin(s) at cursor!
                        let dragged_items: Vec<PaneItem> = st
                            .cfg
                            .panes
                            .iter()
                            .find(|p| p.id == src_pane_id)
                            .map(|p| {
                                p.active_items()
                                    .iter()
                                    .filter(|i| {
                                        paths.iter().any(|mp| mp.eq_ignore_ascii_case(&i.path))
                                    })
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default();

                        if !dragged_items.is_empty() {
                            let mut spawned_ids = Vec::new();
                            let (wx, wy, ww, wh) = primary_work_area();
                            for (idx, item) in dragged_items.into_iter().enumerate() {
                                if st.cfg.panes.len() >= MAX_PANES {
                                    break;
                                }
                                let already = st.cfg.panes.iter().any(|p| {
                                    p.kind == PaneKind::DesktopPin
                                        && p.items
                                            .iter()
                                            .any(|i| i.path.eq_ignore_ascii_case(&item.path))
                                });
                                if already {
                                    continue;
                                }
                                let px = (screen_x - DESKTOP_PIN_WIDTH / 2 + idx as i32 * 22)
                                    .clamp(wx + 8, (wx + ww - DESKTOP_PIN_WIDTH - 8).max(wx + 8));
                                let py = (screen_y - DESKTOP_PIN_HEIGHT / 2 + idx as i32 * 22)
                                    .clamp(wy + 8, (wy + wh - DESKTOP_PIN_HEIGHT - 8).max(wy + 8));
                                let mut pin = PaneModel::new_desktop_pin(item, px, py);
                                pin.page = st.cfg.active_page;
                                spawned_ids.push(pin.id.clone());
                                st.cfg.panes.push(pin);
                            }
                            if !spawned_ids.is_empty() {
                                if let Some(src) =
                                    st.cfg.panes.iter_mut().find(|p| p.id == src_pane_id)
                                {
                                    if src.active_kind() == PaneKind::VirtualGroup {
                                        src.active_items_mut().retain(|i| {
                                            !paths.iter().any(|mp| mp.eq_ignore_ascii_case(&i.path))
                                        });
                                        if let Some(win) = st.panes.get(&src_pane_id) {
                                            win.sync_model(src, &st.cfg.appearance);
                                        }
                                    }
                                }
                                sync_or_spawn_panes(st, &spawned_ids);
                                changed = true;
                            }
                        }
                    }
                }
            }
            PaneAction::CopyItems { paths } => {
                let _ = copy_paths_to_clipboard(st.controller_hwnd, &paths);
            }
            PaneAction::RenameFileOnDisk { path } => {
                let cur_name = Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                if !cur_name.is_empty() {
                    if let Some(new_name) = show_rename_item_dialog(st.controller_hwnd, &cur_name) {
                        if let Ok(new_path) = safe_rename_file_on_disk(&path, &new_name) {
                            let new_display = friendly_display_name(Path::new(&new_path));
                            for pane in &mut st.cfg.panes {
                                for it in &mut pane.items {
                                    if it.path.eq_ignore_ascii_case(&path) {
                                        it.path = new_path.clone();
                                        it.display_name = new_display.clone();
                                    }
                                }
                                for tab in &mut pane.extra_tabs {
                                    for it in &mut tab.items {
                                        if it.path.eq_ignore_ascii_case(&path) {
                                            it.path = new_path.clone();
                                            it.display_name = new_display.clone();
                                        }
                                    }
                                }
                                refresh_portal_pane(pane);
                            }
                            resync_all_panes(st);
                            changed = true;
                        }
                    }
                }
            }
            PaneAction::SelectTab { pane_id, tab_idx } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.active_tab = tab_idx.min(pane.tab_count().saturating_sub(1));
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::AddVirtualTab { pane_id } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.tab_count() < MAX_TABS_PER_PANE {
                        let tab_num = pane.tab_count() + 1;
                        pane.extra_tabs
                            .push(PaneTab::new_virtual(format!("Tab {tab_num}")));
                        pane.active_tab = pane.tab_count() - 1;
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        changed = true;
                    }
                }
            }
            PaneAction::AddPortalTab { pane_id } => {
                if let Some(folder) =
                    pick_folder_dialog(st.controller_hwnd, "Choose a folder for this Pane Tab")
                {
                    let mut added = false;
                    if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                        if pane.tab_count() < MAX_TABS_PER_PANE {
                            let title = friendly_display_name(Path::new(&folder));
                            let mut tab = PaneTab::new_portal(title, folder.clone());
                            tab.items = scan_directory_items(Path::new(&folder), 256);
                            pane.extra_tabs.push(tab);
                            pane.active_tab = pane.tab_count() - 1;
                            if let Some(win) = st.panes.get(&pane_id) {
                                win.sync_model(pane, &st.cfg.appearance);
                            }
                            added = true;
                            changed = true;
                        }
                    }
                    if added {
                        rebuild_watchers(st);
                    }
                }
            }
            PaneAction::MergePaneAsTab {
                dst_pane_id,
                src_pane_id,
            } => {
                if dst_pane_id != src_pane_id {
                    let src_opt = st
                        .cfg
                        .panes
                        .iter()
                        .position(|p| p.id == src_pane_id && p.kind != PaneKind::DesktopPin)
                        .map(|idx| st.cfg.panes.remove(idx));
                    if let Some(src) = src_opt {
                        st.panes.remove(&src_pane_id);
                        let mut merged = false;
                        if let Some(dst) = st.cfg.panes.iter_mut().find(|p| p.id == dst_pane_id) {
                            if dst.tab_count() < MAX_TABS_PER_PANE {
                                dst.extra_tabs.push(PaneTab {
                                    id: Uuid::new_v4().to_string(),
                                    title: src.title,
                                    kind: src.kind,
                                    portal_path: src.portal_path,
                                    items: src.items,
                                    filter: src.filter,
                                    sort_order: src.sort_order,
                                });
                                for extra in src.extra_tabs {
                                    if dst.tab_count() < MAX_TABS_PER_PANE {
                                        dst.extra_tabs.push(extra);
                                    }
                                }
                                dst.active_tab = dst.tab_count() - 1;
                                if let Some(win) = st.panes.get(&dst_pane_id) {
                                    win.sync_model(dst, &st.cfg.appearance);
                                }
                                merged = true;
                                changed = true;
                            }
                        }
                        if merged {
                            rebuild_watchers(st);
                        }
                    }
                }
            }
            PaneAction::CloseActiveTab { pane_id } => {
                let mut closed = false;
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.has_tabs() {
                        if pane.active_tab == 0 {
                            let promoted = pane.extra_tabs.remove(0);
                            pane.title = promoted.title;
                            pane.kind = promoted.kind;
                            pane.portal_path = promoted.portal_path;
                            pane.items = promoted.items;
                            pane.filter = promoted.filter;
                            pane.sort_order = promoted.sort_order;
                            pane.active_tab = 0;
                        } else {
                            let idx = (pane.active_tab - 1).min(pane.extra_tabs.len() - 1);
                            pane.extra_tabs.remove(idx);
                            pane.active_tab = pane.active_tab.min(pane.tab_count() - 1);
                        }
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        closed = true;
                        changed = true;
                    }
                }
                if closed {
                    rebuild_watchers(st);
                }
            }
            PaneAction::SetCustomOpacity { pane_id, opacity } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.custom_opacity = opacity.map(|v| v.clamp(0.15, 0.95));
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::ToggleAutoHideTitlebar { pane_id } => {
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    pane.auto_hide_titlebar = !pane.auto_hide_titlebar;
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
            }
            PaneAction::ApplyFormatPreset { pane_id, preset } => {
                let mut run_smart_reorg = false;
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    let is_virtual = pane.active_kind() == PaneKind::VirtualGroup;
                    *pane.active_filter_mut() =
                        preset.to_filter(is_virtual && preset != FormatPreset::All);
                    if pane.active_kind() == PaneKind::FolderPortal {
                        refresh_portal_pane(pane);
                    } else if is_virtual && pane.active_filter().auto_collect_desktop {
                        run_smart_reorg = true;
                    }
                    if let Some(win) = st.panes.get(&pane_id) {
                        win.sync_model(pane, &st.cfg.appearance);
                    }
                    changed = true;
                }
                if run_smart_reorg {
                    let touched =
                        reorganize_panes_by_smart_filters(&mut st.cfg, primary_work_area());
                    sync_or_spawn_panes(st, &touched);
                }
            }
            PaneAction::ToggleAutoCollect { pane_id } => {
                let mut run_smart_reorg = false;
                if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                    if pane.active_kind() == PaneKind::VirtualGroup {
                        let f = pane.active_filter_mut();
                        f.auto_collect_desktop = !f.auto_collect_desktop;
                        run_smart_reorg = f.auto_collect_desktop && f.is_active();
                        if let Some(win) = st.panes.get(&pane_id) {
                            win.sync_model(pane, &st.cfg.appearance);
                        }
                        changed = true;
                    }
                }
                if run_smart_reorg {
                    let touched =
                        reorganize_panes_by_smart_filters(&mut st.cfg, primary_work_area());
                    sync_or_spawn_panes(st, &touched);
                }
            }
            PaneAction::EditPaneRules { pane_id } => {
                edit_pane_rules_for_id(st, &pane_id);
            }
            PaneAction::DeletePane { pane_id } => {
                st.panes.remove(&pane_id);
                st.cfg.panes.retain(|p| p.id != pane_id);
                changed = true;
            }
        }
    }

    let page_picks: Vec<usize> = st.page_bar_events.borrow_mut().drain(..).collect();
    if let Some(&target_page) = page_picks.last() {
        if target_page < st.cfg.pages.len() && target_page != st.cfg.active_page {
            st.cfg.active_page = target_page;
            st.cfg.panes_hidden = false;
            sync_pane_visibility(st);
            changed = true;
        }
    }

    let settings_evs: Vec<SettingsEvent> = st.settings_events.borrow_mut().drain(..).collect();
    for ev in settings_evs {
        match ev {
            SettingsEvent::SetTheme(theme) => {
                st.cfg.appearance.theme = theme;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::SetOpacity(op) => {
                st.cfg.appearance.opacity = op;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::SetIconSize(sz) => {
                st.cfg.appearance.icon_size = sz;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::ToggleAnimations => {
                st.cfg.appearance.smooth_animations = !st.cfg.appearance.smooth_animations;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::ToggleSnapToGrid => {
                st.cfg.appearance.snap_to_grid = !st.cfg.appearance.snap_to_grid;
                rebuild_all_panes(st);
                changed = true;
            }
            SettingsEvent::ToggleRollUpOnHover => {
                st.cfg.appearance.roll_up_on_hover = !st.cfg.appearance.roll_up_on_hover;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::ToggleItemCounts => {
                st.cfg.appearance.show_item_counts = !st.cfg.appearance.show_item_counts;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::ToggleChameleon => {
                st.cfg.appearance.chameleon_idle_fade = !st.cfg.appearance.chameleon_idle_fade;
                resync_all_panes(st);
                changed = true;
            }
            SettingsEvent::TogglePageBar => {
                st.cfg.appearance.show_page_bar = !st.cfg.appearance.show_page_bar;
                st.page_bar.sync(&st.cfg, st.peek_active);
                changed = true;
            }
            SettingsEvent::ToggleHideNativeIcons => {
                st.cfg.behavior.hide_native_desktop_icons =
                    !st.cfg.behavior.hide_native_desktop_icons;
                let hide = st.cfg.behavior.hide_native_desktop_icons;
                if set_native_desktop_icons_visible(!hide) {
                    st.hid_native_icons_this_session = hide;
                }
                changed = true;
            }
            SettingsEvent::ToggleDoubleClickHide => {
                st.cfg.behavior.double_click_desktop_quick_hide =
                    !st.cfg.behavior.double_click_desktop_quick_hide;
                sync_mouse_hook(st);
                changed = true;
            }
            SettingsEvent::ToggleRouteNewToInbox => {
                st.cfg.behavior.route_new_to_inbox = !st.cfg.behavior.route_new_to_inbox;
                changed = true;
            }
            SettingsEvent::OpenStartupSettings => {
                let _ = open_windows_startup_settings();
            }
            SettingsEvent::NewPane => create_new_pane(st),
            SettingsEvent::NewSmartPane(preset) => create_smart_pane(st, preset),
            SettingsEvent::NewFolderPortal => create_new_folder_portal(st),
            SettingsEvent::EditPaneRules(pane_id) => edit_pane_rules_for_id(st, &pane_id),
            SettingsEvent::ReorganizeDesktop => {
                let touched = reorganize_panes_by_smart_filters(&mut st.cfg, primary_work_area());
                sync_or_spawn_panes(st, &touched);
                changed = true;
            }
            SettingsEvent::TidyLayout => {
                let touched = auto_tidy_active_page(&mut st.cfg, primary_work_area());
                sync_or_spawn_panes(st, &touched);
                changed = true;
            }
            SettingsEvent::SaveSnapshot => save_snapshot(st, "Manual Snapshot".to_string()),
            SettingsEvent::ExportBackup => export_layout_backup_dialog(st),
            SettingsEvent::ImportBackup => import_layout_backup_dialog(st),
            SettingsEvent::CheckUpdates => trigger_update_check(st),
            SettingsEvent::OpenUpdateRelease => open_pending_update_release(st),
        }
    }

    if changed {
        save_config_now(st);
    }
}

unsafe fn resync_all_panes(st: &AppState) {
    for pane in &st.cfg.panes {
        if let Some(win) = st.panes.get(&pane.id) {
            win.sync_model(pane, &st.cfg.appearance);
        }
    }
    st.page_bar.sync(&st.cfg, st.peek_active);
}

unsafe fn move_items_between_panes(
    st: &mut AppState,
    src_pane_id: &str,
    dst_pane_id: &str,
    paths: &[String],
) -> bool {
    if src_pane_id == dst_pane_id || paths.is_empty() {
        return false;
    }
    let moved_items: Vec<PaneItem> = st
        .cfg
        .panes
        .iter()
        .find(|p| p.id == src_pane_id)
        .map(|p| {
            p.active_items()
                .iter()
                .filter(|i| paths.iter().any(|mp| mp.eq_ignore_ascii_case(&i.path)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if moved_items.is_empty() {
        return false;
    }

    let mut moved_ok = false;
    if let Some(dst) = st.cfg.panes.iter_mut().find(|p| p.id == dst_pane_id) {
        if dst.active_kind() == PaneKind::VirtualGroup {
            let order = dst.active_sort_order();
            let items = dst.active_items_mut();
            for item in &moved_items {
                if items.len() >= MAX_ITEMS_PER_PANE {
                    break;
                }
                if !items.iter().any(|i| i.path.eq_ignore_ascii_case(&item.path)) {
                    items.push(item.clone());
                }
            }
            sort_items(items, order);
            if let Some(win) = st.panes.get(dst_pane_id) {
                win.sync_model(dst, &st.cfg.appearance);
            }
            moved_ok = true;
        } else if let Some(portal_dir) = dst.active_portal_path().map(str::to_string) {
            let portal_p = Path::new(&portal_dir);
            if is_safe_user_path(&portal_dir) && !has_reparse_ancestor(portal_p) {
                for item in &moved_items {
                    let _ = safe_copy_dropped_file_into_portal(&item.path, portal_p);
                }
                refresh_portal_pane(dst);
                if let Some(win) = st.panes.get(dst_pane_id) {
                    win.sync_model(dst, &st.cfg.appearance);
                }
                moved_ok = true;
            }
        }
    }

    if moved_ok {
        if let Some(src) = st.cfg.panes.iter_mut().find(|p| p.id == src_pane_id) {
            if src.active_kind() == PaneKind::VirtualGroup {
                src.active_items_mut()
                    .retain(|i| !paths.iter().any(|mp| mp.eq_ignore_ascii_case(&i.path)));
                if let Some(win) = st.panes.get(src_pane_id) {
                    win.sync_model(src, &st.cfg.appearance);
                }
            }
        }
    }
    moved_ok
}

unsafe fn export_layout_backup_dialog(st: &mut AppState) {
    if let Some(dst) = pick_save_json_dialog(st.controller_hwnd, "muntin-layout-backup.json") {
        let _ = ConfigStore::export_backup(&st.cfg, Path::new(&dst));
    }
}

unsafe fn import_layout_backup_dialog(st: &mut AppState) {
    let Some(src) = pick_open_json_dialog(st.controller_hwnd) else {
        return;
    };
    let Ok(mut imported) = ConfigStore::import_backup(Path::new(&src)) else {
        return;
    };
    for pane in &mut imported.panes {
        if pane.kind == PaneKind::FolderPortal
            || pane.extra_tabs.iter().any(|t| t.kind == PaneKind::FolderPortal)
        {
            refresh_portal_pane(pane);
        }
    }
    st.cfg = imported;
    rebuild_all_panes(st);
    rebuild_watchers(st);
    sync_mouse_hook(st);
    st.page_bar.sync(&st.cfg, st.peek_active);
    save_config_now(st);
}

/// Syncs modified Panes and immediately spawns live `PaneWindow`s for newly auto-created ones
/// (such as `"New Items"` or newly created `DesktopPin`s).
unsafe fn sync_or_spawn_panes(st: &mut AppState, pane_ids: &[String]) {
    for id in pane_ids {
        let Some(pane) = st.cfg.panes.iter().find(|p| &p.id == id).cloned() else {
            continue;
        };
        if let Some(win) = st.panes.get(id) {
            win.sync_model(&pane, &st.cfg.appearance);
        } else {
            let snap = build_snap_closure(&st.cfg);
            if let Ok(win) = PaneWindow::create(
                pane.clone(),
                st.cfg.appearance.clone(),
                Rc::clone(&st.gfx),
                Rc::clone(&st.icon_cache),
                Rc::clone(&st.pane_actions),
                snap,
                Rc::clone(&st.pane_list),
            ) {
                let show = !st.cfg.panes_hidden && pane.page == st.cfg.active_page;
                win.set_visible(show);
                if show {
                    win.set_peek(st.peek_active);
                }
                st.panes.insert(pane.id, win);
            }
        }
    }
}

unsafe fn handle_tray_command(st: &mut AppState, cmd: u32) {
    match cmd {
        TRAY_CMD_NEW_PANE => create_new_pane(st),
        TRAY_CMD_NEW_PORTAL => create_new_folder_portal(st),
        TRAY_CMD_OPEN_RECYCLE_BIN => {
            let _ = safe_open_item(RECYCLE_BIN_VIRTUAL_PATH);
        }
        TRAY_CMD_SEARCH => st.search.toggle(&st.cfg),
        TRAY_CMD_PEEK => {
            st.peek_active = !st.peek_active;
            if st.peek_active {
                st.cfg.panes_hidden = false;
            }
            sync_pane_visibility(st);
        }
        TRAY_CMD_TOGGLE_HIDE_PANES => {
            st.cfg.panes_hidden = !st.cfg.panes_hidden;
            sync_pane_visibility(st);
            save_config_now(st);
        }
        TRAY_CMD_TOGGLE_NATIVE_ICONS => {
            let currently_visible = are_native_desktop_icons_visible().unwrap_or(true);
            let hide_next = currently_visible;
            if set_native_desktop_icons_visible(!hide_next) {
                st.hid_native_icons_this_session = hide_next;
            }
            st.cfg.behavior.hide_native_desktop_icons = hide_next;
            save_config_now(st);
        }
        TRAY_CMD_SAVE_SNAPSHOT => save_snapshot(st, "Manual Snapshot".to_string()),
        TRAY_CMD_RESTORE_SNAPSHOT => restore_snapshot_by_sig_or_latest(st, None),
        TRAY_CMD_EXPORT_BACKUP => export_layout_backup_dialog(st),
        TRAY_CMD_IMPORT_BACKUP => import_layout_backup_dialog(st),
        TRAY_CMD_REIMPORT_DESKTOP => {
            let touched = route_new_desktop_items(&mut st.cfg, primary_work_area());
            sync_or_spawn_panes(st, &touched);
            save_config_now(st);
        }
        TRAY_CMD_REORGANIZE => {
            let touched = reorganize_panes_by_smart_filters(&mut st.cfg, primary_work_area());
            sync_or_spawn_panes(st, &touched);
            save_config_now(st);
        }
        TRAY_CMD_TIDY_LAYOUT => {
            let touched = auto_tidy_active_page(&mut st.cfg, primary_work_area());
            sync_or_spawn_panes(st, &touched);
            save_config_now(st);
        }
        TRAY_CMD_SETTINGS => st
            .settings
            .show(&st.cfg, st.icon_cache.borrow().len()),
        TRAY_CMD_CHECK_UPDATES => {
            st.settings
                .show(&st.cfg, st.icon_cache.borrow().len());
            trigger_update_check(st);
        }
        TRAY_CMD_QUIT => {
            PostQuitMessage(0);
        }
        c if c >= TRAY_CMD_PAGE_BASE
            && (c - TRAY_CMD_PAGE_BASE) < st.cfg.pages.len() as u32 =>
        {
            st.cfg.active_page = (c - TRAY_CMD_PAGE_BASE) as usize;
            st.cfg.panes_hidden = false;
            sync_pane_visibility(st);
            save_config_now(st);
        }
        _ => {}
    }
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    if msg == st.wakeup_msg {
        st.settings
            .show(&st.cfg, st.icon_cache.borrow().len());
        return LRESULT(0);
    }

    match msg {
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP {
                if let Some(ref tray) = st.tray {
                    let native_vis = are_native_desktop_icons_visible().unwrap_or(true);
                    let cmd = tray.show_menu(&st.cfg, native_vis);
                    if cmd != 0 {
                        handle_tray_command(st, cmd);
                    }
                }
            } else if event == WM_LBUTTONDBLCLK {
                st.settings
                    .show(&st.cfg, st.icon_cache.borrow().len());
            }
            LRESULT(0)
        }

        WM_HOTKEY => {
            match wparam.0 as i32 {
                HK_PEEK => handle_tray_command(st, TRAY_CMD_PEEK),
                HK_SEARCH => st.search.toggle(&st.cfg),
                HK_QUICK_HIDE => handle_tray_command(st, TRAY_CMD_TOGGLE_HIDE_PANES),
                HK_PAGE_PREV => {
                    let len = st.cfg.pages.len().max(1);
                    st.cfg.active_page = if st.cfg.active_page == 0 {
                        len - 1
                    } else {
                        st.cfg.active_page - 1
                    };
                    st.cfg.panes_hidden = false;
                    sync_pane_visibility(st);
                    save_config_now(st);
                }
                HK_PAGE_NEXT => {
                    let len = st.cfg.pages.len().max(1);
                    st.cfg.active_page = (st.cfg.active_page + 1) % len;
                    st.cfg.panes_hidden = false;
                    sync_pane_visibility(st);
                    save_config_now(st);
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_APP_DESKTOP_DBLCLICK => {
            if wparam.0 == app_msg_token() {
                handle_tray_command(st, TRAY_CMD_TOGGLE_HIDE_PANES);
            }
            LRESULT(0)
        }

        WM_APP_DRAIN => {
            if wparam.0 == app_msg_token() {
                drain_pending_actions(st);
            }
            LRESULT(0)
        }

        WM_APP_WATCH => {
            if wparam.0 != app_msg_token() {
                return LRESULT(0);
            }
            let mut changed = false;
            while let Ok(ev) = st.watch_rx.try_recv() {
                match ev {
                    WatchEvent::DesktopChanged => {
                        let touched = route_new_desktop_items(&mut st.cfg, primary_work_area());
                        if !touched.is_empty() {
                            sync_or_spawn_panes(st, &touched);
                            changed = true;
                        }
                    }
                    WatchEvent::PortalChanged { pane_id } => {
                        if let Some(pane) = st.cfg.panes.iter_mut().find(|p| p.id == pane_id) {
                            if refresh_portal_pane(pane) {
                                if let Some(win) = st.panes.get(&pane_id) {
                                    win.sync_model(pane, &st.cfg.appearance);
                                }
                            }
                        }
                    }
                }
            }
            if changed {
                save_config_now(st);
            }
            LRESULT(0)
        }

        WM_APP_UPDATE_RESULT => {
            if wparam.0 != app_msg_token() {
                return LRESULT(0);
            }
            while let Ok(msg) = st.update_rx.try_recv() {
                match msg {
                    UpdateThreadMsg::Status(text) => {
                        st.settings.set_update_status(text, None);
                    }
                    #[cfg(feature = "standalone-updater")]
                    UpdateThreadMsg::Available(info) => {
                        let status = format!(
                            "v{} available (current v{}) — {} verified on GitHub Releases",
                            info.latest_version, info.current_version, info.asset_name
                        );
                        let ver = info.latest_version.clone();
                        st.pending_update = Some(info);
                        st.settings.set_update_status(status, Some(ver));
                    }
                }
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE => {
            let prev = st.last_monitor_sig.clone();
            let next = monitor_topology_signature();
            if next != prev {
                save_snapshot(st, format!("Auto ({prev})"));
                st.last_monitor_sig = next.clone();
                restore_snapshot_by_sig_or_latest(st, Some(&next));
                for win in st.panes.values() {
                    win.ensure_desktop_zorder();
                }
                st.page_bar.sync(&st.cfg, st.peek_active);
                st.page_bar.ensure_desktop_zorder();
            }
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Safely copies a single dropped local regular file into a Folder Portal without TOCTOU overwrites,
/// symlink/junction redirection, NTFS ADS injection, or unbounded disk writes.
fn safe_copy_dropped_file_into_portal(src: &str, portal_dir: &Path) -> Result<()> {
    if !is_safe_user_path(src) {
        return Ok(());
    }
    let src_p = Path::new(src);
    if has_reparse_ancestor(src_p) || has_reparse_ancestor(portal_dir) {
        return Ok(());
    }
    let meta = fs::symlink_metadata(src_p)?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_PORTAL_DROP_COPY_BYTES {
        return Ok(());
    }
    let Some(name_os) = src_p.file_name() else {
        return Ok(());
    };
    let name_str = name_os.to_string_lossy();
    if name_str.contains(':') || name_str.contains("..") {
        return Ok(());
    }
    let dst = portal_dir.join(name_os);
    if is_reparse_point(&dst) {
        return Ok(());
    }

    let mut reader = File::open(src_p)?;
    // `create_new(true)` is atomic on NTFS: fails if file or dangling symlink already exists!
    let mut writer = OpenOptions::new().write(true).create_new(true).open(&dst)?;
    let mut limited = std::io::Read::take(&mut reader, MAX_PORTAL_DROP_COPY_BYTES + 1);
    let copied = std::io::copy(&mut limited, &mut writer)?;
    if copied > MAX_PORTAL_DROP_COPY_BYTES {
        drop(writer);
        let _ = fs::remove_file(&dst);
    }
    Ok(())
}
