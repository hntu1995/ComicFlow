use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, Context, CornerRadius, FontId, Frame, Key, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Slider, Stroke, StrokeKind, Vec2, ViewportCommand,
};

use crate::ebook::{cache_ebook_cover, is_supported_ebook, EbookDocument, TextBlock};
use crate::library::{discover_comic_folders, discover_ebook_files, Chapter, ComicLibrary};
use crate::loader::{CoverLoader, ImageLoader};
use crate::reader::{compute_page_display_size, ReaderEngine, CHAPTER_BANNER_HEIGHT};
use crate::state::{
    current_unix_secs, normalize_series_key, AppState, LibraryEntry, LibraryFilterKind,
    LibrarySort, MediaKind, ReaderTheme, ReadingMode, SeriesProgress, ZoomMode,
    DEFAULT_EBOOK_FONT_SIZE, MAX_AUTO_SCROLL_SPEED, MAX_EBOOK_FONT_SIZE, MAX_ZOOM,
    MIN_AUTO_SCROLL_SPEED, MIN_EBOOK_FONT_SIZE, MIN_ZOOM,
};
use crate::theme::{apply_dwm_dark_titlebar, apply_theme, configure_fonts, ThemePalette};

const SIDEBAR_WIDTH: f32 = 264.0;
const TOP_BAR_HEIGHT: f32 = 44.0;
const BOTTOM_BAR_HEIGHT: f32 = 40.0;
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_secs(2);
const CHAPTER_TOAST_DURATION: Duration = Duration::from_millis(1600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Library,
    Reader,
}

pub struct ComicFlowApp {
    state: AppState,
    library: Option<ComicLibrary>,
    ebook: Option<EbookDocument>,
    load_error: Option<String>,
    loader: ImageLoader,
    cover_loader: CoverLoader,
    engine: ReaderEngine,
    palette: ThemePalette,
    active_view: ActiveView,
    library_filter: String,
    library_filter_kind: LibraryFilterKind,
    chapter_filter: String,
    scroll_sidebar_to_y: Option<f32>,
    zen_mode: bool,
    is_fullscreen: bool,
    show_settings: bool,
    show_shortcuts: bool,
    chapter_toast: Option<(String, Instant)>,
    last_observed_chapter_idx: Option<usize>,
    last_frame_time: Instant,
    state_dirty_since: Option<Instant>,
    last_saved_progress_key: Option<(usize, usize, i32)>,
    single_wheel_accum: f32,
    pending_zoom_anchor: Option<f64>,
    auto_scroll_active: bool,
    ebook_chapter_idx: usize,
    ebook_scroll_y: f32,
    ebook_max_scroll_y: f32,
    ebook_scroll_dirty: bool,
    ebook_pending_scroll_frac: Option<f32>,
}

impl ComicFlowApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_folder: Option<PathBuf>) -> Self {
        configure_fonts(&cc.egui_ctx);

        let state = AppState::load();
        let palette = apply_theme(&cc.egui_ctx, state.theme);
        apply_dwm_dark_titlebar(cc, palette.dark);

        let mut app = Self {
            state,
            library: None,
            ebook: None,
            load_error: None,
            loader: ImageLoader::new(cc.egui_ctx.clone()),
            cover_loader: CoverLoader::new(cc.egui_ctx.clone()),
            engine: ReaderEngine::default(),
            palette,
            active_view: ActiveView::Library,
            library_filter: String::new(),
            library_filter_kind: LibraryFilterKind::All,
            chapter_filter: String::new(),
            scroll_sidebar_to_y: None,
            zen_mode: false,
            is_fullscreen: false,
            show_settings: false,
            show_shortcuts: false,
            chapter_toast: None,
            last_observed_chapter_idx: None,
            last_frame_time: Instant::now(),
            state_dirty_since: None,
            last_saved_progress_key: None,
            single_wheel_accum: 0.0,
            pending_zoom_anchor: None,
            auto_scroll_active: false,
            ebook_chapter_idx: 0,
            ebook_scroll_y: 0.0,
            ebook_max_scroll_y: 0.0,
            ebook_scroll_dirty: false,
            ebook_pending_scroll_frac: None,
        };

        if !app.state.library_initialized {
            let seeds: Vec<PathBuf> = app
                .state
                .recent_folders
                .iter()
                .filter(|p| p.exists())
                .cloned()
                .collect();
            for seed in seeds {
                if seed.is_file() && is_supported_ebook(&seed) {
                    let _ = app.add_ebook_to_library(seed, false, &cc.egui_ctx);
                } else {
                    let _ = app.add_folder_to_library(seed, false, &cc.egui_ctx);
                }
            }
            app.state.library_initialized = true;
            app.mark_state_dirty();
        }

        let startup_path = initial_folder
            .or_else(|| app.state.last_folder.clone().filter(|p| p.exists()));

