//! Native Win32 dialog for renaming a Pane and configuring custom file-format / folder / keyword filters.
//! Zero extra dependencies, zero handle leaks, crisp Segoe UI typography.

use crate::desktop::{primary_work_area, to_wide};
use crate::model::{FormatPreset, PaneFilter, PaneKind, PaneModel};
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetStockObject, CLEARTYPE_QUALITY, DEFAULT_CHARSET,
    DEFAULT_PITCH, FF_SWISS, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, PostMessageW,
    RegisterClassExW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON,
    BS_PUSHBUTTON, ES_AUTOHSCROLL, GWLP_USERDATA, HMENU, IDC_ARROW, MSG, SW_SHOW, WM_CLOSE,
    WM_COMMAND, WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME,
    WS_POPUPWINDOW, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const EDITOR_CLASS: &str = "MuntinPaneRulesEditorDlg";
const DLG_W: i32 = 472;
const DLG_H: i32 = 382;

const ID_EDIT_TITLE: usize = 101;
const ID_EDIT_EXTS: usize = 102;
const ID_EDIT_KEYWORD: usize = 103;
const ID_CHK_FILES: usize = 104;
const ID_CHK_FOLDERS: usize = 105;
const ID_CHK_AUTOCOLLECT: usize = 106;
const ID_BTN_SAVE: usize = 107;
const ID_BTN_CANCEL: usize = 108;
const ID_PRESET_BASE: usize = 200;

const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;

#[derive(Debug, Clone)]
pub struct PaneEditResult {
    pub title: String,
    pub filter: PaneFilter,
}

struct EditorState {
    hwnd_title: HWND,
    hwnd_exts: HWND,
    hwnd_keyword: HWND,
    hwnd_chk_files: HWND,
    hwnd_chk_folders: HWND,
    hwnd_chk_auto: Option<HWND>,
    is_virtual: bool,
    done: bool,
    saved: Option<PaneEditResult>,
}

/// Opens a crisp native modal editor for renaming a Pane and setting custom format/folder/keyword rules.
pub fn show_pane_editor_dialog(owner: HWND, pane: &PaneModel) -> Option<PaneEditResult> {
    register_editor_class();

    let (wx, wy, ww, wh) = primary_work_area();
    let x = wx + (ww - DLG_W) / 2;
    let y = wy + (wh - DLG_H) / 2;

    let cls = to_wide(EDITOR_CLASS);
    let cap = to_wide(&format!("Edit Pane & Format Rules — {}", pane.active_title()));
    let is_virtual = pane.active_kind() == PaneKind::VirtualGroup;

    let state = Box::new(EditorState {
        hwnd_title: HWND::default(),
        hwnd_exts: HWND::default(),
        hwnd_keyword: HWND::default(),
        hwnd_chk_files: HWND::default(),
        hwnd_chk_folders: HWND::default(),
        hwnd_chk_auto: None,
        is_virtual,
        done: false,
        saved: None,
    });
    let state_ptr = Box::into_raw(state);

    let font = unsafe { create_ui_font() };
    let hwnd = unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let Ok(h) = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(cap.as_ptr()),
            WS_POPUPWINDOW | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            DLG_W,
            DLG_H,
            owner,
            HMENU::default(),
            hinst,
            None,
        ) else {
            drop(Box::from_raw(state_ptr));
            if !font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
            return None;
        };

        SetWindowLongPtrW(h, GWLP_USERDATA, state_ptr as isize);

        // Rounded corners on Windows 11
        let dark = BOOL(0);
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let st = &mut *state_ptr;
        build_controls(h, hinst, font, pane, st);

        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        h
    };

    // Modal loop scoped to this editor window
    let mut msg = MSG::default();
    unsafe {
        while !(*state_ptr).done && GetMessageW(&mut msg, HWND::default(), 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        let final_state = Box::from_raw(state_ptr);
        final_state.saved
    }
}

fn register_editor_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let cls = to_wide(EDITOR_CLASS);
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(editor_wnd_proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                    GetStockObject(WHITE_BRUSH).0,
                ),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        }
    });
}

