//! C-FILEPREVIEW: background file previews for the floating file chooser (images, text, directories,
//! Freedesktop thumbnail cache lookup, and metadata fallback).
//!
//! All disk reads and image decoding run on a dedicated worker thread so the Wayland compositor main
//! loop never blocks. Requests coalesce over a short debounce window (`FILE_PREVIEW_DEBOUNCE_MS`) and
//! carry a monotonic generation counter so stale results are discarded. Preview contents are never
//! logged.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{Cursor, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::config::{
    FILE_PREVIEW_CACHE_CAP, FILE_PREVIEW_DEBOUNCE_MS, FILE_PREVIEW_MAX_DIR_ENTRIES, FILE_PREVIEW_MAX_IMAGE_ALLOC,
    FILE_PREVIEW_MAX_IMAGE_DIM, FILE_PREVIEW_MAX_IMAGE_FILE_BYTES, FILE_PREVIEW_MAX_LINE_CHARS, FILE_PREVIEW_MAX_TEXT_BYTES,
    FILE_PREVIEW_MAX_TEXT_LINES,
};
use crate::filepick::{format_mtime, human_size};

/// A decoded, EXIF-oriented, downscaled preview image ready to blit into a `tiny_skia::Pixmap`.
#[derive(Debug, Clone)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// Opaque RGBA8888 bytes (`width * height * 4`), alpha already composited over a checkerboard.
    pub rgba: Arc<Vec<u8>>,
    pub orig_w: u32,
    pub orig_h: u32,
    pub format: String,
}

impl PartialEq for PreviewImage {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.orig_w == other.orig_w
            && self.orig_h == other.orig_h
            && self.format == other.format
            && Arc::ptr_eq(&self.rgba, &other.rgba)
    }
}

impl Eq for PreviewImage {}

/// The body of a file preview pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewBody {
    Loading,
    Image(PreviewImage),
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    Dir {
        /// `(name, is_dir, size)` of up to `FILE_PREVIEW_MAX_DIR_ENTRIES` entries.
        entries: Vec<(String, bool, u64)>,
        total: usize,
    },
    Meta {
        note: String,
    },
}

/// Complete preview data rendered in the file chooser's right pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreview {
    pub title: String,
    pub meta: String,
    pub body: PreviewBody,
}

impl FilePreview {
    pub fn loading(path: &Path) -> FilePreview {
        FilePreview {
            title: display_title(path),
            meta: String::new(),
            body: PreviewBody::Loading,
        }
    }

    pub fn empty(title: &str, note: &str) -> FilePreview {
        FilePreview {
            title: title.to_string(),
            meta: String::new(),
            body: PreviewBody::Meta { note: note.to_string() },
        }
    }