        if let Some(target) = startup_path {
            if target.is_file() && is_supported_ebook(&target) {
                app.open_ebook(target, &cc.egui_ctx);
            } else {
                app.open_folder(target, &cc.egui_ctx);
            }
        } else {
            app.active_view = ActiveView::Library;
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Title("Library — ComicFlow".to_string()));
        }

        app
    }

    fn mark_state_dirty(&mut self) {
        if self.state_dirty_since.is_none() {
            self.state_dirty_since = Some(Instant::now());
        }
    }

    fn flush_progress_to_state(&mut self, viewport_h: f64) {
        if let Some(doc) = &self.ebook {
            let ch_count = doc.chapters.len();
            if ch_count == 0 {
                return;
            }
            let ch_idx = self.ebook_chapter_idx.min(ch_count - 1);
            let ch = &doc.chapters[ch_idx];
            let frac = if self.ebook_max_scroll_y > 1.0 {
                (self.ebook_scroll_y / self.ebook_max_scroll_y).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let quantized_frac = (frac * 100.0).round() as i32;
            let key = (ch_idx, ch_count, quantized_frac);
            if self.last_saved_progress_key == Some(key) {
                return;
            }
            self.last_saved_progress_key = Some(key);
            self.state.set_progress(
                &doc.file_path,
                SeriesProgress {
                    chapter_name: ch.title.clone(),
                    page_in_chapter: 0,
                    intra_page_offset: frac,
                    last_opened_unix: current_unix_secs(),
                    global_page: ch_idx,
                    chapter_page_count: ch_count,
                },
            );
            self.mark_state_dirty();
            return;
        }

        let Some(lib) = &self.library else {
            return;
        };
        let total = lib.page_count();
        if total == 0 {
            return;
        }
        let (global_idx, intra_frac) =
            self.engine
                .active_page_index(self.state.reading_mode, total, viewport_h);
        let Some(page) = lib.pages.get(global_idx) else {
            return;
        };
        let Some(ch) = lib.chapters.get(page.chapter_index) else {
            return;
        };
        let quantized_frac = (intra_frac * 100.0).round() as i32;
        let key = (ch.index, page.page_in_chapter, quantized_frac);
        if self.last_saved_progress_key == Some(key) {
            return;
        }
        self.last_saved_progress_key = Some(key);
        self.state.set_progress(
            &lib.root_path,
            SeriesProgress {
                chapter_name: ch.name.clone(),
                page_in_chapter: page.page_in_chapter,
                intra_page_offset: intra_frac,
                last_opened_unix: current_unix_secs(),
                global_page: global_idx,
                chapter_page_count: ch.page_count,
            },
        );
        self.mark_state_dirty();
    }

    fn maybe_autosave(&mut self, viewport_h: f64) {
        self.flush_progress_to_state(viewport_h);
        if let Some(since) = self.state_dirty_since {
            if since.elapsed() >= AUTOSAVE_DEBOUNCE {
                let _ = self.state.save();
                self.state_dirty_since = None;
            }
        }
    }

    fn directory_hint(&self) -> Option<PathBuf> {
        let last = self.state.last_folder.as_ref()?;
        if last.is_dir() {
            Some(last.clone())
        } else {
            last.parent().filter(|p| p.exists()).map(Path::to_path_buf)
        }
    }

    fn open_folder_dialog(&mut self, ctx: &Context) {
        let mut dialog = rfd::FileDialog::new().set_title("Open Comic Folder");
        if let Some(dir) = self.directory_hint() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(folder) = dialog.pick_folder() {
            if self.active_view == ActiveView::Library {
                if self.add_folder_to_library(folder.clone(), false, ctx) {
                    let name = folder
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| folder.display().to_string());
                    self.chapter_toast =
                        Some((format!("Added {name} to Library"), Instant::now()));
                }
            } else {
                self.open_folder(folder, ctx);
            }
        }
    }

    fn open_ebook_dialog(&mut self, ctx: &Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open Ebook File")
            .add_filter(
                "Ebooks (EPUB, PRC, MOBI, AZW, TXT, HTML)",
                &["epub", "prc", "mobi", "azw", "azw3", "txt", "html", "htm", "md"],
            );
        if let Some(dir) = self.directory_hint() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(file) = dialog.pick_file() {
            if self.active_view == ActiveView::Library {
                if self.add_ebook_to_library(file.clone(), false, ctx) {
                    let name = file
                        .file_stem()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.display().to_string());
                    self.chapter_toast =
                        Some((format!("Added {name} to Library"), Instant::now()));
                }
            } else {
                self.open_ebook(file, ctx);
            }
        }
    }

    fn scan_parent_folder_dialog(&mut self, ctx: &Context) {
        let mut dialog = rfd::FileDialog::new().set_title("Scan Folder for Comics & Ebooks");
        if let Some(dir) = self.directory_hint() {
            if let Some(parent) = dir.parent() {
                if parent.exists() {
                    dialog = dialog.set_directory(parent);
                } else {
                    dialog = dialog.set_directory(dir);
                }
            } else {
                dialog = dialog.set_directory(dir);
            }
        }
        if let Some(parent) = dialog.pick_folder() {
            let comic_folders = discover_comic_folders(&parent);
            let ebook_files = discover_ebook_files(&parent);
            let mut added_comics = 0usize;
            let mut added_ebooks = 0usize;
            for folder in comic_folders {
                if self.add_folder_to_library(folder, false, ctx) {
                    added_comics += 1;
                }
            }
            for ebook in ebook_files {
                if self.add_ebook_to_library(ebook, false, ctx) {
                    added_ebooks += 1;
                }
            }
            let total = added_comics + added_ebooks;
            let parent_name = parent
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| parent.display().to_string());
            self.active_view = ActiveView::Library;
            self.chapter_toast = Some((
                format!(
                    "Added/updated {total} items ({added_comics} comics, {added_ebooks} ebooks) from {parent_name}"
                ),
                Instant::now(),
            ));
        }
    }

    fn add_folder_to_library(&mut self, folder: PathBuf, open_immediately: bool, ctx: &Context) -> bool {
        if open_immediately {
            self.open_folder(folder, ctx);
            return self.load_error.is_none();
        }
        let Ok(lib) = ComicLibrary::load(folder) else {
            return false;
        };
        let key = normalize_series_key(&lib.root_path);
        if let Some(mut prog) = self.state.get_progress(&lib.root_path).cloned() {
            if prog.chapter_page_count == 0 {
                if let Some(ch) = lib.find_chapter_by_name(&prog.chapter_name) {
                    prog.chapter_page_count = ch.page_count;
                    if let Some(g) = lib.global_index_for(&prog.chapter_name, prog.page_in_chapter)
                    {
                        prog.global_page = g;
                    }
                    self.state.set_progress(&lib.root_path, prog);
                }
            }
        }
        let existing_last_opened = self
            .state
            .get_progress(&lib.root_path)
            .map(|p| p.last_opened_unix)
            .unwrap_or(0);
        let cover_path = lib.cover_path();
        let chapter_count = lib.chapters.len();
        let page_count = lib.page_count();
        self.state.upsert_library_entry(LibraryEntry {
            root_path: lib.root_path,
            title: lib.title,
            cover_path,
            chapter_count,
            page_count,
            added_unix: current_unix_secs(),
            last_opened_unix: existing_last_opened,
            kind: MediaKind::ComicFolder,
            format_badge: None,
            author: None,
        });
        self.cover_loader.invalidate(&key);
        self.mark_state_dirty();
        true
    }

    fn add_ebook_to_library(&mut self, path: PathBuf, open_immediately: bool, ctx: &Context) -> bool {
        if open_immediately {
            self.open_ebook(path, ctx);
            return self.load_error.is_none();
        }
        let doc = match EbookDocument::load(&path) {
            Ok(d) => d,
            Err(err) => {
                self.load_error = Some(err);
                return false;
            }
        };
        let key = normalize_series_key(&doc.file_path);
        let existing_last_opened = self
            .state
            .get_progress(&doc.file_path)
            .map(|p| p.last_opened_unix)
            .unwrap_or(0);
        let cover_path = doc
            .cover_bytes
            .as_deref()
            .and_then(|b| cache_ebook_cover(&key, b));
        let ch_count = doc.chapters.len();
        let badge = doc.format_badge();
        self.state.upsert_library_entry(LibraryEntry {
            root_path: doc.file_path,
            title: doc.title,
            cover_path,
            chapter_count: ch_count,
            page_count: ch_count,
            added_unix: current_unix_secs(),
            last_opened_unix: existing_last_opened,
            kind: MediaKind::EbookFile,
            format_badge: Some(badge),
            author: doc.author,
        });
        self.cover_loader.invalidate(&key);
        self.load_error = None;
        self.mark_state_dirty();
        true
    }

    fn refresh_library(&mut self) {
        let items: Vec<(PathBuf, MediaKind)> = self
            .state
            .library_entries
            .iter()
            .map(|e| (e.root_path.clone(), e.kind))
            .collect();
        let mut updated = 0usize;
        for (path, kind) in items {
            if !path.exists() {
                continue;
            }
            let is_ebook = kind == MediaKind::EbookFile || (path.is_file() && is_supported_ebook(&path));
            if is_ebook {
                if let Ok(doc) = EbookDocument::load(&path) {
                    let key = normalize_series_key(&doc.file_path);
                    let existing_last_opened = self
                        .state
                        .get_progress(&doc.file_path)
                        .map(|p| p.last_opened_unix)
                        .unwrap_or(0);
                    let cover_path = doc
                        .cover_bytes
                        .as_deref()
                        .and_then(|b| cache_ebook_cover(&key, b));
                    let ch_count = doc.chapters.len();
                    let badge = doc.format_badge();
                    self.state.upsert_library_entry(LibraryEntry {
                        root_path: doc.file_path,
                        title: doc.title,
                        cover_path,
                        chapter_count: ch_count,
                        page_count: ch_count,
                        added_unix: current_unix_secs(),
                        last_opened_unix: existing_last_opened,
                        kind: MediaKind::EbookFile,
                        format_badge: Some(badge),
                        author: doc.author,
                    });
                    self.cover_loader.invalidate(&key);
                    updated += 1;
                }
            } else if let Ok(lib) = ComicLibrary::load(path) {
                let key = normalize_series_key(&lib.root_path);
                let existing_last_opened = self
                    .state
                    .get_progress(&lib.root_path)
                    .map(|p| p.last_opened_unix)
                    .unwrap_or(0);
                let cover_path = lib.cover_path();
                let chapter_count = lib.chapters.len();
                let page_count = lib.page_count();
                self.state.upsert_library_entry(LibraryEntry {
                    root_path: lib.root_path,
                    title: lib.title,
                    cover_path,
                    chapter_count,
                    page_count,
                    added_unix: current_unix_secs(),
                    last_opened_unix: existing_last_opened,
                    kind: MediaKind::ComicFolder,
                    format_badge: None,
                    author: None,
                });
                self.cover_loader.invalidate(&key);
                updated += 1;
            }
        }
        self.mark_state_dirty();
        self.chapter_toast = Some((
            format!("Library refreshed · {updated} items"),
            Instant::now(),
        ));
    }

    fn switch_to_library(&mut self, ctx: &Context) {
        self.auto_scroll_active = false;
        self.flush_progress_to_state(800.0);
        self.active_view = ActiveView::Library;
        ctx.send_viewport_cmd(ViewportCommand::Title("Library — ComicFlow".to_string()));
    }

    fn active_media_title(&self) -> Option<&str> {
        self.library
            .as_ref()
            .map(|l| l.title.as_str())
            .or_else(|| self.ebook.as_ref().map(|e| e.title.as_str()))
    }

    fn has_active_media(&self) -> bool {
        self.library.is_some() || self.ebook.is_some()
    }

    fn switch_to_reader(&mut self, ctx: &Context) {
        if let Some(title) = self.active_media_title().map(str::to_string) {
            self.active_view = ActiveView::Reader;
            ctx.send_viewport_cmd(ViewportCommand::Title(format!("{title} — ComicFlow")));
        }
    }

    fn open_folder(&mut self, folder: PathBuf, ctx: &Context) {
        // Save current series progress before switching
        self.flush_progress_to_state(800.0);

        match ComicLibrary::load(folder.clone()) {
            Ok(lib) => {
                self.loader.reset_for_new_library();
                self.engine.reset_for_new_library();
                self.ebook = None;
                self.chapter_filter.clear();
                self.load_error = None;
                self.last_saved_progress_key = None;
                self.auto_scroll_active = false;

                let resume = self.state.get_progress(&lib.root_path).cloned();
                let target_global = resume
                    .as_ref()
                    .and_then(|p| lib.global_index_for(&p.chapter_name, p.page_in_chapter))
                    .unwrap_or(0);
                let target_frac = resume
                    .as_ref()
                    .map(|p| p.intra_page_offset.clamp(0.0, 1.0))
                    .unwrap_or(0.0);

                self.engine
                    .jump_to_page(target_global, target_frac, lib.page_count(), 800.0);
                self.last_observed_chapter_idx = lib
                    .chapter_for_page(target_global)
                    .map(|c| c.index);

                let now_secs = current_unix_secs();
                self.state.upsert_library_entry(LibraryEntry {
                    root_path: lib.root_path.clone(),
                    title: lib.title.clone(),
                    cover_path: lib.cover_path(),
                    chapter_count: lib.chapters.len(),
                    page_count: lib.page_count(),
                    added_unix: now_secs,
                    last_opened_unix: now_secs,
                    kind: MediaKind::ComicFolder,
                    format_badge: None,
                    author: None,
                });
                self.state.record_recent_folder(&lib.root_path);
                self.mark_state_dirty();

                ctx.send_viewport_cmd(ViewportCommand::Title(format!(
                    "{} — ComicFlow",
                    lib.title
                )));

                self.library = Some(lib);
                self.active_view = ActiveView::Reader;
                self.show_settings = false;
                self.scroll_sidebar_to_active();
            }
            Err(err) => {
                self.load_error = Some(err);
            }
        }
    }

    fn open_ebook(&mut self, path: PathBuf, ctx: &Context) {
        self.flush_progress_to_state(800.0);

        match EbookDocument::load(&path) {
            Ok(doc) => {
                self.loader.reset_for_new_library();
                self.engine.reset_for_new_library();
                self.library = None;
                self.chapter_filter.clear();
                self.load_error = None;
                self.last_saved_progress_key = None;
                self.auto_scroll_active = false;

                let resume = self.state.get_progress(&doc.file_path).cloned();
                let ch_count = doc.chapters.len();
                let ch_idx = resume
                    .as_ref()
                    .and_then(|p| {
                        doc.chapters
                            .iter()
                            .position(|c| c.title == p.chapter_name)
                            .or_else(|| (p.global_page < ch_count).then_some(p.global_page))
                    })
                    .unwrap_or(0)
                    .min(ch_count.saturating_sub(1));

                let resume_frac = resume
                    .as_ref()
                    .map(|p| p.intra_page_offset.clamp(0.0, 1.0))
                    .unwrap_or(0.0);

                self.ebook_chapter_idx = ch_idx;
                self.ebook_scroll_y = 0.0;
                self.ebook_max_scroll_y = 0.0;
                self.ebook_scroll_dirty = true;
                self.ebook_pending_scroll_frac = (resume_frac > 0.01).then_some(resume_frac);

                let key = normalize_series_key(&doc.file_path);
                let cover_path = doc
                    .cover_bytes
                    .as_deref()
                    .and_then(|b| cache_ebook_cover(&key, b));
                let now_secs = current_unix_secs();
                let badge = doc.format_badge();

                self.state.upsert_library_entry(LibraryEntry {
                    root_path: doc.file_path.clone(),
                    title: doc.title.clone(),
                    cover_path,
                    chapter_count: ch_count,
                    page_count: ch_count,
                    added_unix: now_secs,
                    last_opened_unix: now_secs,
                    kind: MediaKind::EbookFile,
                    format_badge: Some(badge),
                    author: doc.author.clone(),
                });
                self.cover_loader.invalidate(&key);
                self.state.last_folder = Some(doc.file_path.clone());
                self.mark_state_dirty();

                ctx.send_viewport_cmd(ViewportCommand::Title(format!(
                    "{} — ComicFlow",
                    doc.title
                )));

                self.ebook = Some(doc);
                self.active_view = ActiveView::Reader;
                self.show_settings = false;
                self.scroll_sidebar_to_active();
            }
            Err(err) => {
                self.load_error = Some(err);
            }
        }
    }

    fn scroll_sidebar_to_active(&mut self) {
        let filter_lower = self.chapter_filter.trim().to_lowercase();
        let row_pos = if let Some(doc) = &self.ebook {
            let active_idx = self.ebook_chapter_idx;
            doc.chapters
                .iter()
                .filter(|c| {
                    filter_lower.is_empty() || c.title.to_lowercase().contains(&filter_lower)
                })
                .position(|c| c.index == active_idx)
        } else if let Some(lib) = &self.library {
            let active_idx = self.active_chapter_index(lib, 800.0);
            lib.chapters
                .iter()
                .filter(|c| {
                    filter_lower.is_empty() || c.name.to_lowercase().contains(&filter_lower)
                })
                .position(|c| c.index == active_idx)
        } else {
            None
        };
        if let Some(pos) = row_pos {
            let row_stride = 32.0;
            self.scroll_sidebar_to_y = Some((pos as f32 * row_stride - 120.0).max(0.0));
        }
    }

    fn active_chapter_index(&self, lib: &ComicLibrary, viewport_h: f64) -> usize {
        let (global_idx, _) =
            self.engine
                .active_page_index(self.state.reading_mode, lib.page_count(), viewport_h);
        lib.pages
            .get(global_idx)
            .map(|p| p.chapter_index)
            .unwrap_or(0)
    }

    fn show_chapter_toast(&mut self, ch: &Chapter) {
        self.chapter_toast = Some((
            format!("{}  ·  {} pages", ch.name, ch.page_count),
            Instant::now(),
        ));
    }

    fn jump_to_chapter(&mut self, ch_idx: usize, viewport_h: f64) {
        if let Some(doc) = &self.ebook {
            let Some(ch) = doc.chapters.get(ch_idx) else {
                return;
            };
            self.ebook_chapter_idx = ch.index;
            self.ebook_scroll_y = 0.0;
            self.ebook_scroll_dirty = true;
            self.ebook_pending_scroll_frac = None;
            self.chapter_toast = Some((ch.title.clone(), Instant::now()));
            self.scroll_sidebar_to_active();
            return;
        }
        let Some(lib) = &self.library else {
            return;
        };
        let Some(ch) = lib.chapters.get(ch_idx).cloned() else {
            return;
        };
        self.engine
            .jump_to_page(ch.start_global_page, 0.0, lib.page_count(), viewport_h);
        self.last_observed_chapter_idx = Some(ch.index);
        self.show_chapter_toast(&ch);
        self.scroll_sidebar_to_active();
    }

    fn step_chapter(&mut self, delta: isize, viewport_h: f64) {
        if let Some(doc) = &self.ebook {
            if doc.chapters.is_empty() {
                return;
            }
            let cur = self.ebook_chapter_idx;
            let next = if delta >= 0 {
                cur.saturating_add(delta as usize)
                    .min(doc.chapters.len() - 1)
            } else {
                cur.saturating_sub(delta.unsigned_abs())
            };
            if next != cur {
                self.jump_to_chapter(next, viewport_h);
            }
            return;
        }
        let Some(lib) = &self.library else {
            return;
        };
        if lib.chapters.is_empty() {
            return;
        }
        let cur = self.active_chapter_index(lib, viewport_h);
        let next = if delta >= 0 {
            cur.saturating_add(delta as usize)
                .min(lib.chapters.len() - 1)
        } else {
            cur.saturating_sub(delta.unsigned_abs())
        };
        if next != cur {
            self.jump_to_chapter(next, viewport_h);
        }
    }

    fn adjust_ebook_font_size(&mut self, new_size: f32) {
        let clamped = new_size.clamp(MIN_EBOOK_FONT_SIZE, MAX_EBOOK_FONT_SIZE);
        if (clamped - self.state.ebook_font_size).abs() > 0.1 {
            self.state.ebook_font_size = clamped;
            self.mark_state_dirty();
            self.chapter_toast = Some((
                format!("Font · {} pt", clamped.round() as i32),
                Instant::now(),
            ));
        }
    }

    fn set_zoom_mode(&mut self, mode: ZoomMode) {
        if self.state.zoom_mode != mode {
            self.state.zoom_mode = mode;
            self.state.zoom = mode.default_zoom();
            self.engine.mark_layout_dirty();
            self.mark_state_dirty();
        }
    }

    fn adjust_zoom(&mut self, new_zoom: f32, anchor_screen_y: Option<f64>) {
        let clamped = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (clamped - self.state.zoom).abs() > 1e-4 {
            self.state.zoom = clamped;
            self.pending_zoom_anchor = anchor_screen_y;
            self.engine.mark_layout_dirty();
            self.mark_state_dirty();
        }
    }

    fn reset_zoom(&mut self) {
        let target = self.state.zoom_mode.default_zoom();
        self.adjust_zoom(target, None);
    }

    fn toggle_reading_mode(&mut self, viewport_h: f64) {
        let next = match self.state.reading_mode {
            ReadingMode::ContinuousScroll => ReadingMode::SinglePage,
            ReadingMode::SinglePage => ReadingMode::ContinuousScroll,
        };
        if next == ReadingMode::SinglePage {
            self.auto_scroll_active = false;
        }
        self.state.reading_mode = next;
        if let Some(lib) = &self.library {
            self.engine
                .sync_mode_switch(next, lib.page_count(), viewport_h);
        }
        self.mark_state_dirty();
    }

    fn toggle_auto_scroll(&mut self, viewport_h: f64) {
        if !self.has_active_media() {
            return;
        }
        if !self.auto_scroll_active {
            if let Some(lib) = &self.library {
                if self.state.reading_mode == ReadingMode::SinglePage {
                    self.state.reading_mode = ReadingMode::ContinuousScroll;
                    self.engine.sync_mode_switch(
                        ReadingMode::ContinuousScroll,
                        lib.page_count(),
                        viewport_h,
                    );
                    self.mark_state_dirty();
                }
            }
            self.auto_scroll_active = true;
            let spd = self.state.auto_scroll_speed.round() as i32;
            self.chapter_toast = Some((format!("Auto-Scroll ON · {spd} px/s"), Instant::now()));
        } else {
            self.auto_scroll_active = false;
            self.chapter_toast = Some(("Auto-Scroll Paused".to_string(), Instant::now()));
        }
    }

    fn adjust_auto_scroll_speed(&mut self, delta: f32) {
        let clamped = (self.state.auto_scroll_speed + delta)
            .clamp(MIN_AUTO_SCROLL_SPEED, MAX_AUTO_SCROLL_SPEED);
        if (clamped - self.state.auto_scroll_speed).abs() > 0.1 {
            self.state.auto_scroll_speed = clamped;
            self.mark_state_dirty();
            let spd = clamped.round() as i32;
            self.chapter_toast = Some((format!("Auto-Scroll · {spd} px/s"), Instant::now()));
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &Context) {
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
    }

    fn handle_drag_and_drop(&mut self, ctx: &Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }

        if dropped.len() == 1 && self.active_view == ActiveView::Reader {
            let path = dropped.into_iter().next().unwrap();
            if path.is_file() && is_supported_ebook(&path) {
                self.open_ebook(path, ctx);
                return;
            }
            let folder = if path.is_dir() {
                path
            } else {
                path.parent().map(Path::to_path_buf).unwrap_or(path)
            };
            if self.add_folder_to_library(folder.clone(), true, ctx) {
                return;
            }
            let discovered_comics = discover_comic_folders(&folder);
            let discovered_ebooks = discover_ebook_files(&folder);
            if !discovered_comics.is_empty() || !discovered_ebooks.is_empty() {
                let mut added = 0usize;
                for sub in discovered_comics {
                    if self.add_folder_to_library(sub, false, ctx) {
                        added += 1;
                    }
                }
                for eb in discovered_ebooks {
                    if self.add_ebook_to_library(eb, false, ctx) {
                        added += 1;
                    }
                }
                if added > 0 {
                    self.load_error = None;
                    self.switch_to_library(ctx);
                    self.chapter_toast = Some((
                        format!("Added/updated {added} item(s) to Library"),
                        Instant::now(),
                    ));
                }
            }
            return;
        }

        let mut added = 0usize;
        for path in dropped {
            if path.is_file() && is_supported_ebook(&path) {
                if self.add_ebook_to_library(path, false, ctx) {
                    added += 1;
                }
                continue;
            }
            let folder = if path.is_dir() {
                path
            } else {
                path.parent().map(Path::to_path_buf).unwrap_or(path)
            };
            if self.add_folder_to_library(folder.clone(), false, ctx) {
                added += 1;
            } else {
                for sub in discover_comic_folders(&folder) {
                    if self.add_folder_to_library(sub, false, ctx) {
                        added += 1;
                    }
                }
                for eb in discover_ebook_files(&folder) {
                    if self.add_ebook_to_library(eb, false, ctx) {
                        added += 1;
                    }
                }
            }
        }
        if added > 0 {
            self.chapter_toast = Some((
                format!("Added/updated {added} item(s) to Library"),
                Instant::now(),
            ));
        }
    }

    fn handle_keyboard(&mut self, ctx: &Context, viewport_h: f64) {
        let (open_folder_req, open_ebook_req) = ctx.input(|i| {
            let ctrl_o = i.modifiers.ctrl && i.key_pressed(Key::O);
            (ctrl_o && !i.modifiers.shift, ctrl_o && i.modifiers.shift)
        });
        if open_ebook_req {
            self.open_ebook_dialog(ctx);
            return;
        }
        if open_folder_req {
            self.open_folder_dialog(ctx);
            return;
        }

        if ctx.input(|i| i.key_pressed(Key::F11)) {
            self.toggle_fullscreen(ctx);
            return;
        }

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if self.show_shortcuts {
                self.show_shortcuts = false;
            } else if self.show_settings {
                self.show_settings = false;
            } else if self.is_fullscreen {
                self.toggle_fullscreen(ctx);
            } else if self.zen_mode {
                self.zen_mode = false;
            } else if self.auto_scroll_active {
                self.auto_scroll_active = false;
                self.chapter_toast = Some(("Auto-Scroll Paused".to_string(), Instant::now()));
            }
            return;
        }

        if ctx.wants_keyboard_input() {
            return;
        }

        let (
            f_pressed,
            l_pressed,
            h_pressed,
            b_pressed,
            m_pressed,
            q_pressed,
            zoom_in,
            zoom_out,
            zoom_reset,
            key_1,
            key_2,
            key_3,
            key_4,
            prev_ch,
            next_ch,
            prev_page_key,
            next_page_key,
            up_held,
            down_held,
            space_pressed,
            shift_held,
            page_up,
            page_down,
            home_pressed,
            end_pressed,
            p_pressed,
            comma_pressed,
            period_pressed,
        ) = ctx.input(|i| {
            let shift = i.modifiers.shift;
            let text_zoom_in = i.events.iter().any(|e| {
                matches!(e, egui::Event::Text(t) if t == "+" || t == "=")
            });
            let text_zoom_out = i.events.iter().any(|e| {
                matches!(e, egui::Event::Text(t) if t == "-")
            });
            let text_q = i.events.iter().any(|e| {
                matches!(e, egui::Event::Text(t) if t == "?")
            });
            (
                i.key_pressed(Key::F),
                i.key_pressed(Key::L),
                i.key_pressed(Key::H),
                i.key_pressed(Key::B),
                i.key_pressed(Key::M),
                text_q || i.key_pressed(Key::F1),
                i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) || text_zoom_in,
                i.key_pressed(Key::Minus) || text_zoom_out,
                i.key_pressed(Key::Num0),
                i.key_pressed(Key::Num1),
                i.key_pressed(Key::Num2),
                i.key_pressed(Key::Num3),
                i.key_pressed(Key::Num4),
                i.key_pressed(Key::OpenBracket),
                i.key_pressed(Key::CloseBracket),
                i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::A),
                i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::D),
                i.key_down(Key::ArrowUp) || i.key_down(Key::W),
                i.key_down(Key::ArrowDown) || i.key_down(Key::S),
                i.key_pressed(Key::Space),
                shift,
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::PageDown),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.key_pressed(Key::P),
                i.key_pressed(Key::Comma),
                i.key_pressed(Key::Period),
            )
        });

        if f_pressed {
            self.toggle_fullscreen(ctx);
        }
        if l_pressed {
            match self.active_view {
                ActiveView::Reader => self.switch_to_library(ctx),
                ActiveView::Library => self.switch_to_reader(ctx),
            }
        }
        if q_pressed {
            self.show_shortcuts = !self.show_shortcuts;
        }
        if self.active_view != ActiveView::Reader {
            return;
        }
        if h_pressed {
            self.zen_mode = !self.zen_mode;
        }
        if b_pressed {
            self.state.sidebar_open = !self.state.sidebar_open;
            self.mark_state_dirty();
        }
        if m_pressed && self.library.is_some() {
            self.toggle_reading_mode(viewport_h);
        }
        if zoom_in {
            if self.ebook.is_some() {
                self.adjust_ebook_font_size(self.state.ebook_font_size + 1.0);
            } else {
                self.adjust_zoom(self.state.zoom + 0.10, Some(viewport_h * 0.5));
            }
        }
        if zoom_out {
            if self.ebook.is_some() {
                self.adjust_ebook_font_size(self.state.ebook_font_size - 1.0);
            } else {
                self.adjust_zoom(self.state.zoom - 0.10, Some(viewport_h * 0.5));
            }
        }
        if zoom_reset {
            if self.ebook.is_some() {
                self.adjust_ebook_font_size(DEFAULT_EBOOK_FONT_SIZE);
            } else {
                self.reset_zoom();
            }
        }
        if self.library.is_some() {
            if key_1 {
                self.set_zoom_mode(ZoomMode::FitWidth);
            }
            if key_2 {
                self.set_zoom_mode(ZoomMode::FitHeight);
            }
            if key_3 {
                self.set_zoom_mode(ZoomMode::FitPage);
            }
            if key_4 {
                self.set_zoom_mode(ZoomMode::Original);
            }
        }
        if prev_ch {
            self.step_chapter(-1, viewport_h);
        }
        if next_ch {
            self.step_chapter(1, viewport_h);
        }
        if p_pressed {
            self.toggle_auto_scroll(viewport_h);
        }
        if comma_pressed {
            self.adjust_auto_scroll_speed(-25.0);
        }
        if period_pressed {
            self.adjust_auto_scroll_speed(25.0);
        }

        let mut space_consumed = false;
        if space_pressed && !shift_held && self.auto_scroll_active {
            self.auto_scroll_active = false;
            self.chapter_toast = Some(("Auto-Scroll Paused".to_string(), Instant::now()));
            space_consumed = true;
        }

        if self.ebook.is_some() {
            if prev_page_key {
                self.step_chapter(-1, viewport_h);
            }
            if next_page_key {
                self.step_chapter(1, viewport_h);
            }
            let step_px = 36.0 * self.state.scroll_speed;
            if up_held {
                self.ebook_scroll_y = (self.ebook_scroll_y - step_px).max(0.0);
                self.ebook_scroll_dirty = true;
            }
            if down_held {
                self.ebook_scroll_y =
                    (self.ebook_scroll_y + step_px).min(self.ebook_max_scroll_y.max(0.0));
                self.ebook_scroll_dirty = true;
            }
            if page_down || (space_pressed && !shift_held && !space_consumed) {
                self.ebook_scroll_y = (self.ebook_scroll_y + (viewport_h as f32) * 0.85)
                    .min(self.ebook_max_scroll_y.max(0.0));
                self.ebook_scroll_dirty = true;
            }
            if page_up || (space_pressed && shift_held) {
                self.ebook_scroll_y =
                    (self.ebook_scroll_y - (viewport_h as f32) * 0.85).max(0.0);
                self.ebook_scroll_dirty = true;
            }
            if home_pressed {
                self.ebook_scroll_y = 0.0;
                self.ebook_scroll_dirty = true;
            }
            if end_pressed {
                self.ebook_scroll_y = self.ebook_max_scroll_y.max(0.0);
                self.ebook_scroll_dirty = true;
            }
            return;
        }

        let Some(total_pages) = self.library.as_ref().map(|l| l.page_count()) else {
            return;
        };
        if total_pages == 0 {
            return;
        }

        match self.state.reading_mode {
            ReadingMode::SinglePage => {
                if prev_page_key || page_up || (space_pressed && shift_held) {
                    self.step_single_page(-1);
                }
                if next_page_key || page_down || (space_pressed && !shift_held) {
                    self.step_single_page(1);
                }
                if up_held {
                    self.engine.single_pan_y += 14.0 * self.state.scroll_speed;
                    ctx.request_repaint();
                }
                if down_held {
                    self.engine.single_pan_y -= 14.0 * self.state.scroll_speed;
                    ctx.request_repaint();
                }
            }
            ReadingMode::ContinuousScroll => {
                if prev_page_key {
                    self.step_chapter(-1, viewport_h);
                }
                if next_page_key {
                    self.step_chapter(1, viewport_h);
                }
                let step_px = (28.0 * self.state.scroll_speed) as f64;
                if up_held {
                    self.engine.add_scroll_delta(-step_px, viewport_h);
                }
                if down_held {
                    self.engine.add_scroll_delta(step_px, viewport_h);
                }
                if page_down || (space_pressed && !shift_held && !space_consumed) {
                    self.engine
                        .add_scroll_delta(viewport_h * 0.85, viewport_h);
                }
                if page_up || (space_pressed && shift_held) {
                    self.engine
                        .add_scroll_delta(-viewport_h * 0.85, viewport_h);
                }
            }
        }

        if home_pressed || end_pressed {
            if let Some(lib) = &self.library {
                let ch_idx = self.active_chapter_index(lib, viewport_h);
                if let Some(ch) = lib.chapters.get(ch_idx) {
                    let target = if home_pressed {
                        ch.start_global_page
                    } else {
                        ch.start_global_page + ch.page_count.saturating_sub(1)
                    };
                    self.engine
                        .jump_to_page(target, 0.0, lib.page_count(), viewport_h);
                }
            }
        }
    }

    fn step_single_page(&mut self, delta: isize) {
        let transition = {
            let Some(lib) = &self.library else {
                return;
            };
            let old_ch = lib
                .chapter_for_page(self.engine.current_page)
                .map(|c| c.index);
            if !self.engine.step_page(delta, lib.page_count()) {
                return;
            }
            lib.chapter_for_page(self.engine.current_page)
                .filter(|new_ch| Some(new_ch.index) != old_ch)
                .map(|new_ch| (new_ch.index, new_ch.clone()))
        };
        if let Some((idx, ch)) = transition {
            self.last_observed_chapter_idx = Some(idx);
            self.show_chapter_toast(&ch);
            self.scroll_sidebar_to_active();
        }
    }

    fn render_top_bar(&mut self, ctx: &Context, viewport_h: f64) {
        let pal = self.palette;
        egui::TopBottomPanel::top("top_toolbar")
            .exact_height(TOP_BAR_HEIGHT)
            .frame(
                Frame::NONE
                    .fill(pal.bar_bg)
                    .inner_margin(Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let in_library = self.active_view == ActiveView::Library;
                    if ui
                        .selectable_label(in_library, "Library")
                        .on_hover_text("Toggle Comic Library / Reader (L)")
                        .clicked()
                    {
                        if in_library {
                            self.switch_to_reader(ctx);
                        } else {
                            self.switch_to_library(ctx);
                        }
                    }

                    if in_library {
                        ui.separator();
                        if ui
                            .button("+ Add Comic")
                            .on_hover_text("Add a comic folder to Library (Ctrl+O)")
                            .clicked()
                        {
                            self.open_folder_dialog(ctx);
                        }
                        if ui
                            .button("+ Add Ebook")
                            .on_hover_text("Add an EPUB, PRC, MOBI, AZW, TXT, or HTML book (Ctrl+Shift+O)")
                            .clicked()
                        {
                            self.open_ebook_dialog(ctx);
                        }
                        if ui
                            .button("Scan Folder")
                            .on_hover_text("Scan a parent folder for comics & ebooks")
                            .clicked()
                        {
                            self.scan_parent_folder_dialog(ctx);
                        }
                        if ui
                            .button("Refresh")
                            .on_hover_text("Rescan library items for updates")
                            .clicked()
                        {
                            self.refresh_library();
                        }
                    } else {
                        if ui
                            .selectable_label(self.state.sidebar_open, "☰")
                            .on_hover_text("Toggle Chapter Sidebar (B)")
                            .clicked()
                        {
                            self.state.sidebar_open = !self.state.sidebar_open;
                            self.mark_state_dirty();
                        }

                        if self.ebook.is_some() {
                            if ui
                                .button("Open Ebook")
                                .on_hover_text("Open Ebook File (Ctrl+Shift+O)")
                                .clicked()
                            {
                                self.open_ebook_dialog(ctx);
                            }
                        } else if ui
                            .button("Open Folder")
                            .on_hover_text("Open Comic Folder (Ctrl+O)")
                            .clicked()
                        {
                            self.open_folder_dialog(ctx);
                        }

                        if let Some(doc) = &self.ebook {
                            ui.separator();
                            ui.label(
                                RichText::new(elide_text(&doc.title, 32))
                                    .strong()
                                    .size(14.5)
                                    .color(pal.text_primary),
                            );
                            if let Some(author) = &doc.author {
                                ui.label(
                                    RichText::new(format!("by {}", elide_text(author, 20)))
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            }

                            let active_ch_idx = self.ebook_chapter_idx;
                            let ch_count = doc.chapters.len();
                            let active_ch_name = doc
                                .chapters
                                .get(active_ch_idx)
                                .map(|c| elide_text(&c.title, 26))
                                .unwrap_or_default();

                            ui.separator();
                            if ui
                                .add_enabled(active_ch_idx > 0, egui::Button::new("◀"))
                                .on_hover_text("Previous Chapter ([)")
                                .clicked()
                            {
                                self.step_chapter(-1, viewport_h);
                            }
                            ui.label(
                                RichText::new(active_ch_name)
                                    .size(13.0)
                                    .color(pal.accent),
                            );
                            if ui
                                .add_enabled(active_ch_idx + 1 < ch_count, egui::Button::new("▶"))
                                .on_hover_text("Next Chapter (])")
                                .clicked()
                            {
                                self.step_chapter(1, viewport_h);
                            }
                        } else if let Some(lib) = &self.library {
                            ui.separator();
                            ui.label(
                                RichText::new(&lib.title)
                                    .strong()
                                    .size(14.5)
                                    .color(pal.text_primary),
                            );

                            let active_ch_idx = self.active_chapter_index(lib, viewport_h);
                            let active_ch_name = lib
                                .chapters
                                .get(active_ch_idx)
                                .map(|c| c.name.clone())
                                .unwrap_or_default();
                            let ch_count = lib.chapters.len();

                            ui.separator();
                            if ui
                                .add_enabled(active_ch_idx > 0, egui::Button::new("◀"))
                                .on_hover_text("Previous Chapter ([)")
                                .clicked()
                            {
                                self.step_chapter(-1, viewport_h);
                            }
                            ui.label(
                                RichText::new(active_ch_name)
                                    .size(13.0)
                                    .color(pal.accent),
                            );
                            if ui
                                .add_enabled(active_ch_idx + 1 < ch_count, egui::Button::new("▶"))
                                .on_hover_text("Next Chapter (])")
                                .clicked()
                            {
                                self.step_chapter(1, viewport_h);
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;

                        if ui
                            .selectable_label(self.show_shortcuts, "?")
                            .on_hover_text("Keyboard Shortcuts")
                            .clicked()
                        {
                            self.show_shortcuts = !self.show_shortcuts;
                        }

                        if ui
                            .selectable_label(self.is_fullscreen, "⛶")
                            .on_hover_text("Fullscreen (F11 / F)")
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }

                        if ui
                            .selectable_label(self.show_settings, "⚙")
                            .on_hover_text("Reader Settings")
                            .clicked()
                        {
                            self.show_settings = !self.show_settings;
                        }

                        if !in_library {
                            ui.separator();

                            if self.ebook.is_some() {
                                if ui
                                    .button("+")
                                    .on_hover_text("Larger Font (+)")
                                    .clicked()
                                {
                                    self.adjust_ebook_font_size(self.state.ebook_font_size + 1.0);
                                }
                                let pt = self.state.ebook_font_size.round() as i32;
                                if ui
                                    .button(format!("{pt}pt"))
                                    .on_hover_text("Reset Font Size (0)")
                                    .clicked()
                                {
                                    self.adjust_ebook_font_size(DEFAULT_EBOOK_FONT_SIZE);
                                }
                                if ui
                                    .button("-")
                                    .on_hover_text("Smaller Font (-)")
                                    .clicked()
                                {
                                    self.adjust_ebook_font_size(self.state.ebook_font_size - 1.0);
                                }
                            } else {
                                if ui
                                    .button("+")
                                    .on_hover_text("Zoom In (+)")
                                    .clicked()
                                {
                                    self.adjust_zoom(self.state.zoom + 0.10, Some(viewport_h * 0.5));
                                }

                                let zoom_pct = (self.state.zoom * 100.0).round() as i32;
                                if ui
                                    .button(format!("{zoom_pct}%"))
                                    .on_hover_text("Reset Zoom (0)")
                                    .clicked()
                                {
                                    self.reset_zoom();
                                }

                                if ui
                                    .button("-")
                                    .on_hover_text("Zoom Out (-)")
                                    .clicked()
                                {
                                    self.adjust_zoom(self.state.zoom - 0.10, Some(viewport_h * 0.5));
                                }

                                for mode in [
                                    ZoomMode::Original,
                                    ZoomMode::FitPage,
                                    ZoomMode::FitHeight,
                                    ZoomMode::FitWidth,
                                ] {
                                    if ui
                                        .selectable_label(
                                            self.state.zoom_mode == mode,
                                            mode.short_label(),
                                        )
                                        .clicked()
                                    {
                                        self.set_zoom_mode(mode);
                                    }
                                }

                                ui.separator();

                                let is_single = self.state.reading_mode == ReadingMode::SinglePage;
                                if ui
                                    .selectable_label(is_single, "Single")
                                    .on_hover_text("Single Page Mode (M)")
                                    .clicked()
                                    && !is_single
                                {
                                    self.toggle_reading_mode(viewport_h);
                                }
                                if ui
                                    .selectable_label(!is_single, "Scroll")
                                    .on_hover_text("Continuous Scroll Mode (M)")
                                    .clicked()
                                    && is_single
                                {
                                    self.toggle_reading_mode(viewport_h);
                                }
                            }

                            ui.separator();

                            let auto_label = if self.auto_scroll_active {
                                "⏸ Auto"
                            } else {
                                "▶ Auto"
                            };
                            if ui
                                .selectable_label(self.auto_scroll_active, auto_label)
                                .on_hover_text("Toggle Auto-Scroll (P) · Speed: , / .")
                                .clicked()
                            {
                                self.toggle_auto_scroll(viewport_h);
                            }
                        }
                    });
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &Context, viewport_h: f64) {
        if !self.state.sidebar_open || !self.has_active_media() {
            return;
        }
        let pal = self.palette;
        let mut jump_target: Option<usize> = None;
        let mut jump_to_active = false;

        egui::SidePanel::left("chapter_sidebar")
            .exact_width(SIDEBAR_WIDTH)
            .resizable(false)
            .frame(
                Frame::NONE
                    .fill(pal.panel_bg)
                    .inner_margin(Margin::symmetric(10, 10))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                let (ch_total, active_ch_idx) = if let Some(doc) = &self.ebook {
                    (doc.chapters.len(), self.ebook_chapter_idx)
                } else if let Some(lib) = &self.library {
                    (lib.chapters.len(), self.active_chapter_index(lib, viewport_h))
                } else {
                    (0, 0)
                };

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Chapters ({ch_total})"))
                            .strong()
                            .size(13.5)
                            .color(pal.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("Current")
                            .on_hover_text("Jump sidebar to active chapter")
                            .clicked()
                        {
                            jump_to_active = true;
                        }
                    });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.chapter_filter)
                            .hint_text("Filter chapter...")
                            .desired_width(SIDEBAR_WIDTH - 52.0),
                    );
                    if !self.chapter_filter.is_empty() && ui.small_button("×").clicked() {
                        self.chapter_filter.clear();
                    }
                });
                ui.add_space(6.0);

                let filter_lower = self.chapter_filter.trim().to_lowercase();
                let filtered: Vec<(usize, String, String)> = if let Some(doc) = &self.ebook {
                    doc.chapters
                        .iter()
                        .filter(|c| {
                            filter_lower.is_empty()
                                || c.title.to_lowercase().contains(&filter_lower)
                        })
                        .map(|c| {
                            let kb = (c.char_count.max(500) as f32 / 1000.0).ceil() as usize;
                            (c.index, elide_text(&c.title, 26), format!("{kb}k"))
                        })
                        .collect()
                } else if let Some(lib) = &self.library {
                    lib.chapters
                        .iter()
                        .filter(|c| {
                            filter_lower.is_empty()
                                || c.name.to_lowercase().contains(&filter_lower)
                        })
                        .map(|c| (c.index, c.name.clone(), format!("{}p", c.page_count)))
                        .collect()
                } else {
                    Vec::new()
                };

                let row_height = 28.0;
                let mut scroll_area = ScrollArea::vertical()
                    .id_salt("chapter_list_scroll")
                    .auto_shrink([false, false]);
                if let Some(y) = self.scroll_sidebar_to_y.take() {
                    scroll_area = scroll_area.vertical_scroll_offset(y);
                }

                scroll_area.show_rows(ui, row_height, filtered.len(), |ui, row_range| {
                    for row_idx in row_range {
                        let (ch_idx, name, right_badge) = &filtered[row_idx];
                        let is_active = *ch_idx == active_ch_idx;
                        let bg = if is_active {
                            pal.accent.gamma_multiply(if pal.dark { 0.24 } else { 0.16 })
                        } else {
                            Color32::TRANSPARENT
                        };
                        let text_col = if is_active {
                            pal.accent
                        } else {
                            pal.text_primary
                        };

                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), row_height),
                            Sense::click(),
                        );
                        if resp.hovered() && !is_active {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(5),
                                pal.card_bg,
                            );
                        } else if is_active {
                            ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::same(5),
                                Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.55)),
                                StrokeKind::Inside,
                            );
                        }

                        let inner = rect.shrink2(Vec2::new(8.0, 0.0));
                        ui.painter().text(
                            Pos2::new(inner.left(), inner.center().y),
                            egui::Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(13.0),
                            text_col,
                        );
                        ui.painter().text(
                            Pos2::new(inner.right(), inner.center().y),
                            egui::Align2::RIGHT_CENTER,
                            right_badge,
                            FontId::proportional(11.5),
                            pal.text_muted,
                        );

                        if resp.clicked() {
                            jump_target = Some(*ch_idx);
                        }
                    }
                });
            });

        if jump_to_active {
            self.scroll_sidebar_to_active();
        }
        if let Some(ch_idx) = jump_target {
            self.jump_to_chapter(ch_idx, viewport_h);
        }
    }

    fn render_bottom_hud(&mut self, ctx: &Context, viewport_h: f64) {
        let pal = self.palette;

        if let Some(doc) = &self.ebook {
            let total_ch = doc.chapters.len();
            if total_ch == 0 {
                return;
            }
            let cur_idx = self.ebook_chapter_idx.min(total_ch - 1);
            let ch_title = elide_text(&doc.chapters[cur_idx].title, 36);
            let mut slider_ch = cur_idx + 1;
            let ch_scroll_frac = if self.ebook_max_scroll_y > 1.0 {
                (self.ebook_scroll_y / self.ebook_max_scroll_y).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let overall_pct = (((cur_idx as f32 + ch_scroll_frac) / total_ch as f32) * 100.0)
                .clamp(0.0, 100.0);
            let mut jump_to: Option<usize> = None;

            egui::TopBottomPanel::bottom("bottom_hud")
                .exact_height(BOTTOM_BAR_HEIGHT)
                .frame(
                    Frame::NONE
                        .fill(pal.bar_bg)
                        .inner_margin(Margin::symmetric(14, 6))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.label(
                            RichText::new(format!("{ch_title}  ·  Ch {} / {total_ch}", cur_idx + 1))
                                .size(12.5)
                                .color(pal.text_primary),
                        );

                        ui.add_space(12.0);
                        let avail = (ui.available_width() - 250.0).clamp(100.0, 520.0);
                        ui.spacing_mut().slider_width = avail;
                        if ui
                            .add(
                                Slider::new(&mut slider_ch, 1..=total_ch)
                                    .show_value(false)
                                    .trailing_fill(true),
                            )
                            .changed()
                        {
                            jump_to = Some(slider_ch.saturating_sub(1));
                        }

                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let pt = self.state.ebook_font_size.round() as i32;
                            ui.label(
                                RichText::new(format!("{pt} pt"))
                                    .size(12.0)
                                    .color(pal.accent),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(format!("{overall_pct:.1}%"))
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );
                        });
                    });
                });

            if let Some(target_idx) = jump_to {
                self.jump_to_chapter(target_idx, viewport_h);
            }
            return;
        }

        let Some(lib) = &self.library else {
            return;
        };
        let total = lib.page_count();
        if total == 0 {
            return;
        }
        let (global_idx, _) =
            self.engine
                .active_page_index(self.state.reading_mode, total, viewport_h);
        let page = &lib.pages[global_idx];
        let ch = &lib.chapters[page.chapter_index];
        let ch_name = ch.name.clone();
        let ch_start = ch.start_global_page;
        let ch_pages = ch.page_count.max(1);
        let current_page_1based = page.page_in_chapter + 1;
        let pal = self.palette;

        let mut slider_page = current_page_1based;

        egui::TopBottomPanel::bottom("bottom_hud")
            .exact_height(BOTTOM_BAR_HEIGHT)
            .frame(
                Frame::NONE
                    .fill(pal.bar_bg)
                    .inner_margin(Margin::symmetric(14, 6))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{ch_name}  ·  Page {current_page_1based} / {ch_pages}"
                        ))
                        .size(12.5)
                        .color(pal.text_primary),
                    );

                    ui.add_space(12.0);
                    let avail = (ui.available_width() - 250.0).clamp(100.0, 520.0);
                    ui.spacing_mut().slider_width = avail;
                    let slider_resp = ui.add(
                        Slider::new(&mut slider_page, 1..=ch_pages)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    if slider_resp.changed() {
                        let target_global = ch_start + slider_page.saturating_sub(1);
                        self.engine
                            .jump_to_page(target_global, 0.0, total, viewport_h);
                    }

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let zoom_pct = (self.state.zoom * 100.0).round() as i32;
                        ui.label(
                            RichText::new(format!(
                                "{} · {zoom_pct}%",
                                self.state.zoom_mode.short_label()
                            ))
                            .size(12.0)
                            .color(pal.accent),
                        );
                        ui.separator();
                        let pct = ((global_idx + 1) as f32 / total as f32) * 100.0;
                        ui.label(
                            RichText::new(format!("{} / {} ({pct:.1}%)", global_idx + 1, total))
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    });
                });
            });
    }

    fn render_settings_popup(&mut self, ctx: &Context) {
        if !self.show_settings {
            return;
        }
        let pal = self.palette;
        let mut open_recent: Option<PathBuf> = None;
        let mut theme_changed: Option<ReaderTheme> = None;
        let mut gap_changed: Option<f32> = None;
        let mut banners_toggled = false;
        let mut close_requested = false;

        egui::Window::new("Reader Settings")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-16.0, TOP_BAR_HEIGHT + 8.0))
            .fixed_size(Vec2::new(320.0, 440.0))
            .frame(
                Frame::window(&ctx.style())
                    .fill(pal.panel_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Reader Settings").strong().size(14.5));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Close").clicked() {
                            close_requested = true;
                        }
                    });
                });
                ui.separator();
                ui.add_space(4.0);

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Theme").size(12.5).color(pal.text_muted));
                        ui.horizontal(|ui| {
                            for theme in [
                                ReaderTheme::Charcoal,
                                ReaderTheme::OledBlack,
                                ReaderTheme::Sepia,
                            ] {
                                if ui
                                    .selectable_label(self.state.theme == theme, theme.label())
                                    .clicked()
                                {
                                    theme_changed = Some(theme);
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.label(RichText::new("Page Gap").size(12.5).color(pal.text_muted));
                        ui.horizontal(|ui| {
                            for gap in [0.0_f32, 8.0, 16.0] {
                                let selected = (self.state.page_gap - gap).abs() < 0.5;
                                if ui
                                    .selectable_label(selected, format!("{} px", gap as i32))
                                    .clicked()
                                {
                                    gap_changed = Some(gap);
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Scroll Speed")
                                    .size(12.5)
                                    .color(pal.text_muted),
                            );
                            let mut speed = self.state.scroll_speed;
                            if ui
                                .add(Slider::new(&mut speed, 0.3..=3.0).fixed_decimals(1))
                                .changed()
                            {
                                self.state.scroll_speed = speed;
                                self.mark_state_dirty();
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Auto-Scroll (px/s)")
                                    .size(12.5)
                                    .color(pal.text_muted),
                            );
                            let mut auto_spd = self.state.auto_scroll_speed;
                            if ui
                                .add(
                                    Slider::new(
                                        &mut auto_spd,
                                        MIN_AUTO_SCROLL_SPEED..=MAX_AUTO_SCROLL_SPEED,
                                    )
                                    .step_by(5.0)
                                    .fixed_decimals(0),
                                )
                                .changed()
                            {
                                self.state.auto_scroll_speed = auto_spd;
                                self.mark_state_dirty();
                            }
                        });
                        ui.horizontal(|ui| {
                            for (label, preset) in [
                                ("Slow", 80.0_f32),
                                ("Normal", 140.0_f32),
                                ("Fast", 240.0_f32),
                                ("Turbo", 400.0_f32),
                            ] {
                                let selected =
                                    (self.state.auto_scroll_speed - preset).abs() < 1.0;
                                if ui.selectable_label(selected, label).clicked() {
                                    self.state.auto_scroll_speed = preset;
                                    self.mark_state_dirty();
                                }
                            }
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(
                            RichText::new("Ebook Typography")
                                .strong()
                                .size(12.5)
                                .color(pal.text_primary),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Font Size").size(12.0).color(pal.text_muted));
                            let mut fs = self.state.ebook_font_size;
                            if ui
                                .add(
                                    Slider::new(&mut fs, MIN_EBOOK_FONT_SIZE..=MAX_EBOOK_FONT_SIZE)
                                        .step_by(1.0)
                                        .fixed_decimals(0)
                                        .suffix(" pt"),
                                )
                                .changed()
                            {
                                self.state.ebook_font_size = fs;
                                self.mark_state_dirty();
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Line Height")
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );
                            let mut lh = self.state.ebook_line_height;
                            if ui
                                .add(
                                    Slider::new(&mut lh, 1.2..=2.4)
                                        .step_by(0.05)
                                        .fixed_decimals(2),
                                )
                                .changed()
                            {
                                self.state.ebook_line_height = lh;
                                self.mark_state_dirty();
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Column Width")
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );
                            let mut cw = self.state.ebook_column_width;
                            if ui
                                .add(
                                    Slider::new(&mut cw, 460.0..=1300.0)
                                        .step_by(20.0)
                                        .fixed_decimals(0)
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                self.state.ebook_column_width = cw;
                                self.mark_state_dirty();
                            }
                        });

                        ui.add_space(6.0);
                        let mut banners = self.state.show_chapter_banners;
                        if ui
                            .checkbox(&mut banners, "Show chapter divider banners")
                            .changed()
                        {
                            self.state.show_chapter_banners = banners;
                            banners_toggled = true;
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "Cache: {} pages ({:.1} MB)",
                                self.loader.cached_count(),
                                self.loader.cached_megabytes()
                            ))
                            .size(11.5)
                            .color(pal.text_muted),
                        );

                        if !self.state.recent_folders.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Recent Items")
                                    .size(12.5)
                                    .color(pal.text_muted),
                            );
                            for path in &self.state.recent_folders {
                                let label = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());
                                if ui
                                    .selectable_label(false, label)
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    open_recent = Some(path.clone());
                                }
                            }
                        }
                    });
            });

        if close_requested {
            self.show_settings = false;
        }
        if let Some(theme) = theme_changed {
            self.state.theme = theme;
            self.palette = apply_theme(ctx, theme);
            self.mark_state_dirty();
        }
        if let Some(gap) = gap_changed {
            self.state.page_gap = gap;
            self.engine.mark_layout_dirty();
            self.mark_state_dirty();
        }
        if banners_toggled {
            self.engine.mark_layout_dirty();
            self.mark_state_dirty();
        }
        if let Some(path) = open_recent {
            if path.is_file() && is_supported_ebook(&path) {
                self.open_ebook(path, ctx);
            } else {
                self.open_folder(path, ctx);
            }
        }
    }

    fn render_shortcuts_modal(&mut self, ctx: &Context) {
        if !self.show_shortcuts {
            return;
        }
        let pal = self.palette;
        let mut close = false;
        egui::Window::new("Keyboard & Mouse Shortcuts")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(480.0, 485.0))
            .frame(
                Frame::window(&ctx.style())
                    .fill(pal.panel_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                let rows = [
                    ("Ctrl + Wheel / + / -", "Zoom (Comics) or Font Size (Ebooks)"),
                    ("0", "Reset zoom / font size to default"),
                    ("1 / 2 / 3 / 4", "Fit Width / Fit Height / Fit Page / 100%"),
                    ("Wheel / Up / Down / W / S", "Smooth scroll or vertical pan"),
                    ("Shift + Wheel / Drag", "Pan zoomed page horizontally/vertically"),
                    ("Left / Right / A / D", "Prev/Next page (Single) or chapter"),
                    ("[ / ]", "Previous / Next chapter"),
                    ("Space / PageDown / PageUp", "Pause Auto-Scroll or advance/back"),
                    ("Home / End", "Top / bottom of chapter"),
                    ("L", "Toggle Library / Reader"),
                    ("M", "Toggle Continuous Scroll / Single Page"),
                    ("P", "Toggle Auto-Scroll hands-free reading"),
                    (", / .", "Decrease / Increase Auto-Scroll speed"),
                    ("B", "Toggle chapter sidebar"),
                    ("H / Double-Click", "Toggle Zen mode (auto-hide bars)"),
                    ("F11 / F", "Toggle fullscreen"),
                    ("Ctrl + O / Ctrl+Shift+O", "Open Comic Folder / Open Ebook File"),
                ];
                egui::Grid::new("shortcuts_grid")
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (k, desc) in rows {
                            ui.label(RichText::new(k).strong().color(pal.accent));
                            ui.label(RichText::new(desc).color(pal.text_primary));
                            ui.end_row();
                        }
                    });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close (Esc)").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.show_shortcuts = false;
        }
    }

    fn render_welcome_screen(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let pal = self.palette;
        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(pal.panel_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.set_max_width(480.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("ComicFlow")
                                .strong()
                                .size(26.0)
                                .color(pal.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Seamless multi-chapter comic reader with locked zoom")
                                .size(14.0)
                                .color(pal.text_muted),
                        );
                        ui.add_space(18.0);

                        if let Some(err) = &self.load_error {
                            ui.label(
                                RichText::new(err)
                                    .size(13.0)
                                    .color(Color32::from_rgb(248, 113, 113)),
                            );
                            ui.add_space(12.0);
                        }

                        if ui
                            .button(RichText::new("  Open Comic Folder (Ctrl+O)  ").size(15.0))
                            .clicked()
                        {
                            self.open_folder_dialog(ctx);
                        }
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("Or drag & drop any comic folder onto this window")
                                .size(12.5)
                                .color(pal.text_muted),
                        );

                        if !self.state.recent_folders.is_empty() {
                            ui.add_space(16.0);
                            ui.separator();
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Recent Folders")
                                    .strong()
                                    .size(13.0)
                                    .color(pal.text_muted),
                            );
                            ui.add_space(6.0);
                            let recents = self.state.recent_folders.clone();
                            for path in recents.into_iter().take(5) {
                                if ui
                                    .button(path.display().to_string())
                                    .clicked()
                                {
                                    self.open_folder(path, ctx);
                                }
                            }
                        }
                    });
                });
        });
    }

    fn render_canvas(&mut self, ctx: &Context, dt: f32) {
        let pal = self.palette;
        let max_texture_side = ctx.input(|i| i.max_texture_side).min(8192) as u32;

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(pal.canvas_bg))
            .show(ctx, |ui| {
                if self.library.is_none() {
                    self.render_welcome_screen(ui, ctx);
                    return;
                }

                let canvas_rect = ui.available_rect_before_wrap();
                let vp_w = canvas_rect.width().max(100.0);
                let vp_h = canvas_rect.height().max(100.0);
                let response = ui.allocate_rect(canvas_rect, Sense::click_and_drag());
                let painter = ui.painter_at(canvas_rect);

                if response.double_clicked() {
                    self.zen_mode = !self.zen_mode;
                }

                // Drain background dimension probes & decoded images
                let dims_changed = if let Some(lib) = self.library.as_mut() {
                    self.loader.drain_events(ctx, lib)
                } else {
                    false
                };
                if dims_changed {
                    self.engine.mark_layout_dirty();
                }

                // Handle zoom & wheel inputs when pointer is over canvas (and not blocked by modal)
                let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
                let pointer_in_canvas = pointer_pos
                    .map(|p| canvas_rect.contains(p))
                    .unwrap_or(false);

                if !self.show_shortcuts {
                    let (zoom_delta, raw_scroll, smooth_scroll, ctrl_held, shift_held) =
                        ctx.input(|i| {
                            (
                                i.zoom_delta(),
                                i.raw_scroll_delta,
                                i.smooth_scroll_delta,
                                i.modifiers.ctrl,
                                i.modifiers.shift,
                            )
                        });

                    if pointer_in_canvas || !self.show_settings {
                        let anchor_y = pointer_pos
                            .filter(|p| canvas_rect.contains(*p))
                            .map(|p| (p.y - canvas_rect.top()) as f64)
                            .unwrap_or((vp_h * 0.5) as f64);

                        if (zoom_delta - 1.0).abs() > 1e-3 {
                            self.adjust_zoom(self.state.zoom * zoom_delta, Some(anchor_y));
                        } else if ctrl_held && raw_scroll.y.abs() > 0.1 {
                            let factor = 1.0 + (raw_scroll.y * 0.0025).clamp(-0.35, 0.35);
                            self.adjust_zoom(self.state.zoom * factor, Some(anchor_y));
                        } else if pointer_in_canvas && (smooth_scroll.y.abs() > 0.05 || smooth_scroll.x.abs() > 0.05) {
                            match self.state.reading_mode {
                                ReadingMode::ContinuousScroll => {
                                    if shift_held {
                                        self.engine.pan_x += smooth_scroll.y * 1.1;
                                    } else {
                                        let delta_y =
                                            -(smooth_scroll.y as f64) * 1.45 * (self.state.scroll_speed as f64);
                                        self.engine.add_scroll_delta(delta_y, vp_h as f64);
                                        self.engine.pan_x += smooth_scroll.x;
                                    }
                                }
                                ReadingMode::SinglePage => {
                                    if shift_held {
                                        self.engine.pan_x += smooth_scroll.y * 1.1;
                                    } else {
                                        self.handle_single_page_wheel(smooth_scroll.y, vp_w, vp_h);
                                        self.engine.pan_x += smooth_scroll.x;
                                    }
                                }
                            }
                        }
                    }
                }

                // Drag to pan
                if response.dragged() {
                    let delta = response.drag_delta();
                    self.engine.pan_x += delta.x;
                    match self.state.reading_mode {
                        ReadingMode::ContinuousScroll => {
                            let new_y = self.engine.scroll_y - delta.y as f64;
                            self.engine.set_scroll_immediate(new_y, vp_h as f64);
                        }
                        ReadingMode::SinglePage => {
                            self.engine.single_pan_y += delta.y;
                        }
                    }
                }

                let zoom_anchor = self.pending_zoom_anchor.take().or(Some(0.0));
                {
                    let lib = self.library.as_ref().unwrap();
                    self.engine.ensure_layout(
                        lib,
                        (vp_w, vp_h),
                        self.state.reading_mode,
                        self.state.zoom_mode,
                        self.state.zoom,
                        self.state.page_gap,
                        self.state.show_chapter_banners,
                        zoom_anchor,
                    );
                }

                if self.state.reading_mode == ReadingMode::ContinuousScroll {
                    if self.auto_scroll_active && !response.dragged() {
                        if self.engine.tick_auto_scroll(
                            dt,
                            self.state.auto_scroll_speed,
                            vp_h as f64,
                        ) {
                            ctx.request_repaint();
                        } else {
                            self.auto_scroll_active = false;
                            self.chapter_toast =
                                Some(("Reached end of comic".to_string(), Instant::now()));
                        }
                    }
                    if self.engine.tick_smooth_scroll(dt, vp_h as f64) {
                        ctx.request_repaint();
                    }
                }

                {
                    let lib = self.library.as_ref().unwrap();
                    self.engine.clamp_pan(
                        lib,
                        self.state.reading_mode,
                        (vp_w, vp_h),
                        self.state.zoom_mode,
                        self.state.zoom,
                    );
                }

                // Determine visible range and enqueue background decode/probe jobs
                let total_pages = self.library.as_ref().unwrap().page_count();
                let (center_idx, _) = self.engine.active_page_index(
                    self.state.reading_mode,
                    total_pages,
                    vp_h as f64,
                );
                let visible_range = match self.state.reading_mode {
                    ReadingMode::ContinuousScroll => self
                        .engine
                        .layout
                        .visible_page_range(self.engine.scroll_y, vp_h as f64)
                        .unwrap_or(0..=0),
                    ReadingMode::SinglePage => center_idx..=center_idx,
                };

                {
                    let lib = self.library.as_ref().unwrap();
                    self.loader.request_window(
                        lib,
                        visible_range.clone(),
                        center_idx,
                        max_texture_side,
                    );
                }
                let protected = visible_range.start().saturating_sub(2)
                    ..=(visible_range.end() + 4).min(total_pages.saturating_sub(1));
                self.loader.evict_if_needed(&protected);

                // Detect chapter transitions during continuous scroll for sidebar sync
                {
                    let lib = self.library.as_ref().unwrap();
                    let cur_ch = lib
                        .chapter_for_page(center_idx)
                        .map(|c| c.index);
                    if cur_ch != self.last_observed_chapter_idx {
                        self.last_observed_chapter_idx = cur_ch;
                    }
                }

                // Render visible pages
                match self.state.reading_mode {
                    ReadingMode::ContinuousScroll => {
                        self.render_continuous_pages(ui, &painter, canvas_rect, visible_range);
                        self.render_chapter_scrollbar(ui, &painter, canvas_rect, vp_h as f64);
                    }
                    ReadingMode::SinglePage => {
                        self.render_single_page(&painter, canvas_rect, center_idx);
                    }
                }

                // Render floating chapter transition toast pill
                if !draw_toast_pill(
                    ctx,
                    &painter,
                    Pos2::new(canvas_rect.center().x, canvas_rect.top() + 30.0),
                    &self.chapter_toast,
                    &pal,
                ) {
                    self.chapter_toast = None;
                }

                // Floating Auto-Scroll control pill
                self.render_auto_scroll_pill(ctx);

                // Drag & drop hover overlay
                let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
                if hovering_files {
                    painter.rect_filled(
                        canvas_rect,
                        CornerRadius::ZERO,
                        pal.accent.gamma_multiply(0.14),
                    );
                    painter.rect_stroke(
                        canvas_rect.shrink(12.0),
                        CornerRadius::same(12),
                        Stroke::new(2.0_f32, pal.accent),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        canvas_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop comic folder here to open",
                        FontId::proportional(20.0),
                        pal.text_primary,
                    );
                }
            });
    }

    fn handle_single_page_wheel(&mut self, scroll_delta_y: f32, vp_w: f32, vp_h: f32) {
        let Some(lib) = &self.library else {
            return;
        };
        let page = &lib.pages[self.engine.current_page];
        let (_, disp_h) = compute_page_display_size(
            page.dimensions,
            (vp_w, vp_h),
            self.state.zoom_mode,
            self.state.zoom,
        );
        let max_pan_y = ((disp_h - vp_h) * 0.5).max(0.0);

        if max_pan_y > 1.0 {
            let old_pan = self.engine.single_pan_y;
            let proposed = old_pan + scroll_delta_y * 1.3 * self.state.scroll_speed;
            let at_top = scroll_delta_y > 0.0 && old_pan >= max_pan_y - 1.0;
            let at_bottom = scroll_delta_y < 0.0 && old_pan <= -max_pan_y + 1.0;
            if !at_top && !at_bottom {
                self.engine.single_pan_y = proposed.clamp(-max_pan_y, max_pan_y);
                self.single_wheel_accum = 0.0;
                return;
            }
        }

        self.single_wheel_accum += scroll_delta_y;
        let threshold = 32.0;
        if self.single_wheel_accum <= -threshold {
            self.single_wheel_accum = 0.0;
            self.step_single_page(1);
        } else if self.single_wheel_accum >= threshold {
            self.single_wheel_accum = 0.0;
            self.step_single_page(-1);
        }
    }

    fn render_continuous_pages(
        &mut self,
        _ui: &mut egui::Ui,
        painter: &egui::Painter,
        canvas_rect: Rect,
        visible_range: std::ops::RangeInclusive<usize>,
    ) {
        let pal = self.palette;
        let scroll_y = self.engine.scroll_y;
        let center_x = canvas_rect.center().x + self.engine.pan_x;

        for idx in visible_range {
            if let Some(banner_world_y) = self.engine.layout.banner_top_y[idx] {
                let banner_top = canvas_rect.top() + (banner_world_y - scroll_y) as f32;
                let page_w = self.engine.layout.page_widths[idx] as f32;
                let banner_w = page_w.clamp(280.0, canvas_rect.width() - 32.0);
                let banner_rect = Rect::from_min_size(
                    Pos2::new(center_x - banner_w * 0.5, banner_top),
                    Vec2::new(banner_w, CHAPTER_BANNER_HEIGHT),
                );
                let lib = self.library.as_ref().unwrap();
                let ch = &lib.chapters[lib.pages[idx].chapter_index];
                draw_chapter_banner(painter, banner_rect, &ch.name, ch.page_count, &pal);
            }

            let top_y = canvas_rect.top() + (self.engine.layout.page_top_y[idx] - scroll_y) as f32;
            let w = self.engine.layout.page_widths[idx] as f32;
            let h = self.engine.layout.page_heights[idx] as f32;
            let page_rect = Rect::from_min_size(Pos2::new(center_x - w * 0.5, top_y), Vec2::new(w, h));

            self.draw_page_slot(painter, page_rect, idx);
        }
    }

    fn render_single_page(&mut self, painter: &egui::Painter, canvas_rect: Rect, page_idx: usize) {
        let lib = self.library.as_ref().unwrap();
        let page = &lib.pages[page_idx];
        let (w, h) = compute_page_display_size(
            page.dimensions,
            (canvas_rect.width(), canvas_rect.height()),
            self.state.zoom_mode,
            self.state.zoom,
        );
        let center = Pos2::new(
            canvas_rect.center().x + self.engine.pan_x,
            canvas_rect.center().y + self.engine.single_pan_y,
        );
        let page_rect = Rect::from_center_size(center, Vec2::new(w, h));
        self.draw_page_slot(painter, page_rect, page_idx);
    }

    fn draw_page_slot(&mut self, painter: &egui::Painter, rect: Rect, global_idx: usize) {
        let pal = self.palette;
        if let Some(tex) = self.loader.get_texture(global_idx) {
            painter.image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }

        painter.rect_filled(rect, CornerRadius::same(4), pal.card_bg);
        painter.rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, pal.border),
            StrokeKind::Inside,
        );

        let label = if let Some(err) = self.loader.get_error(global_idx) {
            format!("Unable to load image\n{err}")
        } else if let Some(lib) = &self.library {
            let page = &lib.pages[global_idx];
            let ch = &lib.chapters[page.chapter_index];
            format!("Loading {} · Page {}...", ch.name, page.page_in_chapter + 1)
        } else {
            "Loading...".to_string()
        };

        let text_color = if self.loader.get_error(global_idx).is_some() {
            Color32::from_rgb(248, 113, 113)
        } else {
            pal.text_muted
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            text_color,
        );
    }

    /// Slim right-edge scrollbar scoped to the current chapter so scrubbing 398 chapters stays precise.
    fn render_chapter_scrollbar(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        canvas_rect: Rect,
        vp_h: f64,
    ) {
        let Some(lib) = &self.library else {
            return;
        };
        let (active_page, _) =
            self.engine
                .active_page_index(ReadingMode::ContinuousScroll, lib.page_count(), vp_h);
        let ch_idx = lib.pages[active_page].chapter_index;
        let ch = &lib.chapters[ch_idx];
        let ch_first = ch.start_global_page;
        let ch_last = ch_first + ch.page_count.saturating_sub(1);

        let ch_top_y = self.engine.layout.banner_top_y[ch_first]
            .unwrap_or(self.engine.layout.page_top_y[ch_first]);
        let ch_bottom_y =
            self.engine.layout.page_top_y[ch_last] + self.engine.layout.page_heights[ch_last];
        let ch_span = (ch_bottom_y - ch_top_y).max(vp_h);
        let ch_max_scroll = (ch_bottom_y - vp_h).max(ch_top_y);

        let track_rect = Rect::from_min_max(
            Pos2::new(canvas_rect.right() - 14.0, canvas_rect.top() + 8.0),
            Pos2::new(canvas_rect.right() - 4.0, canvas_rect.bottom() - 8.0),
        );
        let resp = ui.interact(
            track_rect.expand2(Vec2::new(4.0, 0.0)),
            ui.id().with("chapter_scrollbar"),
            Sense::click_and_drag(),
        );

        let track_color = if resp.hovered() || resp.dragged() {
            self.palette.panel_bg.gamma_multiply(0.85)
        } else {
            self.palette.panel_bg.gamma_multiply(0.45)
        };
        painter.rect_filled(track_rect, CornerRadius::same(4), track_color);

        let thumb_ratio = (vp_h / ch_span).clamp(0.08, 1.0) as f32;
        let thumb_h = (track_rect.height() * thumb_ratio).max(28.0);
        let travel = (track_rect.height() - thumb_h).max(1.0);
        let progress = if ch_max_scroll > ch_top_y {
            ((self.engine.scroll_y - ch_top_y) / (ch_max_scroll - ch_top_y)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let thumb_top = track_rect.top() + travel * progress;
        let thumb_rect = Rect::from_min_size(
            Pos2::new(track_rect.left() + 1.0, thumb_top),
            Vec2::new(track_rect.width() - 2.0, thumb_h),
        );
        let thumb_col = if resp.hovered() || resp.dragged() {
            self.palette.accent
        } else {
            self.palette.text_muted.gamma_multiply(0.65)
        };
        painter.rect_filled(thumb_rect, CornerRadius::same(4), thumb_col);

        if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let frac = ((pos.y - track_rect.top() - thumb_h * 0.5) / travel).clamp(0.0, 1.0)
                    as f64;
                let target_y = ch_top_y + frac * (ch_max_scroll - ch_top_y).max(0.0);
                self.engine.set_scroll_immediate(target_y, vp_h);
            }
        }
    }

    fn render_auto_scroll_pill(&mut self, ctx: &Context) {
        if !self.auto_scroll_active {
            return;
        }
        let pal = self.palette;
        let bottom_bar_visible = !self.zen_mode
            || ctx.input(|i| {
                i.pointer
                    .hover_pos()
                    .map(|p| p.y >= ctx.screen_rect().bottom() - 52.0)
                    .unwrap_or(false)
            });
        let bottom_offset = if bottom_bar_visible {
            -(BOTTOM_BAR_HEIGHT + 14.0)
        } else {
            -16.0
        };
        egui::Area::new(egui::Id::new("auto_scroll_pill"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-24.0, bottom_offset))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(pal.bar_bg.gamma_multiply(0.92))
                    .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.75)))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let spd = self.state.auto_scroll_speed.round() as i32;
                            ui.label(
                                RichText::new(format!("▶ {spd} px/s"))
                                    .strong()
                                    .size(12.5)
                                    .color(pal.accent),
                            );
                            if ui
                                .small_button("-")
                                .on_hover_text("Slower (,)")
                                .clicked()
                            {
                                self.adjust_auto_scroll_speed(-25.0);
                            }
                            if ui
                                .small_button("+")
                                .on_hover_text("Faster (.)")
                                .clicked()
                            {
                                self.adjust_auto_scroll_speed(25.0);
                            }
                            if ui
                                .small_button("⏸")
                                .on_hover_text("Pause Auto-Scroll (P / Space)")
                                .clicked()
                            {
                                self.auto_scroll_active = false;
                                self.chapter_toast =
                                    Some(("Auto-Scroll Paused".to_string(), Instant::now()));
                            }
                        });
                    });
            });
    }

    fn render_ebook_canvas(&mut self, ctx: &Context, dt: f32) {
        let pal = self.palette;
        let mut jump_chapter: Option<usize> = None;
        let mut font_delta: Option<f32> = None;

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(pal.canvas_bg))
            .show(ctx, |ui| {
                let Some(doc) = &self.ebook else {
                    self.render_welcome_screen(ui, ctx);
                    return;
                };
                let ch_count = doc.chapters.len();
                if ch_count == 0 {
                    return;
                }
                let ch_idx = self.ebook_chapter_idx.min(ch_count - 1);
                let chapter = &doc.chapters[ch_idx];
                let prev_title = ch_idx
                    .checked_sub(1)
                    .and_then(|i| doc.chapters.get(i))
                    .map(|c| c.title.clone());
                let next_title = doc.chapters.get(ch_idx + 1).map(|c| c.title.clone());

                let canvas_rect = ui.available_rect_before_wrap();

                // Font zoom via Ctrl + Wheel
                let pointer_in_canvas = ctx
                    .input(|i| i.pointer.hover_pos())
                    .map(|p| canvas_rect.contains(p))
                    .unwrap_or(false);
                if !self.show_shortcuts && pointer_in_canvas {
                    let (zoom_delta, raw_scroll, ctrl_held) =
                        ctx.input(|i| (i.zoom_delta(), i.raw_scroll_delta, i.modifiers.ctrl));
                    if (zoom_delta - 1.0).abs() > 1e-3 {
                        font_delta = Some(if zoom_delta > 1.0 { 1.0 } else { -1.0 });
                    } else if ctrl_held && raw_scroll.y.abs() > 0.1 {
                        font_delta = Some(if raw_scroll.y > 0.0 { 1.0 } else { -1.0 });
                    }
                }

                // Auto-Scroll progression across chapters
                if self.auto_scroll_active {
                    let delta = self.state.auto_scroll_speed * dt;
                    if self.ebook_max_scroll_y > 1.0
                        && self.ebook_scroll_y < self.ebook_max_scroll_y - 0.5
                    {
                        self.ebook_scroll_y =
                            (self.ebook_scroll_y + delta).min(self.ebook_max_scroll_y);
                        self.ebook_scroll_dirty = true;
                        ctx.request_repaint();
                    } else if self.ebook_pending_scroll_frac.is_none() {
                        if ch_idx + 1 < ch_count {
                            jump_chapter = Some(ch_idx + 1);
                            ctx.request_repaint();
                        } else {
                            self.auto_scroll_active = false;
                            self.chapter_toast =
                                Some(("Reached end of book".to_string(), Instant::now()));
                        }
                    }
                }

                let avail_w = canvas_rect.width().max(260.0);
                let col_w = self.state.ebook_column_width.min((avail_w - 48.0).max(240.0));
                let side_pad = ((avail_w - col_w) * 0.5).max(16.0);
                let font_size = self.state.ebook_font_size;
                let line_h = font_size * self.state.ebook_line_height;

                let mut scroll_area = ScrollArea::vertical()
                    .id_salt(("ebook_reader_scroll", ch_idx))
                    .auto_shrink([false, false]);
                if self.ebook_scroll_dirty {
                    scroll_area = scroll_area.vertical_scroll_offset(self.ebook_scroll_y);
                    self.ebook_scroll_dirty = false;
                }

                let scroll_out = scroll_area.show(ui, |ui| {
                    ui.add_space(28.0);
                    ui.horizontal(|ui| {
                        ui.add_space(side_pad);
                        ui.vertical(|ui| {
                            ui.set_width(col_w);

                            if let Some(prev) = &prev_title {
                                if ui
                                    .small_button(format!("← {}", elide_text(prev, 32)))
                                    .clicked()
                                {
                                    jump_chapter = Some(ch_idx - 1);
                                }
                                ui.add_space(10.0);
                            }

                            ui.label(
                                RichText::new(&chapter.title)
                                    .strong()
                                    .size((font_size * 1.45).clamp(20.0, 54.0))
                                    .color(pal.accent),
                            );
                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(14.0);

                            for block in &chapter.blocks {
                                match block {
                                    TextBlock::Heading { level, text } => {
                                        let mult = match level {
                                            1 => 1.45,
                                            2 => 1.25,
                                            _ => 1.12,
                                        };
                                        ui.add_space(8.0);
                                        let mut job = egui::text::LayoutJob::default();
                                        job.wrap.max_width = col_w;
                                        job.append(
                                            text,
                                            0.0,
                                            egui::TextFormat {
                                                font_id: FontId::proportional(font_size * mult),
                                                color: pal.text_primary,
                                                line_height: Some(font_size * mult * 1.3),
                                                ..Default::default()
                                            },
                                        );
                                        ui.label(job);
                                        ui.add_space(10.0);
                                    }
                                    TextBlock::Paragraph(text) => {
                                        let mut job = egui::text::LayoutJob::default();
                                        job.wrap.max_width = col_w;
                                        job.append(
                                            text,
                                            0.0,
                                            egui::TextFormat {
                                                font_id: FontId::proportional(font_size),
                                                color: pal.text_primary,
                                                line_height: Some(line_h),
                                                ..Default::default()
                                            },
                                        );
                                        ui.label(job);
                                        ui.add_space((font_size * 0.68).max(10.0));
                                    }
                                    TextBlock::Quote(text) => {
                                        Frame::NONE
                                            .fill(pal.panel_bg)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(14, 10))
                                            .show(ui, |ui| {
                                                let mut job = egui::text::LayoutJob::default();
                                                job.wrap.max_width = (col_w - 30.0).max(160.0);
                                                job.append(
                                                    text,
                                                    0.0,
                                                    egui::TextFormat {
                                                        font_id: FontId::proportional(
                                                            font_size * 0.95,
                                                        ),
                                                        color: pal.text_muted,
                                                        line_height: Some(line_h * 0.95),
                                                        ..Default::default()
                                                    },
                                                );
                                                ui.label(job);
                                            });
                                        ui.add_space((font_size * 0.68).max(10.0));
                                    }
                                    TextBlock::Divider => {
                                        ui.add_space(8.0);
                                        ui.separator();
                                        ui.add_space(12.0);
                                    }
                                }
                            }

                            ui.add_space(20.0);
                            ui.separator();
                            ui.add_space(14.0);

                            ui.horizontal(|ui| {
                                if let Some(prev) = &prev_title {
                                    if ui
                                        .button(format!("← Prev: {}", elide_text(prev, 22)))
                                        .clicked()
                                    {
                                        jump_chapter = Some(ch_idx - 1);
                                    }
                                }
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(next) = &next_title {
                                        if ui
                                            .button(
                                                RichText::new(format!(
                                                    "Next: {} →",
                                                    elide_text(next, 24)
                                                ))
                                                .strong()
                                                .color(pal.accent),
                                            )
                                            .clicked()
                                        {
                                            jump_chapter = Some(ch_idx + 1);
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new("End of Book")
                                                .size(13.0)
                                                .color(pal.text_muted),
                                        );
                                    }
                                });
                            });
                            ui.add_space(44.0);
                        });
                    });
                });

                let max_scroll =
                    (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
                self.ebook_max_scroll_y = max_scroll;
                if let Some(frac) = self.ebook_pending_scroll_frac.take() {
                    self.ebook_scroll_y = (frac * max_scroll).clamp(0.0, max_scroll);
                    self.ebook_scroll_dirty = true;
                    ctx.request_repaint();
                } else {
                    self.ebook_scroll_y = scroll_out.state.offset.y.clamp(0.0, max_scroll);
                }

                // Double-click canvas background toggles Zen mode
                if pointer_in_canvas
                    && ctx.input(|i| {
                        i.pointer.button_double_clicked(egui::PointerButton::Primary)
                    })
                {
                    self.zen_mode = !self.zen_mode;
                }

                if !draw_toast_pill(
                    ctx,
                    ui.painter(),
                    Pos2::new(canvas_rect.center().x, canvas_rect.top() + 30.0),
                    &self.chapter_toast,
                    &pal,
                ) {
                    self.chapter_toast = None;
                }

                self.render_auto_scroll_pill(ctx);

                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    let painter = ui.painter();
                    painter.rect_filled(
                        canvas_rect,
                        CornerRadius::ZERO,
                        pal.accent.gamma_multiply(0.14),
                    );
                    painter.rect_stroke(
                        canvas_rect.shrink(12.0),
                        CornerRadius::same(12),
                        Stroke::new(2.0_f32, pal.accent),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        canvas_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop comic folder or ebook file here to open",
                        FontId::proportional(20.0),
                        pal.text_primary,
                    );
                }
            });

        if let Some(d) = font_delta {
            self.adjust_ebook_font_size(self.state.ebook_font_size + d);
        }
        if let Some(target_ch) = jump_chapter {
            self.jump_to_chapter(target_ch, 800.0);
        }
    }

    fn render_library_view(&mut self, ctx: &Context) {
        self.cover_loader.drain_events(ctx);
        let pal = self.palette;

        let mut open_target: Option<(PathBuf, MediaKind)> = None;
        let mut remove_target: Option<PathBuf> = None;
        let mut continue_reading = false;
        let mut trigger_add = false;
        let mut trigger_add_ebook = false;
        let mut trigger_scan = false;
        let mut sort_update: Option<LibrarySort> = None;
        let mut kind_update: Option<LibraryFilterKind> = None;

        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(pal.canvas_bg)
                    .inner_margin(Margin::symmetric(24, 18)),
            )
            .show(ctx, |ui| {
                let total_items = self.state.library_entries.len();
                let comic_count = self
                    .state
                    .library_entries
                    .iter()
                    .filter(|e| e.kind == MediaKind::ComicFolder)
                    .count();
                let ebook_count = total_items.saturating_sub(comic_count);

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Library")
                                .strong()
                                .size(22.0)
                                .color(pal.text_primary),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{total_items} items · {comic_count} comics · {ebook_count} ebooks"
                            ))
                            .size(12.5)
                            .color(pal.text_muted),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;

                        if let Some(active_title) = self.active_media_title() {
                            if ui
                                .button(
                                    RichText::new(format!(
                                        "Continue: {} →",
                                        elide_text(active_title, 20)
                                    ))
                                    .strong()
                                    .color(pal.accent),
                                )
                                .clicked()
                            {
                                continue_reading = true;
                            }
                            ui.separator();
                        }

                        for sort in [
                            LibrarySort::MostChapters,
                            LibrarySort::Title,
                            LibrarySort::LastRead,
                        ] {
                            if ui
                                .selectable_label(self.state.library_sort == sort, sort.label())
                                .clicked()
                            {
                                sort_update = Some(sort);
                            }
                        }

                        ui.separator();
                        for kf in [
                            LibraryFilterKind::Ebooks,
                            LibraryFilterKind::Comics,
                            LibraryFilterKind::All,
                        ] {
                            if ui
                                .selectable_label(self.library_filter_kind == kf, kf.label())
                                .clicked()
                            {
                                kind_update = Some(kf);
                            }
                        }

                        ui.separator();
                        if !self.library_filter.is_empty() && ui.small_button("×").clicked() {
                            self.library_filter.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.library_filter)
                                .hint_text("Search library...")
                                .desired_width(170.0),
                        );
                    });
                });

                ui.add_space(16.0);

                if let Some(err) = &self.load_error {
                    ui.label(
                        RichText::new(err)
                            .size(13.0)
                            .color(Color32::from_rgb(248, 113, 113)),
                    );
                    ui.add_space(8.0);
                }

                let entries: Vec<LibraryEntry> = self
                    .state
                    .sorted_library_entries_filtered(
                        &self.library_filter,
                        self.library_filter_kind,
                    )
                    .into_iter()
                    .cloned()
                    .collect();

                if entries.is_empty() {
                    ui.centered_and_justified(|ui| {
                        Frame::NONE
                            .fill(pal.panel_bg)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(28))
                            .show(ui, |ui| {
                                ui.set_max_width(480.0);
                                ui.vertical_centered(|ui| {
                                    let heading = if total_items == 0 {
                                        "Your Library is Empty"
                                    } else {
                                        "No Matching Comics or Ebooks Found"
                                    };
                                    ui.label(
                                        RichText::new(heading)
                                            .strong()
                                            .size(18.0)
                                            .color(pal.text_primary),
                                    );
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new("Add a comic folder, open an EPUB/PRC/MOBI/TXT ebook, or scan a folder.")
                                            .size(13.0)
                                            .color(pal.text_muted),
                                    );
                                    ui.add_space(16.0);
                                    ui.horizontal(|ui| {
                                        if ui.button("  + Add Comic  ").clicked() {
                                            trigger_add = true;
                                        }
                                        if ui.button("  + Add Ebook  ").clicked() {
                                            trigger_add_ebook = true;
                                        }
                                        if ui.button("  Scan Folder  ").clicked() {
                                            trigger_scan = true;
                                        }
                                    });
                                });
                            });
                    });
                } else {
                    let card_w = 192.0_f32;
                    let cover_h = 252.0_f32;
                    let card_h = 334.0_f32;
                    let gap = 18.0_f32;
                    let avail_w = ui.available_width().max(card_w);
                    let cols = ((avail_w + gap) / (card_w + gap)).floor().max(1.0) as usize;
                    let active_key = self
                        .library
                        .as_ref()
                        .map(|l| normalize_series_key(&l.root_path))
                        .or_else(|| {
                            self.ebook
                                .as_ref()
                                .map(|e| normalize_series_key(&e.file_path))
                        });

                    ScrollArea::vertical()
                        .id_salt("library_grid_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = gap;
                            for row in entries.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    for entry in row {
                                        let key = normalize_series_key(&entry.root_path);
                                        let is_current = active_key.as_deref() == Some(key.as_str());
                                        let exists = entry.root_path.exists();
                                        let progress =
                                            self.state.get_progress(&entry.root_path).cloned();

                                        let (card_rect, card_resp) = ui.allocate_exact_size(
                                            Vec2::new(card_w, card_h),
                                            Sense::click(),
                                        );
                                        let remove_rect = Rect::from_min_size(
                                            Pos2::new(
                                                card_rect.right() - 30.0,
                                                card_rect.top() + 8.0,
                                            ),
                                            Vec2::new(22.0, 22.0),
                                        );
                                        let remove_resp = ui.interact(
                                            remove_rect,
                                            ui.id().with(("lib_rm", &key)),
                                            Sense::click(),
                                        );
                                        let is_hovered =
                                            card_resp.hovered() || remove_resp.hovered();

                                        let painter = ui.painter();
                                        painter.rect_filled(
                                            card_rect,
                                            CornerRadius::same(10),
                                            pal.card_bg,
                                        );

                                        let cover_rect = Rect::from_min_size(
                                            card_rect.min,
                                            Vec2::new(card_w, cover_h),
                                        );
                                        if let Some(cover_path) = &entry.cover_path {
                                            if let Some(tex) =
                                                self.cover_loader.get_or_request(&key, cover_path)
                                            {
                                                let uv = cover_crop_uv(
                                                    tex.size_vec2(),
                                                    cover_rect.size(),
                                                );
                                                painter.image(
                                                    tex.id(),
                                                    cover_rect,
                                                    uv,
                                                    Color32::WHITE,
                                                );
                                            } else {
                                                draw_cover_placeholder(
                                                    painter,
                                                    cover_rect,
                                                    &entry.title,
                                                    &pal,
                                                );
                                            }
                                        } else {
                                            draw_cover_placeholder(
                                                painter,
                                                cover_rect,
                                                &entry.title,
                                                &pal,
                                            );
                                        }

                                        // Top-left format / chapter badge
                                        let badge_text = if entry.kind == MediaKind::EbookFile {
                                            let fmt = entry
                                                .format_badge
                                                .as_deref()
                                                .unwrap_or("EBOOK");
                                            format!("{fmt} · {} ch", entry.chapter_count)
                                        } else {
                                            format!("{} ch", entry.chapter_count)
                                        };
                                        let badge_w =
                                            (badge_text.len() as f32 * 6.4 + 14.0).max(46.0);
                                        let badge_rect = Rect::from_min_size(
                                            Pos2::new(
                                                cover_rect.left() + 8.0,
                                                cover_rect.top() + 8.0,
                                            ),
                                            Vec2::new(badge_w, 22.0),
                                        );
                                        painter.rect_filled(
                                            badge_rect,
                                            CornerRadius::same(11),
                                            Color32::from_rgba_unmultiplied(10, 12, 18, 200),
                                        );
                                        painter.text(
                                            badge_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            badge_text,
                                            FontId::proportional(11.5),
                                            Color32::from_rgb(236, 240, 248),
                                        );

                                        // Top-right remove button on hover
                                        if is_hovered {
                                            let rm_bg = if remove_resp.hovered() {
                                                Color32::from_rgba_unmultiplied(220, 68, 68, 230)
                                            } else {
                                                Color32::from_rgba_unmultiplied(14, 16, 22, 195)
                                            };
                                            painter.rect_filled(
                                                remove_rect,
                                                CornerRadius::same(11),
                                                rm_bg,
                                            );
                                            painter.text(
                                                remove_rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                "×",
                                                FontId::proportional(14.0),
                                                Color32::WHITE,
                                            );
                                        }

                                        // Progress bar directly below cover
                                        let is_ebook = entry.kind == MediaKind::EbookFile;
                                        let progress_ratio = if let Some(prog) = &progress {
                                            if is_ebook {
                                                if entry.chapter_count > 0 {
                                                    ((prog.global_page as f32
                                                        + prog.intra_page_offset.clamp(0.0, 1.0))
                                                        / entry.chapter_count as f32)
                                                        .clamp(0.0, 1.0)
                                                } else {
                                                    0.0
                                                }
                                            } else if entry.page_count > 0 {
                                                ((prog.global_page + 1) as f32
                                                    / entry.page_count as f32)
                                                    .clamp(0.0, 1.0)
                                            } else {
                                                0.0
                                            }
                                        } else {
                                            0.0
                                        };
                                        let is_completed = progress
                                            .as_ref()
                                            .map(|p| {
                                                if is_ebook {
                                                    entry.chapter_count > 0
                                                        && p.global_page + 1 >= entry.chapter_count
                                                        && p.intra_page_offset >= 0.90
                                                } else {
                                                    entry.page_count > 0
                                                        && p.global_page + 1 >= entry.page_count
                                                }
                                            })
                                            .unwrap_or(false);

                                        let bar_rect = Rect::from_min_size(
                                            Pos2::new(card_rect.left(), cover_rect.bottom()),
                                            Vec2::new(card_w, 4.0),
                                        );
                                        painter.rect_filled(
                                            bar_rect,
                                            CornerRadius::ZERO,
                                            pal.panel_bg,
                                        );
                                        if progress_ratio > 0.0 {
                                            let fill_rect = Rect::from_min_size(
                                                bar_rect.min,
                                                Vec2::new(card_w * progress_ratio, 4.0),
                                            );
                                            let fill_col = if is_completed {
                                                Color32::from_rgb(52, 211, 153)
                                            } else {
                                                pal.accent
                                            };
                                            painter.rect_filled(
                                                fill_rect,
                                                CornerRadius::ZERO,
                                                fill_col,
                                            );
                                        }

                                        // Footer title & progress summary
                                        let footer_top = bar_rect.bottom() + 10.0;
                                        painter.text(
                                            Pos2::new(card_rect.left() + 10.0, footer_top),
                                            egui::Align2::LEFT_TOP,
                                            elide_text(&entry.title, 21),
                                            FontId::proportional(14.0),
                                            if is_current {
                                                pal.accent
                                            } else {
                                                pal.text_primary
                                            },
                                        );

                                        let (sub_text, sub_col) = if !exists {
                                            (
                                                if is_ebook {
                                                    "File unavailable".to_string()
                                                } else {
                                                    "Folder unavailable".to_string()
                                                },
                                                Color32::from_rgb(248, 113, 113),
                                            )
                                        } else if is_completed {
                                            (
                                                "Completed".to_string(),
                                                Color32::from_rgb(52, 211, 153),
                                            )
                                        } else if let Some(prog) = &progress {
                                            let pct = (progress_ratio * 100.0).round() as i32;
                                            let ch_short = elide_text(&prog.chapter_name, 13);
                                            let page_lbl = if is_ebook {
                                                format!(
                                                    "{ch_short} · Ch {}/{} ({pct}%)",
                                                    prog.global_page + 1,
                                                    entry.chapter_count.max(1)
                                                )
                                            } else if prog.chapter_page_count > 0 {
                                                format!(
                                                    "{ch_short} · {}/{} ({pct}%)",
                                                    prog.page_in_chapter + 1,
                                                    prog.chapter_page_count
                                                )
                                            } else {
                                                format!(
                                                    "{ch_short} · p.{} ({pct}%)",
                                                    prog.page_in_chapter + 1
                                                )
                                            };
                                            (page_lbl, pal.text_muted)
                                        } else if let Some(author) = &entry.author {
                                            (
                                                format!("Unread · {}", elide_text(author, 18)),
                                                pal.text_muted,
                                            )
                                        } else if is_ebook {
                                            (
                                                format!("Unread · {} chapters", entry.chapter_count),
                                                pal.text_muted,
                                            )
                                        } else {
                                            (
                                                format!("Unread · {} pages", entry.page_count),
                                                pal.text_muted,
                                            )
                                        };

                                        painter.text(
                                            Pos2::new(
                                                card_rect.left() + 10.0,
                                                footer_top + 24.0,
                                            ),
                                            egui::Align2::LEFT_TOP,
                                            sub_text,
                                            FontId::proportional(12.0),
                                            sub_col,
                                        );
                                        painter.text(
                                            Pos2::new(
                                                card_rect.left() + 10.0,
                                                footer_top + 44.0,
                                            ),
                                            egui::Align2::LEFT_TOP,
                                            elide_text(&entry.root_path.display().to_string(), 27),
                                            FontId::proportional(10.5),
                                            pal.text_muted.gamma_multiply(0.72),
                                        );

                                        let border_stroke = if is_current || is_hovered {
                                            Stroke::new(1.5_f32, pal.accent)
                                        } else {
                                            Stroke::new(1.0_f32, pal.border)
                                        };
                                        painter.rect_stroke(
                                            card_rect,
                                            CornerRadius::same(10),
                                            border_stroke,
                                            StrokeKind::Inside,
                                        );

                                        let remove_clicked = remove_resp
                                            .on_hover_text("Remove from library (files stay on disk)")
                                            .clicked();
                                        let card_clicked = card_resp
                                            .on_hover_text(entry.root_path.display().to_string())
                                            .clicked();

                                        if remove_clicked {
                                            remove_target = Some(entry.root_path.clone());
                                        } else if card_clicked {
                                            open_target =
                                                Some((entry.root_path.clone(), entry.kind));
                                        }
                                    }
                                });
                            }
                        });
                }

                let panel_rect = ui.max_rect();
                if !draw_toast_pill(
                    ctx,
                    ui.painter(),
                    Pos2::new(panel_rect.center().x, panel_rect.top() + 26.0),
                    &self.chapter_toast,
                    &pal,
                ) {
                    self.chapter_toast = None;
                }

                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    let painter = ui.painter();
                    painter.rect_filled(
                        panel_rect,
                        CornerRadius::ZERO,
                        pal.accent.gamma_multiply(0.14),
                    );
                    painter.rect_stroke(
                        panel_rect.shrink(8.0),
                        CornerRadius::same(12),
                        Stroke::new(2.0_f32, pal.accent),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        panel_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop comic folders or ebook files here to add to Library",
                        FontId::proportional(20.0),
                        pal.text_primary,
                    );
                }
            });

        if let Some(sort) = sort_update {
            self.state.library_sort = sort;
            self.mark_state_dirty();
        }
        if let Some(kf) = kind_update {
            self.library_filter_kind = kf;
        }
        if continue_reading {
            self.switch_to_reader(ctx);
        }
        if trigger_add {
            self.open_folder_dialog(ctx);
        }
        if trigger_add_ebook {
            self.open_ebook_dialog(ctx);
        }
        if trigger_scan {
            self.scan_parent_folder_dialog(ctx);
        }
        if let Some(path) = remove_target {
            let key = normalize_series_key(&path);
            self.cover_loader.invalidate(&key);
            self.state.remove_library_entry(&path);
            self.mark_state_dirty();
        }
        if let Some((path, kind)) = open_target {
            if kind == MediaKind::EbookFile || (path.is_file() && is_supported_ebook(&path)) {
                self.open_ebook(path, ctx);
            } else {
                self.open_folder(path, ctx);
            }
        }
    }
}

