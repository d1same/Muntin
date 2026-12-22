use crate::config::{MAX_ITEMS_PER_PANE, MAX_PANES};
use crate::model::{
    AccentTint, AppConfig, AutoSortRule, PaneItem, PaneKind, PaneModel, SortOrder,
    NEW_ITEMS_PANE_TITLE, RECYCLE_BIN_VIRTUAL_PATH, SNAP_GRID_PX,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT};

/// Checks whether a filesystem entry is a symlink, mount point, or NTFS directory junction.
pub fn is_reparse_point(path: &Path) -> bool {
    let mut wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
    wide.push(0);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != u32::MAX && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Checks whether `path` or any existing ancestor component is a reparse point (symlink/junction).
pub fn has_reparse_ancestor(path: &Path) -> bool {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.parent().is_none() {
            // Stop at drive root (e.g. `C:\`)
            break;
        }
        if is_reparse_point(p) {
            return true;
        }
        cur = p.parent();
    }
    false
}

/// Checks that a user-facing file/folder path is safe:
/// - No NUL or control characters, no leading/trailing whitespace
/// - No NT device paths (`\\.\`, `\\?\`) or UNC/SMB paths (`\\`, `//`)
/// - Local drive prefix (`C:\...`) only
/// - No `..` parent traversal segments
/// - No NTFS Alternate Data Streams (`:` after drive prefix)
/// - No reserved DOS device filenames (including trailing spaces/dots variants like `CON .txt`)
pub fn is_safe_user_path(raw: &str) -> bool {
    if raw == RECYCLE_BIN_VIRTUAL_PATH {
        return true;
    }
    if raw.is_empty() || raw.len() > 4096 || raw.chars().any(|c| c.is_control()) {
        return false;
    }
    if raw != raw.trim() {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with(r"\\.\")
        || lower.starts_with(r"\\?\")
        || lower.starts_with(r"\\")
        || lower.starts_with("//")
    {
        return false;
    }
    let bytes = raw.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || (bytes[2] != b'\\' && bytes[2] != b'/')
    {
        return false;
    }
    // Reject NTFS Alternate Data Streams (`:stream`) anywhere past the drive letter.
    if raw[2..].contains(':') {
        return false;
    }

    for comp in Path::new(raw).components() {
        match comp {
            Component::ParentDir => return false,
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                let stem = s
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches([' ', '.'])
                    .to_ascii_uppercase();
                if matches!(
                    stem.as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                ) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// Extracts a friendly display name for a file or shortcut (strips `.lnk` and `.url`).
pub fn friendly_display_name(path: &Path) -> String {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());

    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".lnk") || lower.ends_with(".url") {
        let cut = file_name.len().saturating_sub(4);
        if cut > 0 {
            return file_name[..cut].to_string();
        }
    }
    file_name
}

/// Returns the user Desktop and Public Desktop directories that exist on this machine.
pub fn desktop_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let user_desktop = PathBuf::from(profile).join("Desktop");
        if user_desktop.is_dir() {
            dirs.push(user_desktop);
        }
    }
    if let Ok(public) = std::env::var("PUBLIC") {
        let pub_desktop = PathBuf::from(public).join("Desktop");
        if pub_desktop.is_dir() && !dirs.iter().any(|d| d.eq_ignore_ascii_case(&pub_desktop)) {
            dirs.push(pub_desktop);
        }
    }
    dirs
}

trait PathAsciiEq {
    fn eq_ignore_ascii_case(&self, other: &Path) -> bool;
}

impl PathAsciiEq for Path {
    fn eq_ignore_ascii_case(&self, other: &Path) -> bool {
        self.to_string_lossy()
            .eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

/// Reads visible non-reparse entries from a directory (skips `desktop.ini`, `Thumbs.db`, dot-hidden, symlinks).
pub fn scan_directory_items(dir: &Path, limit: usize) -> Vec<PaneItem> {
    if has_reparse_ancestor(dir) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        if items.len() >= limit {
            break;
        }
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        let lower = name.to_ascii_lowercase();
        if lower == "desktop.ini" || lower == "thumbs.db" || name.starts_with('.') {
            continue;
        }
        let path_str = path.to_string_lossy().into_owned();
        if !is_safe_user_path(&path_str) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Skip symlinks and NTFS reparse points (junctions) to block UNC/NTLM redirection.
        if ft.is_symlink() || is_reparse_point(&path) {
            continue;
        }
        let is_dir = ft.is_dir();
        items.push(PaneItem {
            display_name: friendly_display_name(&path),
            path: path_str,
            is_dir,
            pinned: false,
        });
    }
    sort_items(&mut items, SortOrder::KindThenName);
    items
}

pub fn sort_items(items: &mut [PaneItem], order: SortOrder) {
    match order {
        SortOrder::Manual => {}
        SortOrder::NameAsc => {
            items.sort_by(|a, b| {
                b.pinned.cmp(&a.pinned).then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                })
            });
        }
        SortOrder::KindThenName => {
            items.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.is_dir.cmp(&a.is_dir))
                    .then_with(|| {
                        a.display_name
                            .to_ascii_lowercase()
                            .cmp(&b.display_name.to_ascii_lowercase())
                    })
            });
        }
        SortOrder::ByExtension => {
            items.sort_by(|a, b| {
                let ext_a = if a.is_dir {
                    String::new()
                } else {
                    Path::new(&a.path)
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default()
                };
                let ext_b = if b.is_dir {
                    String::new()
                } else {
                    Path::new(&b.path)
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default()
                };
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.is_dir.cmp(&a.is_dir))
                    .then_with(|| ext_a.cmp(&ext_b))
                    .then_with(|| {
                        a.display_name
                            .to_ascii_lowercase()
                            .cmp(&b.display_name.to_ascii_lowercase())
                    })
            });
        }
        SortOrder::DateModifiedDesc => {
            let mut keyed: Vec<(bool, u64, String, PaneItem)> = items
                .iter()
                .cloned()
                .map(|item| {
                    let mtime = fs::metadata(&item.path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let name_lc = item.display_name.to_ascii_lowercase();
                    (item.pinned, mtime, name_lc, item)
                })
                .collect();
            keyed.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.cmp(&b.2))
            });
            for (dst, (_, _, _, src)) in items.iter_mut().zip(keyed) {
                *dst = src;
            }
        }
    }
}

