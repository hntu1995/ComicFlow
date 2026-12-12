use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use mobi::headers::{Compression, Encryption, ExthRecord, TextEncoding};
use mobi::Mobi;
use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use crate::state::default_state_path;

const SUPPORTED_EBOOK_EXTENSIONS: [&str; 9] = [
    "epub", "prc", "mobi", "azw", "azw3", "txt", "html", "htm", "md",
];

const MAX_CHAPTER_CHARS: usize = 40_000;
const CHUNK_TARGET_CHARS: usize = 25_000;

/// Checks whether `path` has a supported ebook file extension (case-insensitive).
pub fn is_supported_ebook(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EBOOK_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EbookFormat {
    Epub,
    MobiPrc,
    PlainText,
    Html,
}

impl EbookFormat {
    pub fn badge_label(self) -> &'static str {
        match self {
            EbookFormat::Epub => "EPUB",
            EbookFormat::MobiPrc => "PRC/MOBI",
            EbookFormat::PlainText => "TXT",
            EbookFormat::Html => "HTML",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextBlock {
    Heading { level: u8, text: String },
    Paragraph(String),
    Quote(String),
    Divider,
}

impl TextBlock {
    pub fn char_len(&self) -> usize {
        match self {
            TextBlock::Heading { text, .. } => text.chars().count(),
            TextBlock::Paragraph(t) | TextBlock::Quote(t) => t.chars().count(),
            TextBlock::Divider => 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EbookChapter {
    pub index: usize,
    pub title: String,
    pub blocks: Vec<TextBlock>,
    pub char_count: usize,
}

#[derive(Debug, Clone)]
pub struct EbookDocument {
    pub file_path: PathBuf,
    pub title: String,
    pub author: Option<String>,
    pub format: EbookFormat,
    pub chapters: Vec<EbookChapter>,
    pub cover_bytes: Option<Vec<u8>>,
}

impl EbookDocument {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Err(format!("File does not exist: {}", path.display()));
        }
        if !path.is_file() {
            return Err(format!("Path is not a file: {}", path.display()));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "epub" => load_epub(path),
            "prc" | "mobi" | "azw" | "azw3" => load_mobi_prc(path),
            "html" | "htm" => load_html_file(path),
            "txt" | "md" => load_plain_text(path),
            _ => Err(format!("Unsupported ebook format: .{}", ext)),
        }
    }

    pub fn format_badge(&self) -> String {
        let ext = self
            .file_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_default();
        match ext.as_str() {
            "PRC" | "MOBI" | "AZW" | "AZW3" | "EPUB" | "TXT" | "MD" | "HTML" | "HTM" => ext,
            _ => self.format.badge_label().to_string(),
        }
    }

    pub fn total_chars(&self) -> usize {
        self.chapters.iter().map(|c| c.char_count).sum()
    }
}

pub fn looks_like_image(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    // JPEG
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return true;
    }
    // PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return true;
    }
    // GIF
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    // WebP
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return true;
    }
    // BMP
    if bytes.starts_with(b"BM") {
        return true;
    }
    false
}

fn fnv1a_64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Persists extracted cover image bytes into `%APPDATA%\ComicFlow\covers\<hash>.img`
/// so `CoverLoader` can load ebook covers identically to comic covers.
pub fn cache_ebook_cover(series_key: &str, cover_bytes: &[u8]) -> Option<PathBuf> {
    if !looks_like_image(cover_bytes) {
        return None;
    }
    let state_path = default_state_path();
    let covers_dir = state_path.parent()?.join("covers");
    fs::create_dir_all(&covers_dir).ok()?;
    let filename = format!("{:016x}.img", fnv1a_64(series_key));
    let out_path = covers_dir.join(filename);
    fs::write(&out_path, cover_bytes).ok()?;
    Some(out_path)
}

/// Decodes common named HTML entities and numeric decimal/hex character references.
pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx + 1..];
        if let Some(semi_idx) = after_amp.find(';') {
            if semi_idx <= 16 {
                let entity = &after_amp[..semi_idx];
                if let Some(decoded) = decode_single_entity(entity) {
                    out.push_str(&decoded);
                    rest = &after_amp[semi_idx + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" => Some("'".to_string()),
        "nbsp" => Some(" ".to_string()),
        "mdash" => Some("—".to_string()),
        "ndash" => Some("–".to_string()),
        "hellip" => Some("…".to_string()),
        "lsquo" => Some("‘".to_string()),
        "rsquo" => Some("’".to_string()),
        "ldquo" => Some("“".to_string()),
        "rdquo" => Some("”".to_string()),
        "laquo" => Some("«".to_string()),
        "raquo" => Some("»".to_string()),
        "copy" => Some("©".to_string()),
        "reg" => Some("®".to_string()),
        "trade" => Some("™".to_string()),
        _ if entity.starts_with('#') => {
            let num_str = &entity[1..];
            let code = if let Some(hex) = num_str
                .strip_prefix('x')
                .or_else(|| num_str.strip_prefix('X'))
            {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                num_str.parse::<u32>().ok()?
            };
            char::from_u32(code).map(|c| c.to_string())
        }
        _ => None,
    }
}

fn push_normalized_block(out: &mut Vec<TextBlock>, raw_text: &mut String, kind: BlockTarget) {
    let decoded = decode_html_entities(raw_text);
    raw_text.clear();
    let collapsed = collapse_whitespace(&decoded);
    if collapsed.is_empty() {
        return;
    }
    match kind {
        BlockTarget::Heading(level) => out.push(TextBlock::Heading {
            level: level.clamp(1, 3),
            text: collapsed,
        }),
        BlockTarget::Quote => out.push(TextBlock::Quote(collapsed)),
        BlockTarget::Paragraph => out.push(TextBlock::Paragraph(collapsed)),
    }
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockTarget {
    Heading(u8),
    Quote,
    Paragraph,
}

/// Parses HTML/XHTML content into structured `TextBlock`s for native typography rendering.
pub fn parse_html_to_blocks(html: &str) -> Vec<TextBlock> {
    let mut blocks = Vec::new();
    let mut current_text = String::new();
    let mut current_target = BlockTarget::Paragraph;
    let mut in_quote = false;
    let mut skip_depth: usize = 0;

    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // HTML comment <!-- ... -->
            if html[i..].starts_with("<!--") {
                if let Some(end_rel) = html[i + 4..].find("-->") {
                    i += 4 + end_rel + 3;
                    continue;
                }
            }

            if let Some(gt_rel) = html[i..].find('>') {
                let tag_raw = &html[i + 1..i + gt_rel];
                i += gt_rel + 1;

                let trimmed = tag_raw.trim();
                if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
                    continue;
                }
                let is_closing = trimmed.starts_with('/');
                let is_self_closing = trimmed.ends_with('/');
                let name_slice = trimmed
                    .trim_start_matches('/')
                    .trim_end_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();

                if name_slice.is_empty() {
                    continue;
                }

                if matches!(
                    name_slice.as_str(),
                    "head" | "style" | "script" | "title"
                ) {
                    if is_closing {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else if !is_self_closing {
                        skip_depth += 1;
                    }
                    continue;
                }

                if skip_depth > 0 {
                    continue;
                }

                match name_slice.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let lvl = name_slice[1..].parse::<u8>().unwrap_or(2).min(3);
                        if is_closing {
                            push_normalized_block(
                                &mut blocks,
                                &mut current_text,
                                BlockTarget::Heading(lvl),
                            );
                            current_target = if in_quote {
                                BlockTarget::Quote
                            } else {
                                BlockTarget::Paragraph
                            };
                        } else {
                            push_normalized_block(&mut blocks, &mut current_text, current_target);
                            current_target = BlockTarget::Heading(lvl);
                        }
                    }
                    "blockquote" => {
                        if is_closing {
                            push_normalized_block(
                                &mut blocks,
                                &mut current_text,
                                BlockTarget::Quote,
                            );
                            in_quote = false;
                            current_target = BlockTarget::Paragraph;
                        } else {
                            push_normalized_block(&mut blocks, &mut current_text, current_target);
                            in_quote = true;
                            current_target = BlockTarget::Quote;
                        }
                    }
                    "hr" => {
                        push_normalized_block(&mut blocks, &mut current_text, current_target);
                        if blocks.last() != Some(&TextBlock::Divider) {
                            blocks.push(TextBlock::Divider);
                        }
                    }
                    "br" => {
                        if !current_text.trim().is_empty() {
                            push_normalized_block(&mut blocks, &mut current_text, current_target);
                        }
                    }
                    "p" | "div" | "li" | "tr" | "section" | "article" => {
                        push_normalized_block(&mut blocks, &mut current_text, current_target);
                        current_target = if in_quote {
                            BlockTarget::Quote
                        } else {
                            BlockTarget::Paragraph
                        };
                        if !is_closing && name_slice == "li" {
                            current_text.push_str("• ");
                        }
                    }
                    _ => {}
                }
                continue;
            }
        }

        // Plain text run up to next '<'
        let next_lt = html[i..].find('<').map(|rel| i + rel).unwrap_or(bytes.len());
        if skip_depth == 0 {
            current_text.push_str(&html[i..next_lt]);
        }
        i = next_lt;
    }

    push_normalized_block(&mut blocks, &mut current_text, current_target);
    blocks
}

