use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

const SUPPORTED_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "bmp", "gif"];

/// Checks whether a path has a supported image file extension (case-insensitive).
pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Text(&'a str),
    Number {
        int_trimmed: &'a str,
        frac_trimmed: &'a str,
    },
}

fn tokenize_natural(s: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let int_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let int_raw = &s[int_start..i];
            let int_trimmed = int_raw.trim_start_matches('0');

            let frac_trimmed = if i + 1 < bytes.len()
                && bytes[i] == b'.'
                && bytes[i + 1].is_ascii_digit()
            {
                i += 1; // skip '.'
                let frac_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                s[frac_start..i].trim_end_matches('0')
            } else {
                ""
            };

            tokens.push(Token::Number {
                int_trimmed,
                frac_trimmed,
            });
        } else {
            let text_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_digit() {
                // Advance by full UTF-8 char boundary
                let ch_len = s[i..]
                    .chars()
                    .next()
                    .map(|c| c.len_utf8())
                    .unwrap_or(1);
                i += ch_len;
            }
            tokens.push(Token::Text(&s[text_start..i]));
        }
    }

    tokens
}

fn cmp_text_ci(a: &str, b: &str) -> Ordering {
    let mut ca = a.chars().flat_map(|c| c.to_lowercase());
    let mut cb = b.chars().flat_map(|c| c.to_lowercase());
    loop {
        match (ca.next(), cb.next()) {
            (Some(x), Some(y)) => match x.cmp(&y) {
                Ordering::Equal => continue,
                non_eq => return non_eq,
            },
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

/// Decimal-aware natural string comparator.
///
/// Orders `Chương 0 < Chương 1 < Chương 1.2 < Chương 1.5 < Chương 2 < Chương 10 < Chương 10.2 < Chương 100`
/// and `000.jpg < 2.jpg < 10.jpg` while guaranteeing a strict total order.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ta = tokenize_natural(a);
    let tb = tokenize_natural(b);

    for (tok_a, tok_b) in ta.iter().zip(tb.iter()) {
        let ord = match (tok_a, tok_b) {
            (
                Token::Number {
                    int_trimmed: ia,
                    frac_trimmed: fa,
                },
                Token::Number {
                    int_trimmed: ib,
                    frac_trimmed: fb,
                },
            ) => ia
                .len()
                .cmp(&ib.len())
                .then_with(|| ia.cmp(ib))
                .then_with(|| fa.cmp(fb)),
            (Token::Text(sa), Token::Text(sb)) => cmp_text_ci(sa, sb),
            (Token::Number { .. }, Token::Text(_)) => Ordering::Less,
            (Token::Text(_), Token::Number { .. }) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }

    ta.len().cmp(&tb.len()).then_with(|| a.cmp(b))
}

#[derive(Debug, Clone)]
pub struct Chapter {
    pub index: usize,
    pub name: String,
    pub dir_path: PathBuf,
    pub start_global_page: usize,
    pub page_count: usize,
}

#[derive(Debug, Clone)]
pub struct PageEntry {
    pub global_index: usize,
    pub chapter_index: usize,
    pub page_in_chapter: usize,
    pub path: PathBuf,
    pub file_name: String,
    pub dimensions: Option<(u32, u32)>,
}

#[derive(Debug, Clone)]
pub struct ComicLibrary {
    pub root_path: PathBuf,
    pub title: String,
    pub chapters: Vec<Chapter>,
    pub pages: Vec<PageEntry>,
}

fn collect_images_recursive_sorted(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read directory '{}': {e}", dir.display()))?;

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() {
            subdirs.push((name, path));
        } else if (file_type.is_file() || file_type.is_symlink()) && is_supported_image(&path) {
            files.push((name, path));
        }
    }

    files.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    subdirs.sort_by(|a, b| natural_cmp(&a.0, &b.0));

    for (_, p) in files {
        out.push(p);
    }
    for (_, sub) in subdirs {
        collect_images_recursive_sorted(&sub, out)?;
    }

    Ok(())
}

impl ComicLibrary {
    /// Scans `root` for comic chapters and pages.
    ///
    /// Direct image files inside `root` (if any) form an initial chapter named after `root`,
    /// followed by each non-empty direct subdirectory sorted naturally with decimal support.
    pub fn load(root: PathBuf) -> Result<Self, String> {
        if !root.exists() {
            return Err(format!("Folder does not exist: {}", root.display()));
        }
        if !root.is_dir() {
            return Err(format!("Path is not a directory: {}", root.display()));
        }

        let title = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root.display().to_string());

        let entries = fs::read_dir(&root)
            .map_err(|e| format!("Failed to read '{}': {e}", root.display()))?;

        let mut direct_files: Vec<(String, PathBuf)> = Vec::new();
        let mut subdirs: Vec<(String, PathBuf)> = Vec::new();

        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if file_type.is_dir() {
                subdirs.push((name, path));
            } else if (file_type.is_file() || file_type.is_symlink()) && is_supported_image(&path)
            {
                direct_files.push((name, path));
            }
        }

        direct_files.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        subdirs.sort_by(|a, b| natural_cmp(&a.0, &b.0));

        let mut chapters = Vec::new();
        let mut pages = Vec::new();

        if !direct_files.is_empty() {
            let chapter_index = chapters.len();
            let start_global_page = pages.len();
            let page_count = direct_files.len();
            for (page_in_chapter, (file_name, path)) in direct_files.into_iter().enumerate() {
                let global_index = pages.len();
                pages.push(PageEntry {
                    global_index,
                    chapter_index,
                    page_in_chapter,
                    path,
                    file_name,
                    dimensions: None,
                });
            }
            chapters.push(Chapter {
                index: chapter_index,
                name: title.clone(),
                dir_path: root.clone(),
                start_global_page,
                page_count,
            });
        }

        for (dir_name, dir_path) in subdirs {
            let mut chapter_images = Vec::new();
            collect_images_recursive_sorted(&dir_path, &mut chapter_images)?;
            if chapter_images.is_empty() {
                continue;
            }
            let chapter_index = chapters.len();
            let start_global_page = pages.len();
            let page_count = chapter_images.len();
            for (page_in_chapter, path) in chapter_images.into_iter().enumerate() {
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let global_index = pages.len();
                pages.push(PageEntry {
                    global_index,
                    chapter_index,
                    page_in_chapter,
                    path,
                    file_name,
                    dimensions: None,
                });
            }
            chapters.push(Chapter {
                index: chapter_index,
                name: dir_name,
                dir_path,
                start_global_page,
                page_count,
            });
        }

        if pages.is_empty() {
            return Err(format!(
                "No supported images (jpg, png, webp, bmp, gif) found in '{}'",
                root.display()
            ));
        }

        Ok(Self {
            root_path: root,
            title,
            chapters,
            pages,
        })
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn chapter_for_page(&self, global_idx: usize) -> Option<&Chapter> {
        let page = self.pages.get(global_idx)?;
        self.chapters.get(page.chapter_index)
    }

    pub fn find_chapter_by_name(&self, name: &str) -> Option<&Chapter> {
        self.chapters.iter().find(|c| c.name == name)
    }

    pub fn cover_path(&self) -> Option<PathBuf> {
        self.pages.first().map(|p| p.path.clone())
    }

    pub fn global_index_for(&self, chapter_name: &str, page_in_chapter: usize) -> Option<usize> {
        let ch = self.find_chapter_by_name(chapter_name)?;
        if ch.page_count == 0 {
            return None;
        }
        let clamped_page = page_in_chapter.min(ch.page_count - 1);
        Some(ch.start_global_page + clamped_page)
    }
}

fn dir_has_direct_image(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if (ft.is_file() || ft.is_symlink()) && is_supported_image(&entry.path()) {
            return true;
        }
    }
    false
}

