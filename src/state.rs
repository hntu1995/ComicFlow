use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::library::natural_cmp;

pub const MIN_ZOOM: f32 = 0.20;
pub const MAX_ZOOM: f32 = 4.00;
pub const DEFAULT_FIT_WIDTH_ZOOM: f32 = 0.75;
pub const MAX_RECENT_FOLDERS: usize = 10;
pub const MIN_AUTO_SCROLL_SPEED: f32 = 20.0;
pub const MAX_AUTO_SCROLL_SPEED: f32 = 1200.0;
pub const DEFAULT_AUTO_SCROLL_SPEED: f32 = 140.0;
pub const MIN_EBOOK_FONT_SIZE: f32 = 12.0;
pub const MAX_EBOOK_FONT_SIZE: f32 = 40.0;
pub const DEFAULT_EBOOK_FONT_SIZE: f32 = 19.0;
pub const DEFAULT_EBOOK_LINE_HEIGHT: f32 = 1.65;
pub const DEFAULT_EBOOK_COLUMN_WIDTH: f32 = 760.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MediaKind {
    #[default]
    ComicFolder,
    EbookFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryFilterKind {
    #[default]
    All,
    Comics,
    Ebooks,
}

impl LibraryFilterKind {
    pub fn label(self) -> &'static str {
        match self {
            LibraryFilterKind::All => "All",
            LibraryFilterKind::Comics => "Comics",
            LibraryFilterKind::Ebooks => "Ebooks",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ReadingMode {
    #[default]
    ContinuousScroll,
    SinglePage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ZoomMode {
    #[default]
    FitWidth,
    FitHeight,
    FitPage,
    Original,
}

impl ZoomMode {
    pub fn short_label(self) -> &'static str {
        match self {
            ZoomMode::FitWidth => "Fit W",
            ZoomMode::FitHeight => "Fit H",
            ZoomMode::FitPage => "Fit Page",
            ZoomMode::Original => "100%",
        }
    }

    pub fn default_zoom(self) -> f32 {
        match self {
            ZoomMode::FitWidth => DEFAULT_FIT_WIDTH_ZOOM,
            ZoomMode::FitHeight | ZoomMode::FitPage | ZoomMode::Original => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ReaderTheme {
    #[default]
    Charcoal,
    OledBlack,
    Sepia,
}

impl ReaderTheme {
    pub fn label(self) -> &'static str {
        match self {
            ReaderTheme::Charcoal => "Dark",
            ReaderTheme::OledBlack => "OLED",
            ReaderTheme::Sepia => "Sepia",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LibrarySort {
    #[default]
    LastRead,
    Title,
    MostChapters,
}

impl LibrarySort {
    pub fn label(self) -> &'static str {
        match self {
            LibrarySort::LastRead => "Last Read",
            LibrarySort::Title => "A–Z",
            LibrarySort::MostChapters => "Chapters",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub root_path: PathBuf,
    pub title: String,
    pub cover_path: Option<PathBuf>,
    pub chapter_count: usize,
    pub page_count: usize,
    pub added_unix: u64,
    pub last_opened_unix: u64,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default)]
    pub format_badge: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesProgress {
    pub chapter_name: String,
    pub page_in_chapter: usize,
    pub intra_page_offset: f32,
    pub last_opened_unix: u64,
    #[serde(default)]
    pub global_page: usize,
    #[serde(default)]
    pub chapter_page_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub last_folder: Option<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    pub reading_mode: ReadingMode,
    pub zoom_mode: ZoomMode,
    pub zoom: f32,
    pub page_gap: f32,
    pub scroll_speed: f32,
    pub auto_scroll_speed: f32,
    pub theme: ReaderTheme,
    pub sidebar_open: bool,
    pub show_chapter_banners: bool,
    pub series_progress: HashMap<String, SeriesProgress>,
    pub library_entries: Vec<LibraryEntry>,
    pub library_sort: LibrarySort,
    pub library_initialized: bool,
    pub ebook_font_size: f32,
    pub ebook_line_height: f32,
    pub ebook_column_width: f32,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            last_folder: None,
            recent_folders: Vec::new(),
            reading_mode: ReadingMode::ContinuousScroll,
            zoom_mode: ZoomMode::FitWidth,
            zoom: DEFAULT_FIT_WIDTH_ZOOM,
            page_gap: 8.0,
            scroll_speed: 1.0,
            auto_scroll_speed: DEFAULT_AUTO_SCROLL_SPEED,
            theme: ReaderTheme::Charcoal,
            sidebar_open: true,
            show_chapter_banners: true,
            series_progress: HashMap::new(),
            library_entries: Vec::new(),
            library_sort: LibrarySort::LastRead,
            library_initialized: false,
            ebook_font_size: DEFAULT_EBOOK_FONT_SIZE,
            ebook_line_height: DEFAULT_EBOOK_LINE_HEIGHT,
            ebook_column_width: DEFAULT_EBOOK_COLUMN_WIDTH,
        }
    }
}

pub fn normalize_series_key(path: &Path) -> String {
    let cleaned = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = cleaned.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn default_state_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ComicFlow").join("state.json")
}

impl AppState {
    pub fn load() -> Self {
        Self::load_from(&default_state_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let mut state: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        state.clamp_fields();
        state
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&default_state_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create '{}': {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize state: {e}"))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json.as_bytes())
            .map_err(|e| format!("Failed to write '{}': {e}", tmp_path.display()))?;
        if let Err(_rename_err) = fs::rename(&tmp_path, path) {
            fs::write(path, json.as_bytes())
                .map_err(|e| format!("Failed to save '{}': {e}", path.display()))?;
            let _ = fs::remove_file(&tmp_path);
        }
        Ok(())
    }

    pub fn clamp_fields(&mut self) {
        if !self.zoom.is_finite() {
            self.zoom = self.zoom_mode.default_zoom();
        }
        self.zoom = self.zoom.clamp(MIN_ZOOM, MAX_ZOOM);

        if !self.page_gap.is_finite() {
            self.page_gap = 8.0;
        }
        self.page_gap = self.page_gap.clamp(0.0, 64.0);

        if !self.scroll_speed.is_finite() {
            self.scroll_speed = 1.0;
        }
        self.scroll_speed = self.scroll_speed.clamp(0.3, 3.0);

        if !self.auto_scroll_speed.is_finite() {
            self.auto_scroll_speed = DEFAULT_AUTO_SCROLL_SPEED;
        }
        self.auto_scroll_speed = self
            .auto_scroll_speed
            .clamp(MIN_AUTO_SCROLL_SPEED, MAX_AUTO_SCROLL_SPEED);

        if !self.ebook_font_size.is_finite() {
            self.ebook_font_size = DEFAULT_EBOOK_FONT_SIZE;
        }
        self.ebook_font_size = self
            .ebook_font_size
            .clamp(MIN_EBOOK_FONT_SIZE, MAX_EBOOK_FONT_SIZE);

        if !self.ebook_line_height.is_finite() {
            self.ebook_line_height = DEFAULT_EBOOK_LINE_HEIGHT;
        }
        self.ebook_line_height = self.ebook_line_height.clamp(1.2, 2.4);

        if !self.ebook_column_width.is_finite() {
            self.ebook_column_width = DEFAULT_EBOOK_COLUMN_WIDTH;
        }
        self.ebook_column_width = self.ebook_column_width.clamp(460.0, 1300.0);
    }

    pub fn record_recent_folder(&mut self, folder: &Path) {
        let key = normalize_series_key(folder);
        self.recent_folders
            .retain(|existing| normalize_series_key(existing) != key);
        self.recent_folders.insert(0, folder.to_path_buf());
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
        self.last_folder = Some(folder.to_path_buf());
    }

    pub fn get_progress(&self, root: &Path) -> Option<&SeriesProgress> {
        let key = normalize_series_key(root);
        self.series_progress.get(&key)
    }

    pub fn set_progress(&mut self, root: &Path, progress: SeriesProgress) {
        let key = normalize_series_key(root);
        self.series_progress.insert(key, progress);
    }

    pub fn upsert_library_entry(&mut self, mut entry: LibraryEntry) {
        let key = normalize_series_key(&entry.root_path);
        if let Some(existing) = self
            .library_entries
            .iter_mut()
            .find(|e| normalize_series_key(&e.root_path) == key)
        {
            entry.added_unix = existing.added_unix.min(entry.added_unix.max(1));
            if entry.added_unix == 0 {
                entry.added_unix = existing.added_unix;
            }
            if entry.last_opened_unix == 0 {
                entry.last_opened_unix = existing.last_opened_unix;
            } else {
                entry.last_opened_unix = entry.last_opened_unix.max(existing.last_opened_unix);
            }
            *existing = entry;
        } else {
            if entry.added_unix == 0 {
                entry.added_unix = current_unix_secs();
            }
            self.library_entries.push(entry);
        }
    }

    pub fn remove_library_entry(&mut self, root: &Path) {
        let key = normalize_series_key(root);
        self.library_entries
            .retain(|e| normalize_series_key(&e.root_path) != key);
        self.recent_folders
            .retain(|p| normalize_series_key(p) != key);
    }

    pub fn sorted_library_entries(&self, filter: &str) -> Vec<&LibraryEntry> {
        self.sorted_library_entries_filtered(filter, LibraryFilterKind::All)
    }

    pub fn sorted_library_entries_filtered(
        &self,
        filter: &str,
        kind_filter: LibraryFilterKind,
    ) -> Vec<&LibraryEntry> {
        let filter_lower = filter.trim().to_lowercase();
        let mut items: Vec<&LibraryEntry> = self
            .library_entries
            .iter()
            .filter(|e| match kind_filter {
                LibraryFilterKind::All => true,
                LibraryFilterKind::Comics => e.kind == MediaKind::ComicFolder,
                LibraryFilterKind::Ebooks => e.kind == MediaKind::EbookFile,
            })
            .filter(|e| {
                filter_lower.is_empty()
                    || e.title.to_lowercase().contains(&filter_lower)
                    || e.author
                        .as_deref()
                        .map(|a| a.to_lowercase().contains(&filter_lower))
                        .unwrap_or(false)
            })
            .collect();

        match self.library_sort {
            LibrarySort::LastRead => items.sort_by(|a, b| {
                b.last_opened_unix
                    .cmp(&a.last_opened_unix)
                    .then_with(|| b.added_unix.cmp(&a.added_unix))
                    .then_with(|| natural_cmp(&a.title, &b.title))
            }),
            LibrarySort::Title => items.sort_by(|a, b| natural_cmp(&a.title, &b.title)),
            LibrarySort::MostChapters => items.sort_by(|a, b| {
                b.chapter_count
                    .cmp(&a.chapter_count)
                    .then_with(|| natural_cmp(&a.title, &b.title))
            }),
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn json_roundtrip_preserves_zoom_and_progress() {
        let tmp = TempDir::new().unwrap();
        let state_file = tmp.path().join("ComicFlow").join("state.json");

        let mut state = AppState::default();
        state.reading_mode = ReadingMode::SinglePage;
        state.zoom_mode = ZoomMode::FitHeight;
        state.zoom = 1.35;
        state.page_gap = 16.0;
        state.scroll_speed = 1.6;
        state.auto_scroll_speed = 240.0;
        state.theme = ReaderTheme::Sepia;
        state.sidebar_open = false;
        state.show_chapter_banners = false;

        let comic_dir = tmp.path().join("Sample Series");
        state.record_recent_folder(&comic_dir);
        state.set_progress(
            &comic_dir,
            SeriesProgress {
                chapter_name: "Chương 10.2".to_string(),
                page_in_chapter: 14,
                intra_page_offset: 0.42,
                last_opened_unix: 1_700_000_000,
                global_page: 210,
                chapter_page_count: 26,
            },
        );
        state.upsert_library_entry(LibraryEntry {
            root_path: comic_dir.clone(),
            title: "Sample Series".to_string(),
            cover_path: Some(comic_dir.join("Chương 0").join("000.jpg")),
            chapter_count: 398,
            page_count: 10450,
            added_unix: 1_699_000_000,
            last_opened_unix: 1_700_000_000,
            kind: MediaKind::ComicFolder,
            format_badge: None,
            author: None,
        });
        state.ebook_font_size = 22.0;
        state.ebook_line_height = 1.8;
        state.ebook_column_width = 820.0;
        state.library_sort = LibrarySort::MostChapters;
        state.library_initialized = true;

        state.save_to(&state_file).unwrap();
        let loaded = AppState::load_from(&state_file);

        assert_eq!(loaded.reading_mode, ReadingMode::SinglePage);
        assert_eq!(loaded.zoom_mode, ZoomMode::FitHeight);
        assert!((loaded.zoom - 1.35).abs() < 1e-6);
        assert!((loaded.page_gap - 16.0).abs() < 1e-6);
        assert!((loaded.scroll_speed - 1.6).abs() < 1e-6);
        assert!((loaded.auto_scroll_speed - 240.0).abs() < 1e-6);
        assert_eq!(loaded.theme, ReaderTheme::Sepia);
        assert!(!loaded.sidebar_open);
        assert!(!loaded.show_chapter_banners);
        assert_eq!(loaded.recent_folders.len(), 1);
        let prog = loaded.get_progress(&comic_dir).unwrap();
        assert_eq!(prog.chapter_name, "Chương 10.2");
        assert_eq!(prog.page_in_chapter, 14);
        assert!((prog.intra_page_offset - 0.42).abs() < 1e-6);
        assert_eq!(prog.global_page, 210);
        assert_eq!(prog.chapter_page_count, 26);
        assert_eq!(loaded.library_entries.len(), 1);
        assert_eq!(loaded.library_entries[0].chapter_count, 398);
        assert_eq!(loaded.library_sort, LibrarySort::MostChapters);
        assert!(loaded.library_initialized);
        assert!((loaded.ebook_font_size - 22.0).abs() < 1e-6);
        assert!((loaded.ebook_line_height - 1.8).abs() < 1e-6);
        assert!((loaded.ebook_column_width - 820.0).abs() < 1e-6);
    }

    #[test]
    fn library_upsert_sort_and_remove_work_cleanly() {
        let tmp = TempDir::new().unwrap();
        let mut state = AppState::default();
        let p1 = tmp.path().join("Series Zebra");
        let p2 = tmp.path().join("Series Alpha");

        state.upsert_library_entry(LibraryEntry {
            root_path: p1.clone(),
            title: "Series Zebra".to_string(),
            cover_path: None,
            chapter_count: 398,
            page_count: 10450,
            added_unix: 100,
            last_opened_unix: 200,
            kind: MediaKind::ComicFolder,
            format_badge: None,
            author: None,
        });
        state.upsert_library_entry(LibraryEntry {
            root_path: p2.clone(),
            title: "Series Alpha".to_string(),
            cover_path: None,
            chapter_count: 12,
            page_count: 12,
            added_unix: 150,
            last_opened_unix: 500,
            kind: MediaKind::EbookFile,
            format_badge: Some("EPUB".to_string()),
            author: Some("Author A".to_string()),
        });

        // Re-upsert p1 with newer open timestamp should keep original added_unix=100
        state.upsert_library_entry(LibraryEntry {
            root_path: p1.clone(),
            title: "Series Zebra".to_string(),
            cover_path: Some(p1.join("000.jpg")),
            chapter_count: 399,
            page_count: 10470,
            added_unix: 999,
            last_opened_unix: 800,
            kind: MediaKind::ComicFolder,
            format_badge: None,
            author: None,
        });
        assert_eq!(state.library_entries.len(), 2);
        assert_eq!(state.library_entries[0].added_unix, 100);
        assert_eq!(state.library_entries[0].chapter_count, 399);

        // Kind filter
        assert_eq!(
            state
                .sorted_library_entries_filtered("", LibraryFilterKind::Ebooks)
                .len(),
            1
        );
        assert_eq!(
            state
                .sorted_library_entries_filtered("", LibraryFilterKind::Comics)
                .len(),
            1
        );

        // LastRead: p1 (800) before p2 (500)
        state.library_sort = LibrarySort::LastRead;
        let by_recent = state.sorted_library_entries("");
        assert_eq!(by_recent[0].title, "Series Zebra");

        // Title: Alpha before Zebra
        state.library_sort = LibrarySort::Title;
        let by_title = state.sorted_library_entries("");
        assert_eq!(by_title[0].title, "Series Alpha");

        // Filter
        let filtered = state.sorted_library_entries("alpha");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title, "Series Alpha");

        // Remove p2
        state.remove_library_entry(&p2);
        assert_eq!(state.library_entries.len(), 1);
        assert_eq!(state.library_entries[0].title, "Series Zebra");
    }

    #[test]
    fn missing_or_corrupt_state_returns_defaults() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("missing.json");
        let default_state = AppState::load_from(&missing);
        assert_eq!(default_state.zoom_mode, ZoomMode::FitWidth);
        assert!((default_state.zoom - 0.75).abs() < 1e-6);

        let corrupt = tmp.path().join("corrupt.json");
        fs::write(&corrupt, b"{not valid json").unwrap();
        let fallback = AppState::load_from(&corrupt);
        assert_eq!(fallback.reading_mode, ReadingMode::ContinuousScroll);
        assert!((fallback.auto_scroll_speed - DEFAULT_AUTO_SCROLL_SPEED).abs() < 1e-6);

        let legacy = tmp.path().join("legacy.json");
        fs::write(&legacy, r#"{"zoom": 1.1}"#).unwrap();
        let legacy_loaded = AppState::load_from(&legacy);
        assert!((legacy_loaded.zoom - 1.1).abs() < 1e-6);
        assert!((legacy_loaded.auto_scroll_speed - DEFAULT_AUTO_SCROLL_SPEED).abs() < 1e-6);
    }
}
