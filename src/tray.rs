//! Native Windows System Tray icon & crisp context menu for Muntin.

use crate::desktop::to_wide;
use crate::error::Result;
use crate::model::AppConfig;
use crate::win_raii::OwnedHmenu;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, GetCursorPos, LoadIconW, LoadImageW, SetForegroundWindow,
    TrackPopupMenu, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP,
};

pub const WM_TRAY_CALLBACK: u32 = WM_APP + 10;

pub const TRAY_CMD_NEW_PANE: u32 = 3001;
pub const TRAY_CMD_NEW_PORTAL: u32 = 3002;
pub const TRAY_CMD_SEARCH: u32 = 3003;
pub const TRAY_CMD_PEEK: u32 = 3004;
pub const TRAY_CMD_TOGGLE_HIDE_PANES: u32 = 3005;
pub const TRAY_CMD_TOGGLE_NATIVE_ICONS: u32 = 3006;
pub const TRAY_CMD_SAVE_SNAPSHOT: u32 = 3007;
pub const TRAY_CMD_RESTORE_SNAPSHOT: u32 = 3008;
pub const TRAY_CMD_REIMPORT_DESKTOP: u32 = 3009;
pub const TRAY_CMD_SETTINGS: u32 = 3010;
pub const TRAY_CMD_CHECK_UPDATES: u32 = 3011;
pub const TRAY_CMD_QUIT: u32 = 3012;
pub const TRAY_CMD_OPEN_RECYCLE_BIN: u32 = 3013;
pub const TRAY_CMD_REORGANIZE: u32 = 3014;
pub const TRAY_CMD_TIDY_LAYOUT: u32 = 3015;
pub const TRAY_CMD_EXPORT_BACKUP: u32 = 3016;
pub const TRAY_CMD_IMPORT_BACKUP: u32 = 3017;
pub const TRAY_CMD_PAGE_BASE: u32 = 3100;

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let icon = load_app_icon();
        let mut tip = [0u16; 128];
        let text: Vec<u16> = "Muntin — Desktop Organizer".encode_utf16().collect();
        let n = text.len().min(tip.len() - 1);
        tip[..n].copy_from_slice(&text[..n]);

        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: icon,
            szTip: tip,
            ..Default::default()
        };

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool();
        Ok(Self { hwnd, added: ok })
    }

    pub fn show_menu(&self, cfg: &AppConfig, native_icons_visible: bool) -> u32 {
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return 0;
            };
            let menu = OwnedHmenu(hmenu);

            append(menu.0, TRAY_CMD_NEW_PANE, "New Glass Pane");
            append(menu.0, TRAY_CMD_NEW_PORTAL, "Add Folder Portal...");
            append(menu.0, TRAY_CMD_OPEN_RECYCLE_BIN, "Open Recycle Bin");
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

            append(menu.0, TRAY_CMD_SEARCH, "Quick Search  (Ctrl+Alt+F)");
            append(menu.0, TRAY_CMD_PEEK, "Peek Panes on Top  (Ctrl+Alt+Space)");
            append_checked(
                menu.0,
                TRAY_CMD_TOGGLE_HIDE_PANES,
                "Hide All Panes  (Ctrl+Alt+H)",
                cfg.panes_hidden,
            );
            append_checked(
                menu.0,
                TRAY_CMD_TOGGLE_NATIVE_ICONS,
                "Hide Native Windows Desktop Icons",
                !native_icons_visible,
            );
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

            for (idx, page) in cfg.pages.iter().enumerate() {
                append_checked(
                    menu.0,
                    TRAY_CMD_PAGE_BASE + idx as u32,
                    &format!("Page: {page}"),
                    idx == cfg.active_page,
                );
            }
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

            append(menu.0, TRAY_CMD_SAVE_SNAPSHOT, "Save Layout Snapshot");
            if !cfg.snapshots.is_empty() {
                append(menu.0, TRAY_CMD_RESTORE_SNAPSHOT, "Restore Latest Snapshot");
            }
            append(menu.0, TRAY_CMD_EXPORT_BACKUP, "Export Layout Backup (.json)...");
            append(menu.0, TRAY_CMD_IMPORT_BACKUP, "Import Layout Backup (.json)...");
            append(menu.0, TRAY_CMD_REIMPORT_DESKTOP, "Sync New Desktop Items");
            append(menu.0, TRAY_CMD_REORGANIZE, "Re-Organize Desktop by Pane Rules");
            append(menu.0, TRAY_CMD_TIDY_LAYOUT, "Tidy Pane Layout (Align Grid)");
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());

            append(menu.0, TRAY_CMD_SETTINGS, "Muntin Studio & Settings...");
            append(menu.0, TRAY_CMD_CHECK_UPDATES, "Check for Updates...");
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
            append(menu.0, TRAY_CMD_QUIT, "Quit Muntin");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            TrackPopupMenu(
                menu.0,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            )
            .0 as u32
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }
}

pub fn load_app_icon() -> HICON {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        // Resource ID 1 is embedded by winresource when assets/muntin.ico exists
        if let Ok(handle) = LoadImageW(
            hinst,
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTSIZE | LR_SHARED,
        ) {
            if !handle.is_invalid() {
                return HICON(handle.0);
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

unsafe fn append(menu: HMENU, id: u32, text: &str) {
    let w = to_wide(text);
    let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
}

unsafe fn append_checked(menu: HMENU, id: u32, text: &str, checked: bool) {
    let w = to_wide(text);
    let flags = if checked {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
}