fn is_comic_folder_candidate(dir: &Path) -> bool {
    if dir_has_direct_image(dir) {
        return true;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() && dir_has_direct_image(&entry.path()) {
            return true;
        }
    }
    false
}

/// Discovers immediate subdirectories of `parent` that look like comic folders
/// (containing images directly or inside immediate chapter subfolders).
pub fn discover_comic_folders(parent: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.')
            || name.starts_with('$')
            || name.eq_ignore_ascii_case("System Volume Information")
        {
            continue;
        }
        dirs.push((name, entry.path()));
    }

    dirs.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    dirs.into_iter()
        .map(|(_, p)| p)
        .filter(|p| is_comic_folder_candidate(p))
        .collect()
}

/// Discovers supported ebook files directly inside `parent` and 1 level deep in immediate
/// non-system subdirectories, sorted naturally.
pub fn discover_ebook_files(parent: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.')
            || name.starts_with('$')
            || name.eq_ignore_ascii_case("System Volume Information")
        {
            continue;
        }
        let path = entry.path();
        if (ft.is_file() || ft.is_symlink()) && crate::ebook::is_supported_ebook(&path) {
            found.push((name, path));
        } else if ft.is_dir() {
            subdirs.push((name, path));
        }
    }

    subdirs.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    for (_, dir) in subdirs {
        let Ok(sub_entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in sub_entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if (ft.is_file() || ft.is_symlink()) && crate::ebook::is_supported_ebook(&path) {
                let name = entry.file_name().to_string_lossy().into_owned();
                found.push((name, path));
            }
        }
    }

    found.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    found.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::TempDir;

    #[test]
    fn natural_cmp_handles_decimal_chapters_and_padded_pages() {
        let mut chapters = vec![
            "Chương 100",
            "Chương 10.2",
            "Chương 2",
            "Chương 1.5",
            "Chương 10",
            "Chương 0",
            "Chương 1",
            "Chương 1.2",
        ];
        chapters.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            chapters,
            vec![
                "Chương 0",
                "Chương 1",
                "Chương 1.2",
                "Chương 1.5",
                "Chương 2",
                "Chương 10",
                "Chương 10.2",
                "Chương 100",
            ]
        );

        let mut pages = vec!["10.jpg", "000.jpg", "2.jpg", "001.jpg", "1.png"];
        pages.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            pages,
            vec!["000.jpg", "001.jpg", "1.png", "2.jpg", "10.jpg"]
        );
    }

    #[test]
    fn loads_multi_chapter_and_skips_empty_or_non_image_files() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::create_dir_all(root.join("Chương 2")).unwrap();
        fs::create_dir_all(root.join("Chương 1.5")).unwrap();
        fs::create_dir_all(root.join("Chương 1")).unwrap();
        fs::create_dir_all(root.join("EmptyChapter")).unwrap();

        File::create(root.join("Chương 1").join("002.jpg")).unwrap();
        File::create(root.join("Chương 1").join("001.jpg")).unwrap();
        File::create(root.join("Chương 1").join("notes.txt")).unwrap();
        File::create(root.join("Chương 1.5").join("000.png")).unwrap();
        File::create(root.join("Chương 2").join("000.webp")).unwrap();

        let lib = ComicLibrary::load(root.to_path_buf()).unwrap();
        assert_eq!(lib.chapters.len(), 3);
        assert_eq!(lib.chapters[0].name, "Chương 1");
        assert_eq!(lib.chapters[1].name, "Chương 1.5");
        assert_eq!(lib.chapters[2].name, "Chương 2");

        assert_eq!(lib.page_count(), 4);
        assert_eq!(lib.pages[0].file_name, "001.jpg");
        assert_eq!(lib.pages[1].file_name, "002.jpg");
        assert_eq!(lib.pages[2].file_name, "000.png");
        assert_eq!(lib.pages[3].file_name, "000.webp");

        assert_eq!(lib.global_index_for("Chương 1.5", 0), Some(2));
        assert_eq!(lib.chapter_for_page(3).unwrap().name, "Chương 2");
    }

    #[test]
    fn loads_flat_single_chapter_folder() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("OneShot");
        fs::create_dir_all(&root).unwrap();
        File::create(root.join("002.jpg")).unwrap();
        File::create(root.join("001.jpg")).unwrap();

        let lib = ComicLibrary::load(root).unwrap();
        assert_eq!(lib.chapters.len(), 1);
        assert_eq!(lib.chapters[0].name, "OneShot");
        assert_eq!(lib.page_count(), 2);
        assert_eq!(lib.pages[0].file_name, "001.jpg");
    }

    #[test]
    fn loads_decimal_chapters_in_natural_order() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("Sample Series");
        for (ch, file) in [
            ("Chương 2", "000.jpg"),
            ("Chương 1.5", "000.jpg"),
            ("Chương 0", "000.jpg"),
            ("Chương 1", "000.jpg"),
        ] {
            fs::create_dir_all(root.join(ch)).unwrap();
            File::create(root.join(ch).join(file)).unwrap();
        }
        let lib = ComicLibrary::load(root).unwrap();
        assert_eq!(lib.chapters.len(), 4);
        assert_eq!(lib.page_count(), 4);
        assert_eq!(lib.chapters[0].name, "Chương 0");
        assert_eq!(lib.chapters[1].name, "Chương 1");
        assert_eq!(lib.chapters[2].name, "Chương 1.5");
        assert_eq!(lib.chapters[3].name, "Chương 2");
    }

    #[test]
    fn discovers_comic_folders_under_parent_and_ignores_non_comics() {
        let tmp = TempDir::new().unwrap();
        let parent = tmp.path();

        // Multi-chapter comic
        let series_a = parent.join("Sample Manga");
        fs::create_dir_all(series_a.join("Chương 1")).unwrap();
        File::create(series_a.join("Chương 1").join("000.jpg")).unwrap();

        // Flat single-folder comic
        let series_b = parent.join("OneShot Comic");
        fs::create_dir_all(&series_b).unwrap();
        File::create(series_b.join("cover.png")).unwrap();

        // Ignored folders
        fs::create_dir_all(parent.join("EmptyFolder")).unwrap();
        let docs = parent.join("Documents");
        fs::create_dir_all(&docs).unwrap();
        File::create(docs.join("readme.txt")).unwrap();

        let sys_bin = parent.join("$RECYCLE.BIN");
        fs::create_dir_all(&sys_bin).unwrap();
        File::create(sys_bin.join("001.jpg")).unwrap();

        let found = discover_comic_folders(parent);
        assert_eq!(found, vec![series_b, series_a]);
    }

    #[test]
    fn discovers_ebook_files_under_parent() {
        let tmp = TempDir::new().unwrap();
        let parent = tmp.path();
        let epub = parent.join("Alpha.epub");
        let prc = parent.join("Books").join("Beta.prc");
        let ignored = parent.join("$RECYCLE.BIN").join("trash.epub");
        fs::create_dir_all(prc.parent().unwrap()).unwrap();
        fs::create_dir_all(ignored.parent().unwrap()).unwrap();
        File::create(&epub).unwrap();
        File::create(&prc).unwrap();
        File::create(&ignored).unwrap();
        File::create(parent.join("image.jpg")).unwrap();

        let found = discover_ebook_files(parent);
        assert_eq!(found, vec![epub, prc]);
    }
}