/// Evaluates auto-sort rules for a single file/folder and returns the target Pane title.
pub fn match_rule_target<'a>(rules: &'a [AutoSortRule], item: &PaneItem) -> Option<&'a str> {
    let ext = if item.is_dir {
        "*folder*".to_string()
    } else {
        Path::new(&item.path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        if rule
            .extensions
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(&ext))
        {
            return Some(rule.target_pane_title.as_str());
        }
    }
    None
}

/// Populates smart starter Panes on first run from the user's real Desktop items (non-destructive).
pub fn build_starter_panes(cfg: &AppConfig, work_x: i32, work_y: i32, work_w: i32, work_h: i32) -> Vec<PaneModel> {
    let mut all_items = Vec::new();
    let mut seen_paths = HashSet::new();

    for dir in desktop_directories() {
        for item in scan_directory_items(&dir, 256) {
            let key = item.path.to_ascii_lowercase();
            if seen_paths.insert(key) {
                all_items.push(item);
            }
        }
    }

    let bucket_specs: [(&str, AccentTint); 4] = [
        ("Apps", AccentTint::Glacier),
        ("Folders", AccentTint::Amber),
        ("Documents", AccentTint::Sage),
        ("Media", AccentTint::Indigo),
    ];

    let mut buckets: Vec<(String, AccentTint, Vec<PaneItem>)> = bucket_specs
        .iter()
        .map(|(title, accent)| (title.to_string(), *accent, Vec::new()))
        .collect();
    let mut misc: Vec<PaneItem> = Vec::new();

    for item in all_items {
        if let Some(target_title) = match_rule_target(&cfg.rules, &item) {
            if let Some((_, _, list)) = buckets
                .iter_mut()
                .find(|(t, _, _)| t.eq_ignore_ascii_case(target_title))
            {
                list.push(item);
                continue;
            }
        }
        misc.push(item);
    }

    if !misc.is_empty() {
        buckets.push(("Quick Access".to_string(), AccentTint::Slate, misc));
    }

    // Only keep non-empty buckets, or create two inviting empty starter Panes if desktop is spotless.
    let non_empty: Vec<_> = buckets
        .into_iter()
        .filter(|(_, _, list)| !list.is_empty())
        .collect();

    let final_buckets = if non_empty.is_empty() {
        vec![
            ("Apps".to_string(), AccentTint::Glacier, Vec::new()),
            ("Workspace".to_string(), AccentTint::Amber, Vec::new()),
        ]
    } else {
        non_empty
    };

    let margin = 24;
    let gap = 18;
    let pane_w = 360.min((work_w - margin * 2).max(220));
    let pane_h = 264.min((work_h - margin * 2).max(160));
    let cols = ((work_w - margin * 2 + gap) / (pane_w + gap)).max(1) as usize;

    let mut panes = Vec::new();
    for (idx, (title, accent, mut items)) in final_buckets.into_iter().enumerate() {
        sort_items(&mut items, SortOrder::KindThenName);
        let col = (idx % cols) as i32;
        let row = (idx / cols) as i32;
        let x = snap_to_grid(work_x + margin + col * (pane_w + gap));
        let y = snap_to_grid(work_y + margin + row * (pane_h + gap));
        let mut pane = PaneModel::new_virtual(title, x, y, pane_w, pane_h);
        pane.accent = accent;
        pane.items = items;
        panes.push(pane);
    }

    // Also add a live Downloads Folder Portal if the user has a Downloads directory and room on screen.
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let downloads = PathBuf::from(profile).join("Downloads");
        if downloads.is_dir() && panes.len() < 5 {
            let idx = panes.len();
            let col = (idx % cols) as i32;
            let row = (idx / cols) as i32;
            let x = snap_to_grid(work_x + margin + col * (pane_w + gap));
            let y = snap_to_grid(work_y + margin + row * (pane_h + gap));
            let dl_str = downloads.to_string_lossy().into_owned();
            if is_safe_user_path(&dl_str) {
                let mut portal = PaneModel::new_portal("Downloads Portal", dl_str, x, y, pane_w, pane_h);
                portal.accent = AccentTint::Rose;
                portal.items = scan_directory_items(&downloads, 64);
                panes.push(portal);
            }
        }
    }

    // Ensure native Windows Recycle Bin is always reachable (right-click -> Place on Desktop to pin outside Panes).
    let bin_idx = panes
        .iter()
        .position(|p| p.kind == PaneKind::VirtualGroup && p.title.eq_ignore_ascii_case("Folders"))
        .or_else(|| panes.iter().position(|p| p.kind == PaneKind::VirtualGroup));
    if let Some(idx) = bin_idx {
        let target_pane = &mut panes[idx];
        if !target_pane.items.iter().any(|i| i.is_recycle_bin()) {
            target_pane.items.push(PaneItem::recycle_bin());
            sort_items(&mut target_pane.items, target_pane.sort_order);
        }
    }

    panes
}

