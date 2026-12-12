use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use image::ImageReader;

use crate::library::ComicLibrary;

pub const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_CACHE_TEXTURES: usize = 45;
const WORKER_COUNT: usize = 3;
const MAX_UPLOADS_PER_FRAME: usize = 3;

#[derive(Debug, Clone)]
struct DecodeJob {
    generation: u64,
    global_index: usize,
    path: PathBuf,
    max_side: u32,
}

#[derive(Debug, Clone)]
struct ProbeJob {
    generation: u64,
    global_index: usize,
    path: PathBuf,
}

struct SharedQueue {
    generation: u64,
    decode_queue: VecDeque<DecodeJob>,
    probe_queue: VecDeque<ProbeJob>,
    in_flight_decode: HashSet<usize>,
    in_flight_probe: HashSet<usize>,
    shutdown: bool,
}

enum LoaderEvent {
    Decoded {
        generation: u64,
        global_index: usize,
        orig_size: Option<(u32, u32)>,
        result: Result<ColorImage, String>,
    },
    Probed {
        generation: u64,
        global_index: usize,
        dims: Option<(u32, u32)>,
    },
}

enum WorkerTask {
    Decode(DecodeJob),
    Probe(ProbeJob),
}

pub struct CachedTexture {
    pub texture: TextureHandle,
    pub last_used_frame: u64,
    pub byte_size: usize,
    pub orig_size: (u32, u32),
}

pub struct ImageLoader {
    shared: Arc<(Mutex<SharedQueue>, Condvar)>,
    rx: Receiver<LoaderEvent>,
    workers: Vec<JoinHandle<()>>,
    generation: u64,
    pub textures: HashMap<usize, CachedTexture>,
    pub failed: HashMap<usize, String>,
    pending_uploads: VecDeque<(usize, (u32, u32), ColorImage)>,
    pending_upload_indices: HashSet<usize>,
    total_bytes: usize,
    frame_counter: u64,
}

