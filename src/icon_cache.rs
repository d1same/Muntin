//! Bounded LRU shell icon cache with zero GDI/HICON handle leaks and zero-click NTLM protection.
//!
//! Security controls:
//! - Shortcuts (`.lnk`, `.url`, `.library-ms`, `.searchconnector-ms`, `.scf`, `.website`) and
//!   Mark-of-the-Web (`Zone.Identifier`) files extract extension-only icons via `SHGFI_USEFILEATTRIBUTES`
//!   so Windows Shell never resolves remote UNC `IconLocation` paths or runs untrusted icon handlers.
//! - Actual `HBITMAP` dimensions are queried via `GetObjectW` with overflow-checked bounds before `GetDIBits`.

use crate::model::RECYCLE_BIN_VIRTUAL_PATH;
use crate::rules::{has_reparse_ancestor, is_safe_user_path};
use crate::win_raii::{BorrowedWindowDc, OwnedHbitmap, OwnedHicon, OwnedMemDc};
use lru::LruCache;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, GetDC, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_RecycleBinFolder, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName,
    SHGetFileInfoW, SHGetKnownFolderIDList, ShellLink, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    SHGFI_PIDL, SHGFI_USEFILEATTRIBUTES, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL};

const MAX_CACHED_ICONS: usize = 256;
pub const ICON_PIXEL_SIZE: u32 = 48;
const MAX_ICON_DIM: u32 = 512;

#[derive(Debug, Clone)]
pub struct IconBitmapData {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8 pixels (`width * height * 4` bytes).
    pub bgra: Vec<u8>,
}

pub struct IconCache {
    cache: LruCache<String, Arc<IconBitmapData>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            cache: LruCache::new(NonZeroUsize::new(MAX_CACHED_ICONS).expect("non-zero capacity")),
        }
    }

    pub fn get_cached(&mut self, path: &str) -> Option<Arc<IconBitmapData>> {
        let key = path.to_ascii_lowercase();
        self.cache.get(&key).map(Arc::clone)
    }

    pub fn insert(&mut self, path: &str, data: Arc<IconBitmapData>) {
        let key = path.to_ascii_lowercase();
        self.cache.put(key, data);
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }
}

/// Returns `true` when extracting an icon directly from file bytes could trigger remote UNC
/// `IconLocation` NTLM/SMB coercion or execute an untrusted shell handler on downloaded content.
pub fn should_use_extension_only_icon(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".url")
        || lower.ends_with(".library-ms")
        || lower.ends_with(".searchconnector-ms")
        || lower.ends_with(".scf")
        || lower.ends_with(".website")
    {
        return true;
    }
    // Check Mark-of-the-Web (`Zone.Identifier` ADS) for files downloaded from the internet
    if has_mark_of_the_web(path) {
        return true;
    }
    if lower.ends_with(".lnk") {
        // Only allow real app icons for `.lnk` files whose Target and IconLocation are verified
        // strictly local paths (zero UNC/SMB coercion).
        return !is_lnk_strictly_local(path);
    }
    false
}

/// Safely inspects a `.lnk` shortcut without resolving network targets (`SLR_NO_UI` / no `Resolve`)
/// and returns `true` only if both its `IconLocation` (if set) and target path are verified local drive paths.
fn is_lnk_strictly_local(path: &str) -> bool {
    if has_reparse_ancestor(Path::new(path)) {
        return false;
    }
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let Ok(link): windows::core::Result<IShellLinkW> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let Ok(persist): windows::core::Result<IPersistFile> = link.cast() else {
            return false;
        };
        if persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).is_err() {
            return false;
        }

        // Check IconLocation first: if present, it MUST be a safe local path (never `\\server\...`)
        let mut icon_buf = [0u16; 512];
        let mut icon_idx: i32 = 0;
        if link.GetIconLocation(&mut icon_buf, &mut icon_idx).is_ok() {
            let len = icon_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(icon_buf.len());
            if len > 0 {
                let icon_str = expand_safe_env_prefix(&String::from_utf16_lossy(&icon_buf[..len]));
                if !is_safe_user_path(&icon_str) {
                    return false;
                }
            }
        }

        // Check raw target path: must be a safe local path (or empty for UWP/AppID shortcuts with local icon)
        let mut target_buf = [0u16; 512];
        if link
            .GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .is_ok()
        {
            let len = target_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(target_buf.len());
            if len > 0 {
                let target_str =
                    expand_safe_env_prefix(&String::from_utf16_lossy(&target_buf[..len]));
                if !is_safe_user_path(&target_str) {
                    return false;
                }
            }
        }

        true
    }
}