/// Syncs a live Folder Portal (and any Folder Portal tabs inside it) from disk.
/// Returns true if any item list changed.
pub fn refresh_portal_pane(pane: &mut PaneModel) -> bool {
    let mut any_changed = false;
    if pane.kind == PaneKind::FolderPortal {
        if let Some(ref portal_path) = pane.portal_path {
            if is_safe_user_path(portal_path) {
                let mut fresh = scan_directory_items(Path::new(portal_path), 256);
                if pane.filter.is_active() {
                    fresh.retain(|item| pane.filter.matches_item(item));
                }
                sort_items(&mut fresh, pane.sort_order);
                let changed = fresh.len() != pane.items.len()
                    || fresh
                        .iter()
                        .zip(pane.items.iter())
                        .any(|(a, b)| a.path != b.path || a.display_name != b.display_name);
                if changed {
                    pane.items = fresh;
                    any_changed = true;
                }
            }
        }
    }
    for tab in &mut pane.extra_tabs {
        if tab.kind == PaneKind::FolderPortal {
            if let Some(ref portal_path) = tab.portal_path {
                if is_safe_user_path(portal_path) {
                    let mut fresh = scan_directory_items(Path::new(portal_path), 256);
                    if tab.filter.is_active() {
                        fresh.retain(|item| tab.filter.matches_item(item));
                    }
                    sort_items(&mut fresh, tab.sort_order);
                    let changed = fresh.len() != tab.items.len()
                        || fresh
                            .iter()
                            .zip(tab.items.iter())
                            .any(|(a, b)| a.path != b.path || a.display_name != b.display_name);
                    if changed {
                        tab.items = fresh;
                        any_changed = true;
                    }
                }
            }
        }
    }
    any_changed
}