fn elide_text(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn cover_crop_uv(tex_size: Vec2, target_size: Vec2) -> Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || target_size.x <= 0.0 || target_size.y <= 0.0 {
        return Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
    }
    let tex_aspect = tex_size.x / tex_size.y;
    let rect_aspect = target_size.x / target_size.y;
    if tex_aspect > rect_aspect {
        let keep = (rect_aspect / tex_aspect).clamp(0.1, 1.0);
        let pad = 0.5 * (1.0 - keep);
        Rect::from_min_max(Pos2::new(pad, 0.0), Pos2::new(1.0 - pad, 1.0))
    } else {
        let keep = (tex_aspect / rect_aspect).clamp(0.1, 1.0);
        let pad = 0.5 * (1.0 - keep);
        Rect::from_min_max(Pos2::new(0.0, pad), Pos2::new(1.0, 1.0 - pad))
    }
}

fn draw_cover_placeholder(
    painter: &egui::Painter,
    rect: Rect,
    title: &str,
    pal: &ThemePalette,
) {
    painter.rect_filled(rect, CornerRadius::ZERO, pal.panel_bg);
    let initial = title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "C".to_string());
    painter.text(
        rect.center() - Vec2::new(0.0, 10.0),
        egui::Align2::CENTER_CENTER,
        initial,
        FontId::proportional(42.0),
        pal.accent.gamma_multiply(0.65),
    );
    painter.text(
        rect.center() + Vec2::new(0.0, 26.0),
        egui::Align2::CENTER_CENTER,
        "Loading cover...",
        FontId::proportional(11.5),
        pal.text_muted,
    );
}