fn expand_safe_env_prefix(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    for (prefix, var) in [
        ("%systemroot%", "SystemRoot"),
        ("%windir%", "WINDIR"),
        ("%programfiles%", "ProgramFiles"),
        ("%programfiles(x86)%", "ProgramFiles(x86)"),
        ("%localappdata%", "LOCALAPPDATA"),
        ("%appdata%", "APPDATA"),
        ("%userprofile%", "USERPROFILE"),
    ] {
        if lower.starts_with(prefix) {
            if let Ok(val) = std::env::var(var) {
                return format!("{val}{}", &raw[prefix.len()..]);
            }
        }
    }
    raw.to_string()
}

fn has_mark_of_the_web(path: &str) -> bool {
    let mut ads: Vec<u16> = format!("{path}:Zone.Identifier").encode_utf16().collect();
    ads.push(0);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(ads.as_ptr())) };
    attrs != u32::MAX
}

pub fn extract_shell_icon_bgra(path: &str, size: u32) -> Option<IconBitmapData> {
    if size == 0 || size > MAX_ICON_DIM || !is_safe_user_path(path) {
        return None;
    }

    if path == RECYCLE_BIN_VIRTUAL_PATH {
        return try_recycle_bin_icon(size);
    }

    // Safe attribute-only extraction for shortcut/network-capable/downloaded files
    if should_use_extension_only_icon(path) {
        return try_shgetfileinfo_icon(path, size, true);
    }

    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);

    // Primary path: IShellItemImageFactory for trusted local items
    if let Some(data) = try_shell_item_image(&wide, size) {
        return Some(data);
    }

    // Fallback: SHGetFileInfoW -> DrawIconEx into 32-bit DIB section
    try_shgetfileinfo_icon(path, size, false)
}

fn try_recycle_bin_icon(size: u32) -> Option<IconBitmapData> {
    let total_bytes = checked_bgra_len(size, size)?;
    unsafe {
        let pidl = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None).ok()?;
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(pidl as *const u16),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON,
        );
        CoTaskMemFree(Some(pidl as *const _));
        if res == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let icon = OwnedHicon(sfi.hIcon);
        render_hicon_to_bgra(icon.0, size, total_bytes)
    }
}

fn try_shell_item_image(wide_path: &[u16], size: u32) -> Option<IconBitmapData> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide_path.as_ptr()), None).ok()?;
        let hbmp = factory
            .GetImage(
                SIZE {
                    cx: size as i32,
                    cy: size as i32,
                },
                SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT,
            )
            .ok()?;
        let owned = OwnedHbitmap(hbmp);
        hbitmap_to_premul_bgra(owned.0)
    }
}

