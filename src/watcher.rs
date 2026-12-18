//! Event-driven directory watcher using Win32 `ReadDirectoryChangesW` with Overlapped I/O.
//! Consumes 0% CPU when idle and cleanly terminates via an explicit Win32 stop event.

use crate::win_raii::OwnedHandle;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

#[derive(Debug, Clone)]
pub enum WatchEvent {
    DesktopChanged,
    PortalChanged { pane_id: String },
}

struct WatchEntry {
    stop_event: HANDLE,
    thread: Option<JoinHandle<()>>,
}

pub struct DirectoryWatcherPool {
    entries: Vec<WatchEntry>,
}

impl DirectoryWatcherPool {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn watch(&mut self, dir: PathBuf, event: WatchEvent, tx: Sender<WatchEvent>) {
        if !dir.is_dir() {
            return;
        }
        let Ok(stop_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
            return;
        };
        let stop_raw = stop_event.0 as usize;

        let handle = thread::Builder::new()
            .name("muntin-watcher".to_string())
            .spawn(move || {
                run_watch_loop(dir, event, tx, HANDLE(stop_raw as *mut _));
            });

        match handle {
            Ok(thread) => {
                self.entries.push(WatchEntry {
                    stop_event,
                    thread: Some(thread),
                });
            }
            Err(_) => unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(stop_event);
            },
        }
    }

    pub fn stop_all(&mut self) {
        for entry in &self.entries {
            unsafe {
                let _ = SetEvent(entry.stop_event);
            }
        }
        for entry in &mut self.entries {
            if let Some(t) = entry.thread.take() {
                let _ = t.join();
            }
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(entry.stop_event);
            }
        }
        self.entries.clear();
    }
}

impl Drop for DirectoryWatcherPool {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn run_watch_loop(dir: PathBuf, event: WatchEvent, tx: Sender<WatchEvent>, stop_event: HANDLE) {
    let mut wide: Vec<u16> = dir.as_os_str().to_string_lossy().encode_utf16().collect();
    wide.push(0);

    let dir_handle = match unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return,
    };

    let io_event = match unsafe { CreateEventW(None, true, false, None) } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return,
    };

    let mut buffer = vec![0u8; 4096];
    let mut last_sent = Instant::now() - Duration::from_secs(5);
    let debounce = Duration::from_millis(350);

    loop {
        unsafe {
            let _ = ResetEvent(io_event.0);
        }
        let mut overlapped = OVERLAPPED {
            hEvent: io_event.0,
            ..Default::default()
        };

        let ok = unsafe {
            ReadDirectoryChangesW(
                dir_handle.0,
                buffer.as_mut_ptr() as *mut _,
                buffer.len() as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&mut overlapped),
                None,
            )
        };
        if ok.is_err() {
            break;
        }

        let handles = [stop_event, io_event.0];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            unsafe {
                let _ = CancelIoEx(dir_handle.0, Some(&overlapped));
                // Wait for kernel IRP cancellation to finish before dropping `overlapped` and `buffer`!
                let mut cancelled_bytes = 0u32;
                let _ = GetOverlappedResult(dir_handle.0, &overlapped, &mut cancelled_bytes, true);
            }
            break;
        }
        if wait.0 != WAIT_OBJECT_0.0 + 1 {
            unsafe {
                let _ = CancelIoEx(dir_handle.0, Some(&overlapped));
                let mut cancelled_bytes = 0u32;
                let _ = GetOverlappedResult(dir_handle.0, &overlapped, &mut cancelled_bytes, true);
            }
            break;
        }

        let mut bytes_transferred = 0u32;
        if unsafe { GetOverlappedResult(dir_handle.0, &overlapped, &mut bytes_transferred, false) }
            .is_err()
        {
            break;
        }

        if bytes_transferred > 0 && last_sent.elapsed() >= debounce {
            last_sent = Instant::now();
            if tx.send(event.clone()).is_err() {
                break;
            }
        }
    }
}