/// Finds the existing `"New Items"` Pane or creates one in an open slot on the active page.
pub fn ensure_new_items_pane(cfg: &mut AppConfig, work_area: (i32, i32, i32, i32)) -> Option<usize> {
    if let Some(idx) = cfg.panes.iter().position(|p| {
        p.kind == PaneKind::VirtualGroup && p.title.eq_ignore_ascii_case(NEW_ITEMS_PANE_TITLE)
    }) {
        return Some(idx);
    }
    if cfg.panes.len() >= MAX_PANES {
        return None;
    }
    let (wx, wy, ww, wh) = work_area;
    let margin = 24;
    let gap = 18;
    let pane_w = 360.min((ww - margin * 2).max(220));
    let pane_h = 264.min((wh - margin * 2).max(160));
    let cols = ((ww - margin * 2 + gap) / (pane_w + gap)).max(1) as usize;

    let active_count = cfg
        .panes
        .iter()
        .filter(|p| p.page == cfg.active_page && p.kind != PaneKind::DesktopPin)
        .count();
    let col = (active_count % cols) as i32;
    let row = (active_count / cols) as i32;
    let x = snap_to_grid(wx + margin + col * (pane_w + gap));
    let y = snap_to_grid(wy + margin + row * (pane_h + gap)).min((wy + wh - pane_h).max(wy));

    let mut pane = PaneModel::new_virtual(NEW_ITEMS_PANE_TITLE, x, y, pane_w, pane_h);
    pane.page = cfg.active_page;
    pane.accent = AccentTint::Amber;
    cfg.panes.push(pane);
    Some(cfg.panes.len() - 1)
}

/// Finds the best matching Smart Pane (`VirtualGroup` with `auto_collect_desktop == true` and an
/// active format/folder/keyword filter). Highest filter specificity wins (e.g. `.pdf` beats Docs).
pub fn find_smart_pane_target(cfg: &AppConfig, item: &PaneItem) -> Option<usize> {
    let mut best: Option<(u32, usize)> = None;
    for (idx, pane) in cfg.panes.iter().enumerate() {
        if pane.kind != PaneKind::VirtualGroup
            || !pane.filter.auto_collect_desktop
            || !pane.filter.is_active()
            || pane.items.len() >= MAX_ITEMS_PER_PANE
        {
            continue;
        }
        if pane.filter.matches_item(item) {
            let spec = pane.filter.specificity();
            if best.map(|(best_s, _)| spec > best_s).unwrap_or(true) {
                best = Some((spec, idx));
            }
        }
    }
    best.map(|(_, idx)| idx)
}

/// Routes candidate desktop items into Panes.
/// Priority:
/// 1. Manually pinned desktop items (`DesktopPin`) are never touched.
/// 2. Matching Smart Panes (`auto_collect_desktop == true`), highest specificity first.
/// 3. Fallback: `"New Items"` Pane (default `route_new_to_inbox == true`) or legacy category rules.
pub fn route_candidate_items(
    cfg: &mut AppConfig,
    candidates: Vec<PaneItem>,
    work_area: (i32, i32, i32, i32),
) -> Vec<String> {
    if !cfg.behavior.auto_sort_new_desktop_files {
        return Vec::new();
    }
    let mut existing: HashSet<String> = cfg
        .panes
        .iter()
        .filter(|p| matches!(p.kind, PaneKind::VirtualGroup | PaneKind::DesktopPin))
        .flat_map(|p| p.all_items().map(|i| i.path.to_ascii_lowercase()))
        .collect();

    let mut touched = Vec::new();
    for item in candidates {
        let key = item.path.to_ascii_lowercase();
        if !existing.insert(key) {
            continue;
        }

        let target_idx = find_smart_pane_target(cfg, &item).or_else(|| {
            if cfg.behavior.route_new_to_inbox {
                ensure_new_items_pane(cfg, work_area)
            } else {
                let matched_title = match_rule_target(&cfg.rules, &item);
                matched_title
                    .and_then(|title| {
                        cfg.panes.iter().position(|p| {
                            p.kind == PaneKind::VirtualGroup && p.title.eq_ignore_ascii_case(title)
                        })
                    })
                    .or_else(|| ensure_new_items_pane(cfg, work_area))
            }
        });

        if let Some(idx) = target_idx {
            let pane = &mut cfg.panes[idx];
            if pane.items.len() >= MAX_ITEMS_PER_PANE {
                continue;
            }
            pane.items.push(item);
            sort_items(&mut pane.items, pane.sort_order);
            if !touched.contains(&pane.id) {
                touched.push(pane.id.clone());
            }
        }
    }
    touched
}

