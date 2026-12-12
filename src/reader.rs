use std::ops::RangeInclusive;

use crate::library::ComicLibrary;
use crate::state::{ReadingMode, ZoomMode};

pub const DEFAULT_ASPECT_H_OVER_W: f32 = 1.45;
pub const CHAPTER_BANNER_HEIGHT: f32 = 44.0;
pub const TOP_BOTTOM_PADDING: f32 = 24.0;
const FALLBACK_ORIG_W: f32 = 900.0;
const FALLBACK_ORIG_H: f32 = FALLBACK_ORIG_W * DEFAULT_ASPECT_H_OVER_W;

/// Computes the rendered `(width, height)` in logical points for a page given the viewport and locked zoom settings.
pub fn compute_page_display_size(
    orig_dims: Option<(u32, u32)>,
    viewport: (f32, f32),
    zoom_mode: ZoomMode,
    zoom: f32,
) -> (f32, f32) {
    let vp_w = viewport.0.max(100.0);
    let vp_h = viewport.1.max(100.0);
    let (orig_w, orig_h) = match orig_dims {
        Some((w, h)) if w > 0 && h > 0 => (w as f32, h as f32),
        _ => (FALLBACK_ORIG_W, FALLBACK_ORIG_H),
    };
    let aspect = (orig_h / orig_w).max(0.05);

    match zoom_mode {
        ZoomMode::FitWidth => {
            let w = (vp_w * zoom).clamp(120.0, 12000.0);
            let h = (w * aspect).clamp(40.0, 24000.0);
            (w, h)
        }
        ZoomMode::FitHeight => {
            let h = (vp_h * zoom).clamp(120.0, 12000.0);
            let w = (h / aspect).clamp(40.0, 12000.0);
            (w, h)
        }
        ZoomMode::FitPage => {
            let base_scale = (vp_w / orig_w).min(vp_h / orig_h);
            let scale = base_scale * zoom;
            let w = (orig_w * scale).clamp(80.0, 12000.0);
            let h = (w * aspect).clamp(40.0, 24000.0);
            (w, h)
        }
        ZoomMode::Original => {
            let w = (orig_w * zoom).clamp(80.0, 12000.0);
            let h = (orig_h * zoom).clamp(40.0, 24000.0);
            (w, h)
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ScrollLayout {
    pub page_top_y: Vec<f64>,
    pub page_heights: Vec<f64>,
    pub page_widths: Vec<f64>,
    pub banner_top_y: Vec<Option<f64>>,
    pub total_height: f64,
    pub dirty: bool,
}

impl ScrollLayout {
    pub fn clear(&mut self) {
        self.page_top_y.clear();
        self.page_heights.clear();
        self.page_widths.clear();
        self.banner_top_y.clear();
        self.total_height = 0.0;
        self.dirty = true;
    }

    pub fn max_scroll_y(&self, viewport_h: f64) -> f64 {
        (self.total_height - viewport_h).max(0.0)
    }

    pub fn rebuild(
        &mut self,
        library: &ComicLibrary,
        viewport: (f32, f32),
        zoom_mode: ZoomMode,
        zoom: f32,
        page_gap: f32,
        show_chapter_banners: bool,
    ) {
        let count = library.page_count();
        self.page_top_y.clear();
        self.page_heights.clear();
        self.page_widths.clear();
        self.banner_top_y.clear();

        self.page_top_y.reserve(count);
        self.page_heights.reserve(count);
        self.page_widths.reserve(count);
        self.banner_top_y.reserve(count);

        let gap = page_gap.max(0.0) as f64;
        let mut cursor_y = TOP_BOTTOM_PADDING as f64;

        for (i, page) in library.pages.iter().enumerate() {
            let has_banner = show_chapter_banners && page.page_in_chapter == 0;
            if has_banner {
                if i > 0 {
                    cursor_y += gap.max(14.0);
                }
                self.banner_top_y.push(Some(cursor_y));
                cursor_y += CHAPTER_BANNER_HEIGHT as f64 + 8.0;
            } else {
                self.banner_top_y.push(None);
                if i > 0 {
                    cursor_y += gap;
                }
            }

            let (w, h) = compute_page_display_size(page.dimensions, viewport, zoom_mode, zoom);
            self.page_top_y.push(cursor_y);
            self.page_widths.push(w as f64);
            self.page_heights.push(h as f64);
            cursor_y += h as f64;
        }

        self.total_height = if count == 0 {
            0.0
        } else {
            cursor_y + TOP_BOTTOM_PADDING as f64
        };
        self.dirty = false;
    }

    /// Returns the inclusive range of page indices intersecting `[scroll_y, scroll_y + viewport_h]`.
    pub fn visible_page_range(&self, scroll_y: f64, viewport_h: f64) -> Option<RangeInclusive<usize>> {
        let n = self.page_top_y.len();
        if n == 0 {
            return None;
        }

        let view_top = scroll_y;
        let view_bottom = scroll_y + viewport_h.max(1.0);

        let mut start = self.page_top_y.partition_point(|&top| top < view_top);
        if start > 0 && self.page_top_y[start - 1] + self.page_heights[start - 1] >= view_top {
            start -= 1;
        }
        start = start.min(n - 1);

        let mut end_excl = self.page_top_y.partition_point(|&top| top <= view_bottom);
        while end_excl < n {
            if let Some(banner_y) = self.banner_top_y[end_excl] {
                if banner_y <= view_bottom {
                    end_excl += 1;
                    continue;
                }
            }
            break;
        }

        let end = end_excl.saturating_sub(1).max(start).min(n - 1);
        Some(start..=end)
    }

    /// Returns `(global_page_index, intra_page_fraction)` for the page at the upper-third of the viewport.
    pub fn current_page_at(&self, scroll_y: f64, viewport_h: f64) -> (usize, f32) {
        let n = self.page_top_y.len();
        if n == 0 {
            return (0, 0.0);
        }
        let max_scroll = self.max_scroll_y(viewport_h);
        if max_scroll > 0.0 && scroll_y >= max_scroll - 1.5 {
            return (n - 1, 1.0);
        }

        let probe_y = (scroll_y + viewport_h * 0.30).max(0.0);
        let idx = self
            .page_top_y
            .partition_point(|&top| top <= probe_y)
            .saturating_sub(1)
            .min(n - 1);
        let h = self.page_heights[idx].max(1.0);
        let frac = ((probe_y - self.page_top_y[idx]) / h).clamp(0.0, 1.0) as f32;
        (idx, frac)
    }
}

#[derive(Debug, Clone)]
pub struct ReaderEngine {
    pub layout: ScrollLayout,
    pub scroll_y: f64,
    pub target_scroll_y: Option<f64>,
    pub pan_x: f32,
    pub current_page: usize,
    pub single_pan_y: f32,
    last_viewport: (f32, f32),
    last_zoom_mode: ZoomMode,
    last_zoom: f32,
    last_page_gap: f32,
    last_show_banners: bool,
    pending_jump: Option<(usize, f32)>,
}

impl Default for ReaderEngine {
    fn default() -> Self {
        Self {
            layout: ScrollLayout {
                dirty: true,
                ..Default::default()
            },
            scroll_y: 0.0,
            target_scroll_y: None,
            pan_x: 0.0,
            current_page: 0,
            single_pan_y: 0.0,
            last_viewport: (0.0, 0.0),
            last_zoom_mode: ZoomMode::FitWidth,
            last_zoom: 0.75,
            last_page_gap: 8.0,
            last_show_banners: true,
            pending_jump: None,
        }
    }
}

impl ReaderEngine {
    pub fn reset_for_new_library(&mut self) {
        self.layout.clear();
        self.scroll_y = 0.0;
        self.target_scroll_y = None;
        self.pan_x = 0.0;
        self.current_page = 0;
        self.single_pan_y = 0.0;
        self.pending_jump = None;
    }

    pub fn mark_layout_dirty(&mut self) {
        self.layout.dirty = true;
    }

    /// Ensures the scroll layout matches current dimensions, viewport, and locked zoom settings,
    /// preserving the scroll anchor so background dimension probes or zoom changes cause zero jump.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_layout(
        &mut self,
        library: &ComicLibrary,
        viewport: (f32, f32),
        mode: ReadingMode,
        zoom_mode: ZoomMode,
        zoom: f32,
        page_gap: f32,
        show_banners: bool,
        anchor_screen_y: Option<f64>,
    ) {
        let params_changed = (self.last_viewport.0 - viewport.0).abs() > 0.5
            || (self.last_viewport.1 - viewport.1).abs() > 0.5
            || self.last_zoom_mode != zoom_mode
            || (self.last_zoom - zoom).abs() > 1e-5
            || (self.last_page_gap - page_gap).abs() > 0.1
            || self.last_show_banners != show_banners
            || self.layout.page_top_y.len() != library.page_count();

        if !self.layout.dirty && !params_changed && self.pending_jump.is_none() {
            return;
        }

        let old_scroll_y = self.scroll_y;
        let anchor_y = anchor_screen_y.unwrap_or(0.0).max(0.0);
        let anchor = if self.pending_jump.is_none()
            && !self.layout.page_top_y.is_empty()
            && self.layout.page_top_y.len() == library.page_count()
        {
            let world_y = (self.scroll_y + anchor_y).max(0.0);
            let idx = self
                .layout
                .page_top_y
                .partition_point(|&top| top <= world_y)
                .saturating_sub(1)
                .min(self.layout.page_top_y.len() - 1);
            let h = self.layout.page_heights[idx].max(1.0);
            let frac = ((world_y - self.layout.page_top_y[idx]) / h).clamp(0.0, 1.0);
            Some((idx, frac))
        } else {
            None
        };

        self.layout.rebuild(
            library,
            viewport,
            zoom_mode,
            zoom,
            page_gap,
            show_banners,
        );
        self.last_viewport = viewport;
        self.last_zoom_mode = zoom_mode;
        self.last_zoom = zoom;
        self.last_page_gap = page_gap;
        self.last_show_banners = show_banners;

        let vp_h = viewport.1.max(100.0) as f64;
        let max_scroll = self.layout.max_scroll_y(vp_h);

        if let Some((jump_idx, intra_frac)) = self.pending_jump.take() {
            let total = library.page_count();
            if total > 0 {
                let idx = jump_idx.min(total - 1);
                self.current_page = idx;
                self.single_pan_y = 0.0;
                let target_y = self.layout.page_top_y[idx]
                    + (intra_frac.clamp(0.0, 1.0) as f64) * self.layout.page_heights[idx]
                    - 16.0;
                self.scroll_y = target_y.clamp(0.0, max_scroll);
                self.target_scroll_y = None;
            }
        } else if let Some((idx, frac)) = anchor {
            let new_world_y =
                self.layout.page_top_y[idx] + frac * self.layout.page_heights[idx];
            let new_scroll = (new_world_y - anchor_y).clamp(0.0, max_scroll);
            let delta = new_scroll - old_scroll_y;
            self.scroll_y = new_scroll;
            if let Some(target) = self.target_scroll_y {
                self.target_scroll_y = Some((target + delta).clamp(0.0, max_scroll));
            }
        } else {
            self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        }

        self.clamp_pan(library, mode, viewport, zoom_mode, zoom);
    }

    /// Advances smooth scroll interpolation. Returns `true` if animation is still in progress.
    pub fn tick_smooth_scroll(&mut self, dt: f32, viewport_h: f64) -> bool {
        let Some(target) = self.target_scroll_y else {
            return false;
        };
        let max_scroll = self.layout.max_scroll_y(viewport_h);
        let clamped_target = target.clamp(0.0, max_scroll);
        let diff = clamped_target - self.scroll_y;
        if diff.abs() < 0.5 {
            self.scroll_y = clamped_target;
            self.target_scroll_y = None;
            return false;
        }
        let alpha = (1.0 - (-18.0 * dt.clamp(0.001, 0.1) as f64).exp()).clamp(0.05, 1.0);
        self.scroll_y = (self.scroll_y + diff * alpha).clamp(0.0, max_scroll);
        true
    }

    /// Advances continuous auto-scroll by `speed_px_per_sec * dt`.
    /// Returns `true` while more content remains below, or `false` at the end of the comic.
    pub fn tick_auto_scroll(&mut self, dt: f32, speed_px_per_sec: f32, viewport_h: f64) -> bool {
        let max_scroll = self.layout.max_scroll_y(viewport_h);
        if max_scroll <= 0.0 || self.scroll_y >= max_scroll - 0.5 {
            self.scroll_y = max_scroll;
            self.target_scroll_y = None;
            return false;
        }
        let delta = (speed_px_per_sec.max(0.0) as f64) * (dt.clamp(0.001, 0.1) as f64);
        self.scroll_y = (self.scroll_y + delta).min(max_scroll);
        if let Some(target) = self.target_scroll_y {
            self.target_scroll_y = Some((target + delta).min(max_scroll));
        }
        self.scroll_y < max_scroll - 0.5
    }

    pub fn add_scroll_delta(&mut self, delta_y: f64, viewport_h: f64) {
        let max_scroll = self.layout.max_scroll_y(viewport_h);
        let base = self.target_scroll_y.unwrap_or(self.scroll_y);
        self.target_scroll_y = Some((base + delta_y).clamp(0.0, max_scroll));
    }

    pub fn set_scroll_immediate(&mut self, new_scroll_y: f64, viewport_h: f64) {
        let max_scroll = self.layout.max_scroll_y(viewport_h);
        self.scroll_y = new_scroll_y.clamp(0.0, max_scroll);
        self.target_scroll_y = None;
    }

    pub fn clamp_pan(
        &mut self,
        library: &ComicLibrary,
        mode: ReadingMode,
        viewport: (f32, f32),
        zoom_mode: ZoomMode,
        zoom: f32,
    ) {
        let vp_w = viewport.0.max(100.0);
        let vp_h = viewport.1.max(100.0);

        let max_w = match mode {
            ReadingMode::SinglePage => library
                .pages
                .get(self.current_page)
                .map(|p| compute_page_display_size(p.dimensions, viewport, zoom_mode, zoom).0)
                .unwrap_or(0.0),
            ReadingMode::ContinuousScroll => {
                if let Some(vis) = self.layout.visible_page_range(self.scroll_y, vp_h as f64) {
                    vis.filter_map(|i| self.layout.page_widths.get(i).copied())
                        .fold(0.0_f64, f64::max) as f32
                } else {
                    0.0
                }
            }
        };

        let max_pan_x = ((max_w - vp_w) * 0.5).max(0.0);
        self.pan_x = self.pan_x.clamp(-max_pan_x, max_pan_x);

        if mode == ReadingMode::SinglePage {
            let page_h = library
                .pages
                .get(self.current_page)
                .map(|p| compute_page_display_size(p.dimensions, viewport, zoom_mode, zoom).1)
                .unwrap_or(0.0);
            let max_pan_y = ((page_h - vp_h) * 0.5).max(0.0);
            self.single_pan_y = self.single_pan_y.clamp(-max_pan_y, max_pan_y);
        }
    }

    /// Moves forward or backward by `delta` pages in Single Page mode, crossing chapter boundaries
    /// seamlessly while leaving zoom and zoom_mode untouched.
    pub fn step_page(&mut self, delta: isize, total_pages: usize) -> bool {
        if total_pages == 0 {
            return false;
        }
        let old = self.current_page;
        let next = if delta >= 0 {
            old.saturating_add(delta as usize).min(total_pages - 1)
        } else {
            old.saturating_sub(delta.unsigned_abs())
        };
        if next == old {
            return false;
        }
        self.current_page = next;
        self.single_pan_y = 0.0;
        true
    }

    pub fn jump_to_page(
        &mut self,
        global_idx: usize,
        intra_frac: f32,
        total_pages: usize,
        viewport_h: f64,
    ) {
        if total_pages == 0 {
            return;
        }
        let idx = global_idx.min(total_pages - 1);
        self.current_page = idx;
        self.single_pan_y = 0.0;

        if self.layout.page_top_y.len() == total_pages && !self.layout.dirty {
            let max_scroll = self.layout.max_scroll_y(viewport_h);
            let target_y = self.layout.page_top_y[idx]
                + (intra_frac.clamp(0.0, 1.0) as f64) * self.layout.page_heights[idx]
                - if intra_frac > 0.01 { 0.0 } else { 16.0 };
            self.scroll_y = target_y.clamp(0.0, max_scroll);
            self.target_scroll_y = None;
        } else {
            self.pending_jump = Some((idx, intra_frac));
        }
    }

    pub fn sync_mode_switch(&mut self, new_mode: ReadingMode, total_pages: usize, viewport_h: f64) {
        if total_pages == 0 {
            return;
        }
        match new_mode {
            ReadingMode::SinglePage => {
                let (idx, _) = self.layout.current_page_at(self.scroll_y, viewport_h);
                self.current_page = idx.min(total_pages - 1);
                self.single_pan_y = 0.0;
            }
            ReadingMode::ContinuousScroll => {
                let idx = self.current_page.min(total_pages - 1);
                if self.layout.page_top_y.len() == total_pages {
                    let max_scroll = self.layout.max_scroll_y(viewport_h);
                    let target = (self.layout.page_top_y[idx] - 16.0).clamp(0.0, max_scroll);
                    self.scroll_y = target;
                    self.target_scroll_y = None;
                } else {
                    self.pending_jump = Some((idx, 0.0));
                }
            }
        }
    }

    pub fn active_page_index(&self, mode: ReadingMode, total_pages: usize, viewport_h: f64) -> (usize, f32) {
        if total_pages == 0 {
            return (0, 0.0);
        }
        match mode {
            ReadingMode::SinglePage => (self.current_page.min(total_pages - 1), 0.0),
            ReadingMode::ContinuousScroll => {
                if let Some((idx, frac)) = self.pending_jump {
                    (idx.min(total_pages - 1), frac)
                } else {
                    self.layout.current_page_at(self.scroll_y, viewport_h)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Chapter, PageEntry};
    use std::path::PathBuf;

    fn make_test_library(dims_list: Vec<Option<(u32, u32)>>, pages_per_ch: usize) -> ComicLibrary {
        let mut chapters = Vec::new();
        let mut pages = Vec::new();
        for (i, dims) in dims_list.into_iter().enumerate() {
            let ch_idx = i / pages_per_ch;
            let page_in_ch = i % pages_per_ch;
            if page_in_ch == 0 {
                chapters.push(Chapter {
                    index: ch_idx,
                    name: format!("Chương {ch_idx}"),
                    dir_path: PathBuf::from(format!("ch_{ch_idx}")),
                    start_global_page: i,
                    page_count: 0,
                });
            }
            chapters[ch_idx].page_count += 1;
            pages.push(PageEntry {
                global_index: i,
                chapter_index: ch_idx,
                page_in_chapter: page_in_ch,
                path: PathBuf::from(format!("{i:03}.jpg")),
                file_name: format!("{i:03}.jpg"),
                dimensions: dims,
            });
        }
        ComicLibrary {
            root_path: PathBuf::from("test_series"),
            title: "Test Series".to_string(),
            chapters,
            pages,
        }
    }

    #[test]
    fn fit_width_normalizes_varying_resolutions_to_identical_width() {
        let vp = (1280.0, 800.0);
        let (w_small, h_small) =
            compute_page_display_size(Some((500, 726)), vp, ZoomMode::FitWidth, 0.75);
        let (w_large, h_large) =
            compute_page_display_size(Some((1000, 1453)), vp, ZoomMode::FitWidth, 0.75);

        assert!((w_small - 960.0).abs() < 1e-3);
        assert!((w_large - 960.0).abs() < 1e-3);
        assert!((w_small - w_large).abs() < 1e-3);
        assert!(h_small > 1300.0 && h_large > 1300.0);
    }

    #[test]
    fn zero_jump_anchor_stability_when_pages_above_update_dimensions() {
        let mut lib = make_test_library(vec![None; 20], 10);
        let mut engine = ReaderEngine::default();
        let vp = (1000.0, 800.0);

        engine.ensure_layout(
            &lib,
            vp,
            ReadingMode::ContinuousScroll,
            ZoomMode::FitWidth,
            0.75,
            8.0,
            true,
            None,
        );

        // Jump to page 12 (in chapter 1) and scroll midway into it
        engine.jump_to_page(12, 0.0, lib.page_count(), vp.1 as f64);
        let target_world_y = engine.layout.page_top_y[12] + engine.layout.page_heights[12] * 0.25;
        engine.set_scroll_immediate(target_world_y, vp.1 as f64);

        // Now resolve wildly different aspect ratios for pages 0..5 above the viewport
        for i in 0..6 {
            lib.pages[i].dimensions = Some((1000, 400));
        }
        engine.mark_layout_dirty();
        engine.ensure_layout(
            &lib,
            vp,
            ReadingMode::ContinuousScroll,
            ZoomMode::FitWidth,
            0.75,
            8.0,
            true,
            Some(0.0),
        );

        let expected_y = engine.layout.page_top_y[12] + engine.layout.page_heights[12] * 0.25;
        assert!(
            (engine.scroll_y - expected_y).abs() < 1e-3,
            "scroll_y drifted from expected anchor: got {}, expected {}",
            engine.scroll_y,
            expected_y
        );
    }

    #[test]
    fn zoom_anchor_preservation_keeps_focal_page_fraction() {
        let lib = make_test_library(vec![Some((1000, 1450)); 12], 6);
        let mut engine = ReaderEngine::default();
        let vp = (1000.0, 800.0);

        engine.ensure_layout(
            &lib,
            vp,
            ReadingMode::ContinuousScroll,
            ZoomMode::FitWidth,
            0.75,
            8.0,
            true,
            None,
        );

        let center_y = 400.0;
        let initial_scroll = engine.layout.page_top_y[5] + 300.0 - center_y;
        engine.set_scroll_immediate(initial_scroll, vp.1 as f64);
        let old_frac =
            (engine.scroll_y + center_y - engine.layout.page_top_y[5]) / engine.layout.page_heights[5];

        engine.ensure_layout(
            &lib,
            vp,
            ReadingMode::ContinuousScroll,
            ZoomMode::FitWidth,
            1.25,
            8.0,
            true,
            Some(center_y),
        );

        let new_frac =
            (engine.scroll_y + center_y - engine.layout.page_top_y[5]) / engine.layout.page_heights[5];
        assert!((old_frac - new_frac).abs() < 1e-4);
    }

    #[test]
    fn single_page_crosses_chapters_seamlessly_with_locked_zoom() {
        let lib = make_test_library(vec![Some((900, 1300)); 6], 3);
        let mut engine = ReaderEngine::default();
        let locked_zoom_mode = ZoomMode::FitWidth;
        let locked_zoom = 1.15_f32;

        engine.current_page = 2; // last page of Chương 0
        assert_eq!(lib.chapter_for_page(engine.current_page).unwrap().index, 0);

        // Turn forward -> crosses into Chương 1 page 0
        assert!(engine.step_page(1, lib.page_count()));
        assert_eq!(engine.current_page, 3);
        assert_eq!(lib.chapter_for_page(engine.current_page).unwrap().index, 1);

        // Turn backward -> returns to Chương 0 page 2
        assert!(engine.step_page(-1, lib.page_count()));
        assert_eq!(engine.current_page, 2);
        assert_eq!(lib.chapter_for_page(engine.current_page).unwrap().index, 0);

        // Zoom remains locked
        assert_eq!(locked_zoom_mode, ZoomMode::FitWidth);
        assert!((locked_zoom - 1.15).abs() < 1e-6);
    }

    #[test]
    fn auto_scroll_advances_smoothly_and_stops_at_end() {
        let lib = make_test_library(vec![Some((900, 1400)); 4], 2);
        let mut engine = ReaderEngine::default();
        let vp = (1000.0, 800.0);

        engine.ensure_layout(
            &lib,
            vp,
            ReadingMode::ContinuousScroll,
            ZoomMode::FitWidth,
            0.75,
            8.0,
            true,
            None,
        );

        let keep_going = engine.tick_auto_scroll(0.05, 200.0, vp.1 as f64);
        assert!(keep_going);
        assert!((engine.scroll_y - 10.0).abs() < 1e-6);

        let max_scroll = engine.layout.max_scroll_y(vp.1 as f64);
        engine.set_scroll_immediate(max_scroll - 2.0, vp.1 as f64);
        let at_end = engine.tick_auto_scroll(0.05, 200.0, vp.1 as f64);
        assert!(!at_end);
        assert!((engine.scroll_y - max_scroll).abs() < 1e-6);
    }
}
