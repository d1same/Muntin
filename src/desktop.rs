//! Store-safe Windows desktop integration (zero DLL injection):
//! - Monitor work-area discovery & display signature
//! - Native desktop icon visibility query & 1-click toggle
//! - Safe Shell item launching, `SHOpenFolderAndSelectItems`, and native file/folder pickers
//! - Process RAM & GDI/USER handle diagnostics

use crate::error::{MuntinError, Result};
use crate::model::RECYCLE_BIN_VIRTUAL_PATH;
use crate::rules::{has_reparse_ancestor, is_safe_user_path};
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, ILCreateFromPathW, ILFree, SHEmptyRecycleBinW,
    SHFileOperationW, SHOpenFolderAndSelectItems, ShellExecuteExW, FOF_ALLOWUNDO, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FO_DELETE, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetParent, GetShellWindow, GetWindowThreadProcessId,
    IsWindowVisible, SendMessageW, SystemParametersInfoW, SPI_GETWORKAREA, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_COMMAND,
};

#[derive(Debug, Clone, Copy)]
pub struct RuntimeDiagnostics {
    pub working_set_kb: u64,
    pub gdi_objects: u32,
    pub user_objects: u32,
}

pub fn collect_diagnostics() -> RuntimeDiagnostics {
    unsafe {
        let proc = GetCurrentProcess();
        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let ws_kb = if K32GetProcessMemoryInfo(proc, &mut pmc, pmc.cb).as_bool() {
            (pmc.WorkingSetSize as u64) / 1024
        } else {
            0
        };
        let gdi = GetGuiResources(proc, GR_GDIOBJECTS);
        let user = GetGuiResources(proc, GR_USEROBJECTS);
        RuntimeDiagnostics {
            working_set_kb: ws_kb,
            gdi_objects: gdi,
            user_objects: user,
        }
    }
}

