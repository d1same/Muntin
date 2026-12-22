use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

pub const CONFIG_SCHEMA_VERSION: u32 = 3;
pub const MIN_PANE_WIDTH: i32 = 172;
pub const MIN_PANE_HEIGHT: i32 = 112;
pub const DESKTOP_PIN_WIDTH: i32 = 96;
pub const DESKTOP_PIN_HEIGHT: i32 = 98;
pub const MAX_PANE_WIDTH: i32 = 2400;
pub const MAX_PANE_HEIGHT: i32 = 1600;
pub const HEADER_HEIGHT_DIP: f32 = 38.0;
pub const TAB_STRIP_HEIGHT_DIP: f32 = 28.0;
pub const MAX_TABS_PER_PANE: usize = 8;
pub const SNAP_GRID_PX: i32 = 12;
pub const NEW_ITEMS_PANE_TITLE: &str = "New Items";
pub const RECYCLE_BIN_VIRTUAL_PATH: &str = "shell:RecycleBinFolder";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    ObsidianGlass,
    FrostLight,
    MicaAdaptive,
    PaperMatte,
}

impl ThemePreset {
    pub const ALL: [Self; 4] = [
        Self::ObsidianGlass,
        Self::FrostLight,
        Self::MicaAdaptive,
        Self::PaperMatte,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ObsidianGlass => "Obsidian Glass",
            Self::FrostLight => "Frost Light",
            Self::MicaAdaptive => "Mica Adaptive",
            Self::PaperMatte => "Paper Matte",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentTint {
    Slate,
    #[default]
    Glacier,
    Amber,
    Sage,
    Rose,
    Indigo,
}

impl AccentTint {
    pub const ALL: [Self; 6] = [
        Self::Slate,
        Self::Glacier,
        Self::Amber,
        Self::Sage,
        Self::Rose,
        Self::Indigo,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Slate => "Slate",
            Self::Glacier => "Glacier",
            Self::Amber => "Amber",
            Self::Sage => "Sage",
            Self::Rose => "Rose",
            Self::Indigo => "Indigo",
        }
    }

    pub fn rgb(self) -> (f32, f32, f32) {
        match self {
            Self::Slate => (0.58, 0.64, 0.72),
            Self::Glacier => (0.37, 0.65, 0.98),
            Self::Amber => (0.93, 0.68, 0.34),
            Self::Sage => (0.38, 0.76, 0.58),
            Self::Rose => (0.89, 0.45, 0.56),
            Self::Indigo => (0.53, 0.54, 0.95),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconSizePreset {
    Compact,
    #[default]
    Standard,
    Large,
}

impl IconSizePreset {
    pub fn icon_dip(self) -> f32 {
        match self {
            Self::Compact => 32.0,
            Self::Standard => 40.0,
            Self::Large => 48.0,
        }
    }

    pub fn cell_width_dip(self) -> f32 {
        match self {
            Self::Compact => 74.0,
            Self::Standard => 84.0,
            Self::Large => 96.0,
        }
    }

    pub fn cell_height_dip(self) -> f32 {
        match self {
            Self::Compact => 76.0,
            Self::Standard => 88.0,
            Self::Large => 100.0,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Compact => "Compact (32px)",
            Self::Standard => "Standard (40px)",
            Self::Large => "Large (48px)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneKind {
    /// Non-destructive virtual group referencing Desktop or arbitrary file paths.
    VirtualGroup,
    /// Live mirror of a real directory on disk.
    FolderPortal,
    /// Frameless standalone item manually placed onto the desktop via right-click.
    DesktopPin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Manual,
    NameAsc,
    #[default]
    KindThenName,
    ByExtension,
    DateModifiedDesc,
}

/// Curated 1-click format filter presets for Panes and Folder Portals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatPreset {
    All,
    FoldersOnly,
    Apps,
    PdfsOnly,
    Documents,
    Images,
    Media,
    ArchivesAndInstallers,
    Code,
}

impl FormatPreset {
    pub const ALL: [Self; 9] = [
        Self::All,
        Self::FoldersOnly,
        Self::Apps,
        Self::PdfsOnly,
        Self::Documents,
        Self::Images,
        Self::Media,
        Self::ArchivesAndInstallers,
        Self::Code,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::All => "All Files & Folders",
            Self::FoldersOnly => "Folders Only",
            Self::Apps => "Apps & Shortcuts (.lnk, .exe)",
            Self::PdfsOnly => "PDFs Only (.pdf)",
            Self::Documents => "Documents (.pdf, .docx, .xlsx, .txt)",
            Self::Images => "Images & Design (.png, .jpg, .webp, .svg)",
            Self::Media => "Video & Audio (.mp4, .mov, .mp3)",
            Self::ArchivesAndInstallers => "Archives & Installers (.zip, .7z, .msi)",
            Self::Code => "Code & Config (.rs, .ts, .py, .json)",
        }
    }

    pub fn default_pane_title(self) -> &'static str {
        match self {
            Self::All => "Pane",
            Self::FoldersOnly => "Folders",
            Self::Apps => "Apps",
            Self::PdfsOnly => "PDFs",
            Self::Documents => "Documents",
            Self::Images => "Images",
            Self::Media => "Media",
            Self::ArchivesAndInstallers => "Archives",
            Self::Code => "Code",
        }
    }

    pub fn default_accent(self) -> AccentTint {
        match self {
            Self::All => AccentTint::Slate,
            Self::FoldersOnly => AccentTint::Amber,
            Self::Apps => AccentTint::Glacier,
            Self::PdfsOnly => AccentTint::Rose,
            Self::Documents => AccentTint::Sage,
            Self::Images => AccentTint::Indigo,
            Self::Media => AccentTint::Rose,
            Self::ArchivesAndInstallers => AccentTint::Amber,
            Self::Code => AccentTint::Glacier,
        }
    }

    pub fn to_filter(self, auto_collect: bool) -> PaneFilter {
        let exts = |list: &[&str]| -> Vec<String> { list.iter().map(|s| (*s).to_string()).collect() };
        match self {
            Self::All => PaneFilter::default(),
            Self::FoldersOnly => PaneFilter {
                extensions: Vec::new(),
                include_folders: true,
                include_files: false,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::Apps => PaneFilter {
                extensions: exts(&["lnk", "url", "exe", "appref-ms", "bat", "cmd"]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::PdfsOnly => PaneFilter {
                extensions: exts(&["pdf"]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::Documents => PaneFilter {
                extensions: exts(&[
                    "pdf", "doc", "docx", "txt", "md", "rtf", "xls", "xlsx", "ppt", "pptx", "csv",
                    "odt",
                ]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::Images => PaneFilter {
                extensions: exts(&[
                    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "psd", "fig", "ai",
                    "heic", "tif", "tiff",
                ]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::Media => PaneFilter {
                extensions: exts(&[
                    "mp4", "mov", "mkv", "avi", "webm", "wmv", "mp3", "wav", "flac", "m4a", "ogg",
                ]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::ArchivesAndInstallers => PaneFilter {
                extensions: exts(&["zip", "7z", "rar", "tar", "gz", "iso", "msi", "msix", "exe"]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
            Self::Code => PaneFilter {
                extensions: exts(&[
                    "rs", "py", "ts", "tsx", "js", "jsx", "json", "toml", "yaml", "yml", "html",
                    "css", "sql", "ps1", "sh", "c", "cpp", "h", "cs", "go", "java",
                ]),
                include_folders: false,
                include_files: true,
                name_contains: String::new(),
                auto_collect_desktop: auto_collect,
            },
        }
    }
}

/// Per-Pane format & keyword filter + optional automatic Desktop collection rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneFilter {
    /// Lowercase file extensions without leading dot (e.g. `["pdf"]` or `["png", "jpg"]`).
    /// Empty means "any file extension" when `include_files == true`.
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default = "default_true")]
    pub include_folders: bool,
    #[serde(default = "default_true")]
    pub include_files: bool,
    /// Optional case-insensitive filename substring match (e.g. `"invoice"` or `"screenshot"`).
    #[serde(default)]
    pub name_contains: String,
    /// When true on a VirtualGroup Pane, matching Desktop items automatically route into this Pane.
    #[serde(default)]
    pub auto_collect_desktop: bool,
}

impl Default for PaneFilter {
    fn default() -> Self {
        Self {
            extensions: Vec::new(),
            include_folders: true,
            include_files: true,
            name_contains: String::new(),
            auto_collect_desktop: false,
        }
    }
}

impl PaneFilter {
    pub fn is_active(&self) -> bool {
        !self.extensions.is_empty()
            || !self.include_folders
            || !self.include_files
            || !self.name_contains.trim().is_empty()
    }

    pub fn parse_extensions_csv(raw: &str) -> Vec<String> {
        let mut out = Vec::new();
        for tok in raw.split([',', ';', ' ', '\t', '|']) {
            let cleaned: String = tok
                .trim()
                .trim_start_matches('*')
                .trim_start_matches('.')
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(16)
                .collect::<String>()
                .to_ascii_lowercase();
            if !cleaned.is_empty() && !out.contains(&cleaned) && out.len() < 32 {
                out.push(cleaned);
            }
        }
        out
    }

    pub fn format_extensions_csv(&self) -> String {
        self.extensions.join(", ")
    }

    pub fn matches_item(&self, item: &PaneItem) -> bool {
        if !self.is_active() {
            return true;
        }
        if item.is_recycle_bin() {
            return false;
        }
        let kw = self.name_contains.trim();
        if !kw.is_empty()
            && !item
                .display_name
                .to_ascii_lowercase()
                .contains(&kw.to_ascii_lowercase())
        {
            return false;
        }
        if item.is_dir {
            return self.include_folders;
        }
        if !self.include_files {
            return false;
        }
        if self.extensions.is_empty() {
            return true;
        }
        let ext = std::path::Path::new(&item.path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        self.extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext))
    }

    /// Higher score wins when multiple Smart Panes match a Desktop item (e.g. `.pdf` beats broad Docs).
    pub fn specificity(&self) -> u32 {
        if !self.is_active() {
            return 0;
        }
        let mut score = 0u32;
        if !self.name_contains.trim().is_empty() {
            score += 100;
        }
        if !self.extensions.is_empty() {
            score += 60u32.saturating_sub(self.extensions.len().min(45) as u32);
        } else if self.include_folders && !self.include_files {
            score += 25;
        } else if !self.include_folders && self.include_files {
            score += 10;
        }
        score
    }

    pub fn badge_label(&self) -> Option<String> {
        if !self.is_active() {
            return None;
        }
        if self.include_folders && !self.include_files && self.name_contains.trim().is_empty() {
            return Some("FOLDERS".to_string());
        }
        if self.extensions.len() == 1 && self.name_contains.trim().is_empty() {
            return Some(format!(".{}", self.extensions[0].to_ascii_uppercase()));
        }
        if self.extensions.len() == 2 && self.name_contains.trim().is_empty() {
            return Some(format!(
                "{}/{}",
                self.extensions[0].to_ascii_uppercase(),
                self.extensions[1].to_ascii_uppercase()
            ));
        }
        if !self.extensions.is_empty() {
            for preset in [
                FormatPreset::Apps,
                FormatPreset::Documents,
                FormatPreset::Images,
                FormatPreset::Media,
                FormatPreset::ArchivesAndInstallers,
                FormatPreset::Code,
            ] {
                if self.extensions == preset.to_filter(false).extensions {
                    return Some(preset.default_pane_title().to_ascii_uppercase());
                }
            }
            return Some(format!("{} EXT", self.extensions.len()));
        }
        let kw = self.name_contains.trim();
        if !kw.is_empty() {
            let short: String = kw.chars().take(8).collect();
            return Some(format!("~{short}"));
        }
        Some("FILES".to_string())
    }

    pub fn summary_text(&self) -> String {
        if !self.is_active() {
            return "All files & folders".to_string();
        }
        let mut parts = Vec::new();
        if self.include_folders && !self.include_files {
            parts.push("Folders only".to_string());
        } else if !self.extensions.is_empty() {
            let preview: Vec<String> = self
                .extensions
                .iter()
                .take(4)
                .map(|e| format!(".{e}"))
                .collect();
            let mut s = preview.join(", ");
            if self.extensions.len() > 4 {
                s.push_str(&format!(" +{}", self.extensions.len() - 4));
            }
            if self.include_folders {
                s.push_str(" + Folders");
            }
            parts.push(s);
        } else if self.include_files && !self.include_folders {
            parts.push("Files only".to_string());
        }
        let kw = self.name_contains.trim();
        if !kw.is_empty() {
            parts.push(format!("name contains \"{kw}\""));
        }
        if self.auto_collect_desktop {
            parts.push("Auto-Collect".to_string());
        }
        parts.join("  •  ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneItem {
    pub display_name: String,
    pub path: String,
    pub is_dir: bool,
    #[serde(default)]
    pub pinned: bool,
}

impl PaneItem {
    pub fn recycle_bin() -> Self {
        Self {
            display_name: "Recycle Bin".to_string(),
            path: RECYCLE_BIN_VIRTUAL_PATH.to_string(),
            is_dir: true,
            pinned: true,
        }
    }

    pub fn is_recycle_bin(&self) -> bool {
        self.path == RECYCLE_BIN_VIRTUAL_PATH
    }
}

/// Secondary tab hosted inside a Tabbed Pane (shares the parent Pane's single HWND & GPU surface).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneTab {
    pub id: String,
    pub title: String,
    pub kind: PaneKind,
    #[serde(default)]
    pub portal_path: Option<String>,
    #[serde(default)]
    pub items: Vec<PaneItem>,
    #[serde(default)]
    pub sort_order: SortOrder,
    #[serde(default)]
    pub filter: PaneFilter,
}

impl PaneTab {
    pub fn new_virtual(title: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            kind: PaneKind::VirtualGroup,
            portal_path: None,
            items: Vec::new(),
            sort_order: SortOrder::KindThenName,
            filter: PaneFilter::default(),
        }
    }

    pub fn new_portal(title: impl Into<String>, portal_path: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            kind: PaneKind::FolderPortal,
            portal_path: Some(portal_path),
            items: Vec::new(),
            sort_order: SortOrder::KindThenName,
            filter: PaneFilter::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneModel {
    pub id: String,
    pub title: String,
    pub kind: PaneKind,
    /// Only populated when `kind == PaneKind::FolderPortal`.
    #[serde(default)]
    pub portal_path: Option<String>,
    /// Virtual group item paths (and cached runtime entries for Folder Portals).
    #[serde(default)]
    pub items: Vec<PaneItem>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub page: usize,
    #[serde(default)]
    pub rolled_up: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub accent: AccentTint,
    #[serde(default)]
    pub sort_order: SortOrder,
    /// Optional per-Pane format/folder/keyword filter & Smart Auto-Collect rule.
    #[serde(default)]
    pub filter: PaneFilter,
    /// Optional per-Pane glass opacity override (`None` uses global `AppearanceSettings.opacity`).
    #[serde(default)]
    pub custom_opacity: Option<f32>,
    /// When true, header bar hides cleanly until the cursor hovers over the Pane.
    #[serde(default)]
    pub auto_hide_titlebar: bool,
    /// Additional tabs inside this Pane (`active_tab == 0` is the primary Pane; `1..` indexes `extra_tabs`).
    #[serde(default)]
    pub extra_tabs: Vec<PaneTab>,
    #[serde(default)]
    pub active_tab: usize,
}

impl PaneModel {
    pub fn new_virtual(title: impl Into<String>, x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            kind: PaneKind::VirtualGroup,
            portal_path: None,
            items: Vec::new(),
            x,
            y,
            width: width.clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH),
            height: height.clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT),
            page: 0,
            rolled_up: false,
            locked: false,
            accent: AccentTint::Glacier,
            sort_order: SortOrder::KindThenName,
            filter: PaneFilter::default(),
            custom_opacity: None,
            auto_hide_titlebar: false,
            extra_tabs: Vec::new(),
            active_tab: 0,
        }
    }

    pub fn new_portal(
        title: impl Into<String>,
        portal_path: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            kind: PaneKind::FolderPortal,
            portal_path: Some(portal_path),
            items: Vec::new(),
            x,
            y,
            width: width.clamp(MIN_PANE_WIDTH, MAX_PANE_WIDTH),
            height: height.clamp(MIN_PANE_HEIGHT, MAX_PANE_HEIGHT),
            page: 0,
            rolled_up: false,
            locked: false,
            accent: AccentTint::Amber,
            sort_order: SortOrder::KindThenName,
            filter: PaneFilter::default(),
            custom_opacity: None,
            auto_hide_titlebar: false,
            extra_tabs: Vec::new(),
            active_tab: 0,
        }
    }

    pub fn new_desktop_pin(item: PaneItem, x: i32, y: i32) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: item.display_name.clone(),
            kind: PaneKind::DesktopPin,
            portal_path: None,
            items: vec![item],
            x,
            y,
            width: DESKTOP_PIN_WIDTH,
            height: DESKTOP_PIN_HEIGHT,
            page: 0,
            rolled_up: false,
            locked: false,
            accent: AccentTint::Slate,
            sort_order: SortOrder::Manual,
            filter: PaneFilter::default(),
            custom_opacity: None,
            auto_hide_titlebar: false,
            extra_tabs: Vec::new(),
            active_tab: 0,
        }
    }

    #[inline]
    pub fn has_tabs(&self) -> bool {
        !self.extra_tabs.is_empty() && self.kind != PaneKind::DesktopPin
    }

    #[inline]
    pub fn tab_count(&self) -> usize {
        if self.kind == PaneKind::DesktopPin {
            1
        } else {
            1 + self.extra_tabs.len()
        }
    }

    pub fn tab_title(&self, idx: usize) -> &str {
        if idx == 0 {
            &self.title
        } else {
            self.extra_tabs
                .get(idx - 1)
                .map(|t| t.title.as_str())
                .unwrap_or(&self.title)
        }
    }

    pub fn active_title(&self) -> &str {
        self.tab_title(self.active_tab)
    }

    pub fn set_active_title(&mut self, title: String) {
        if self.active_tab == 0 {
            self.title = title;
        } else if let Some(tab) = self.extra_tabs.get_mut(self.active_tab - 1) {
            tab.title = title;
        }
    }

    pub fn active_kind(&self) -> PaneKind {
        if self.active_tab == 0 {
            self.kind
        } else {
            self.extra_tabs
                .get(self.active_tab - 1)
                .map(|t| t.kind)
                .unwrap_or(self.kind)
        }
    }

    pub fn active_portal_path(&self) -> Option<&str> {
        if self.active_tab == 0 {
            self.portal_path.as_deref()
        } else {
            self.extra_tabs
                .get(self.active_tab - 1)
                .and_then(|t| t.portal_path.as_deref())
        }
    }

    pub fn active_items(&self) -> &[PaneItem] {
        if self.active_tab == 0 {
            &self.items
        } else {
            self.extra_tabs
                .get(self.active_tab - 1)
                .map(|t| t.items.as_slice())
                .unwrap_or(&self.items)
        }
    }

    pub fn active_items_mut(&mut self) -> &mut Vec<PaneItem> {
        if self.active_tab == 0 {
            &mut self.items
        } else if self.active_tab - 1 < self.extra_tabs.len() {
            &mut self.extra_tabs[self.active_tab - 1].items
        } else {
            &mut self.items
        }
    }

    pub fn active_filter(&self) -> &PaneFilter {
        if self.active_tab == 0 {
            &self.filter
        } else {
            self.extra_tabs
                .get(self.active_tab - 1)
                .map(|t| &t.filter)
                .unwrap_or(&self.filter)
        }
    }

    pub fn active_filter_mut(&mut self) -> &mut PaneFilter {
        if self.active_tab == 0 {
            &mut self.filter
        } else if self.active_tab - 1 < self.extra_tabs.len() {
            &mut self.extra_tabs[self.active_tab - 1].filter
        } else {
            &mut self.filter
        }
    }

    pub fn active_sort_order(&self) -> SortOrder {
        if self.active_tab == 0 {
            self.sort_order
        } else {
            self.extra_tabs
                .get(self.active_tab - 1)
                .map(|t| t.sort_order)
                .unwrap_or(self.sort_order)
        }
    }

    pub fn set_active_sort_order(&mut self, order: SortOrder) {
        if self.active_tab == 0 {
            self.sort_order = order;
        } else if let Some(tab) = self.extra_tabs.get_mut(self.active_tab - 1) {
            tab.sort_order = order;
        }
    }

    pub fn all_items(&self) -> impl Iterator<Item = &PaneItem> {
        self.items
            .iter()
            .chain(self.extra_tabs.iter().flat_map(|t| t.items.iter()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoSortRule {
    pub id: String,
    pub name: String,
    /// Lowercase extensions without leading dot (e.g. `["lnk", "url", "exe"]`), or `["*folder*"]` for directories.
    pub extensions: Vec<String>,
    pub target_pane_title: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub rolled_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutSnapshot {
    pub name: String,
    pub monitor_signature: String,
    pub created_unix: u64,
    pub bounds: HashMap<String, PaneBounds>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceSettings {
    #[serde(default)]
    pub theme: ThemePreset,
    /// Glass surface tint opacity (0.15 .. 0.92).
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub icon_size: IconSizePreset,
    #[serde(default = "default_true")]
    pub show_item_counts: bool,
    #[serde(default = "default_true")]
    pub smooth_animations: bool,
    #[serde(default = "default_true")]
    pub snap_to_grid: bool,
    #[serde(default = "default_true")]
    pub roll_up_on_hover: bool,
    /// Chameleon Mode: fade Panes to subtle low opacity when not hovered, brighten smoothly on hover.
    #[serde(default)]
    pub chameleon_idle_fade: bool,
    /// Show the compact floating Desktop Page switcher bar at the bottom edge of the desktop.
    #[serde(default = "default_true")]
    pub show_page_bar: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreset::ObsidianGlass,
            opacity: default_opacity(),
            icon_size: IconSizePreset::Standard,
            show_item_counts: true,
            smooth_animations: true,
            snap_to_grid: true,
            roll_up_on_hover: true,
            chameleon_idle_fade: false,
            show_page_bar: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BehaviorSettings {
    /// Hide raw Windows desktop icons by default so nothing clutters the desktop outside Panes.
    #[serde(default = "default_true")]
    pub hide_native_desktop_icons: bool,
    #[serde(default)]
    pub double_click_desktop_quick_hide: bool,
    #[serde(default = "default_true")]
    pub auto_import_desktop: bool,
    #[serde(default = "default_true")]
    pub auto_sort_new_desktop_files: bool,
    /// When true (default), all newly added desktop files and newly installed app shortcuts
    /// automatically route into a dedicated "New Items" Pane (created on the fly if missing).
    #[serde(default = "default_true")]
    pub route_new_to_inbox: bool,
}

impl Default for BehaviorSettings {
    fn default() -> Self {
        Self {
            hide_native_desktop_icons: true,
            double_click_desktop_quick_hide: false,
            auto_import_desktop: true,
            auto_sort_new_desktop_files: true,
            route_new_to_inbox: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_pages")]
    pub pages: Vec<String>,
    #[serde(default)]
    pub active_page: usize,
    #[serde(default)]
    pub panes_hidden: bool,
    #[serde(default)]
    pub appearance: AppearanceSettings,
    #[serde(default)]
    pub behavior: BehaviorSettings,
    #[serde(default)]
    pub panes: Vec<PaneModel>,
    #[serde(default = "default_rules")]
    pub rules: Vec<AutoSortRule>,
    #[serde(default)]
    pub snapshots: Vec<LayoutSnapshot>,
    #[serde(default)]
    pub first_run_completed: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            pages: default_pages(),
            active_page: 0,
            panes_hidden: false,
            appearance: AppearanceSettings::default(),
            behavior: BehaviorSettings::default(),
            panes: Vec::new(),
            rules: default_rules(),
            snapshots: Vec::new(),
            first_run_completed: false,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f32 {
    0.72
}

fn default_schema_version() -> u32 {
    CONFIG_SCHEMA_VERSION
}

fn default_pages() -> Vec<String> {
    vec!["Main".to_string(), "Work".to_string(), "Focus".to_string()]
}

pub fn default_rules() -> Vec<AutoSortRule> {
    vec![
        AutoSortRule {
            id: "rule-apps".to_string(),
            name: "Applications & Shortcuts".to_string(),
            extensions: vec![
                "lnk".into(),
                "url".into(),
                "exe".into(),
                "appref-ms".into(),
                "msi".into(),
            ],
            target_pane_title: "Apps".to_string(),
            enabled: true,
        },
        AutoSortRule {
            id: "rule-folders".to_string(),
            name: "Folders".to_string(),
            extensions: vec!["*folder*".into()],
            target_pane_title: "Folders".to_string(),
            enabled: true,
        },
        AutoSortRule {
            id: "rule-docs".to_string(),
            name: "Documents & Notes".to_string(),
            extensions: vec![
                "pdf".into(),
                "doc".into(),
                "docx".into(),
                "xls".into(),
                "xlsx".into(),
                "ppt".into(),
                "pptx".into(),
                "txt".into(),
                "md".into(),
                "csv".into(),
                "json".into(),
            ],
            target_pane_title: "Documents".to_string(),
            enabled: true,
        },
        AutoSortRule {
            id: "rule-media".to_string(),
            name: "Images & Media".to_string(),
            extensions: vec![
                "png".into(),
                "jpg".into(),
                "jpeg".into(),
                "webp".into(),
                "gif".into(),
                "svg".into(),
                "mp4".into(),
                "mkv".into(),
                "mov".into(),
                "mp3".into(),
                "wav".into(),
                "flac".into(),
            ],
            target_pane_title: "Media".to_string(),
            enabled: true,
        },
    ]
}