    pub fn marked_summary(marked: &[String]) -> FilePreview {
        let entries: Vec<(String, bool, u64)> = marked
            .iter()
            .take(FILE_PREVIEW_MAX_DIR_ENTRIES)
            .map(|p| {
                let name = Path::new(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.clone());
                let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                (name, false, size)
            })
            .collect();
        FilePreview {
            title: format!("{} selected file{}", marked.len(), if marked.len() == 1 { "" } else { "s" }),
            meta: "Marked with Tab/Shift-Tab".into(),
            body: PreviewBody::Dir {
                entries,
                total: marked.len(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewCacheKey {
    pub path: PathBuf,
    pub max_w: u32,
    pub max_h: u32,
}

#[derive(Debug, Clone)]
pub struct PreviewReq {
    pub gen: u64,
    pub path: PathBuf,
    pub max_w: u32,
    pub max_h: u32,
    pub scale_x100: u32,
}

#[derive(Debug, Clone)]
pub struct PreviewReady {
    pub gen: u64,
    pub key: PreviewCacheKey,
    pub preview: FilePreview,
}

pub type PreviewSink = Arc<dyn Fn(PreviewReady) + Send + Sync>;

// ---------- background worker with coalescing debounce ----------

struct WorkerSlot {
    latest_gen: u64,
    pending: Option<(PreviewReq, Instant)>,
    shutdown: bool,
}

struct PreviewWorker {
    slot: Arc<(Mutex<WorkerSlot>, Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PreviewWorker {
    fn spawn(sink: PreviewSink) -> PreviewWorker {
        let slot = Arc::new((
            Mutex::new(WorkerSlot {
                latest_gen: 0,
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_slot = slot.clone();
        let handle = std::thread::Builder::new()
            .name("web-filepreview".into())
            .spawn(move || worker_loop(worker_slot, sink))
            .ok();
        PreviewWorker { slot, handle }
    }

    fn submit(&self, req: PreviewReq, debounce: Duration) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut s) = lock.lock() {
            s.latest_gen = req.gen;
            s.pending = Some((req, Instant::now() + debounce));
            cvar.notify_one();
        }
    }

    fn cancel(&self, gen: u64) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut s) = lock.lock() {
            s.latest_gen = gen;
            s.pending = None;
            cvar.notify_one();
        }
    }
}

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut s) = lock.lock() {
            s.shutdown = true;
            s.pending = None;
            cvar.notify_one();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn worker_loop(slot: Arc<(Mutex<WorkerSlot>, Condvar)>, sink: PreviewSink) {
    let (lock, cvar) = &*slot;
    loop {
        let req = {
            let Ok(mut s) = lock.lock() else { return };
            loop {
                if s.shutdown {
                    return;
                }
                let Some((_, deadline)) = &s.pending else {
                    s = match cvar.wait(s) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    continue;
                };
                let now = Instant::now();
                if *deadline > now {
                    let wait = *deadline - now;
                    s = match cvar.wait_timeout(s, wait) {
                        Ok((g, _)) => g,
                        Err(_) => return,
                    };
                    continue;
                }
                if let Some((req, _)) = s.pending.take() {
                    break req;
                }
            }
        };
        let preview = build_preview(&req.path, req.max_w, req.max_h, (req.scale_x100 as f32 / 100.0).max(1.0));
        let still_current = lock.lock().map(|s| !s.shutdown && s.latest_gen == req.gen).unwrap_or(false);
        if still_current {
            let key = PreviewCacheKey {
                path: req.path,
                max_w: req.max_w,
                max_h: req.max_h,
            };
            sink(PreviewReady {
                gen: req.gen,
                key,
                preview,
            });
        }
    }
}

// ---------- per-shell state & session LRU cache ----------

/// Held on `Keys`: manages active preview generation, session-scoped LRU cache, and lazy worker.
pub struct FilePreviewState {
    sink: Option<PreviewSink>,
    worker: Option<PreviewWorker>,
    gen: u64,
    active: Option<PreviewCacheKey>,
    pub current: Option<FilePreview>,
    cache: VecDeque<(PreviewCacheKey, FilePreview)>,
    debounce: Duration,
}

impl Default for FilePreviewState {
    fn default() -> FilePreviewState {
        FilePreviewState {
            sink: None,
            worker: None,
            gen: 0,
            active: None,
            current: None,
            cache: VecDeque::new(),
            debounce: Duration::from_millis(FILE_PREVIEW_DEBOUNCE_MS),
        }
    }
}

impl FilePreviewState {
    pub fn set_sink(&mut self, sink: PreviewSink) {
        self.sink = Some(sink);
        self.worker = None;
    }

    #[cfg(test)]
    pub fn set_debounce(&mut self, d: Duration) {
        self.debounce = d;
    }

    /// Cancels any pending preview and clears the session cache so decoded pixels are freed at once.
    pub fn clear(&mut self) {
        self.gen = self.gen.wrapping_add(1);
        if let Some(w) = &self.worker {
            w.cancel(self.gen);
        }
        self.active = None;
        self.current = None;
        self.cache.clear();
    }

    /// Sets an instant in-memory preview (e.g. marked summary or empty state) and cancels worker I/O.
    pub fn set_instant(&mut self, preview: FilePreview) {
        if self.active.is_none() && self.current.as_ref() == Some(&preview) {
            return;
        }
        self.gen = self.gen.wrapping_add(1);
        if let Some(w) = &self.worker {
            w.cancel(self.gen);
        }
        self.active = None;
        self.current = Some(preview);
    }

    /// Requests a preview for `path` sized to `max_w x max_h` physical px at `scale`.
    pub fn request(&mut self, path: PathBuf, max_w: u32, max_h: u32, scale: f64) {
        let key = PreviewCacheKey {
            path: path.clone(),
            max_w: max_w.max(1),
            max_h: max_h.max(1),
        };
        if self.active.as_ref() == Some(&key) {
            return;
        }
        self.active = Some(key.clone());
        self.gen = self.gen.wrapping_add(1);
        let gen = self.gen;

        if let Some(pos) = self.cache.iter().position(|(k, _)| k == &key) {
            let entry = self.cache.remove(pos).unwrap();
            let preview = entry.1.clone();
            self.cache.push_front(entry);
            if let Some(w) = &self.worker {
                w.cancel(gen);
            }
            self.current = Some(preview);
            return;
        }

        self.current = Some(FilePreview::loading(&path));
        if self.worker.is_none() {
            if let Some(sink) = self.sink.clone() {
                self.worker = Some(PreviewWorker::spawn(sink));
            }
        }
        if let Some(w) = &self.worker {
            w.submit(
                PreviewReq {
                    gen,
                    path,
                    max_w: key.max_w,
                    max_h: key.max_h,
                    scale_x100: (scale * 100.0).round().clamp(100.0, 800.0) as u32,
                },
                self.debounce,
            );
        }
    }

    /// Delivers a finished background preview. Returns `true` if it matched the active request.
    pub fn on_ready(&mut self, ready: PreviewReady) -> bool {
        if ready.gen != self.gen {
            return false;
        }
        self.cache.retain(|(k, _)| k != &ready.key);
        self.cache.push_front((ready.key, ready.preview.clone()));
        while self.cache.len() > FILE_PREVIEW_CACHE_CAP {
            self.cache.pop_back();
        }
        self.current = Some(ready.preview);
        true
    }
}

// ---------- preview builder (runs off the main thread) ----------

fn display_title(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn join_meta(parts: &[String]) -> String {
    parts.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ")
}

/// Builds a preview for `path` sized to `max_w x max_h` physical px. Safe against FIFOs,
/// decompression bombs, giant files, and binary content.
pub fn build_preview(path: &Path, max_w: u32, max_h: u32, scale: f32) -> FilePreview {
    build_preview_with_thumb_dir(path, max_w, max_h, scale, freedesktop_thumbnail_dir().as_deref())
}

pub fn build_preview_with_thumb_dir(path: &Path, max_w: u32, max_h: u32, scale: f32, thumb_dir: Option<&Path>) -> FilePreview {
    let title = display_title(path);
    let md = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            return FilePreview {
                title,
                meta: String::new(),
                body: PreviewBody::Meta {
                    note: format!("Cannot read: {e}"),
                },
            };
        }
    };
    let mt = md.modified().ok().map(format_mtime).unwrap_or_default();

    if md.is_dir() {
        return build_dir_preview(path, title, mt);
    }
    if !md.file_type().is_file() {
        return FilePreview {
            title,
            meta: mt,
            body: PreviewBody::Meta {
                note: "Special file (not previewed)".into(),
            },
        };
    }

    let size = md.len();
    let mtime = md.modified().ok();
    let size_s = human_size(size);

    if size == 0 {
        return FilePreview {
            title,
            meta: join_meta(&["Empty".into(), size_s, mt]),
            body: PreviewBody::Meta { note: "Empty file".into() },
        };
    }

    // Open non-blocking and re-check file type to guard against TOCTOU to a FIFO.
    let mut file = match OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
        Ok(f) => f,
        Err(e) => {
            return FilePreview {
                title,
                meta: join_meta(&[size_s, mt]),
                body: PreviewBody::Meta {
                    note: format!("Cannot open: {e}"),
                },
            };
        }
    };
    if !file.metadata().map(|m| m.file_type().is_file()).unwrap_or(false) {
        return FilePreview {
            title,
            meta: mt,
            body: PreviewBody::Meta {
                note: "Special file (not previewed)".into(),
            },
        };
    }

    // Read up to 4 KiB first to sniff format without slurping large files.
    let mut sniff = Vec::with_capacity(4096.min(size as usize));
    if let Err(e) = (&mut file).take(4096).read_to_end(&mut sniff) {
        return FilePreview {
            title,
            meta: join_meta(&[size_s, mt]),
            body: PreviewBody::Meta {
                note: format!("Cannot read: {e}"),
            },
        };
    }

    // 1) Directly supported pure-Rust image formats (PNG, JPEG, WebP, GIF, BMP).
    if let Ok(fmt) = image::guess_format(&sniff) {
        if supported_image_format(fmt) {
            if size > FILE_PREVIEW_MAX_IMAGE_FILE_BYTES {
                if let Some(p) = try_cached_thumbnail(path, &title, size, mtime, &size_s, &mt, max_w, max_h, scale, thumb_dir) {
                    return p;
                }
                return FilePreview {
                    title,
                    meta: join_meta(&[format_name(fmt).into(), size_s, mt]),
                    body: PreviewBody::Meta {
                        note: "Image file too large to preview".into(),
                    },
                };
            }
            let mut bytes = sniff;
            let rest_cap = FILE_PREVIEW_MAX_IMAGE_FILE_BYTES.saturating_sub(bytes.len() as u64) + 1;
            if let Err(e) = (&mut file).take(rest_cap).read_to_end(&mut bytes) {
                return FilePreview {
                    title,
                    meta: join_meta(&[format_name(fmt).into(), size_s, mt]),
                    body: PreviewBody::Meta {
                        note: format!("Cannot read image: {e}"),
                    },
                };
            }
            if bytes.len() as u64 > FILE_PREVIEW_MAX_IMAGE_FILE_BYTES {
                return FilePreview {
                    title,
                    meta: join_meta(&[format_name(fmt).into(), size_s, mt]),
                    body: PreviewBody::Meta {
                        note: "Image file too large to preview".into(),
                    },
                };
            }
            return match decode_image_bytes(&bytes, fmt, max_w, max_h, scale) {
                Ok(img) => {
                    let dims = format!("{}×{}", img.orig_w, img.orig_h);
                    let meta = join_meta(&[img.format.clone(), dims, size_s, mt]);
                    FilePreview {
                        title,
                        meta,
                        body: PreviewBody::Image(img),
                    }
                }
                Err(reason) => {
                    if let Some(p) = try_cached_thumbnail(path, &title, size, mtime, &size_s, &mt, max_w, max_h, scale, thumb_dir) {
                        return p;
                    }
                    FilePreview {
                        title,
                        meta: join_meta(&[format_name(fmt).into(), size_s, mt]),
                        body: PreviewBody::Meta {
                            note: format!("Cannot preview image: {reason}"),
                        },
                    }
                }
            };
        }
    }

    // 2) Opportunistic read-only Freedesktop thumbnail cache lookup (videos, PDFs, SVGs, HEIC, etc.).
    if let Some(p) = try_cached_thumbnail(path, &title, size, mtime, &size_s, &mt, max_w, max_h, scale, thumb_dir) {
        return p;
    }

    // 3) Text preview if the prefix looks like UTF-8 text (no NULs).
    if looks_like_text(&sniff) {
        let mut buf = sniff;
        let rem = FILE_PREVIEW_MAX_TEXT_BYTES.saturating_sub(buf.len() as u64);
        if rem > 0 {
            let _ = (&mut file).take(rem).read_to_end(&mut buf);
        }
        if let Some(text) = decode_utf8_prefix(&buf) {
            if is_printable_text(text) {
                let (lines, lines_truncated) = slice_text_lines(text);
                let truncated = size > FILE_PREVIEW_MAX_TEXT_BYTES || lines_truncated;
                return FilePreview {
                    title,
                    meta: join_meta(&["Text".into(), size_s, mt]),
                    body: PreviewBody::Text { lines, truncated },
                };
            }
        }
    }

    // 4) Metadata-only fallback for binary/unsupported files.
    let kind = ext_label(path);
    FilePreview {
        title,
        meta: join_meta(&[kind, size_s, mt]),
        body: PreviewBody::Meta {
            note: "No preview available".into(),
        },
    }
}

fn build_dir_preview(path: &Path, title: String, mt: String) -> FilePreview {
    let rd = match std::fs::read_dir(path) {
        Ok(r) => r,
        Err(e) => {
            return FilePreview {
                title,
                meta: join_meta(&["Directory".into(), mt]),
                body: PreviewBody::Meta {
                    note: format!("Cannot list directory: {e}"),
                },
            };
        }
    };
    let mut items: Vec<(String, bool, u64)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(md) = std::fs::metadata(entry.path()) else { continue };
        items.push((name, md.is_dir(), md.len()));
    }
    items.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });
    let total = items.len();
    items.truncate(FILE_PREVIEW_MAX_DIR_ENTRIES);
    let count = format!("{total} item{}", if total == 1 { "" } else { "s" });
    let meta = join_meta(&["Directory".into(), count, mt]);
    if total == 0 {
        return FilePreview {
            title,
            meta,
            body: PreviewBody::Meta {
                note: "Directory is empty".into(),
            },
        };
    }
    FilePreview {
        title,
        meta,
        body: PreviewBody::Dir { entries: items, total },
    }
}

// ---------- image decoding, EXIF orientation, alpha checkerboard ----------

fn supported_image_format(fmt: ImageFormat) -> bool {
    matches!(
        fmt,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp
    )
}

fn format_name(fmt: ImageFormat) -> &'static str {
    match fmt {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::WebP => "WebP",
        ImageFormat::Gif => "GIF",
        ImageFormat::Bmp => "BMP",
        _ => "Image",
    }
}

fn ext_label(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 10)
        .map(|e| e.to_ascii_uppercase())
        .unwrap_or_else(|| "File".into())
}