/// Gently asks Windows to trim unused transient working-set pages (safe during idle/hide).
pub fn trim_working_set() {
    unsafe {
        let proc = GetCurrentProcess();
        let _ = SetProcessWorkingSetSizeEx(
            proc,
            usize::MAX,
            usize::MAX,
            windows::Win32::System::Memory::SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

/// Returns `(x, y, width, height)` of the primary monitor work area (excluding Taskbar).
pub fn primary_work_area() -> (i32, i32, i32, i32) {
    let mut rc = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() && rc.right > rc.left && rc.bottom > rc.top {
        (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
    } else {
        (0, 0, 1920, 1040)
    }
}

/// Builds a deterministic monitor-topology signature string (e.g. `1920x1080@0,0|2560x1440@1920,0`)
/// used to auto-restore per-monitor-configuration layout snapshots.
pub fn monitor_topology_signature() -> String {
    let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
    unsafe extern "system" fn enum_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _lprect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<(i32, i32, i32, i32)>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            list.push((r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_cb),
            LPARAM(&mut rects as *mut _ as isize),
        );
    }
    rects.sort_unstable();
    if rects.is_empty() {
        return "default".to_string();
    }
    rects
        .into_iter()
        .map(|(x, y, w, h)| format!("{w}x{h}@{x},{y}"))
        .collect::<Vec<_>>()
        .join("|")
}

/// Finds `SHELLDLL_DefView` on the Windows Desktop (works on Windows 10 and Windows 11 24H2/26300).
pub fn find_desktop_defview() -> Option<HWND> {
    unsafe {
        let progman_cls = to_wide("Progman");
        let defview_cls = to_wide("SHELLDLL_DefView");
        if let Ok(progman) = FindWindowW(PCWSTR(progman_cls.as_ptr()), PCWSTR::null()) {
            if let Ok(defview) = FindWindowExW(
                progman,
                HWND::default(),
                PCWSTR(defview_cls.as_ptr()),
                PCWSTR::null(),
            ) {
                if !defview.is_invalid() {
                    return Some(defview);
                }
            }
        }

        // Fallback: enumerate top-level WorkerW windows looking for SHELLDLL_DefView child
        let mut found = HWND::default();
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let defview_cls: [u16; 17] = [
                b'S' as u16,
                b'H' as u16,
                b'E' as u16,
                b'L' as u16,
                b'L' as u16,
                b'D' as u16,
                b'L' as u16,
                b'L' as u16,
                b'_' as u16,
                b'D' as u16,
                b'e' as u16,
                b'f' as u16,
                b'V' as u16,
                b'i' as u16,
                b'e' as u16,
                b'w' as u16,
                0,
            ];
            if let Ok(dv) = FindWindowExW(
                hwnd,
                HWND::default(),
                PCWSTR(defview_cls.as_ptr()),
                PCWSTR::null(),
            ) {
                if !dv.is_invalid() {
                    *(lparam.0 as *mut HWND) = dv;
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut found as *mut HWND as isize));
        if !found.is_invalid() {
            Some(found)
        } else {
            None
        }
    }
}

/// Verifies that `hwnd` is genuinely part of the Windows Desktop shell view
/// (`SHELLDLL_DefView`, its direct `SysListView32` child, or its direct `Progman`/`WorkerW` parent)
/// AND belongs to the same Explorer shell process as `GetShellWindow()`.
pub fn is_desktop_shell_hwnd(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let Some(defview) = find_desktop_defview() else {
        return false;
    };
    unsafe {
        let shell_win = GetShellWindow();
        if shell_win.is_invalid() {
            return false;
        }
        let mut shell_pid: u32 = 0;
        let mut target_pid: u32 = 0;
        GetWindowThreadProcessId(shell_win, Some(&mut shell_pid));
        GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
        if shell_pid == 0 || target_pid != shell_pid {
            return false;
        }

        if hwnd == defview || hwnd == shell_win {
            return true;
        }
        if let Ok(parent) = GetParent(hwnd) {
            if parent == defview {
                return true;
            }
        }
        if let Ok(defview_parent) = GetParent(defview) {
            if hwnd == defview_parent {
                return true;
            }
        }
        false
    }
}

/// Queries whether Windows native desktop icons are currently visible.
pub fn are_native_desktop_icons_visible() -> Option<bool> {
    let defview = find_desktop_defview()?;
    let lv_cls = to_wide("SysListView32");
    unsafe {
        let lv = FindWindowExW(
            defview,
            HWND::default(),
            PCWSTR(lv_cls.as_ptr()),
            PCWSTR::null(),
        )
        .ok()?;
        Some(IsWindowVisible(lv).as_bool())
    }
}

/// Sets native Windows desktop icons visibility cleanly using the documented Explorer view toggle.
/// Zero DLL injection, non-destructive.
pub fn set_native_desktop_icons_visible(visible: bool) -> bool {
    let Some(defview) = find_desktop_defview() else {
        return false;
    };
    let current = are_native_desktop_icons_visible().unwrap_or(true);
    if current == visible {
        return true;
    }
    // 0x7402 = standard Explorer SHELLDLL_DefView "Show desktop icons" command ID
    unsafe {
        let _ = SendMessageW(defview, WM_COMMAND, WPARAM(0x7402), LPARAM(0));
    }
    true
}

/// Safely opens a local non-reparse file, folder, or shortcut via `ShellExecuteExW` (`open` verb only).
/// Never invokes `cmd.exe` or PowerShell; rejects non-local/device/reparse paths and sets explicit `lpDirectory`.
pub fn safe_open_item(path: &str) -> Result<()> {
    if !is_safe_user_path(path) {
        return Err(MuntinError::Security(format!(
            "Blocked opening unsafe path: {path}"
        )));
    }
    if path == RECYCLE_BIN_VIRTUAL_PATH {
        let verb = to_wide("open");
        let target = to_wide(RECYCLE_BIN_VIRTUAL_PATH);
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(target.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            ShellExecuteExW(&mut sei)?;
        }
        return Ok(());
    }
    let p = Path::new(path);
    if has_reparse_ancestor(p) {
        return Err(MuntinError::Security(
            "Blocked opening symlink or junction target".into(),
        ));
    }
    if !p.exists() {
        return Err(MuntinError::Validation(format!(
            "Item no longer exists on disk: {path}"
        )));
    }

    let verb = to_wide("open");
    let file = to_wide(path);
    let parent_dir_w = p
        .parent()
        .map(|d| to_wide(&d.to_string_lossy()))
        .unwrap_or_else(|| to_wide(""));
    let lp_dir = if parent_dir_w.len() > 1 {
        PCWSTR(parent_dir_w.as_ptr())
    } else {
        PCWSTR::null()
    };

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: lp_dir,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut sei)?;
    }
    Ok(())
}

/// Safely opens the Windows Properties dialog for a local non-reparse item.
pub fn safe_show_properties(path: &str) -> Result<()> {
    let p = Path::new(path);
    if !is_safe_user_path(path) || has_reparse_ancestor(p) || !p.exists() {
        return Err(MuntinError::Security("Invalid path for properties".into()));
    }
    let verb = to_wide("properties");
    let file = to_wide(path);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut sei)?;
    }
    Ok(())
}