fn draw_toast_pill(
    ctx: &Context,
    painter: &egui::Painter,
    center: Pos2,
    toast: &Option<(String, Instant)>,
    pal: &ThemePalette,
) -> bool {
    let Some((msg, started)) = toast else {
        return true;
    };
    let elapsed = started.elapsed();
    if elapsed >= CHAPTER_TOAST_DURATION {
        return false;
    }
    let alpha = if elapsed > CHAPTER_TOAST_DURATION - Duration::from_millis(350) {
        let rem = (CHAPTER_TOAST_DURATION - elapsed).as_secs_f32() / 0.35;
        rem.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let pill_w = (msg.len() as f32 * 8.2 + 40.0).clamp(180.0, 440.0);
    let pill_rect = Rect::from_center_size(center, Vec2::new(pill_w, 32.0));
    painter.rect_filled(
        pill_rect,
        CornerRadius::same(16),
        pal.bar_bg.gamma_multiply(0.92 * alpha),
    );
    painter.rect_stroke(
        pill_rect,
        CornerRadius::same(16),
        Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.7 * alpha)),
        StrokeKind::Inside,
    );
    painter.text(
        pill_rect.center(),
        egui::Align2::CENTER_CENTER,
        msg,
        FontId::proportional(13.5),
        pal.text_primary.gamma_multiply(alpha),
    );
    ctx.request_repaint();
    true
}

