use crate::error::{MuntinError, Result};
use crate::model::{
    AppConfig, PaneFilter, PaneItem, PaneKind, PaneModel, PaneTab, CONFIG_SCHEMA_VERSION,
    DESKTOP_PIN_HEIGHT, DESKTOP_PIN_WIDTH, MAX_PANE_HEIGHT, MAX_PANE_WIDTH, MAX_TABS_PER_PANE,
    MIN_PANE_HEIGHT, MIN_PANE_WIDTH,
};
use crate::rules::{has_reparse_ancestor, is_reparse_point, is_safe_user_path};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

pub const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB hard cap
pub const MAX_PANES: usize = 64;
pub const MAX_ITEMS_PER_PANE: usize = 512;
pub const MAX_PAGES: usize = 12;
pub const MAX_SNAPSHOTS: usize = 24;
pub const MAX_RULES: usize = 32;
pub const MAX_EXTENSIONS_PER_RULE: usize = 64;

#[derive(Debug, Clone)]
pub struct ConfigStore {
    dir: PathBuf,
    config_path: PathBuf,
}

impl ConfigStore {
    pub fn default_store() -> Result<Self> {
        let base = dirs_local_app_data()?;
        let dir = base.join("Muntin");
        Self::with_dir(dir)
    }

    pub fn with_dir(dir: PathBuf) -> Result<Self> {
        if has_reparse_ancestor(&dir) {
            return Err(MuntinError::Security(
                "Refusing to use symlink or junction as Muntin data directory".into(),
            ));
        }
        fs::create_dir_all(&dir)?;
        if is_reparse_point(&dir) {
            return Err(MuntinError::Security(
                "Muntin data directory must not be a reparse point".into(),
            ));
        }
        let config_path = dir.join("config.json");
        Ok(Self { dir, config_path })
    }

    pub fn data_dir(&self) -> &Path {
        &self.dir
    }

    pub fn load(&self) -> Result<AppConfig> {
        if has_reparse_ancestor(&self.dir) || is_reparse_point(&self.config_path) {
            return Err(MuntinError::Security(
                "Refusing to load config from symlink or junction".into(),
            ));
        }

        let file = match File::open(&self.config_path) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(AppConfig::default()),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(MuntinError::Security(
                "Config path is not a regular file".into(),
            ));
        }
        if meta.len() > MAX_CONFIG_BYTES {
            return Err(MuntinError::Validation(format!(
                "Config file exceeds {} bytes limit",
                MAX_CONFIG_BYTES
            )));
        }

        let mut buf = String::with_capacity(meta.len().min(MAX_CONFIG_BYTES) as usize);
        file.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut buf)?;
        if buf.len() as u64 > MAX_CONFIG_BYTES {
            return Err(MuntinError::Validation(
                "Config content exceeded maximum allowed size".into(),
            ));
        }

        let mut cfg: AppConfig = serde_json::from_str(&buf)?;
        sanitize_config(&mut cfg);
        Ok(cfg)
    }

    pub fn save(&self, cfg: &AppConfig) -> Result<()> {
        let mut sanitized = cfg.clone();
        sanitize_config(&mut sanitized);
        let payload = serde_json::to_vec_pretty(&sanitized)?;
        if payload.len() as u64 > MAX_CONFIG_BYTES {
            return Err(MuntinError::Validation(
                "Serialized config exceeds maximum allowed size".into(),
            ));
        }

        if has_reparse_ancestor(&self.dir) || is_reparse_point(&self.config_path) {
            return Err(MuntinError::Security(
                "Refusing to save config through symlink or junction".into(),
            ));
        }
        fs::create_dir_all(&self.dir)?;

        // Random UUID temp file opened exclusively (`create_new`) prevents predictable-name races.
        let tmp_name = format!("config.json.tmp.{}", Uuid::new_v4().simple());
        let tmp_path = self.dir.join(tmp_name);
        {
            let mut tmp = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            tmp.write_all(&payload)?;
            tmp.sync_all()?;
        }

        atomic_replace_file(&tmp_path, &self.config_path)?;
        Ok(())
    }

    /// Exports a sanitized backup JSON of the user's complete Muntin layout & rules.
    pub fn export_backup(cfg: &AppConfig, dst: &Path) -> Result<()> {
        let dst_str = dst.to_string_lossy();
        if !is_safe_user_path(&dst_str) || has_reparse_ancestor(dst) {
            return Err(MuntinError::Security(
                "Refusing to export backup to unsafe or symlinked path".into(),
            ));
        }
        let mut clean = cfg.clone();
        sanitize_config(&mut clean);
        let payload = serde_json::to_vec_pretty(&clean)?;
        if payload.len() as u64 > MAX_CONFIG_BYTES {
            return Err(MuntinError::Validation("Backup exceeds maximum size".into()));
        }
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(dst)?;
        f.write_all(&payload)?;
        f.sync_all()?;
        Ok(())
    }

    /// Imports and strictly validates/sanitizes a layout backup JSON file (`<= 2 MiB`).
    pub fn import_backup(src: &Path) -> Result<AppConfig> {
        let src_str = src.to_string_lossy();
        if !is_safe_user_path(&src_str) || has_reparse_ancestor(src) || is_reparse_point(src) {
            return Err(MuntinError::Security(
                "Refusing to import backup from unsafe or symlinked path".into(),
            ));
        }
        let meta = fs::symlink_metadata(src)?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            return Err(MuntinError::Validation(
                "Backup file is invalid or exceeds 2 MiB safety limit".into(),
            ));
        }
        let mut raw = Vec::with_capacity(meta.len() as usize);
        File::open(src)?.read_to_end(&mut raw)?;
        let mut cfg: AppConfig = serde_json::from_slice(&raw)?;
        sanitize_config(&mut cfg);
        cfg.first_run_completed = true;
        Ok(cfg)
    }
}

