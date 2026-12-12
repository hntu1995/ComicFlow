use std::path::Path;

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

use crate::state::ReaderTheme;

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub dark: bool,
    pub canvas_bg: Color32,
    pub panel_bg: Color32,
    pub bar_bg: Color32,
    pub card_bg: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
}

impl ThemePalette {
    pub fn for_theme(theme: ReaderTheme) -> Self {
        match theme {
            ReaderTheme::Charcoal => Self {
                dark: true,
                canvas_bg: Color32::from_rgb(16, 17, 20),
                panel_bg: Color32::from_rgb(24, 26, 32),
                bar_bg: Color32::from_rgb(20, 22, 27),
                card_bg: Color32::from_rgb(31, 34, 42),
                border: Color32::from_rgb(50, 55, 68),
                accent: Color32::from_rgb(96, 165, 250),
                text_primary: Color32::from_rgb(236, 240, 248),
                text_muted: Color32::from_rgb(148, 158, 178),
            },
            ReaderTheme::OledBlack => Self {
                dark: true,
                canvas_bg: Color32::from_rgb(0, 0, 0),
                panel_bg: Color32::from_rgb(12, 12, 14),
                bar_bg: Color32::from_rgb(8, 8, 10),
                card_bg: Color32::from_rgb(20, 20, 24),
                border: Color32::from_rgb(42, 42, 50),
                accent: Color32::from_rgb(56, 189, 248),
                text_primary: Color32::from_rgb(240, 244, 250),
                text_muted: Color32::from_rgb(142, 148, 162),
            },
            ReaderTheme::Sepia => Self {
                dark: false,
                canvas_bg: Color32::from_rgb(238, 228, 206),
                panel_bg: Color32::from_rgb(246, 239, 223),
                bar_bg: Color32::from_rgb(232, 221, 198),
                card_bg: Color32::from_rgb(252, 247, 236),
                border: Color32::from_rgb(206, 191, 164),
                accent: Color32::from_rgb(168, 88, 38),
                text_primary: Color32::from_rgb(56, 44, 32),
                text_muted: Color32::from_rgb(120, 102, 82),
            },
        }
    }
}

pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded_any = false;

    let candidates = [
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("segoe_sym", r"C:\Windows\Fonts\seguisym.ttf"),
    ];

    for (name, path_str) in candidates {
        let path = Path::new(path_str);
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), FontData::from_owned(bytes).into());
            if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                if name == "segoe_ui" {
                    prop.insert(0, name.to_string());
                } else {
                    prop.push(name.to_string());
                }
            }
            loaded_any = true;
        }
    }

    if loaded_any {
        ctx.set_fonts(fonts);
    }
}

pub fn apply_theme(ctx: &egui::Context, theme: ReaderTheme) -> ThemePalette {
    let pal = ThemePalette::for_theme(theme);
    let mut visuals = if pal.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.window_fill = pal.panel_bg;
    visuals.panel_fill = pal.panel_bg;
    visuals.faint_bg_color = pal.card_bg;
    visuals.extreme_bg_color = pal.canvas_bg;
    visuals.override_text_color = Some(pal.text_primary);
    visuals.selection.bg_fill = pal.accent.gamma_multiply(if pal.dark { 0.30 } else { 0.20 });
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent);

    visuals.widgets.noninteractive.bg_fill = pal.panel_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.inactive.bg_fill = pal.card_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.hovered.bg_fill = pal.accent.gamma_multiply(0.18);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.active.bg_fill = pal.accent.gamma_multiply(0.28);
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    ctx.set_visuals(visuals);
    pal
}

#[cfg(windows)]
pub fn apply_dwm_dark_titlebar(cc: &eframe::CreationContext<'_>, dark: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{BOOL, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};

    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut core::ffi::c_void);
    let val = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&val as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn apply_dwm_dark_titlebar(_cc: &eframe::CreationContext<'_>, _dark: bool) {}

/// Generates a crisp 64x64 RGBA window icon showing an open comic book emblem.
pub fn generate_app_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Rounded square background
            let corner_r = 14.0_f32;
            let dx = (fx - 32.0).abs() - (32.0 - corner_r);
            let dy = (fy - 32.0).abs() - (32.0 - corner_r);
            let outside_dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - corner_r;

            let idx = ((y * size + x) * 4) as usize;
            if outside_dist > 0.6 {
                continue;
            }
            let alpha = ((0.6 - outside_dist).clamp(0.0, 1.0) * 255.0) as u8;

            // Dark indigo gradient base
            let t = (fx + fy) / 128.0;
            let mut r = (22.0 + t * 18.0) as u8;
            let mut g = (30.0 + t * 24.0) as u8;
            let mut b = (54.0 + t * 44.0) as u8;

            // Open comic book pages in center
            let in_left_page = (12.0..=30.0).contains(&fx) && (17.0..=47.0).contains(&fy);
            let in_right_page = (34.0..=52.0).contains(&fx) && (17.0..=47.0).contains(&fy);
            let in_spine = (30.5..=33.5).contains(&fx) && (19.0..=48.0).contains(&fy);

            if in_left_page || in_right_page {
                r = 236;
                g = 242;
                b = 252;

                // Subtle comic panel lines inside pages
                let panel_top = (21.0..=29.0).contains(&fy);
                let panel_bot = (32.0..=42.0).contains(&fy);
                let left_col = (15.0..=27.0).contains(&fx);
                let right_col = (37.0..=49.0).contains(&fx);
                if (left_col || right_col) && (panel_top || panel_bot) {
                    r = 96;
                    g = 165;
                    b = 250;
                }
            } else if in_spine {
                r = 56;
                g = 189;
                b = 248;
            }

            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = alpha;
        }
    }

    (rgba, size, size)
}