impl ImageLoader {
    pub fn new(ctx: Context) -> Self {
        let shared = Arc::new((
            Mutex::new(SharedQueue {
                generation: 1,
                decode_queue: VecDeque::new(),
                probe_queue: VecDeque::new(),
                in_flight_decode: HashSet::new(),
                in_flight_probe: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel::<LoaderEvent>();

        let mut workers = Vec::with_capacity(WORKER_COUNT);
        for idx in 0..WORKER_COUNT {
            let shared_clone = Arc::clone(&shared);
            let tx_clone = tx.clone();
            let ctx_clone = ctx.clone();
            let handle = thread::Builder::new()
                .name(format!("comicflow-img-{idx}"))
                .spawn(move || worker_loop(shared_clone, tx_clone, ctx_clone))
                .expect("Failed to spawn image loader worker thread");
            workers.push(handle);
        }

        Self {
            shared,
            rx,
            workers,
            generation: 1,
            textures: HashMap::new(),
            failed: HashMap::new(),
            pending_uploads: VecDeque::new(),
            pending_upload_indices: HashSet::new(),
            total_bytes: 0,
            frame_counter: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    pub fn reset_for_new_library(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.textures.clear();
        self.failed.clear();
        self.pending_uploads.clear();
        self.pending_upload_indices.clear();
        self.total_bytes = 0;

        {
            let (lock, _) = &*self.shared;
            if let Ok(mut q) = lock.lock() {
                q.generation = self.generation;
                q.decode_queue.clear();
                q.probe_queue.clear();
                q.in_flight_decode.clear();
                q.in_flight_probe.clear();
            }
        }

        while self.rx.try_recv().is_ok() {}
    }

    pub fn get_texture(&mut self, global_index: usize) -> Option<&TextureHandle> {
        let frame = self.frame_counter;
        let entry = self.textures.get_mut(&global_index)?;
        entry.last_used_frame = frame;
        Some(&entry.texture)
    }

    pub fn get_error(&self, global_index: usize) -> Option<&str> {
        self.failed.get(&global_index).map(String::as_str)
    }

    /// Drains worker results and uploads at most `MAX_UPLOADS_PER_FRAME` textures to the GPU.
    /// Returns `true` if any page dimensions were newly discovered or refined.
    pub fn drain_events(&mut self, ctx: &Context, library: &mut ComicLibrary) -> bool {
        let mut dims_changed = false;

        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                LoaderEvent::Probed {
                    generation,
                    global_index,
                    dims,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(d) = dims {
                        if let Some(page) = library.pages.get_mut(global_index) {
                            if page.dimensions != Some(d) {
                                page.dimensions = Some(d);
                                dims_changed = true;
                            }
                        }
                    }
                }
                LoaderEvent::Decoded {
                    generation,
                    global_index,
                    orig_size,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(d) = orig_size {
                        if let Some(page) = library.pages.get_mut(global_index) {
                            if page.dimensions != Some(d) {
                                page.dimensions = Some(d);
                                dims_changed = true;
                            }
                        }
                    }
                    match result {
                        Ok(color_image) => {
                            let resolved_size = orig_size.unwrap_or((
                                color_image.size[0] as u32,
                                color_image.size[1] as u32,
                            ));
                            if !self.textures.contains_key(&global_index)
                                && !self.pending_upload_indices.contains(&global_index)
                            {
                                self.pending_upload_indices.insert(global_index);
                                self.pending_uploads.push_back((
                                    global_index,
                                    resolved_size,
                                    color_image,
                                ));
                            }
                        }
                        Err(err) => {
                            self.failed.insert(global_index, err);
                        }
                    }
                }
            }
        }

        let mut uploaded = 0;
        while uploaded < MAX_UPLOADS_PER_FRAME {
            let Some((global_index, orig_size, color_image)) = self.pending_uploads.pop_front()
            else {
                break;
            };
            self.pending_upload_indices.remove(&global_index);
            if self.textures.contains_key(&global_index) {
                continue;
            }
            let byte_size = color_image.size[0] * color_image.size[1] * 4;
            let tex = ctx.load_texture(
                format!("comicflow-page-{global_index}"),
                color_image,
                TextureOptions::LINEAR,
            );
            self.total_bytes += byte_size;
            self.textures.insert(
                global_index,
                CachedTexture {
                    texture: tex,
                    last_used_frame: self.frame_counter,
                    byte_size,
                    orig_size,
                },
            );
            uploaded += 1;
        }

        if !self.pending_uploads.is_empty() {
            ctx.request_repaint();
        }

        dims_changed
    }

    /// Updates prioritized background decode and header-probe queues around the visible range.
    pub fn request_window(
        &self,
        library: &ComicLibrary,
        visible: RangeInclusive<usize>,
        center_idx: usize,
        max_texture_side: u32,
    ) {
        let total = library.page_count();
        if total == 0 {
            return;
        }
        let vis_start = (*visible.start()).min(total - 1);
        let vis_end = (*visible.end()).min(total - 1);
        let max_side = max_texture_side.clamp(1024, 8192);

        let mut desired_decode = Vec::with_capacity(24);
        for idx in vis_start..=vis_end {
            desired_decode.push(idx);
        }
        let ahead_end = (vis_end + 8).min(total - 1);
        for idx in (vis_end + 1)..=ahead_end {
            desired_decode.push(idx);
        }
        let behind_start = vis_start.saturating_sub(3);
        for idx in (behind_start..vis_start).rev() {
            desired_decode.push(idx);
        }

        let probe_start = center_idx.saturating_sub(40);
        let probe_end = (center_idx + 80).min(total - 1);
        let mut desired_probe: Vec<usize> = (probe_start..=probe_end)
            .filter(|&idx| {
                library
                    .pages
                    .get(idx)
                    .map(|p| p.dimensions.is_none())
                    .unwrap_or(false)
                    && !self.failed.contains_key(&idx)
            })
            .collect();
        desired_probe.sort_by_key(|&idx| idx.abs_diff(center_idx));

        let (lock, cvar) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            q.decode_queue.clear();
            for idx in desired_decode {
                if self.textures.contains_key(&idx)
                    || self.failed.contains_key(&idx)
                    || self.pending_upload_indices.contains(&idx)
                    || q.in_flight_decode.contains(&idx)
                {
                    continue;
                }
                if let Some(page) = library.pages.get(idx) {
                    q.decode_queue.push_back(DecodeJob {
                        generation: self.generation,
                        global_index: idx,
                        path: page.path.clone(),
                        max_side,
                    });
                }
            }

            q.probe_queue.clear();
            for idx in desired_probe {
                if q.in_flight_probe.contains(&idx) || q.in_flight_decode.contains(&idx) {
                    continue;
                }
                if let Some(page) = library.pages.get(idx) {
                    q.probe_queue.push_back(ProbeJob {
                        generation: self.generation,
                        global_index: idx,
                        path: page.path.clone(),
                    });
                }
            }

            cvar.notify_all();
        }
    }

    pub fn evict_if_needed(&mut self, protected: &RangeInclusive<usize>) {
        while self.textures.len() > MAX_CACHE_TEXTURES || self.total_bytes > MAX_CACHE_BYTES {
            let candidate = self
                .textures
                .iter()
                .filter(|(idx, _)| !protected.contains(idx))
                .min_by_key(|(_, tex)| tex.last_used_frame)
                .map(|(idx, _)| *idx);

            let Some(evict_idx) = candidate else {
                break;
            };

            if let Some(removed) = self.textures.remove(&evict_idx) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
            }
        }
    }

    pub fn cached_count(&self) -> usize {
        self.textures.len()
    }

    pub fn cached_megabytes(&self) -> f32 {
        self.total_bytes as f32 / (1024.0 * 1024.0)
    }
}

impl Drop for ImageLoader {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            if let Ok(mut q) = lock.lock() {
                q.shutdown = true;
                q.decode_queue.clear();
                q.probe_queue.clear();
                cvar.notify_all();
            }
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    shared: Arc<(Mutex<SharedQueue>, Condvar)>,
    tx: Sender<LoaderEvent>,
    ctx: Context,
) {
    loop {
        let task = {
            let (lock, cvar) = &*shared;
            let mut q = match lock.lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(job) = q.decode_queue.pop_front() {
                    q.in_flight_decode.insert(job.global_index);
                    break WorkerTask::Decode(job);
                }
                if let Some(job) = q.probe_queue.pop_front() {
                    q.in_flight_probe.insert(job.global_index);
                    break WorkerTask::Probe(job);
                }
                q = match cvar.wait(q) {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
            }
        };

        match task {
            WorkerTask::Decode(job) => {
                let decoded = decode_to_color_image(&job.path, job.max_side);
                let (orig_size, result) = match decoded {
                    Ok((orig, img)) => (Some(orig), Ok(img)),
                    Err(e) => (None, Err(e)),
                };
                {
                    let (lock, _) = &*shared;
                    if let Ok(mut q) = lock.lock() {
                        if q.generation == job.generation {
                            q.in_flight_decode.remove(&job.global_index);
                        }
                    }
                }
                let _ = tx.send(LoaderEvent::Decoded {
                    generation: job.generation,
                    global_index: job.global_index,
                    orig_size,
                    result,
                });
                ctx.request_repaint();
            }
            WorkerTask::Probe(job) => {
                let dims = probe_dimensions(&job.path);
                {
                    let (lock, _) = &*shared;
                    if let Ok(mut q) = lock.lock() {
                        if q.generation == job.generation {
                            q.in_flight_probe.remove(&job.global_index);
                        }
                    }
                }
                let _ = tx.send(LoaderEvent::Probed {
                    generation: job.generation,
                    global_index: job.global_index,
                    dims,
                });
                ctx.request_repaint();
            }
        }
    }
}

fn probe_dimensions(path: &Path) -> Option<(u32, u32)> {
    if let Ok(dims) = image::image_dimensions(path) {
        return Some(dims);
    }
    ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn decode_to_color_image(
    path: &Path,
    max_side: u32,
) -> Result<((u32, u32), ColorImage), String> {
    let reader = ImageReader::open(path)
        .map_err(|e| format!("Failed to open '{}': {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| format!("Failed to detect format '{}': {e}", path.display()))?;

    let mut dyn_img = reader
        .decode()
        .map_err(|e| format!("Failed to decode '{}': {e}", path.display()))?;

    let orig_w = dyn_img.width();
    let orig_h = dyn_img.height();

    if orig_w > max_side || orig_h > max_side {
        let scale = (max_side as f64 / orig_w.max(1) as f64)
            .min(max_side as f64 / orig_h.max(1) as f64);
        let target_w = ((orig_w as f64 * scale).round() as u32).max(1);
        let target_h = ((orig_h as f64 * scale).round() as u32).max(1);
        dyn_img = dyn_img.resize(target_w, target_h, FilterType::Triangle);
    }

    let rgba = dyn_img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(((orig_w, orig_h), color_image))
}

/// Synchronous single-image probe + decode helper used by `--self-check`.
pub fn decode_single_for_check(path: &Path) -> Result<(u32, u32), String> {
    let probed = probe_dimensions(path)
        .ok_or_else(|| format!("Header probe failed for '{}'", path.display()))?;
    let (decoded_dims, _) = decode_to_color_image(path, 8192)?;
    if probed != decoded_dims {
        return Err(format!(
            "Dimension mismatch for '{}': probed {:?} vs decoded {:?}",
            path.display(),
            probed,
            decoded_dims
        ));
    }
    Ok(decoded_dims)
}

const COVER_MAX_SIDE: u32 = 360;
const MAX_COVER_UPLOADS_PER_FRAME: usize = 4;

struct CoverResult {
    key: String,
    result: Result<ColorImage, String>,
}

/// Dedicated asynchronous cover-thumbnail decoder for the Library bookshelf view.
pub struct CoverLoader {
    job_tx: Option<Sender<(String, PathBuf)>>,
    result_rx: Receiver<CoverResult>,
    worker: Option<JoinHandle<()>>,
    textures: HashMap<String, TextureHandle>,
    requested: HashSet<String>,
    failed: HashSet<String>,
    pending_uploads: VecDeque<(String, ColorImage)>,
}

impl CoverLoader {
    pub fn new(ctx: Context) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<(String, PathBuf)>();
        let (result_tx, result_rx) = mpsc::channel::<CoverResult>();

        let worker = thread::Builder::new()
            .name("comicflow-covers".to_string())
            .spawn(move || {
                while let Ok((key, path)) = job_rx.recv() {
                    let result = decode_to_color_image(&path, COVER_MAX_SIDE).map(|(_, img)| img);
                    let _ = result_tx.send(CoverResult { key, result });
                    ctx.request_repaint();
                }
            })
            .expect("Failed to spawn cover loader thread");

        Self {
            job_tx: Some(job_tx),
            result_rx,
            worker: Some(worker),
            textures: HashMap::new(),
            requested: HashSet::new(),
            failed: HashSet::new(),
            pending_uploads: VecDeque::new(),
        }
    }

    pub fn drain_events(&mut self, ctx: &Context) {
        while let Ok(ev) = self.result_rx.try_recv() {
            self.requested.remove(&ev.key);
            match ev.result {
                Ok(img) => {
                    if !self.textures.contains_key(&ev.key) {
                        self.pending_uploads.push_back((ev.key, img));
                    }
                }
                Err(_) => {
                    self.failed.insert(ev.key);
                }
            }
        }

        let mut uploaded = 0;
        while uploaded < MAX_COVER_UPLOADS_PER_FRAME {
            let Some((key, img)) = self.pending_uploads.pop_front() else {
                break;
            };
            if self.textures.contains_key(&key) {
                continue;
            }
            let tex = ctx.load_texture(
                format!("comicflow-cover-{key}"),
                img,
                TextureOptions::LINEAR,
            );
            self.textures.insert(key, tex);
            uploaded += 1;
        }

        if !self.pending_uploads.is_empty() {
            ctx.request_repaint();
        }
    }

    pub fn get_or_request(&mut self, key: &str, path: &Path) -> Option<&TextureHandle> {
        if !self.textures.contains_key(key)
            && !self.failed.contains(key)
            && !self.requested.contains(key)
        {
            if let Some(tx) = &self.job_tx {
                if tx.send((key.to_string(), path.to_path_buf())).is_ok() {
                    self.requested.insert(key.to_string());
                }
            }
        }
        self.textures.get(key)
    }

    pub fn invalidate(&mut self, key: &str) {
        self.textures.remove(key);
        self.requested.remove(key);
        self.failed.remove(key);
        self.pending_uploads.retain(|(k, _)| k != key);
    }
}

impl Drop for CoverLoader {
    fn drop(&mut self) {
        self.job_tx.take();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

