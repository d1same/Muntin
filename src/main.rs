#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod desktop;
mod error;
mod icon_cache;
mod installer;
mod model;
mod pane_window;
mod renderer;
mod rules;
mod search_overlay;
mod settings_window;
mod theme;
mod tray;
mod updater;
mod watcher;
mod win_raii;

use crate::app::{wakeup_message_id, MuntinApp};
use crate::config::ConfigStore;
use crate::desktop::to_wide;
use crate::installer::{install_standalone, uninstall_standalone};
use crate::rules::is_reparse_point;
use crate::win_raii::{ComGuard, OwnedHandle};
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_DELETE_ON_CLOSE, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_ALWAYS,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, HWND_BROADCAST};

fn acquire_single_instance_lock(store: &ConfigStore) -> Option<OwnedHandle> {
    let lock_path = store.data_dir().join(".instance.lock");
    if is_reparse_point(&lock_path) {
        return None;
    }
    let wide = to_wide(&lock_path.to_string_lossy());
    unsafe {
        let h = CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_HIDDEN | FILE_FLAG_DELETE_ON_CLOSE,
            None,
        )
        .ok()?;
        Some(OwnedHandle(h))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    let do_install = args.iter().any(|a| a == "--install");
    let do_uninstall = args.iter().any(|a| a == "--uninstall");
    let custom_data_dir = args
        .windows(2)
        .find(|w| w[0] == "--data-dir")
        .map(|w| PathBuf::from(&w[1]));

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let _com = match ComGuard::init_sta() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("Muntin failed to initialize COM: {e}");
            std::process::exit(1);
        }
    };

    if do_install {
        match install_standalone() {
            Ok(path) => {
                println!("Installed Muntin to {}", path.display());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Install failed: {e}");
                std::process::exit(1);
            }
        }
    }

    if do_uninstall {
        match uninstall_standalone() {
            Ok(()) => {
                println!("Uninstalled Muntin cleanly and restored desktop icons.");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Uninstall failed: {e}");
                std::process::exit(1);
            }
        }
    }

    let store = match custom_data_dir {
        Some(dir) if smoke_test => ConfigStore::with_dir(dir),
        _ => ConfigStore::default_store(),
    };
    let store = match store {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to open Muntin config store: {e}");
            std::process::exit(1);
        }
    };

    // Exclusive per-user lockfile inside `%LOCALAPPDATA%\Muntin` avoids global named-mutex squatting.
    let _instance_lock = if !smoke_test {
        match acquire_single_instance_lock(&store) {
            Some(guard) => Some(guard),
            None => {
                let msg = wakeup_message_id();
                unsafe {
                    let _ = PostMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0));
                }
                return;
            }
        }
    } else {
        None
    };

    let app = match MuntinApp::start(store, smoke_test) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Failed to start Muntin: {e}");
            std::process::exit(1);
        }
    };

    if smoke_test {
        if let Err(e) = app.run_smoke_verification() {
            eprintln!("Smoke verification failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    app.run_event_loop();
}
