# ComicFlow

A fast, 100% offline, pure-Rust Windows comic, manga, and manhua reader built with `eframe`/`egui` 0.31—designed for large multi-chapter image folders (hundreds of chapters and 10,000+ pages).

## Features

- **Comic Library / Bookshelf (`L`)**: Automatically tracks every comic folder you open with asynchronous cover thumbnails, chapter counts, reading progress bars, search & sorting (`Last Read`, `A–Z`, `Chapters`), and 1-click **Scan Folder** discovery for parent folders containing multiple series.
- **Locked Persistent Zoom**: Choose `Fit W` (default 75% width, normalizing varying page resolutions into one clean column), `Fit H`, `Fit Page`, or `100%` (`Original`), plus custom zoom (`20%–400%`). Your zoom mode and level stay locked across every page and chapter and persist across restarts.
- **Seamless Cross-Chapter Reading**:
  - **Continuous Scroll** (default): Scroll effortlessly across all chapters in one virtualized strip with optional chapter divider banners.
  - **Auto-Scroll (`P`)**: Hands-free continuous scrolling across chapters with adjustable speed (`20–1200 px/s`), presets (`Slow`, `Normal`, `Fast`, `Turbo`), and a floating mini control pill in Zen/Fullscreen mode.
  - **Single Page**: Flip pages smoothly across chapter boundaries without ever manually opening the next folder.
- **Zero-Jank Virtualized Engine**: Uses a binary-searched layout (`f64` coordinates), multi-threaded background JPEG/PNG/WebP/BMP/GIF decoding and header probing, zero-jump scroll anchoring, and a bounded LRU GPU texture cache (~256 MB / 45 pages).
- **Decimal-Aware Natural Sorting**: Orders chapters like `Chương 0 < Chương 1 < Chương 1.5 < Chương 2 < Chương 10 < Chương 10.2 < Chương 100`.
- **Auto-Resume, Themes & Vietnamese Support**: Automatically saves reading position per series to `%APPDATA%\ComicFlow\state.json`, with Charcoal Dark, OLED Black, and Sepia themes, Windows 11 dark titlebar, and crisp Vietnamese diacritics.

## Keyboard & Mouse Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl + Wheel` / `+` / `-` | Zoom in / out (locked across chapters) |
| `0` | Reset zoom to mode default |
| `1` / `2` / `3` / `4` | `Fit Width` / `Fit Height` / `Fit Page` / `100%` |
| `Wheel` / `Up` / `Down` / `W` / `S` | Smooth scroll or vertical pan |
| `Shift + Wheel` / Drag | Pan horizontally / vertically |
| `Left` / `Right` / `A` / `D` | Prev/Next page (Single) or chapter (Scroll) |
| `[` / `]` | Previous / Next chapter |
| `Space` / `PageDown` / `PageUp` | Pause Auto-Scroll (when active) or advance / go back |
| `Home` / `End` | First / last page of current chapter |
| `L` | Toggle Comic Library / Reader |
| `M` | Toggle Continuous Scroll / Single Page |
| `P` | Toggle Auto-Scroll (hands-free reading) |
| `,` / `.` | Decrease / Increase Auto-Scroll speed (`±25 px/s`) |
| `B` | Toggle chapter sidebar |
| `H` / Double-click | Toggle Zen mode |
| `F11` / `F` | Toggle fullscreen |
| `Ctrl + O` | Open comic folder (or drag & drop onto window) |
| `?` / `F1` | Toggle shortcuts help |

## Build & Package

```powershell
# Run unit tests & self-check
cargo test
cargo run -- --self-check

# Build standalone EXE, ZIP, and SHA256SUMS.txt into dist/
.\scripts\build-release.ps1 -Version v1.0.0

# Generate Microsoft Store PNG assets & build MSIX package into dist/
python scripts/generate-assets.py
.\scripts\package-msix.ps1
```

## Documentation & Legal

- [Privacy Policy](PRIVACY.md)
- [Microsoft Store Launch Guide](STORE_LAUNCH_GUIDE.md)
- [MIT License](LICENSE)