fn file_stem_title(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    cow.into_owned()
}

fn is_chapter_heading_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 90 {
        return false;
    }
    let lower = trimmed.to_lowercase();
    let prefixes = [
        "chương ",
        "hồi ",
        "quyển ",
        "phần ",
        "chapter ",
        "part ",
        "book ",
        "prologue",
        "epilogue",
    ];
    prefixes.iter().any(|p| lower.starts_with(p))
}

fn build_chapters_from_blocks(
    blocks: Vec<TextBlock>,
    fallback_title: &str,
) -> Vec<EbookChapter> {
    let mut raw_sections: Vec<(String, Vec<TextBlock>)> = Vec::new();
    let mut cur_title: Option<String> = None;
    let mut cur_blocks: Vec<TextBlock> = Vec::new();

    for block in blocks {
        let split_title = match &block {
            TextBlock::Heading { level, text } if *level <= 2 => Some(text.clone()),
            TextBlock::Paragraph(text) if is_chapter_heading_line(text) => Some(text.clone()),
            _ => None,
        };

        if let Some(heading_title) = split_title {
            if !cur_blocks.is_empty() {
                let idx = raw_sections.len() + 1;
                let title = cur_title
                    .take()
                    .unwrap_or_else(|| format!("{fallback_title} ({idx})"));
                raw_sections.push((title, std::mem::take(&mut cur_blocks)));
            }
            cur_title = Some(heading_title);
        }
        cur_blocks.push(block);
    }

    if !cur_blocks.is_empty() {
        let title = cur_title.unwrap_or_else(|| {
            if raw_sections.is_empty() {
                fallback_title.to_string()
            } else {
                format!("{fallback_title} ({})", raw_sections.len() + 1)
            }
        });
        raw_sections.push((title, cur_blocks));
    }

    finalize_and_chunk_chapters(raw_sections)
}

