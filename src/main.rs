#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::{Path, PathBuf};

use comicflow::app::ComicFlowApp;
use comicflow::library::ComicLibrary;
use comicflow::loader::decode_single_for_check;
use comicflow::theme::generate_app_icon_rgba;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some("--self-check") {
        let code = if let Some(custom_path) = args.get(1) {
            run_self_check(PathBuf::from(custom_path))
        } else {
            run_self_contained_check()
        };
        std::process::exit(code);
    }

    let initial_folder = args.into_iter().next().map(PathBuf::from);

    let (icon_rgba, icon_w, icon_h) = generate_app_icon_rgba();
    let viewport = egui::ViewportBuilder::default()
        .with_title("ComicFlow")
        .with_inner_size([1280.0, 860.0])
        .with_min_inner_size([720.0, 520.0])
        .with_icon(egui::IconData {
            rgba: icon_rgba,
            width: icon_w,
            height: icon_h,
        });

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "ComicFlow",
        options,
        Box::new(move |cc| Ok(Box::new(ComicFlowApp::new(cc, initial_folder)))),
    )
}

fn create_sample_image(path: &Path, width: u32, height: u32, color: [u8; 4]) -> Result<(), String> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    rgb.save(path)
        .map_err(|e| format!("Failed to save sample image '{}': {e}", path.display()))
}

fn run_self_contained_check() -> i32 {
    let temp_root = std::env::temp_dir().join(format!(
        "comicflow-self-check-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&temp_root);

    let series_dir = temp_root.join("Sample Comic");
    let ch0 = series_dir.join("Chương 0");
    let ch1 = series_dir.join("Chương 1");
    let ch15 = series_dir.join("Chương 1.5");

    for dir in [&ch0, &ch1, &ch15] {
        if let Err(e) = fs::create_dir_all(dir) {
            eprintln!("self_check_setup_error={e}");
            let _ = fs::remove_dir_all(&temp_root);
            return 1;
        }
    }

    let samples = [
        (ch0.join("000.jpg"), 64, 96, [40, 90, 180, 255]),
        (ch0.join("001.jpg"), 64, 96, [50, 110, 200, 255]),
        (ch1.join("000.jpg"), 96, 128, [120, 70, 160, 255]),
        (ch15.join("000.png"), 80, 120, [40, 160, 130, 255]),
    ];
    for (path, w, h, col) in samples {
        if let Err(e) = create_sample_image(&path, w, h, col) {
            eprintln!("self_check_setup_error={e}");
            let _ = fs::remove_dir_all(&temp_root);
            return 1;
        }
    }

    let code = run_self_check(series_dir);
    let _ = fs::remove_dir_all(&temp_root);
    code
}

fn run_self_check(target: PathBuf) -> i32 {
    println!("self_check_target={}", target.display());
    let lib = match ComicLibrary::load(target) {
        Ok(lib) => lib,
        Err(err) => {
            eprintln!("library_load_error={err}");
            return 1;
        }
    };

    println!(
        "title={} chapters={} pages={}",
        lib.title,
        lib.chapters.len(),
        lib.page_count()
    );

    let preview: Vec<&str> = lib
        .chapters
        .iter()
        .take(6)
        .map(|c| c.name.as_str())
        .collect();
    println!("opening_chapters={preview:?}");

    let mut sample_indices: Vec<usize> = Vec::new();
    if let Some(ch0) = lib.chapters.first() {
        let last_of_ch0 = ch0.start_global_page + ch0.page_count.saturating_sub(1);
        sample_indices.push(last_of_ch0);
    }
    if let Some(ch1) = lib.chapters.get(1) {
        sample_indices.push(ch1.start_global_page);
    }
    if let Some(decimal_ch) = lib.chapters.iter().find(|c| c.name.contains('.')) {
        sample_indices.push(decimal_ch.start_global_page);
    }
    sample_indices.sort_unstable();
    sample_indices.dedup();

    for idx in sample_indices {
        let page = &lib.pages[idx];
        let ch = &lib.chapters[page.chapter_index];
        match decode_single_for_check(&page.path) {
            Ok((w, h)) => {
                println!(
                    "decoded_ok chapter={} page={} dims={}x{}",
                    ch.name, page.file_name, w, h
                );
            }
            Err(err) => {
                eprintln!("decode_error={err}");
                return 1;
            }
        }
    }

    0
}