pub fn decode_image_bytes(bytes: &[u8], fmt: ImageFormat, max_w: u32, max_h: u32, scale: f32) -> Result<PreviewImage, String> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(FILE_PREVIEW_MAX_IMAGE_DIM);
    limits.max_image_height = Some(FILE_PREVIEW_MAX_IMAGE_DIM);
    limits.max_alloc = Some(FILE_PREVIEW_MAX_IMAGE_ALLOC);

    let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);

    let orig_w = img.width().max(1);
    let orig_h = img.height().max(1);
    let max_w = max_w.max(1);
    let max_h = max_h.max(1);

    let resized = if orig_w > max_w || orig_h > max_h {
        let factor = (max_w as f64 / orig_w as f64).min(max_h as f64 / orig_h as f64);
        let tw = ((orig_w as f64 * factor).round() as u32).clamp(1, max_w);
        let th = ((orig_h as f64 * factor).round() as u32).clamp(1, max_h);
        img.resize_exact(tw, th, FilterType::Triangle)
    } else {
        img
    };

    let mut rgba = resized.into_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    composite_checkerboard_if_alpha(rgba.as_mut(), w, h, scale);

    Ok(PreviewImage {
        width: w,
        height: h,
        rgba: Arc::new(rgba.into_raw()),
        orig_w,
        orig_h,
        format: format_name(fmt).to_string(),
    })
}