/// Opens the native Windows Empty Recycle Bin confirmation dialog.
pub fn empty_recycle_bin(hwnd: HWND) -> Result<()> {
    unsafe {
        let _ = SHEmptyRecycleBinW(hwnd, PCWSTR::null(), 0);
    }
    Ok(())
}

/// Safely moves one or more validated local non-reparse files/folders to the Windows Recycle Bin
/// via native `SHFileOperationW` (`FO_DELETE | FOF_ALLOWUNDO`) with Windows' standard confirmation.
/// Returns `Ok(true)` if the operation succeeded and was not aborted by the user.
pub fn safe_recycle_items(hwnd: HWND, paths: &[String]) -> Result<bool> {
    let mut wide_list: Vec<u16> = Vec::new();
    let mut valid_count = 0usize;

    for raw in paths {
        if raw == RECYCLE_BIN_VIRTUAL_PATH || !is_safe_user_path(raw) {
            continue;
        }
        let p = Path::new(raw);
        if has_reparse_ancestor(p) || !p.exists() {
            continue;
        }
        wide_list.extend(raw.encode_utf16());
        wide_list.push(0);
        valid_count += 1;
    }

    if valid_count == 0 {
        return Ok(false);
    }
    // SHFileOperationW requires a double-NUL-terminated list of paths
    wide_list.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide_list.as_ptr()),
        fFlags: FOF_ALLOWUNDO.0 as u16,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    Ok(rc == 0 && !op.fAnyOperationsAborted.as_bool())
}

/// Safely reveals an item in Windows Explorer using `SHOpenFolderAndSelectItems` (PIDL API,
/// immune to command-line argument injection).
pub fn safe_reveal_in_explorer(path: &str) -> Result<()> {
    let p = Path::new(path);
    if !is_safe_user_path(path) || has_reparse_ancestor(p) || !p.exists() {
        return Err(MuntinError::Security(
            "Invalid path for Explorer reveal".into(),
        ));
    }
    let wide = to_wide(path);
    unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if pidl.is_null() {
            return Err(MuntinError::Validation("Could not create shell PIDL".into()));
        }
        let res = SHOpenFolderAndSelectItems(pidl, None, 0);
        ILFree(Some(pidl));
        res?;
    }
    Ok(())
}

/// Safely opens strictly allowlisted Microsoft Store or official Muntin GitHub Release URIs only.
pub fn safe_open_store_updates_url(url: &str) -> Result<()> {
    let allowed = matches!(
        url,
        "ms-windows-store://downloadsandupdates"
            | "https://github.com/d1same/Muntin/releases/latest"
    );
    if !allowed
        || url.len() > 256
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        return Err(MuntinError::Security(
            "Blocked disallowed external URI".into(),
        ));
    }
    let verb = to_wide("open");
    let target = to_wide(url);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(target.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut sei)?;
    }
    Ok(())
}

/// Opens a native Windows 11 folder picker dialog (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
pub fn pick_folder_dialog(owner: HWND, title: &str) -> Option<String> {
    pick_dialog_inner(owner, title, true)
}

/// Opens a native Windows 11 file picker dialog (`IFileOpenDialog`).
pub fn pick_file_dialog(owner: HWND, title: &str) -> Option<String> {
    pick_dialog_inner(owner, title, false)
}

fn pick_dialog_inner(owner: HWND, title: &str, folder_only: bool) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dialog.GetOptions().ok()?;
        opts |= FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
        if folder_only {
            opts |= FOS_PICKFOLDERS;
        }
        dialog.SetOptions(opts).ok()?;
        let title_w = to_wide(title);
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        path_str.filter(|p| is_safe_user_path(p))
    }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}