unsafe fn create_ui_font() -> HFONT {
    let face = to_wide("Segoe UI");
    CreateFontW(
        -14,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        0,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        PCWSTR(face.as_ptr()),
    )
}

unsafe fn set_font(hwnd: HWND, font: HFONT) {
    if !font.is_invalid() {
        let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    }
}

unsafe fn make_label(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    text: &str,
    bounds: (i32, i32, i32, i32),
) {
    let (x, y, w, h) = bounds;
    let cls = to_wide("STATIC");
    let txt = to_wide(text);
    if let Ok(ctl) = CreateWindowExW(
        Default::default(),
        PCWSTR(cls.as_ptr()),
        PCWSTR(txt.as_ptr()),
        WS_CHILD | WS_VISIBLE,
        x,
        y,
        w,
        h,
        parent,
        HMENU::default(),
        hinst,
        None,
    ) {
        set_font(ctl, font);
    }
}

unsafe fn make_edit(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    text: &str,
    id: usize,
    bounds: (i32, i32, i32, i32),
) -> HWND {
    let (x, y, w, h) = bounds;
    let cls = to_wide("EDIT");
    let txt = to_wide(text);
    let ctl = CreateWindowExW(
        Default::default(),
        PCWSTR(cls.as_ptr()),
        PCWSTR(txt.as_ptr()),
        WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as *mut _),
        hinst,
        None,
    )
    .unwrap_or_default();
    set_font(ctl, font);
    ctl
}

unsafe fn make_button(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    text: &str,
    id: usize,
    style_extra: u32,
    bounds: (i32, i32, i32, i32),
) -> HWND {
    let (x, y, w, h) = bounds;
    let cls = to_wide("BUTTON");
    let txt = to_wide(text);
    let ctl = CreateWindowExW(
        Default::default(),
        PCWSTR(cls.as_ptr()),
        PCWSTR(txt.as_ptr()),
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style_extra),
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as *mut _),
        hinst,
        None,
    )
    .unwrap_or_default();
    set_font(ctl, font);
    ctl
}