fn draw_chapter_banner(
    painter: &egui::Painter,
    rect: Rect,
    chapter_name: &str,
    page_count: usize,
    pal: &ThemePalette,
) {
    painter.rect_filled(rect, CornerRadius::same(8), pal.panel_bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );
    let label = format!("──  {chapter_name}  ·  {page_count} pages  ──");
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.5),
        pal.accent,
    );
}

impl eframe::App for ComicFlowApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.loader.begin_frame();

        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame_time = now;

        let screen_rect = ctx.screen_rect();
        let viewport_h = (screen_rect.height() - TOP_BAR_HEIGHT - BOTTOM_BAR_HEIGHT).max(200.0) as f64;

        self.handle_drag_and_drop(ctx);
        self.handle_keyboard(ctx, viewport_h);

        let in_reader = self.active_view == ActiveView::Reader;
        let pointer_y = ctx.input(|i| i.pointer.hover_pos().map(|p| p.y));
        let show_top_bar = !in_reader
            || !self.zen_mode
            || self.show_settings
            || self.show_shortcuts
            || pointer_y.map(|y| y <= 56.0).unwrap_or(false);
        let show_bottom_bar = in_reader
            && (!self.zen_mode
                || pointer_y
                    .map(|y| y >= screen_rect.bottom() - 52.0)
                    .unwrap_or(false));

        if show_top_bar {
            self.render_top_bar(ctx, viewport_h);
        }
        if in_reader && !self.zen_mode {
            self.render_sidebar(ctx, viewport_h);
        }
        if show_bottom_bar {
            self.render_bottom_hud(ctx, viewport_h);
        }

        if in_reader {
            if self.ebook.is_some() {
                self.render_ebook_canvas(ctx, dt);
            } else {
                self.render_canvas(ctx, dt);
            }
        } else {
            self.render_library_view(ctx);
        }
        self.render_settings_popup(ctx);
        self.render_shortcuts_modal(ctx);

        self.maybe_autosave(viewport_h);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_progress_to_state(800.0);
        let _ = self.state.save();
    }
}