/// If any pixel has `alpha < 255`, composites the image over a subtle checkerboard so both dark
/// and light transparent graphics remain legible on the dark preview background.
fn composite_checkerboard_if_alpha(rgba: &mut [u8], w: u32, h: u32, scale: f32) {
    if !rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255) {
        return;
    }
    let cell = ((8.0 * scale).round() as u32).max(4);
    for y in 0..h {
        let cy = y / cell;
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let a = rgba[idx + 3] as u32;
            if a == 255 {
                continue;
            }
            let bg: u32 = if (x / cell + cy).is_multiple_of(2) { 58 } else { 82 };
            let inv = 255 - a;
            rgba[idx] = ((rgba[idx] as u32 * a + bg * inv + 127) / 255) as u8;
            rgba[idx + 1] = ((rgba[idx + 1] as u32 * a + bg * inv + 127) / 255) as u8;
            rgba[idx + 2] = ((rgba[idx + 2] as u32 * a + bg * inv + 127) / 255) as u8;
            rgba[idx + 3] = 255;
        }
    }
}

// ---------- text sniffing & line slicing ----------

fn looks_like_text(buf: &[u8]) -> bool {
    !buf.is_empty() && !buf.contains(&0)
}

/// Decodes UTF-8, trimming up to 3 trailing bytes if a multi-byte sequence was split by the read cap.
fn decode_utf8_prefix(buf: &[u8]) -> Option<&str> {
    match std::str::from_utf8(buf) {
        Ok(s) => Some(s),
        Err(e) => {
            let valid = e.valid_up_to();
            if buf.len() - valid <= 3 && e.error_len().is_none() {
                std::str::from_utf8(&buf[..valid]).ok()
            } else {
                None
            }
        }
    }
}