unsafe fn build_controls(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    pane: &PaneModel,
    st: &mut EditorState,
) {
    let pad = 18;
    let full_w = DLG_W - pad * 2 - 16;

    let active_filter = pane.active_filter();
    make_label(parent, hinst, font, "Pane / Tab Title:", (pad, 14, full_w, 18));
    st.hwnd_title = make_edit(
        parent,
        hinst,
        font,
        pane.active_title(),
        ID_EDIT_TITLE,
        (pad, 34, full_w, 26),
    );

    make_label(
        parent,
        hinst,
        font,
        "Allowed File Formats (comma-separated, e.g. pdf, jpg, png — blank = all):",
        (pad, 70, full_w, 18),
    );
    st.hwnd_exts = make_edit(
        parent,
        hinst,
        font,
        &active_filter.format_extensions_csv(),
        ID_EDIT_EXTS,
        (pad, 90, full_w, 26),
    );

    // 1-click quick preset buttons row
    let quick_presets: [(&str, FormatPreset); 6] = [
        ("All", FormatPreset::All),
        ("Folders", FormatPreset::FoldersOnly),
        ("PDF", FormatPreset::PdfsOnly),
        ("Images", FormatPreset::Images),
        ("Docs", FormatPreset::Documents),
        ("Code", FormatPreset::Code),
    ];
    let bw = (full_w - 25) / 6;
    for (i, (lbl, _)) in quick_presets.iter().enumerate() {
        let bx = pad + i as i32 * (bw + 5);
        let _ = make_button(
            parent,
            hinst,
            font,
            lbl,
            ID_PRESET_BASE + i,
            BS_PUSHBUTTON as u32,
            (bx, 122, bw, 24),
        );
    }

    make_label(
        parent,
        hinst,
        font,
        "Filename Keyword Filter (optional, e.g. invoice, screenshot):",
        (pad, 158, full_w, 18),
    );
    st.hwnd_keyword = make_edit(
        parent,
        hinst,
        font,
        &active_filter.name_contains,
        ID_EDIT_KEYWORD,
        (pad, 178, full_w, 26),
    );

    st.hwnd_chk_files = make_button(
        parent,
        hinst,
        font,
        "Show Files matching the extensions above",
        ID_CHK_FILES,
        BS_AUTOCHECKBOX as u32,
        (pad, 214, full_w, 22),
    );
    let _ = SendMessageW(
        st.hwnd_chk_files,
        BM_SETCHECK,
        WPARAM(if active_filter.include_files { BST_CHECKED } else { BST_UNCHECKED }),
        LPARAM(0),
    );

    st.hwnd_chk_folders = make_button(
        parent,
        hinst,
        font,
        "Show Folders",
        ID_CHK_FOLDERS,
        BS_AUTOCHECKBOX as u32,
        (pad, 240, full_w, 22),
    );
    let _ = SendMessageW(
        st.hwnd_chk_folders,
        BM_SETCHECK,
        WPARAM(if active_filter.include_folders { BST_CHECKED } else { BST_UNCHECKED }),
        LPARAM(0),
    );

    if st.is_virtual {
        let chk_auto = make_button(
            parent,
            hinst,
            font,
            "Auto-Collect matching Desktop items into this Pane",
            ID_CHK_AUTOCOLLECT,
            BS_AUTOCHECKBOX as u32,
            (pad, 266, full_w, 22),
        );
        let _ = SendMessageW(
            chk_auto,
            BM_SETCHECK,
            WPARAM(if active_filter.auto_collect_desktop { BST_CHECKED } else { BST_UNCHECKED }),
            LPARAM(0),
        );
        st.hwnd_chk_auto = Some(chk_auto);
    }

    let _ = make_button(
        parent,
        hinst,
        font,
        "Save & Apply",
        ID_BTN_SAVE,
        BS_DEFPUSHBUTTON as u32,
        (pad + full_w - 210, 304, 106, 30),
    );
    let _ = make_button(
        parent,
        hinst,
        font,
        "Cancel",
        ID_BTN_CANCEL,
        BS_PUSHBUTTON as u32,
        (pad + full_w - 96, 304, 96, 30),
    );
}

unsafe fn read_control_text(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let got = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..got as usize])
}

unsafe fn is_checked(hwnd: HWND) -> bool {
    SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED
}