fn try_shgetfileinfo_icon(
    path: &str,
    size: u32,
    use_file_attributes_only: bool,
) -> Option<IconBitmapData> {
    let total_bytes = checked_bgra_len(size, size)?;
    let (query_str, attrs, flags) = if use_file_attributes_only {
        let is_dir = Path::new(path).is_dir();
        let ext_query = if is_dir {
            "folder".to_string()
        } else {
            let ext = Path::new(path)
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            if ext.is_empty() {
                "file".to_string()
            } else {
                format!("file.{ext}")
            }
        };
        let a = if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        (
            ext_query,
            a,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    } else {
        (
            path.to_string(),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };

    let mut wide: Vec<u16> = query_str.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let icon = OwnedHicon(sfi.hIcon);
        render_hicon_to_bgra(icon.0, size, total_bytes)
    }
}

fn render_hicon_to_bgra(
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    size: u32,
    total_bytes: usize,
) -> Option<IconBitmapData> {
    unsafe {
        let screen_dc = BorrowedWindowDc {
            hwnd: HWND::default(),
            hdc: GetDC(HWND::default()),
        };
        if screen_dc.hdc.is_invalid() {
            return None;
        }
        let mem_dc = OwnedMemDc(CreateCompatibleDC(screen_dc.hdc));
        if mem_dc.0.is_invalid() {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: total_bytes as u32,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let owned_dib = OwnedHbitmap(dib);
        if bits.is_null() {
            return None;
        }

        std::ptr::write_bytes(bits as *mut u8, 0, total_bytes);

        let prev = SelectObject(mem_dc.0, HGDIOBJ(owned_dib.0 .0));
        if prev.is_invalid() {
            return None;
        }
        let draw_ok = DrawIconEx(
            mem_dc.0,
            0,
            0,
            hicon,
            size as i32,
            size as i32,
            0,
            None,
            DI_NORMAL,
        )
        .is_ok();
        let _ = SelectObject(mem_dc.0, prev);
        if !draw_ok {
            return None;
        }

        let mut bgra = vec![0u8; total_bytes];
        std::ptr::copy_nonoverlapping(bits as *const u8, bgra.as_mut_ptr(), total_bytes);
        premultiply_bgra_in_place(&mut bgra);

        Some(IconBitmapData {
            width: size,
            height: size,
            bgra,
        })
    }
}

fn hbitmap_to_premul_bgra(hbmp: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<IconBitmapData> {
    unsafe {
        // Query actual HBITMAP dimensions before allocating buffer to prevent GetDIBits overflow
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return None;
        }
        let actual_w = bm.bmWidth as u32;
        let actual_h = bm.bmHeight as u32;
        if actual_w > MAX_ICON_DIM || actual_h > MAX_ICON_DIM {
            return None;
        }
        let total_bytes = checked_bgra_len(actual_w, actual_h)?;

        let screen_dc = BorrowedWindowDc {
            hwnd: HWND::default(),
            hdc: GetDC(HWND::default()),
        };
        if screen_dc.hdc.is_invalid() {
            return None;
        }
        let mem_dc = OwnedMemDc(CreateCompatibleDC(screen_dc.hdc));
        if mem_dc.0.is_invalid() {
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: actual_w as i32,
                biHeight: -(actual_h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: total_bytes as u32,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; total_bytes];
        let lines = GetDIBits(
            mem_dc.0,
            hbmp,
            0,
            actual_h,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if lines != actual_h as i32 {
            return None;
        }

        let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_alpha {
            for px in bgra.as_chunks_mut::<4>().0 {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    px[3] = 255;
                }
            }
        } else {
            premultiply_bgra_in_place(&mut bgra);
        }

        Some(IconBitmapData {
            width: actual_w,
            height: actual_h,
            bgra,
        })
    }
}

fn checked_bgra_len(w: u32, h: u32) -> Option<usize> {
    let pixels = w.checked_mul(h)?;
    let bytes = pixels.checked_mul(4)?;
    usize::try_from(bytes).ok()
}

fn premultiply_bgra_in_place(bgra: &mut [u8]) {
    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_use_extension_only_icons_to_block_ntlm_coercion() {
        // Non-existent / unverified .lnk fails closed to extension-only icon
        assert!(should_use_extension_only_icon(r"C:\Users\Alice\Downloads\evil.lnk"));
        assert!(should_use_extension_only_icon(r"C:\Users\Alice\Desktop\site.URL"));
        assert!(should_use_extension_only_icon(r"C:\Users\Alice\Downloads\lib.library-ms"));
        assert!(!should_use_extension_only_icon(r"C:\Users\Alice\Desktop\notes.txt"));
    }

    #[test]
    fn icon_dimension_checks_reject_overflow_and_zero() {
        assert!(checked_bgra_len(48, 48) == Some(9216));
        assert!(checked_bgra_len(u32::MAX, 4).is_none());
        assert!(extract_shell_icon_bgra(r"C:\Windows\notepad.exe", 0).is_none());
        assert!(extract_shell_icon_bgra(r"C:\Windows\notepad.exe", 4096).is_none());
    }
}