/// Sweeps existing non-pinned items across unlocked VirtualGroup Panes into their best-matching
/// Smart Pane (respecting manually pinned items, Recycle Bin, and DesktopPins).
/// Returns IDs of all modified Panes.
pub fn reorganize_panes_by_smart_filters(
    cfg: &mut AppConfig,
    work_area: (i32, i32, i32, i32),
) -> Vec<String> {
    let mut touched: Vec<String> = Vec::new();

    // Collect moves: (src_pane_idx, item)
    let mut moves: Vec<(usize, usize, PaneItem)> = Vec::new();
    for src_idx in 0..cfg.panes.len() {
        let pane = &cfg.panes[src_idx];
        if pane.kind != PaneKind::VirtualGroup || pane.locked {
            continue;
        }
        for item in &pane.items {
            if item.pinned || item.is_recycle_bin() {
                continue;
            }
            if let Some(dst_idx) = find_smart_pane_target(cfg, item) {
                if dst_idx != src_idx {
                    moves.push((src_idx, dst_idx, item.clone()));
                }
            }
        }
    }

    for (src_idx, dst_idx, item) in moves {
        let path_lc = item.path.to_ascii_lowercase();
        if cfg.panes[dst_idx].items.len() >= MAX_ITEMS_PER_PANE {
            continue;
        }
        cfg.panes[src_idx]
            .items
            .retain(|i| i.path.to_ascii_lowercase() != path_lc);
        if !cfg.panes[dst_idx]
            .items
            .iter()
            .any(|i| i.path.to_ascii_lowercase() == path_lc)
        {
            cfg.panes[dst_idx].items.push(item);
        }
        let src_id = cfg.panes[src_idx].id.clone();
        let dst_id = cfg.panes[dst_idx].id.clone();
        if !touched.contains(&src_id) {
            touched.push(src_id);
        }
        if !touched.contains(&dst_id) {
            touched.push(dst_id);
        }
    }

    for id in &touched {
        if let Some(pane) = cfg.panes.iter_mut().find(|p| &p.id == id) {
            sort_items(&mut pane.items, pane.sort_order);
        }
    }

    // Also pick up any newly added desktop files right away
    let routed = route_new_desktop_items(cfg, work_area);
    for id in routed {
        if !touched.contains(&id) {
            touched.push(id);
        }
    }
    touched
}

/// Neatly arranges all unlocked Panes & Portals on the active page into a balanced snapped grid.
/// Leaves locked Panes and manual DesktopPins untouched.
pub fn auto_tidy_active_page(cfg: &mut AppConfig, work_area: (i32, i32, i32, i32)) -> Vec<String> {
    let (wx, wy, ww, wh) = work_area;
    let margin = 24;
    let gap = 18;
    let pane_w = 360.min((ww - margin * 2).max(220));
    let pane_h = 264.min((wh - margin * 2).max(160));
    let cols = ((ww - margin * 2 + gap) / (pane_w + gap)).max(1) as usize;

    let mut touched = Vec::new();
    let mut slot = 0usize;
    for pane in &mut cfg.panes {
        if pane.page != cfg.active_page || pane.kind == PaneKind::DesktopPin || pane.locked {
            continue;
        }
        let col = (slot % cols) as i32;
        let row = (slot / cols) as i32;
        pane.x = snap_to_grid(wx + margin + col * (pane_w + gap));
        pane.y = snap_to_grid(wy + margin + row * (pane_h + gap)).min((wy + wh - pane_h).max(wy));
        pane.width = pane_w;
        pane.height = pane_h;
        touched.push(pane.id.clone());
        slot += 1;
    }
    touched
}