unsafe extern "system" fn editor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_BTN_SAVE => {
                    let raw_title = read_control_text(st.hwnd_title).trim().to_string();
                    let title = if raw_title.is_empty() {
                        "Pane".to_string()
                    } else {
                        raw_title.chars().filter(|c| !c.is_control()).take(48).collect()
                    };
                    let exts = PaneFilter::parse_extensions_csv(&read_control_text(st.hwnd_exts));
                    let kw: String = read_control_text(st.hwnd_keyword)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(48)
                        .collect::<String>()
                        .trim()
                        .to_string();
                    let mut include_files = is_checked(st.hwnd_chk_files);
                    let include_folders = is_checked(st.hwnd_chk_folders);
                    if !include_files && !include_folders {
                        include_files = true;
                    }
                    let auto_collect_desktop = st
                        .hwnd_chk_auto
                        .map(|h| is_checked(h))
                        .unwrap_or(false);

                    let filter = PaneFilter {
                        extensions: exts,
                        include_folders,
                        include_files,
                        name_contains: kw,
                        auto_collect_desktop: auto_collect_desktop && st.is_virtual,
                    };
                    st.saved = Some(PaneEditResult { title, filter });
                    st.done = true;
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                ID_BTN_CANCEL => {
                    st.done = true;
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                p if (ID_PRESET_BASE..ID_PRESET_BASE + 6).contains(&p) => {
                    let presets = [
                        FormatPreset::All,
                        FormatPreset::FoldersOnly,
                        FormatPreset::PdfsOnly,
                        FormatPreset::Images,
                        FormatPreset::Documents,
                        FormatPreset::Code,
                    ];
                    let preset = presets[p - ID_PRESET_BASE];
                    let f = preset.to_filter(st.is_virtual && preset != FormatPreset::All);
                    let csv = to_wide(&f.format_extensions_csv());
                    let _ = SetWindowTextW(st.hwnd_exts, PCWSTR(csv.as_ptr()));
                    let _ = SendMessageW(
                        st.hwnd_chk_files,
                        BM_SETCHECK,
                        WPARAM(if f.include_files { BST_CHECKED } else { BST_UNCHECKED }),
                        LPARAM(0),
                    );
                    let _ = SendMessageW(
                        st.hwnd_chk_folders,
                        BM_SETCHECK,
                        WPARAM(if f.include_folders { BST_CHECKED } else { BST_UNCHECKED }),
                        LPARAM(0),
                    );
                    if let Some(chk_auto) = st.hwnd_chk_auto {
                        let _ = SendMessageW(
                            chk_auto,
                            BM_SETCHECK,
                            WPARAM(if f.auto_collect_desktop { BST_CHECKED } else { BST_UNCHECKED }),
                            LPARAM(0),
                        );
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_CLOSE => {
            st.done = true;
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Compact native modal prompt for renaming a single file/folder (`F2` or right-click -> Rename).
pub fn show_rename_item_dialog(owner: HWND, current_filename: &str) -> Option<String> {
    register_rename_class();
    let (wx, wy, ww, wh) = primary_work_area();
    let rw = 390;
    let rh = 152;
    let x = wx + (ww - rw) / 2;
    let y = wy + (wh - rh) / 2;

    struct RenameState {
        hwnd_edit: HWND,
        done: bool,
        result: Option<String>,
    }

    unsafe extern "system" fn rename_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RenameState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;
        match msg {
            WM_COMMAND => {
                match wparam.0 & 0xFFFF {
                    ID_BTN_SAVE => {
                        let txt = read_control_text(st.hwnd_edit).trim().to_string();
                        if !txt.is_empty() {
                            st.result = Some(txt);
                        }
                        st.done = true;
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    ID_BTN_CANCEL => {
                        st.done = true;
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                st.done = true;
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn register_rename_class() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let cls = to_wide("MuntinRenameItemDlg");
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(rename_wnd_proc),
                    hInstance: hinst,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                        GetStockObject(WHITE_BRUSH).0,
                    ),
                    lpszClassName: PCWSTR(cls.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassExW(&wc);
            }
        });
    }

    let state_ptr = Box::into_raw(Box::new(RenameState {
        hwnd_edit: HWND::default(),
        done: false,
        result: None,
    }));
    let font = unsafe { create_ui_font() };
    let cls = to_wide("MuntinRenameItemDlg");
    let cap = to_wide("Rename File or Folder");

    let hwnd = unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let Ok(h) = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(cap.as_ptr()),
            WS_POPUPWINDOW | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            rw,
            rh,
            owner,
            HMENU::default(),
            hinst,
            None,
        ) else {
            drop(Box::from_raw(state_ptr));
            if !font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
            return None;
        };
        SetWindowLongPtrW(h, GWLP_USERDATA, state_ptr as isize);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        make_label(h, hinst, font, "New filename:", (16, 12, rw - 48, 18));
        (*state_ptr).hwnd_edit =
            make_edit(h, hinst, font, current_filename, ID_EDIT_TITLE, (16, 34, rw - 48, 26));
        let _ = make_button(
            h,
            hinst,
            font,
            "Rename",
            ID_BTN_SAVE,
            BS_DEFPUSHBUTTON as u32,
            (rw - 210, 72, 92, 28),
        );
        let _ = make_button(
            h,
            hinst,
            font,
            "Cancel",
            ID_BTN_CANCEL,
            BS_PUSHBUTTON as u32,
            (rw - 110, 72, 78, 28),
        );
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        h
    };

    let mut msg = MSG::default();
    unsafe {
        while !(*state_ptr).done && GetMessageW(&mut msg, HWND::default(), 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        Box::from_raw(state_ptr).result
    }
}
