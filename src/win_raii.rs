//! Strict RAII wrappers around Win32/GDI/COM handles to prevent resource and memory leaks.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{
    DeleteDC, DeleteObject, ReleaseDC, HBITMAP, HBRUSH, HDC, HGDIOBJ,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, DestroyMenu, HICON, HMENU};

/// Ensures COM is initialized on the owning thread and uninitialized deterministically on Drop.
pub struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    pub fn init_sta() -> crate::error::Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self { initialized: true })
        } else {
            Err(crate::error::MuntinError::Win32(hr.into()))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

/// Owned Win32 kernel `HANDLE` closed unconditionally on Drop.
pub struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid() && !self.0 .0.is_null()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Owned Win32 `HICON` destroyed unconditionally on Drop.
pub struct OwnedHicon(pub HICON);

impl OwnedHicon {
    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid()
    }
}

impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

/// Owned GDI `HBITMAP` deleted unconditionally on Drop.
pub struct OwnedHbitmap(pub HBITMAP);

impl OwnedHbitmap {
    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid()
    }
}

impl Drop for OwnedHbitmap {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

/// Owned GDI `HBRUSH` deleted unconditionally on Drop.
#[allow(dead_code)]
pub struct OwnedHbrush(pub HBRUSH);

impl Drop for OwnedHbrush {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

/// Owned memory `HDC` deleted via `DeleteDC` on Drop.
pub struct OwnedMemDc(pub HDC);

impl Drop for OwnedMemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

/// Borrowed window `HDC` released via `ReleaseDC` on Drop.
pub struct BorrowedWindowDc {
    pub hwnd: HWND,
    pub hdc: HDC,
}

impl Drop for BorrowedWindowDc {
    fn drop(&mut self) {
        if !self.hdc.is_invalid() {
            unsafe {
                let _ = ReleaseDC(self.hwnd, self.hdc);
            }
        }
    }
}

/// Owned Win32 `HMENU` destroyed unconditionally on Drop.
pub struct OwnedHmenu(pub HMENU);

impl Drop for OwnedHmenu {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyMenu(self.0);
            }
        }
    }
}