/// Routes any newly created Desktop items or newly installed app shortcuts into Panes.
/// Returns the IDs of Panes that were created or modified.
pub fn route_new_desktop_items(cfg: &mut AppConfig, work_area: (i32, i32, i32, i32)) -> Vec<String> {
    if !cfg.behavior.auto_sort_new_desktop_files {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    for dir in desktop_directories() {
        candidates.extend(scan_directory_items(&dir, 256));
    }
    route_candidate_items(cfg, candidates, work_area)
}

#[inline]
pub fn snap_to_grid(val: i32) -> i32 {
    let half = SNAP_GRID_PX / 2;
    if val >= 0 {
        ((val + half) / SNAP_GRID_PX) * SNAP_GRID_PX
    } else {
        ((val - half) / SNAP_GRID_PX) * SNAP_GRID_PX
    }
}

/// Magnetic snapping against grid and sibling Pane edges (distance threshold in px).
pub fn snap_pane_position(
    mut x: i32,
    mut y: i32,
    width: i32,
    height: i32,
    siblings: &[(i32, i32, i32, i32)],
    work_area: (i32, i32, i32, i32),
    enable_snap: bool,
) -> (i32, i32) {
    let (wx, wy, ww, wh) = work_area;
    if enable_snap {
        const MAGNET: i32 = 14;
        const GAP: i32 = 12;

        // Magnetic alignment to monitor edges with comfortable margin
        if (x - (wx + GAP)).abs() <= MAGNET {
            x = wx + GAP;
        } else if ((x + width) - (wx + ww - GAP)).abs() <= MAGNET {
            x = wx + ww - GAP - width;
        }
        if (y - (wy + GAP)).abs() <= MAGNET {
            y = wy + GAP;
        } else if ((y + height) - (wy + wh - GAP)).abs() <= MAGNET {
            y = wy + wh - GAP - height;
        }

        // Magnetic alignment to sibling panes
        for &(sx, sy, sw, sh) in siblings {
            if (x - sx).abs() <= MAGNET {
                x = sx;
            } else if (x - (sx + sw + GAP)).abs() <= MAGNET {
                x = sx + sw + GAP;
            } else if ((x + width + GAP) - sx).abs() <= MAGNET {
                x = sx - width - GAP;
            }

            if (y - sy).abs() <= MAGNET {
                y = sy;
            } else if (y - (sy + sh + GAP)).abs() <= MAGNET {
                y = sy + sh + GAP;
            } else if ((y + height + GAP) - sy).abs() <= MAGNET {
                y = sy - height - GAP;
            }
        }

        x = snap_to_grid(x);
        y = snap_to_grid(y);
    }

    // Always keep at least the title bar reachable inside the desktop work area.
    let min_x = wx - width + 72;
    let max_x = wx + ww - 72;
    let min_y = wy;
    let max_y = wy + wh - 42;
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

/// Fast case-insensitive fuzzy matcher for Spotlight Quick Search. Higher score = better match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let c = candidate.to_ascii_lowercase();
    if c == q {
        return Some(1000);
    }
    if c.starts_with(&q) {
        return Some(800 - (c.len() as i32).min(200));
    }
    if let Some(pos) = c.find(&q) {
        return Some(600 - (pos as i32 * 4).min(300));
    }

    // Subsequence scoring with consecutive-character bonus
    let mut score = 100i32;
    let mut last_idx: Option<usize> = None;
    let c_chars: Vec<char> = c.chars().collect();
    let mut cursor = 0usize;

    for qc in q.chars() {
        let mut found = None;
        for (i, &cc) in c_chars.iter().enumerate().skip(cursor) {
            if cc == qc {
                found = Some(i);
                break;
            }
        }
        let idx = found?;
        if let Some(prev) = last_idx {
            if idx == prev + 1 {
                score += 24;
            } else {
                score -= ((idx - prev) as i32).min(12);
            }
        } else if idx == 0 {
            score += 30;
        }
        last_idx = Some(idx);
        cursor = idx + 1;
    }

    Some(score.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::default_rules;

    #[test]
    fn path_security_rejects_device_unc_traversal_and_ads() {
        assert!(is_safe_user_path(r"C:\Users\Alice\Desktop\Notes.txt"));
        assert!(is_safe_user_path(r"D:\Projects\Muntin"));
        assert!(is_safe_user_path(RECYCLE_BIN_VIRTUAL_PATH));
        assert!(!is_safe_user_path("shell:Startup"));
        assert!(!is_safe_user_path("shell:RecycleBinFolder\\evil"));
        assert!(!is_safe_user_path(r"\\evil-server\share\payload.lnk"));
        assert!(!is_safe_user_path(r"\\.\COM1"));
        assert!(!is_safe_user_path(r"\\?\C:\Windows\System32"));
        assert!(!is_safe_user_path(r"C:\Users\Alice\CON.txt"));
        assert!(!is_safe_user_path(r"C:\Users\Alice\CON .txt"));
        assert!(!is_safe_user_path(r"C:\Users\Alice\CON:stream"));
        assert!(!is_safe_user_path(r"C:\Users\Alice\file.txt:Zone.Identifier"));
        assert!(!is_safe_user_path(r"C:\Users\Alice\..\Bob\secret.txt"));
        assert!(!is_safe_user_path(" C:\\Users\\Alice\\Desktop\\Notes.txt"));
        assert!(!is_safe_user_path("C:\\Users\\Alice\\bad\0file.txt"));
        assert!(!is_safe_user_path("relative/path.txt"));
    }

    #[test]
    fn rules_route_items_correctly() {
        let rules = default_rules();
        let app = PaneItem {
            display_name: "VS Code".into(),
            path: r"C:\Users\Alice\Desktop\VS Code.lnk".into(),
            is_dir: false,
            pinned: false,
        };
        let folder = PaneItem {
            display_name: "Projects".into(),
            path: r"C:\Users\Alice\Desktop\Projects".into(),
            is_dir: true,
            pinned: false,
        };
        let pdf = PaneItem {
            display_name: "Budget.pdf".into(),
            path: r"C:\Users\Alice\Desktop\Budget.pdf".into(),
            is_dir: false,
            pinned: false,
        };
        assert_eq!(match_rule_target(&rules, &app), Some("Apps"));
        assert_eq!(match_rule_target(&rules, &folder), Some("Folders"));
        assert_eq!(match_rule_target(&rules, &pdf), Some("Documents"));
    }

    #[test]
    fn magnetic_snapping_aligns_to_sibling_edge() {
        let siblings = [(24, 24, 360, 264)];
        let (x, y) = snap_pane_position(390, 28, 360, 264, &siblings, (0, 0, 1920, 1040), true);
        // 24 + 360 + 12 = 396 (within MAGNET=14 of 390), and y snaps to 24
        assert_eq!(x, 396);
        assert_eq!(y, 24);
    }

    #[test]
    fn fuzzy_search_ranks_prefix_above_subsequence() {
        let exact = fuzzy_score("code", "Code").unwrap();
        let prefix = fuzzy_score("code", "Code Studio").unwrap();
        let subseq = fuzzy_score("code", "Cloud Folder Editor").unwrap();
        assert!(exact > prefix);
        assert!(prefix > subseq);
        assert!(fuzzy_score("zzz", "Desktop").is_none());
    }

    #[test]
    fn new_desktop_items_go_to_auto_created_new_items_pane_and_respect_desktop_pins() {
        let mut cfg = AppConfig::default();
        assert!(cfg.behavior.hide_native_desktop_icons);
        assert!(cfg.behavior.route_new_to_inbox);

        // One item already manually pinned on the desktop
        let pinned_item = PaneItem {
            display_name: "PinnedApp".into(),
            path: r"C:\Users\Alice\Desktop\PinnedApp.lnk".into(),
            is_dir: false,
            pinned: false,
        };
        cfg.panes.push(PaneModel::new_desktop_pin(pinned_item.clone(), 100, 100));

        // Incoming newly installed app + newly saved document + the already-pinned item
        let incoming = vec![
            pinned_item,
            PaneItem {
                display_name: "FreshApp".into(),
                path: r"C:\Users\Public\Desktop\FreshApp.lnk".into(),
                is_dir: false,
                pinned: false,
            },
            PaneItem {
                display_name: "Report.pdf".into(),
                path: r"C:\Users\Alice\Desktop\Report.pdf".into(),
                is_dir: false,
                pinned: false,
            },
        ];

        let touched = route_candidate_items(&mut cfg, incoming, (0, 0, 1920, 1040));
        assert_eq!(touched.len(), 1);
        let new_pane = cfg
            .panes
            .iter()
            .find(|p| p.kind == PaneKind::VirtualGroup && p.title == NEW_ITEMS_PANE_TITLE)
            .expect("New Items pane should be auto-created");
        assert_eq!(new_pane.items.len(), 2);
        assert!(new_pane.items.iter().any(|i| i.display_name == "FreshApp"));
        assert!(new_pane.items.iter().any(|i| i.display_name == "Report.pdf"));
        assert!(!new_pane.items.iter().any(|i| i.display_name == "PinnedApp"));
    }

    #[test]
    fn smart_pane_specificity_routes_pdfs_folders_and_keywords_precisely() {
        use crate::model::{FormatPreset, PaneFilter};

        let mut cfg = AppConfig::default();

        let mut docs_pane = PaneModel::new_virtual("Documents", 24, 24, 360, 260);
        docs_pane.filter = FormatPreset::Documents.to_filter(true);

        let mut pdf_pane = PaneModel::new_virtual("PDFs", 400, 24, 360, 260);
        pdf_pane.filter = FormatPreset::PdfsOnly.to_filter(true);

        let mut invoice_pane = PaneModel::new_virtual("Invoices", 780, 24, 360, 260);
        invoice_pane.filter = PaneFilter {
            extensions: vec!["pdf".into()],
            include_folders: false,
            include_files: true,
            name_contains: "invoice".into(),
            auto_collect_desktop: true,
        };

        let mut folders_pane = PaneModel::new_virtual("Folders", 24, 300, 360, 260);
        folders_pane.filter = FormatPreset::FoldersOnly.to_filter(true);

        cfg.panes = vec![docs_pane, pdf_pane, invoice_pane, folders_pane];

        let incoming = vec![
            PaneItem {
                display_name: "Invoice_2026.pdf".into(),
                path: r"C:\Users\Alice\Desktop\Invoice_2026.pdf".into(),
                is_dir: false,
                pinned: false,
            },
            PaneItem {
                display_name: "Handbook.pdf".into(),
                path: r"C:\Users\Alice\Desktop\Handbook.pdf".into(),
                is_dir: false,
                pinned: false,
            },
            PaneItem {
                display_name: "Notes.docx".into(),
                path: r"C:\Users\Alice\Desktop\Notes.docx".into(),
                is_dir: false,
                pinned: false,
            },
            PaneItem {
                display_name: "ClientWork".into(),
                path: r"C:\Users\Alice\Desktop\ClientWork".into(),
                is_dir: true,
                pinned: false,
            },
            PaneItem {
                display_name: "Photo.jpg".into(),
                path: r"C:\Users\Alice\Desktop\Photo.jpg".into(),
                is_dir: false,
                pinned: false,
            },
        ];

        let _ = route_candidate_items(&mut cfg, incoming, (0, 0, 1920, 1040));

        assert_eq!(cfg.panes[2].items.len(), 1); // Invoices: Invoice_2026.pdf
        assert_eq!(cfg.panes[2].items[0].display_name, "Invoice_2026.pdf");
        assert_eq!(cfg.panes[1].items.len(), 1); // PDFs: Handbook.pdf
        assert_eq!(cfg.panes[1].items[0].display_name, "Handbook.pdf");
        assert_eq!(cfg.panes[0].items.len(), 1); // Documents: Notes.docx
        assert_eq!(cfg.panes[0].items[0].display_name, "Notes.docx");
        assert_eq!(cfg.panes[3].items.len(), 1); // Folders: ClientWork
        assert_eq!(cfg.panes[3].items[0].display_name, "ClientWork");
        // Unmatched Photo.jpg falls through to auto-created "New Items"
        let inbox = cfg
            .panes
            .iter()
            .find(|p| p.title == NEW_ITEMS_PANE_TITLE)
            .expect("New Items fallback should receive unmatched Photo.jpg");
        assert_eq!(inbox.items.len(), 1);
        assert_eq!(inbox.items[0].display_name, "Photo.jpg");
    }
}