fn finalize_and_chunk_chapters(
    raw_sections: Vec<(String, Vec<TextBlock>)>,
) -> Vec<EbookChapter> {
    let mut out = Vec::new();

    for (title, blocks) in raw_sections {
        let total_chars: usize = blocks.iter().map(TextBlock::char_len).sum();
        if total_chars <= MAX_CHAPTER_CHARS {
            out.push(EbookChapter {
                index: out.len(),
                title,
                blocks,
                char_count: total_chars,
            });
            continue;
        }

        // Chunk large sections at paragraph boundaries to keep UI responsive
        let mut part_num = 1usize;
        let mut part_blocks = Vec::new();
        let mut part_chars = 0usize;

        for block in blocks {
            let blen = block.char_len();
            if part_chars >= CHUNK_TARGET_CHARS && !part_blocks.is_empty() {
                out.push(EbookChapter {
                    index: out.len(),
                    title: if part_num == 1 {
                        title.clone()
                    } else {
                        format!("{title} (Part {part_num})")
                    },
                    blocks: std::mem::take(&mut part_blocks),
                    char_count: part_chars,
                });
                part_num += 1;
                part_chars = 0;
            }
            part_chars += blen;
            part_blocks.push(block);
        }

        if !part_blocks.is_empty() {
            out.push(EbookChapter {
                index: out.len(),
                title: if part_num == 1 {
                    title
                } else {
                    format!("{title} (Part {part_num})")
                },
                blocks: part_blocks,
                char_count: part_chars,
            });
        }
    }

    out
}

