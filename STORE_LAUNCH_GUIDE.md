# Microsoft Store Launch Guide — ComicFlow

Follow these steps to publish **ComicFlow - Comic & Manga Reader** to the Microsoft Store via Partner Center.

---

## 1. Reserve the App Name in Partner Center

1. Sign in to **Microsoft Partner Center** → **Apps and games** → **New product** → **MSIX or PWA app**.
2. Reserve the app name (for example, `ComicFlow - Comic & Manga Reader`).
3. Open **Product management → Product Identity** and verify the values match `msix/AppxManifest.xml`:
   - **Package/Identity/Name**: `hntu1995.ComicFlow` (update `msix/AppxManifest.xml` if Partner Center assigns a different suffix)
   - **Package/Identity/Publisher**: `CN=D253D1A8-135B-45EA-BF00-97D5AEB86634`
   - **PackageDisplayName**: `ComicFlow - Comic & Manga Reader`
   - **PublisherDisplayName**: `hntu1995`

---

## 2. Build & Pack the Store `.msix`

Ensure the Windows 10/11 SDK (`makeappx.exe`) and Rust toolchain are installed, then run from the repository root:

```powershell
# Regenerate PNG logos/tiles if you customized scripts/generate-assets.py
python scripts/generate-assets.py

# Build release binary and pack the unsigned Store MSIX
.\scripts\package-msix.ps1
```

This creates:
- `dist\ComicFlow_1.0.0.0_x64.msix` (upload this **unsigned** `.msix` directly to Partner Center — Microsoft signs Store packages with your Store certificate).

### Optional: Local Sideload Test

To test installing the `.msix` locally on Windows 11 before uploading:

```powershell
.\scripts\package-msix.ps1 -SelfSign
```

Double-click `dist\ComicFlow_1.0.0.0_x64.msix` (after trusting the generated dev certificate in **Local Machine → Trusted Root Certification Authorities** if needed).

---

## 3. Partner Center Submission Checklist

| Field | Value |
|---|---|
| **Package** | `dist\ComicFlow_1.0.0.0_x64.msix` |
| **Store Listing Icon (300×300)** | `msix\Assets\StoreListingIcon300.png` |
| **Category** | Books & reference / Entertainment |
| **Pricing & Availability** | Free |
| **Privacy Policy URL** | `https://github.com/hntu1995/ComicFlow/blob/main/PRIVACY.md` |
| **Support / Website URL** | `https://github.com/hntu1995/ComicFlow` |
| **System Requirements** | Windows 10 version 2004 (19041) or Windows 11, x64 |
| **Capabilities Disclosure** | Uses `runFullTrust` solely to open user-selected local comic image folders and ebook files (`rfd` file/folder picker / drag-and-drop) and save local progress in `%APPDATA%\ComicFlow\state.json`. Zero network access or telemetry. |

---

## 4. Ready-to-Paste Store Listing Copy

**Short Description:**
> Fast, offline Windows comic, manga, and ebook reader (EPUB, PRC, MOBI, AZW, TXT) with a visual bookshelf library, locked persistent zoom, hands-free Auto-Scroll, and seamless cross-chapter reading.

**Key Features:**
- **Unified Comic & Ebook Library**: Automatically tracks every comic folder and ebook file (`.epub`, `.prc`, `.mobi`, `.azw`, `.txt`, `.html`) you open with cover thumbnails, format badges, search, sorting, and per-series progress bars.
- **Locked Persistent Zoom**: Keep `Fit Width`, `Fit Height`, `Fit Page`, or `100%` (`20%–400%`) locked across every page and chapter—automatically normalizing mixed image resolutions into one clean column.
- **Seamless Cross-Chapter Reading**: Scroll continuously across hundreds of chapters without manual folder switching, or flip pages in Single Page mode across chapter boundaries.
- **Hands-Free Auto-Scroll**: Built-in smooth auto-scroll (`20–1200 px/s`) with quick presets (`Slow`, `Normal`, `Fast`, `Turbo`) and a floating Zen-mode control pill.
- **Fast on 10,000+ Pages**: Multi-threaded background image decoding, header probing, zero-jump scroll anchoring, and bounded GPU texture caching.
- **100% Offline & Private**: Zero telemetry, zero accounts, and full English & Vietnamese UI/font support.
