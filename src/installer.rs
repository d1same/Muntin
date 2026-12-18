//! Standalone 1-click installer/uninstaller, Start-with-Windows integration,
//! and Microsoft Store MSIX package identity detection.

use crate::desktop::{set_native_desktop_icons_visible, to_wide};
use crate::error::{MuntinError, Result};
use crate::rules::{has_reparse_ancestor, is_reparse_point, is_safe_user_path};
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Muntin";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_VALUE_NAME: &str = "Muntin";

/// Returns `true` when running inside a packaged MSIX container (Microsoft Store or sideloaded MSIX).
/// In Store mode, self-updating binaries MUST be disabled (Store Policy 10.2.1).
pub fn is_packaged_msix() -> bool {
    let mut len: u32 = 0;
    let err = unsafe { GetCurrentPackageFullName(&mut len, windows::core::PWSTR::null()) };
    err == ERROR_INSUFFICIENT_BUFFER
}

pub fn standalone_install_dir() -> Result<PathBuf> {
    let local = std::env::var("LOCALAPPDATA").map_err(|_| {
        MuntinError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "LOCALAPPDATA is unavailable",
        ))
    })?;
    if !is_safe_user_path(&local) {
        return Err(MuntinError::Security(
            "LOCALAPPDATA path failed validation".into(),
        ));
    }
    Ok(PathBuf::from(local).join("Programs").join("Muntin"))
}

pub fn standalone_installed_exe() -> Result<PathBuf> {
    Ok(standalone_install_dir()?.join("muntin.exe"))
}

/// Installs Muntin cleanly into `%LOCALAPPDATA%\Programs\Muntin` with zero UAC elevation,
/// creates a Start Menu shortcut, and registers Add/Remove Programs.
pub fn install_standalone() -> Result<PathBuf> {
    if is_packaged_msix() {
        return Err(MuntinError::Validation(
            "Muntin is already installed as an MSIX package".into(),
        ));
    }

    let current_exe = std::env::current_exe()?;
    let install_dir = standalone_install_dir()?;
    if has_reparse_ancestor(&install_dir) {
        return Err(MuntinError::Security(
            "Refusing to install through a symlink or junction".into(),
        ));
    }
    fs::create_dir_all(&install_dir)?;
    let target_exe = install_dir.join("muntin.exe");
    if is_reparse_point(&install_dir) || is_reparse_point(&target_exe) {
        return Err(MuntinError::Security(
            "Install target must not be a symlink or junction".into(),
        ));
    }

    let same_path = match (fs::canonicalize(&current_exe), fs::canonicalize(&target_exe)) {
        (Ok(a), Ok(b)) => a == b,
        _ => current_exe
            .to_string_lossy()
            .eq_ignore_ascii_case(&target_exe.to_string_lossy()),
    };
    if !same_path {
        fs::copy(&current_exe, &target_exe)?;
    }

    register_uninstall_entry(&target_exe, &install_dir)?;
    let _ = create_start_menu_shortcut(&target_exe);
    Ok(target_exe)
}

/// Cleanly removes Start Menu shortcut, Startup key, and Add/Remove Programs registration,
/// and guarantees native Windows desktop icons are visible again!
pub fn uninstall_standalone() -> Result<()> {
    if is_packaged_msix() {
        return Err(MuntinError::Validation(
            "Uninstall MSIX builds via Windows Settings > Installed Apps".into(),
        ));
    }

    // Always restore native desktop icons so the user never gets stuck with hidden icons.
    let _ = set_native_desktop_icons_visible(true);
    let _ = set_start_with_windows(false);

    unsafe {
        let sub = to_wide(UNINSTALL_SUBKEY);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()));
    }

    if let Some(lnk) = start_menu_shortcut_path() {
        if !has_reparse_ancestor(&lnk) {
            let _ = fs::remove_file(lnk);
        }
    }

    if let (Ok(cur), Ok(installed)) = (std::env::current_exe(), standalone_installed_exe()) {
        if !has_reparse_ancestor(&installed) {
            let same = match (fs::canonicalize(&cur), fs::canonicalize(&installed)) {
                (Ok(a), Ok(b)) => a == b,
                _ => cur
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&installed.to_string_lossy()),
            };
            if !same {
                let _ = fs::remove_file(&installed);
                if let Some(dir) = installed.parent() {
                    let _ = fs::remove_dir(dir);
                }
            }
        }
    }
    Ok(())
}

/// Toggles Run-at-Startup for standalone installs via HKCU Run key.
/// Always installs to and registers the user-private `%LOCALAPPDATA%\Programs\Muntin\muntin.exe`
/// binary rather than persisting a transient/shared/Downloads `current_exe()`.
pub fn set_start_with_windows(enable: bool) -> Result<()> {
    if is_packaged_msix() {
        return Ok(());
    }
    let target_exe = if enable {
        Some(install_standalone()?)
    } else {
        None
    };

    let sub = to_wide(RUN_SUBKEY);
    let name = to_wide(APP_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .ok()?;

        let res = if let Some(exe) = target_exe {
            let cmd = format!("\"{}\"", exe.to_string_lossy());
            set_reg_sz(hkey, &name, &cmd)
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        res
    }
}

fn register_uninstall_entry(exe_path: &Path, install_dir: &Path) -> Result<()> {
    let sub = to_wide(UNINSTALL_SUBKEY);
    unsafe {
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()?;

        let uninstall_cmd = format!("\"{}\" --uninstall", exe_path.to_string_lossy());
        let icon = format!("\"{}\",0", exe_path.to_string_lossy());
        let pairs = [
            ("DisplayName", "Muntin"),
            ("DisplayVersion", env!("CARGO_PKG_VERSION")),
            ("Publisher", "Muntin"),
            ("InstallLocation", &install_dir.to_string_lossy()),
            ("DisplayIcon", &icon),
            ("UninstallString", &uninstall_cmd),
        ];

        for (k, v) in pairs {
            let kw = to_wide(k);
            let _ = set_reg_sz(hkey, &kw, v);
        }
        let _ = RegCloseKey(hkey);
    }
    Ok(())
}

unsafe fn set_reg_sz(hkey: HKEY, name: &[u16], value: &str) -> Result<()> {
    let wide = to_wide(value);
    let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
    RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes)).ok()?;
    Ok(())
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    if !is_safe_user_path(&appdata) {
        return None;
    }
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Muntin.lnk"),
    )
}

fn create_start_menu_shortcut(target_exe: &Path) -> Result<()> {
    let Some(lnk_path) = start_menu_shortcut_path() else {
        return Ok(());
    };
    if has_reparse_ancestor(&lnk_path) {
        return Err(MuntinError::Security(
            "Start Menu path contains a symlink or junction".into(),
        ));
    }
    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)?;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe_w = to_wide(&target_exe.to_string_lossy());
        let desc_w = to_wide("Muntin — Lightweight Windows Desktop Organizer");
        link.SetPath(PCWSTR(exe_w.as_ptr()))?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))?;
        let persist: IPersistFile = link.cast()?;
        let lnk_w = to_wide(&lnk_path.to_string_lossy());
        persist.Save(PCWSTR(lnk_w.as_ptr()), true)?;
    }
    Ok(())
}