pub fn sanitize_config(cfg: &mut AppConfig) {
    let prev_schema = cfg.schema_version;
    // One-time v1 -> v2 migration: clean desktop by default (hide raw desktop icons)
    // and route all new desktop items / installed apps into the "New Items" Pane.
    if prev_schema < 2 {
        cfg.behavior.hide_native_desktop_icons = true;
        cfg.behavior.route_new_to_inbox = true;
    }
    cfg.schema_version = CONFIG_SCHEMA_VERSION;
    if cfg.pages.is_empty() {
        cfg.pages = vec!["Main".to_string()];
    }
    cfg.pages.truncate(MAX_PAGES);
    for page in &mut cfg.pages {
        let cleaned: String = page
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        let trimmed = cleaned.trim();
        *page = if trimmed.is_empty() {
            "Page".to_string()
        } else {
            trimmed.to_string()
        };
    }
    if cfg.active_page >= cfg.pages.len() {
        cfg.active_page = 0;
    }

    cfg.appearance.opacity = if cfg.appearance.opacity.is_finite() {
        cfg.appearance.opacity.clamp(0.15, 0.94)
    } else {
        0.72
    };

    cfg.panes.truncate(MAX_PANES);
    for pane in &mut cfg.panes {
        sanitize_pane(pane, cfg.pages.len());
    }
    cfg.panes
        .retain(|p| !(p.kind == PaneKind::DesktopPin && p.items.is_empty()));

    // One-time v2 -> v3 migration: include Recycle Bin so users with hidden native desktop icons
    // still have 1-click Recycle Bin access (and can right-click -> Place on Desktop if desired).
    if prev_schema < 3 && cfg.first_run_completed {
        let has_bin = cfg
            .panes
            .iter()
            .any(|p| p.items.iter().any(|i| i.is_recycle_bin()));
        if !has_bin {
            let target_idx = cfg
                .panes
                .iter()
                .position(|p| p.kind == PaneKind::VirtualGroup && p.title.eq_ignore_ascii_case("Folders"))
                .or_else(|| cfg.panes.iter().position(|p| p.kind == PaneKind::VirtualGroup));
            if let Some(idx) = target_idx {
                let target = &mut cfg.panes[idx];
                if target.items.len() < MAX_ITEMS_PER_PANE {
                    target.items.insert(0, PaneItem::recycle_bin());
                }
            }
        }
    }

    cfg.rules.truncate(MAX_RULES);
    for rule in &mut cfg.rules {
        rule.id = rule
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(48)
            .collect();
        rule.name = rule
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        rule.target_pane_title = rule
            .target_pane_title
            .chars()
            .filter(|c| !c.is_control())
            .take(48)
            .collect();
        rule.extensions.truncate(MAX_EXTENSIONS_PER_RULE);
        for ext in &mut rule.extensions {
            *ext = ext
                .chars()
                .filter(|c| !c.is_control())
                .take(24)
                .collect();
        }
    }

    cfg.snapshots.truncate(MAX_SNAPSHOTS);
    for snap in &mut cfg.snapshots {
        snap.name = snap
            .name
            .chars()
            .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
            .take(48)
            .collect();
        if snap.name.is_empty() {
            snap.name = "Snapshot".to_string();
        }
        snap.monitor_signature = snap
            .monitor_signature
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
        if snap.bounds.len() > MAX_PANES {
            let keys: Vec<String> = snap.bounds.keys().skip(MAX_PANES).cloned().collect();
            for k in keys {
                snap.bounds.remove(&k);
            }
        }
        for b in snap.bounds.values_mut() {
            b.x = b.x.clamp(-16384, 16384);
            b.y = b.y.clamp(-16384, 16384);
            b.width = b.width.clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH);
            b.height = b.height.clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT);
        }
    }
}