fn split_stream_into_chapters(raw_html: &str, book_title: &str) -> Vec<EbookChapter> {
    // First check for <mbp:pagebreak> markers common in PRC/MOBI files
    let lower = raw_html.to_ascii_lowercase();
    let mut break_offsets = Vec::new();
    let mut search_from = 0;
    while let Some(pos) = lower[search_from..].find("<mbp:pagebreak") {
        let abs = search_from + pos;
        if let Some(gt) = raw_html[abs..].find('>') {
            break_offsets.push((abs, abs + gt + 1));
            search_from = abs + gt + 1;
        } else {
            break;
        }
    }

    if !break_offsets.is_empty() {
        let mut slices = Vec::new();
        let mut cursor = 0;
        for (start, end) in break_offsets {
            if start > cursor {
                slices.push(&raw_html[cursor..start]);
            }
            cursor = end;
        }
        if cursor < raw_html.len() {
            slices.push(&raw_html[cursor..]);
        }

        let mut sections = Vec::new();
        for slice in slices {
            let blocks = parse_html_to_blocks(slice);
            if blocks.is_empty() {
                continue;
            }
            let title = blocks
                .iter()
                .find_map(|b| match b {
                    TextBlock::Heading { text, .. } => Some(text.clone()),
                    TextBlock::Paragraph(t) if is_chapter_heading_line(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| format!("Chapter {}", sections.len() + 1));
            sections.push((title, blocks));
        }

        if sections.len() >= 2 {
            return finalize_and_chunk_chapters(sections);
        }
    }

    let blocks = parse_html_to_blocks(raw_html);
    build_chapters_from_blocks(blocks, book_title)
}

fn load_html_file(path: &Path) -> Result<EbookDocument, String> {
    let bytes = fs::read(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    let text = decode_text_bytes(&bytes);
    let title = extract_html_title(&text).unwrap_or_else(|| file_stem_title(path));
    let chapters = split_stream_into_chapters(&text, &title);
    if chapters.is_empty() {
        return Err(format!("No readable text found in '{}'", path.display()));
    }
    Ok(EbookDocument {
        file_path: path.to_path_buf(),
        title,
        author: None,
        format: EbookFormat::Html,
        chapters,
        cover_bytes: None,
    })
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = html[start..].find('>')? + start + 1;
    let close = lower[open_end..].find("</title>")? + open_end;
    let title = collapse_whitespace(&decode_html_entities(&html[open_end..close]));
    if title.is_empty() {
        None
    } else {
        Some(title)
    }
}

fn load_plain_text(path: &Path) -> Result<EbookDocument, String> {
    let bytes = fs::read(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    let text = decode_text_bytes(&bytes);
    let title = file_stem_title(path);
    let is_md = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("md"))
        .unwrap_or(false);

    let mut blocks = Vec::new();
    let mut para_buf = String::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            let flushed = collapse_whitespace(&para_buf);
            para_buf.clear();
            if !flushed.is_empty() {
                blocks.push(TextBlock::Paragraph(flushed));
            }
            continue;
        }

        if is_md && trimmed.starts_with('#') {
            let hashes = trimmed.chars().take_while(|&c| c == '#').count();
            let rest = trimmed[hashes..].trim();
            if !rest.is_empty() && hashes <= 6 {
                let flushed = collapse_whitespace(&para_buf);
                para_buf.clear();
                if !flushed.is_empty() {
                    blocks.push(TextBlock::Paragraph(flushed));
                }
                blocks.push(TextBlock::Heading {
                    level: (hashes as u8).min(3),
                    text: rest.to_string(),
                });
                continue;
            }
        }

        if is_chapter_heading_line(trimmed) {
            let flushed = collapse_whitespace(&para_buf);
            para_buf.clear();
            if !flushed.is_empty() {
                blocks.push(TextBlock::Paragraph(flushed));
            }
            blocks.push(TextBlock::Heading {
                level: 1,
                text: trimmed.to_string(),
            });
            continue;
        }

        if !para_buf.is_empty() {
            para_buf.push(' ');
        }
        para_buf.push_str(trimmed);
    }

    let flushed = collapse_whitespace(&para_buf);
    if !flushed.is_empty() {
        blocks.push(TextBlock::Paragraph(flushed));
    }

    let chapters = build_chapters_from_blocks(blocks, &title);
    if chapters.is_empty() {
        return Err(format!("No readable text found in '{}'", path.display()));
    }

    Ok(EbookDocument {
        file_path: path.to_path_buf(),
        title,
        author: None,
        format: EbookFormat::PlainText,
        chapters,
        cover_bytes: None,
    })
}

// ============================================================================
// EPUB 2 & 3 Loader
// ============================================================================

fn read_zip_entry_bytes(archive: &mut ZipArchive<BufReader<File>>, target: &str) -> Option<Vec<u8>> {
    if let Ok(mut file) = archive.by_name(target) {
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_ok() {
            return Some(buf);
        }
    }
    // Case-insensitive fallback lookup
    let target_lower = target.to_ascii_lowercase();
    let found_name = (0..archive.len()).find_map(|idx| {
        let name = archive.by_index(idx).ok()?.name().to_string();
        (name.to_ascii_lowercase() == target_lower).then_some(name)
    })?;
    let mut file = archive.by_name(&found_name).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn percent_decode_path(input: &str) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let (Some(h), Some(l)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2])) {
                bytes.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_zip_path(base_dir: &str, href: &str) -> String {
    let no_frag = href.split('#').next().unwrap_or(href);
    let decoded = percent_decode_path(no_frag).replace('\\', "/");
    let combined = if decoded.starts_with('/') || base_dir.is_empty() {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{}/{}", base_dir.trim_end_matches('/'), decoded)
    };

    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn check_epub_drm(archive: &mut ZipArchive<BufReader<File>>) -> Result<(), String> {
    let Some(enc_bytes) = read_zip_entry_bytes(archive, "META-INF/encryption.xml") else {
        return Ok(());
    };
    let xml = decode_text_bytes(&enc_bytes);
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let mut has_encrypted_non_font = false;
    let mut saw_encrypted_data = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let local = e.local_name();
                if local.as_ref() == b"EncryptedData" {
                    saw_encrypted_data = true;
                } else if local.as_ref() == b"CipherReference" {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"URI" {
                            if let Ok(uri) = attr.unescape_value() {
                                let lower = uri.to_ascii_lowercase();
                                let is_font = lower.ends_with(".ttf")
                                    || lower.ends_with(".otf")
                                    || lower.ends_with(".woff")
                                    || lower.ends_with(".woff2");
                                if !is_font {
                                    has_encrypted_non_font = true;
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if saw_encrypted_data && has_encrypted_non_font {
        return Err("This EPUB file is DRM-encrypted and cannot be opened.".to_string());
    }
    Ok(())
}

fn parse_container_opf_path(xml: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"rootfile" {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"full-path" {
                            if let Ok(val) = attr.unescape_value() {
                                let p = val.trim().to_string();
                                if !p.is_empty() {
                                    return Some(p);
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

#[derive(Debug, Clone)]
struct ManifestItem {
    href: String,
    media_type: String,
    properties: String,
}

#[derive(Debug, Default)]
struct OpfPackage {
    title: Option<String>,
    author: Option<String>,
    cover_id: Option<String>,
    manifest: HashMap<String, ManifestItem>,
    spine_idrefs: Vec<String>,
}

fn parse_opf(xml: &str) -> OpfPackage {
    let mut pkg = OpfPackage::default();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut active_meta_tag: Option<&'static str> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"title" => active_meta_tag = Some("title"),
                    b"creator" => active_meta_tag = Some("creator"),
                    b"meta" => handle_opf_meta(&e, &mut pkg),
                    b"item" => handle_opf_item(&e, &mut pkg),
                    b"itemref" => handle_opf_itemref(&e, &mut pkg),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"meta" => handle_opf_meta(&e, &mut pkg),
                    b"item" => handle_opf_item(&e, &mut pkg),
                    b"itemref" => handle_opf_itemref(&e, &mut pkg),
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(tag) = active_meta_tag {
                    if let Ok(text) = e.unescape() {
                        let clean = collapse_whitespace(&text);
                        if !clean.is_empty() {
                            match tag {
                                "title" if pkg.title.is_none() => pkg.title = Some(clean),
                                "creator" if pkg.author.is_none() => pkg.author = Some(clean),
                                _ => {}
                            }
                        }
                    }
                }
            }
            Ok(Event::End(_)) => active_meta_tag = None,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    pkg
}

fn handle_opf_meta(e: &quick_xml::events::BytesStart<'_>, pkg: &mut OpfPackage) {
    let mut name_val = None;
    let mut content_val = None;
    for attr in e.attributes().flatten() {
        let key = attr.key.local_name();
        if let Ok(val) = attr.unescape_value() {
            if key.as_ref() == b"name" {
                name_val = Some(val.into_owned());
            } else if key.as_ref() == b"content" {
                content_val = Some(val.into_owned());
            }
        }
    }
    if name_val.as_deref() == Some("cover") {
        if let Some(c) = content_val {
            pkg.cover_id = Some(c);
        }
    }
}

fn handle_opf_item(e: &quick_xml::events::BytesStart<'_>, pkg: &mut OpfPackage) {
    let mut id = None;
    let mut href = None;
    let mut media_type = String::new();
    let mut properties = String::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.local_name();
        if let Ok(val) = attr.unescape_value() {
            match key.as_ref() {
                b"id" => id = Some(val.into_owned()),
                b"href" => href = Some(val.into_owned()),
                b"media-type" => media_type = val.into_owned(),
                b"properties" => properties = val.into_owned(),
                _ => {}
            }
        }
    }
    if let (Some(id), Some(href)) = (id, href) {
        pkg.manifest.insert(
            id,
            ManifestItem {
                href,
                media_type,
                properties,
            },
        );
    }
}

fn handle_opf_itemref(e: &quick_xml::events::BytesStart<'_>, pkg: &mut OpfPackage) {
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"idref" {
            if let Ok(val) = attr.unescape_value() {
                pkg.spine_idrefs.push(val.into_owned());
            }
        }
    }
}

fn parse_ncx_toc(xml: &str, ncx_dir: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut in_text = false;
    let mut pending_label: Option<String> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                if local.as_ref() == b"text" {
                    in_text = true;
                } else if local.as_ref() == b"content" {
                    record_ncx_content(&e, ncx_dir, &pending_label, &mut map);
                }
            }
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"content" {
                    record_ncx_content(&e, ncx_dir, &pending_label, &mut map);
                }
            }
            Ok(Event::Text(e)) if in_text => {
                if let Ok(t) = e.unescape() {
                    let clean = collapse_whitespace(&t);
                    if !clean.is_empty() {
                        pending_label = Some(clean);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = e.local_name();
                if local.as_ref() == b"text" {
                    in_text = false;
                } else if local.as_ref() == b"navPoint" {
                    pending_label = None;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn record_ncx_content(
    e: &quick_xml::events::BytesStart<'_>,
    ncx_dir: &str,
    pending_label: &Option<String>,
    map: &mut HashMap<String, String>,
) {
    let Some(label) = pending_label else {
        return;
    };
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"src" {
            if let Ok(src) = attr.unescape_value() {
                let resolved = resolve_zip_path(ncx_dir, &src);
                map.entry(resolved).or_insert_with(|| label.clone());
            }
        }
    }
}

fn parse_nav_toc(html: &str, nav_dir: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_str(html);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut current_href: Option<String> = None;
    let mut current_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if e.local_name().as_ref() == b"a" {
                    current_text.clear();
                    current_href = e.attributes().flatten().find_map(|attr| {
                        (attr.key.local_name().as_ref() == b"href")
                            .then(|| attr.unescape_value().ok().map(|v| v.into_owned()))
                            .flatten()
                    });
                }
            }
            Ok(Event::Text(e)) if current_href.is_some() => {
                if let Ok(t) = e.unescape() {
                    current_text.push_str(&t);
                }
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref() == b"a" {
                    if let Some(href) = current_href.take() {
                        let label = collapse_whitespace(&current_text);
                        if !label.is_empty() {
                            let resolved = resolve_zip_path(nav_dir, &href);
                            map.entry(resolved).or_insert(label);
                        }
                    }
                    current_text.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn load_epub(path: &Path) -> Result<EbookDocument, String> {
    let file = File::open(path)
        .map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| format!("Failed to open EPUB archive '{}': {e}", path.display()))?;

    check_epub_drm(&mut archive)?;

    let container_bytes = read_zip_entry_bytes(&mut archive, "META-INF/container.xml")
        .ok_or_else(|| "Invalid EPUB: missing META-INF/container.xml".to_string())?;
    let opf_path = parse_container_opf_path(&decode_text_bytes(&container_bytes))
        .ok_or_else(|| "Invalid EPUB: missing OPF rootfile path".to_string())?;
    let opf_bytes = read_zip_entry_bytes(&mut archive, &opf_path)
        .ok_or_else(|| format!("Invalid EPUB: missing OPF file '{opf_path}'"))?;
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");

    let pkg = parse_opf(&decode_text_bytes(&opf_bytes));
    let title = pkg.title.unwrap_or_else(|| file_stem_title(path));

    // Build TOC map from EPUB 3 nav or EPUB 2 toc.ncx
    let mut toc_map: HashMap<String, String> = HashMap::new();
    let nav_href = pkg.manifest.values().find_map(|item| {
        item.properties
            .split_whitespace()
            .any(|p| p == "nav")
            .then(|| item.href.clone())
    });
    if let Some(href) = nav_href {
        let resolved = resolve_zip_path(opf_dir, &href);
        if let Some(bytes) = read_zip_entry_bytes(&mut archive, &resolved) {
            let nav_dir = resolved.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            toc_map.extend(parse_nav_toc(&decode_text_bytes(&bytes), nav_dir));
        }
    }
    if toc_map.is_empty() {
        let ncx_href = pkg.manifest.iter().find_map(|(id, item)| {
            let is_ncx = item.media_type.eq_ignore_ascii_case("application/x-dtbncx+xml")
                || id.eq_ignore_ascii_case("ncx")
                || item.href.to_ascii_lowercase().ends_with(".ncx");
            is_ncx.then(|| item.href.clone())
        });
        if let Some(href) = ncx_href {
            let resolved = resolve_zip_path(opf_dir, &href);
            if let Some(bytes) = read_zip_entry_bytes(&mut archive, &resolved) {
                let ncx_dir = resolved.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                toc_map.extend(parse_ncx_toc(&decode_text_bytes(&bytes), ncx_dir));
            }
        }
    }

    // Extract cover image bytes
    let cover_href = pkg
        .manifest
        .values()
        .find(|item| {
            item.properties
                .split_whitespace()
                .any(|p| p == "cover-image")
        })
        .or_else(|| pkg.cover_id.as_ref().and_then(|id| pkg.manifest.get(id)))
        .or_else(|| {
            pkg.manifest.iter().find_map(|(id, item)| {
                let is_img = item.media_type.starts_with("image/");
                let has_cover = id.to_ascii_lowercase().contains("cover")
                    || item.href.to_ascii_lowercase().contains("cover");
                (is_img && has_cover).then_some(item)
            })
        })
        .map(|item| resolve_zip_path(opf_dir, &item.href));

    let cover_bytes = cover_href
        .and_then(|href| read_zip_entry_bytes(&mut archive, &href))
        .filter(|b| looks_like_image(b));

    let mut chapters = Vec::new();
    for idref in &pkg.spine_idrefs {
        let Some(item) = pkg.manifest.get(idref) else {
            continue;
        };
        let resolved = resolve_zip_path(opf_dir, &item.href);
        let Some(bytes) = read_zip_entry_bytes(&mut archive, &resolved) else {
            continue;
        };
        let html = decode_text_bytes(&bytes);
        let blocks = parse_html_to_blocks(&html);
        if blocks.is_empty() {
            continue;
        }
        let ch_title = toc_map
            .get(&resolved)
            .cloned()
            .or_else(|| {
                blocks.iter().find_map(|b| match b {
                    TextBlock::Heading { text, .. } => Some(text.clone()),
                    _ => None,
                })
            })
            .unwrap_or_else(|| format!("Chapter {}", chapters.len() + 1));

        let char_count = blocks.iter().map(TextBlock::char_len).sum();
        chapters.push(EbookChapter {
            index: chapters.len(),
            title: ch_title,
            blocks,
            char_count,
        });
    }

    if chapters.is_empty() {
        return Err(format!("No readable chapters found in '{}'", path.display()));
    }

    Ok(EbookDocument {
        file_path: path.to_path_buf(),
        title,
        author: pkg.author,
        format: EbookFormat::Epub,
        chapters,
        cover_bytes,
    })
}

// ============================================================================
// PRC / MOBI / AZW Loader & PalmDOC Decompressor
// ============================================================================

/// Decompresses one PalmDOC LZ77 record directly into `out`.
pub fn palmdoc_decompress(src: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < src.len() {
        let b = src[i];
        i += 1;
        match b {
            0x00 => out.push(0x00),
            0x01..=0x08 => {
                let count = (b as usize).min(src.len() - i);
                out.extend_from_slice(&src[i..i + count]);
                i += count;
            }
            0x09..=0x7F => out.push(b),
            0x80..=0xBF => {
                if i >= src.len() {
                    break;
                }
                let next = src[i];
                i += 1;
                let pair = ((b as usize) << 8) | (next as usize);
                let distance = (pair >> 3) & 0x07FF;
                let length = (pair & 0x0007) + 3;
                if distance == 0 || distance > out.len() {
                    continue;
                }
                for _ in 0..length {
                    let src_idx = out.len() - distance;
                    let byte = out[src_idx];
                    out.push(byte);
                }
            }
            0xC0..=0xFF => {
                out.push(b' ');
                out.push(b ^ 0x80);
            }
        }
    }
}

fn load_mobi_prc(path: &Path) -> Result<EbookDocument, String> {
    match Mobi::from_path(path) {
        Ok(m) => {
            if m.encryption() != Encryption::No {
                return Err(
                    "This PRC/MOBI file is DRM-encrypted and cannot be opened.".to_string()
                );
            }

            let raw_title = m.title();
            let title = if raw_title.trim().is_empty() {
                file_stem_title(path)
            } else {
                raw_title.trim().to_string()
            };
            let author = m.author().and_then(|a| {
                let t = a.trim();
                (!t.is_empty()).then(|| t.to_string())
            });

            // Concatenate decompressed text bytes across all text records first
            // so multi-byte UTF-8 sequences split across 4KB record boundaries decode intact.
            let raw_html = match m.compression() {
                Compression::No | Compression::PalmDoc => {
                    let records = m.raw_records();
                    let all_recs = records.records();
                    let count = m.metadata.palmdoc.record_count as usize;
                    let end = (1 + count).min(all_recs.len());
                    let mut all_bytes = Vec::with_capacity(count.saturating_mul(4096));
                    if end > 1 {
                        for rec in &all_recs[1..end] {
                            match m.compression() {
                                Compression::No => all_bytes.extend_from_slice(rec.content),
                                Compression::PalmDoc => {
                                    palmdoc_decompress(rec.content, &mut all_bytes);
                                }
                                Compression::Huff => {}
                            }
                        }
                    }
                    if m.text_encoding() == TextEncoding::UTF8 || std::str::from_utf8(&all_bytes).is_ok()
                    {
                        String::from_utf8_lossy(&all_bytes).into_owned()
                    } else {
                        encoding_rs::WINDOWS_1252.decode(&all_bytes).0.into_owned()
                    }
                }
                Compression::Huff => m.content_as_string_lossy(),
            };

            let cover_bytes = extract_mobi_cover(&m);
            let chapters = split_stream_into_chapters(&raw_html, &title);
            if chapters.is_empty() {
                return Err(format!("No readable text found in '{}'", path.display()));
            }

            Ok(EbookDocument {
                file_path: path.to_path_buf(),
                title,
                author,
                format: EbookFormat::MobiPrc,
                chapters,
                cover_bytes,
            })
        }
        Err(mobi_err) => {
            // Fallback for plain PalmDOC .prc files without a MOBI header
            load_plain_palmdoc_pdb(path).map_err(|_| {
                format!("Failed to open PRC/MOBI '{}': {mobi_err}", path.display())
            })
        }
    }
}

fn extract_mobi_cover(m: &Mobi) -> Option<Vec<u8>> {
    let raw = m.raw_records();
    let all_recs = raw.records();
    let first_img = m.metadata.mobi.first_image_index as usize;
    if let Some(cover_records) = m.metadata.exth.get_record(ExthRecord::CoverOffset) {
        if let Some(cover_bytes) = cover_records.first() {
            if cover_bytes.len() >= 4 {
                let off = u32::from_be_bytes([
                    cover_bytes[0],
                    cover_bytes[1],
                    cover_bytes[2],
                    cover_bytes[3],
                ]) as usize;
                if let Some(rec) = all_recs.get(first_img + off) {
                    if looks_like_image(rec.content) {
                        return Some(rec.content.to_vec());
                    }
                }
            }
        }
    }
    m.image_records()
        .into_iter()
        .find(|r| looks_like_image(r.content))
        .map(|r| r.content.to_vec())
}

fn load_plain_palmdoc_pdb(path: &Path) -> Result<EbookDocument, String> {
    let bytes = fs::read(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    if bytes.len() < 86 {
        return Err("File too small to be a PalmDOC PDB".to_string());
    }
    let num_records = u16::from_be_bytes([bytes[76], bytes[77]]) as usize;
    if num_records < 2 || bytes.len() < 78 + num_records * 8 {
        return Err("Invalid PDB record table".to_string());
    }

    let mut offsets = Vec::with_capacity(num_records + 1);
    for idx in 0..num_records {
        let base = 78 + idx * 8;
        let off = u32::from_be_bytes([
            bytes[base],
            bytes[base + 1],
            bytes[base + 2],
            bytes[base + 3],
        ]) as usize;
        if off > bytes.len() {
            return Err("Invalid PDB record offset".to_string());
        }
        offsets.push(off);
    }
    offsets.push(bytes.len());

    let r0 = &bytes[offsets[0]..offsets[1]];
    if r0.len() < 16 {
        return Err("Invalid PalmDOC header record".to_string());
    }
    let compression = u16::from_be_bytes([r0[0], r0[1]]);
    let text_rec_count = u16::from_be_bytes([r0[8], r0[9]]) as usize;
    if compression != 1 && compression != 2 {
        return Err(format!("Unsupported PalmDOC compression: {compression}"));
    }

    let mut all_bytes = Vec::new();
    let end = (1 + text_rec_count).min(num_records);
    for idx in 1..end {
        let start = offsets[idx];
        let stop = offsets[idx + 1];
        if stop < start {
            continue;
        }
        let slice = &bytes[start..stop];
        if compression == 1 {
            all_bytes.extend_from_slice(slice);
        } else {
            palmdoc_decompress(slice, &mut all_bytes);
        }
    }

    let pdb_name = bytes[..32]
        .split(|&b| b == 0)
        .next()
        .map(|s| decode_text_bytes(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_stem_title(path));

    let raw_text = decode_text_bytes(&all_bytes);
    let chapters = if raw_text.contains('<') && raw_text.contains('>') {
        split_stream_into_chapters(&raw_text, &pdb_name)
    } else {
        let blocks: Vec<TextBlock> = raw_text
            .split("\n\n")
            .map(|p| collapse_whitespace(p))
            .filter(|p| !p.is_empty())
            .map(TextBlock::Paragraph)
            .collect();
        build_chapters_from_blocks(blocks, &pdb_name)
    };

    if chapters.is_empty() {
        return Err("No readable text in PalmDOC file".to_string());
    }

    Ok(EbookDocument {
        file_path: path.to_path_buf(),
        title: pdb_name,
        author: None,
        format: EbookFormat::MobiPrc,
        chapters,
        cover_bytes: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn decode_html_entities_handles_vietnamese_numeric_and_named_entities() {
        let raw = "S&#x1A1;n H&#7843;i &mdash; &ldquo;Ti&#7871;ng Vi&#7879;t&rdquo; &amp; &nbsp;test";
        let decoded = decode_html_entities(raw);
        assert_eq!(decoded, "Sơn Hải — “Tiếng Việt” &  test");
    }

    #[test]
    fn palmdoc_roundtrip_and_multibyte_utf8_across_records() {
        // Construct a minimal plain PalmDOC PDB (.prc) where a Vietnamese UTF-8 char ('ế' = E1 BA BF)
        // is split across record 1 and record 2.
        let part_a = "Chương 1\n\nTi".as_bytes();
        let viet = "ế".as_bytes(); // 3 bytes: E1 BA BF
        let part_b = "ng Việt trong file PRC.\n\nChương 2\n\nHết.".as_bytes();

        let mut rec1 = Vec::new();
        rec1.extend_from_slice(part_a);
        rec1.push(viet[0]); // split mid-UTF8!

        let mut rec2 = Vec::new();
        rec2.extend_from_slice(&viet[1..]);
        rec2.extend_from_slice(part_b);

        // PalmDOC header record (16 bytes): compression=1 (uncompressed), record_count=2
        let mut r0 = vec![0u8; 16];
        r0[0..2].copy_from_slice(&1u16.to_be_bytes());
        r0[8..10].copy_from_slice(&2u16.to_be_bytes());

        let num_records = 3u16;
        let table_end = 78 + (num_records as usize) * 8;
        let off0 = table_end as u32;
        let off1 = off0 + r0.len() as u32;
        let off2 = off1 + rec1.len() as u32;

        let mut pdb = vec![0u8; 78];
        pdb[..12].copy_from_slice(b"Truyen Viet\0");
        pdb[60..68].copy_from_slice(b"TEXtREAd");
        pdb[76..78].copy_from_slice(&num_records.to_be_bytes());

        for (i, off) in [off0, off1, off2].iter().enumerate() {
            let mut entry = [0u8; 8];
            entry[0..4].copy_from_slice(&off.to_be_bytes());
            entry[7] = i as u8;
            pdb.extend_from_slice(&entry);
        }
        pdb.extend_from_slice(&r0);
        pdb.extend_from_slice(&rec1);
        pdb.extend_from_slice(&rec2);

        let tmp = TempDir::new().unwrap();
        let prc_path = tmp.path().join("truyen.prc");
        fs::write(&prc_path, pdb).unwrap();

        let doc = EbookDocument::load(&prc_path).unwrap();
        assert_eq!(doc.format, EbookFormat::MobiPrc);
        assert_eq!(doc.title, "Truyen Viet");
        assert_eq!(doc.chapters.len(), 2);
        assert_eq!(doc.chapters[0].title, "Chương 1");
        assert!(doc.chapters[0]
            .blocks
            .iter()
            .any(|b| matches!(b, TextBlock::Paragraph(t) if t.contains("Tiếng Việt trong file PRC."))));
        assert_eq!(doc.chapters[1].title, "Chương 2");
    }

    #[test]
    fn loads_synthetic_epub_with_toc_and_cover() {
        let tmp = TempDir::new().unwrap();
        let epub_path = tmp.path().join("novel.epub");
        let file = File::create(&epub_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();

        zip.start_file("mimetype", opts).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();

        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        )
        .unwrap();

        zip.start_file("OEBPS/content.opf", opts).unwrap();
        zip.write_all(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Huyền Huyễn</dc:title>
    <dc:creator>Tác Giả</dc:creator>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="cover-img" href="images/cover.png" media-type="image/png"/>
    <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#
                .as_bytes(),
        )
        .unwrap();

        zip.start_file("OEBPS/toc.ncx", opts).unwrap();
        zip.write_all(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <navMap>
    <navPoint id="n1" playOrder="1">
      <navLabel><text>Mở Đầu</text></navLabel>
      <content src="text/ch1.xhtml"/>
    </navPoint>
    <navPoint id="n2" playOrder="2">
      <navLabel><text>Khởi Hành</text></navLabel>
      <content src="text/ch2.xhtml"/>
    </navPoint>
  </navMap>
</ncx>"#
                .as_bytes(),
        )
        .unwrap();

        // Valid tiny PNG bytes (1x1)
        let png_bytes: [u8; 67] = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        zip.start_file("OEBPS/images/cover.png", opts).unwrap();
        zip.write_all(&png_bytes).unwrap();

        zip.start_file("OEBPS/text/ch1.xhtml", opts).unwrap();
        zip.write_all(
            "<html><head><title>Ignored</title></head><body><h1>Chương 1</h1><p>Đoạn văn đầu tiên.</p><blockquote>Trích dẫn hay</blockquote></body></html>"
                .as_bytes(),
        )
        .unwrap();

        zip.start_file("OEBPS/text/ch2.xhtml", opts).unwrap();
        zip.write_all(
            "<html><body><p>Đoạn thứ hai.</p></body></html>".as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap();

        let doc = EbookDocument::load(&epub_path).unwrap();
        assert_eq!(doc.format, EbookFormat::Epub);
        assert_eq!(doc.title, "Huyền Huyễn");
        assert_eq!(doc.author.as_deref(), Some("Tác Giả"));
        assert!(doc.cover_bytes.is_some());
        assert_eq!(doc.chapters.len(), 2);
        assert_eq!(doc.chapters[0].title, "Mở Đầu");
        assert_eq!(doc.chapters[1].title, "Khởi Hành");
        assert!(doc.chapters[0]
            .blocks
            .iter()
            .any(|b| matches!(b, TextBlock::Quote(q) if q == "Trích dẫn hay")));
    }

    #[test]
    fn loads_plain_text_and_splits_chapters() {
        let tmp = TempDir::new().unwrap();
        let txt_path = tmp.path().join("Story.txt");
        fs::write(
            &txt_path,
            "Chương 1: Khởi đầu\n\nDòng một.\nDòng tiếp theo.\n\nChương 2: Kết thúc\n\nĐoạn cuối.",
        )
        .unwrap();

        let doc = EbookDocument::load(&txt_path).unwrap();
        assert_eq!(doc.format, EbookFormat::PlainText);
        assert_eq!(doc.title, "Story");
        assert_eq!(doc.chapters.len(), 2);
        assert_eq!(doc.chapters[0].title, "Chương 1: Khởi đầu");
        assert_eq!(doc.chapters[1].title, "Chương 2: Kết thúc");
    }
}
