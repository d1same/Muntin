//! Packaging detection and Windows-native startup management.
//!
//! Security & AV hygiene:
//! Muntin never self-copies executables into `%LOCALAPPDATA%` or writes `HKCU\...\Run` persistence
//! keys from an unsigned runtime binary (which triggers `Behavior:Win32/Persistence.A!ml` in
//! Windows Defender). Instead:
//! - Microsoft Store / MSIX builds use the declarative `windows.startupTask` in `AppxManifest.xml`.
//! - Standalone portable builds open Windows' official Startup folder (`shell:startup`) or
//!   Windows Settings (`ms-settings:startupapps`) so the user controls startup natively.

use crate::desktop::to_wide;
use crate::error::Result;
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Returns `true` when running inside a packaged MSIX container (Microsoft Store or sideloaded MSIX).
/// In Store mode, self-updating code is disabled (Store Policy 10.2.1).
pub fn is_packaged_msix() -> bool {
    let mut len: u32 = 0;
    let err = unsafe { GetCurrentPackageFullName(&mut len, windows::core::PWSTR::null()) };
    err == ERROR_INSUFFICIENT_BUFFER
}

/// Opens Windows Settings > Startup Apps (MSIX) or the user's Windows Startup folder (portable)
/// so startup is managed cleanly through Windows without registry persistence heuristics.
pub fn open_windows_startup_settings() -> Result<()> {
    let target = if is_packaged_msix() {
        "ms-settings:startupapps"
    } else {
        "shell:startup"
    };
    let verb = to_wide("open");
    let target_w = to_wide(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(target_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut sei)?;
    }
    Ok(())
}