fn is_printable_text(s: &str) -> bool {
    let mut total = 0usize;
    let mut bad = 0usize;
    for c in s.chars().take(4096) {
        total += 1;
        if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            bad += 1;
        }
    }
    total > 0 && bad * 10 <= total
}

fn slice_text_lines(text: &str) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut truncated = false;
    for raw in text.lines() {
        if lines.len() >= FILE_PREVIEW_MAX_TEXT_LINES {
            truncated = true;
            break;
        }
        let mut out = String::new();
        let mut count = 0usize;
        for c in raw.chars() {
            if c == '\t' {
                for _ in 0..4 {
                    if count >= FILE_PREVIEW_MAX_LINE_CHARS {
                        break;
                    }
                    out.push(' ');
                    count += 1;
                }
            } else {
                if count >= FILE_PREVIEW_MAX_LINE_CHARS {
                    out.push('…');
                    break;
                }
                out.push(if c.is_control() { ' ' } else { c });
                count += 1;
            }
        }
        lines.push(out);
    }
    (lines, truncated)
}

// ---------- Freedesktop Thumbnail Managing Standard (read-only) ----------

/// `$XDG_CACHE_HOME/thumbnails`, else `$HOME/.cache/thumbnails`.
pub fn freedesktop_thumbnail_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("thumbnails"));
        }
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join(".cache/thumbnails"))
}