fn sanitize_pane(pane: &mut PaneModel, page_count: usize) {
    pane.id = pane
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    if pane.id.is_empty() {
        pane.id = Uuid::new_v4().to_string();
    }

    pane.title = pane
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect::<String>()
        .trim()
        .to_string();
    if pane.title.is_empty() {
        pane.title = "Pane".to_string();
    }
    if pane.kind == PaneKind::DesktopPin {
        pane.width = DESKTOP_PIN_WIDTH;
        pane.height = DESKTOP_PIN_HEIGHT;
        pane.rolled_up = false;
    } else {
        pane.width = pane.width.clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH);
        pane.height = pane.height.clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT);
    }
    pane.x = pane.x.clamp(-16384, 16384);
    pane.y = pane.y.clamp(-16384, 16384);
    if pane.page >= page_count {
        pane.page = 0;
    }

    if pane.kind == PaneKind::FolderPortal {
        let valid = pane
            .portal_path
            .as_deref()
            .map(|p| is_safe_user_path(p) && !has_reparse_ancestor(Path::new(p)))
            .unwrap_or(false);
        if !valid {
            pane.portal_path = None;
            pane.kind = PaneKind::VirtualGroup;
        }
    } else {
        pane.portal_path = None;
    }

    if pane.kind == PaneKind::DesktopPin {
        pane.items.truncate(1);
    } else {
        pane.items.truncate(MAX_ITEMS_PER_PANE);
    }
    pane.items.retain(|item| is_safe_user_path(&item.path));
    for item in &mut pane.items {
        item.display_name = item
            .display_name
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
    }

    // Sanitize per-Pane format filter extensions & keyword
    sanitize_filter(&mut pane.filter);

    if let Some(op) = pane.custom_opacity {
        pane.custom_opacity = if op.is_finite() {
            Some(op.clamp(0.15, 0.94))
        } else {
            None
        };
    }

    if pane.kind == PaneKind::DesktopPin {
        pane.filter = PaneFilter::default();
        pane.custom_opacity = None;
        pane.auto_hide_titlebar = false;
        pane.extra_tabs.clear();
        pane.active_tab = 0;
    } else {
        pane.extra_tabs.truncate(MAX_TABS_PER_PANE.saturating_sub(1));
        for tab in &mut pane.extra_tabs {
            sanitize_tab(tab);
        }
        if pane.active_tab > pane.extra_tabs.len() {
            pane.active_tab = 0;
        }
    }
}

fn sanitize_filter(filter: &mut PaneFilter) {
    filter.extensions = PaneFilter::parse_extensions_csv(&filter.extensions.join(","));
    filter.name_contains = filter
        .name_contains
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect::<String>()
        .trim()
        .to_string();
    if !filter.include_folders && !filter.include_files {
        filter.include_files = true;
    }
}

fn sanitize_tab(tab: &mut PaneTab) {
    tab.id = tab
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    if tab.id.is_empty() {
        tab.id = Uuid::new_v4().to_string();
    }
    tab.title = tab
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(36)
        .collect::<String>()
        .trim()
        .to_string();
    if tab.title.is_empty() {
        tab.title = "Tab".to_string();
    }
    if tab.kind == PaneKind::DesktopPin {
        tab.kind = PaneKind::VirtualGroup;
    }
    if tab.kind == PaneKind::FolderPortal {
        let valid = tab
            .portal_path
            .as_deref()
            .map(|p| is_safe_user_path(p) && !has_reparse_ancestor(Path::new(p)))
            .unwrap_or(false);
        if !valid {
            tab.portal_path = None;
            tab.kind = PaneKind::VirtualGroup;
        }
    } else {
        tab.portal_path = None;
    }
    tab.items.truncate(MAX_ITEMS_PER_PANE);
    tab.items.retain(|item| is_safe_user_path(&item.path));
    for item in &mut tab.items {
        item.display_name = item
            .display_name
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
    }
    sanitize_filter(&mut tab.filter);
}

fn dirs_local_app_data() -> Result<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.is_empty() && is_safe_user_path(&local) {
            return Ok(PathBuf::from(local));
        }
    }
    Err(MuntinError::Io(std::io::Error::new(
        ErrorKind::NotFound,
        "LOCALAPPDATA environment variable is unavailable or invalid",
    )))
}

fn atomic_replace_file(src: &Path, dst: &Path) -> Result<()> {
    let mut src_w: Vec<u16> = src
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .collect();
    src_w.push(0);
    let mut dst_w: Vec<u16> = dst
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .collect();
    dst_w.push(0);

    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LayoutSnapshot, PaneBounds, PaneItem, PaneModel};
    use std::collections::HashMap;

    #[test]
    fn config_roundtrip_and_sanitization() {
        let dir = std::env::temp_dir().join(format!("muntin-cfg-test-{}", Uuid::new_v4()));
        let store = ConfigStore::with_dir(dir.clone()).expect("store create");

        let mut cfg = AppConfig::default();
        cfg.appearance.opacity = 9.5;
        cfg.pages = vec!["Main\x07\n".into()];
        let mut p = PaneModel::new_virtual("Apps", 24, 24, 99999, 10);
        p.items.push(PaneItem {
            display_name: "Safe".into(),
            path: r"C:\Users\Test\Desktop\App.lnk".into(),
            is_dir: false,
            pinned: false,
        });
        p.items.push(PaneItem {
            display_name: "EvilDevice".into(),
            path: r"\\.\PhysicalDrive0".into(),
            is_dir: false,
            pinned: false,
        });
        p.items.push(PaneItem {
            display_name: "EvilTraversal".into(),
            path: r"C:\Users\Test\..\Admin\secret.txt".into(),
            is_dir: false,
            pinned: false,
        });
        let pid = p.id.clone();
        cfg.panes.push(p);

        let mut bounds = HashMap::new();
        bounds.insert(
            pid.clone(),
            PaneBounds {
                x: -99999,
                y: 99999,
                width: 10,
                height: 99999,
                rolled_up: false,
            },
        );
        cfg.snapshots.push(LayoutSnapshot {
            name: "../evil\x00snap".into(),
            monitor_signature: "sig\nbad".into(),
            created_unix: 0,
            bounds,
        });

        store.save(&cfg).expect("save config");
        let loaded = store.load().expect("load config");

        assert!((loaded.appearance.opacity - 0.94).abs() < 0.001);
        assert_eq!(loaded.pages[0], "Main");
        assert_eq!(loaded.panes[0].width, MAX_PANE_WIDTH);
        assert_eq!(loaded.panes[0].height, MIN_PANE_HEIGHT);
        assert_eq!(loaded.panes[0].items.len(), 1);
        assert_eq!(loaded.panes[0].items[0].display_name, "Safe");
        let b = loaded.snapshots[0].bounds.get(&pid).unwrap();
        assert_eq!(b.x, -16384);
        assert_eq!(b.width, MIN_PANE_WIDTH);
        assert_eq!(b.height, MAX_PANE_HEIGHT);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_export_import_and_tabs_sanitization() {
        let dir = std::env::temp_dir().join(format!("muntin-backup-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("mkdir");
        let backup_file = dir.join("layout-backup.json");

        let mut cfg = AppConfig::default();
        cfg.appearance.chameleon_idle_fade = true;
        cfg.appearance.show_page_bar = false;
        let mut pane = PaneModel::new_virtual("Workspace", 40, 40, 360, 260);
        pane.custom_opacity = Some(0.45);
        pane.auto_hide_titlebar = true;
        let mut tab = crate::model::PaneTab::new_virtual("PDFs");
        tab.items.push(PaneItem {
            display_name: "Invoice".into(),
            path: r"C:\Users\Test\Desktop\Invoice.pdf".into(),
            is_dir: false,
            pinned: false,
        });
        tab.items.push(PaneItem {
            display_name: "Evil".into(),
            path: r"\\.\PhysicalDrive0".into(),
            is_dir: false,
            pinned: false,
        });
        pane.extra_tabs.push(tab);
        pane.active_tab = 99; // Out of range -> must clamp to 0
        cfg.panes.push(pane);

        ConfigStore::export_backup(&cfg, &backup_file).expect("export backup");
        let restored = ConfigStore::import_backup(&backup_file).expect("import backup");

        assert!(restored.appearance.chameleon_idle_fade);
        assert!(!restored.appearance.show_page_bar);
        assert_eq!(restored.panes.len(), 1);
        let rp = &restored.panes[0];
        assert_eq!(rp.custom_opacity, Some(0.45));
        assert!(rp.auto_hide_titlebar);
        assert_eq!(rp.active_tab, 0);
        assert_eq!(rp.extra_tabs.len(), 1);
        assert_eq!(rp.extra_tabs[0].title, "PDFs");
        assert_eq!(rp.extra_tabs[0].items.len(), 1);
        assert_eq!(rp.extra_tabs[0].items[0].display_name, "Invoice");

        let _ = fs::remove_dir_all(&dir);
    }
}