/// Canonical `file://` URI for Freedesktop thumbnail hashing.
pub fn file_uri_for_thumbnail(path: &Path) -> Option<String> {
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    url::Url::from_file_path(&canon).ok().map(|u| u.to_string())
}

#[allow(clippy::too_many_arguments)]
fn try_cached_thumbnail(
    path: &Path,
    title: &str,
    size: u64,
    mtime: Option<SystemTime>,
    size_s: &str,
    mt: &str,
    max_w: u32,
    max_h: u32,
    scale: f32,
    thumb_dir: Option<&Path>,
) -> Option<FilePreview> {
    let thumb_dir = thumb_dir?;
    let mtime_secs = mtime?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let uri = file_uri_for_thumbnail(path)?;
    let hash = md5_hex(uri.as_bytes());
    let filename = format!("{hash}.png");

    for sub in ["xx-large", "x-large", "large", "normal"] {
        let candidate = thumb_dir.join(sub).join(&filename);
        let Ok(md) = std::fs::metadata(&candidate) else { continue };
        if !md.file_type().is_file() || md.len() > FILE_PREVIEW_MAX_IMAGE_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&candidate) else { continue };
        if !thumbnail_matches(&bytes, &uri, mtime_secs, size) {
            continue;
        }
        if let Ok(mut img) = decode_image_bytes(&bytes, ImageFormat::Png, max_w, max_h, scale) {
            let ext = ext_label(path);
            img.format = format!("Thumbnail ({ext})");
            let meta = join_meta(&[img.format.clone(), size_s.to_string(), mt.to_string()]);
            return Some(FilePreview {
                title: title.to_string(),
                meta,
                body: PreviewBody::Image(img),
            });
        }
    }
    None
}

/// Validates Freedesktop `Thumb::MTime` (required), plus `Thumb::URI` and `Thumb::Size` when present.
pub fn thumbnail_matches(png_bytes: &[u8], expected_uri: &str, expected_mtime_secs: u64, expected_size: u64) -> bool {
    let chunks = parse_png_text_chunks(png_bytes);
    let mut saw_mtime = false;
    for (k, v) in chunks {
        match k.as_str() {
            "Thumb::MTime" => {
                if v.trim().parse::<u64>().ok() != Some(expected_mtime_secs) {
                    return false;
                }
                saw_mtime = true;
            }
            "Thumb::URI" if v != expected_uri => return false,
            "Thumb::Size" if v.trim().parse::<u64>().ok() != Some(expected_size) => return false,
            _ => {}
        }
    }
    saw_mtime
}

/// Extracts `(keyword, text)` pairs from uncompressed PNG `tEXt` chunks.
pub fn parse_png_text_chunks(bytes: &[u8]) -> Vec<(String, String)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    let mut out = Vec::new();
    if bytes.len() < 8 || bytes[..8] != SIG {
        return out;
    }
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else { break };
        let Some(next) = data_end.checked_add(4) else { break };
        if next > bytes.len() {
            break;
        }
        if kind == b"tEXt" {
            let data = &bytes[data_start..data_end];
            if let Some(nul) = data.iter().position(|&b| b == 0) {
                let key = String::from_utf8_lossy(&data[..nul]).into_owned();
                let val = String::from_utf8_lossy(&data[nul + 1..]).into_owned();
                out.push((key, val));
            }
        } else if kind == b"IEND" {
            break;
        }
        pos = next;
    }
    out
}

/// RFC 1321 MD5 lowercase hex digest, used strictly as the Freedesktop thumbnail cache key.
pub fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1,
        0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453,
        0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942,
        0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
        0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d,
        0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let o = i * 4;
            *w = u32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    let mut hex = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
