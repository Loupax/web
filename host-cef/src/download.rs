//! C-DL: Downloads (originally from spike W5, branch web/w5-streaming). Without a
//! `DownloadHandler` CEF refuses every download (`can_download` defaults to 0). This
//! handler saves each download under `--downloads <dir>` (default `<profile>/downloads`,
//! overridden by the shell to the user's Downloads directory) with no prompt, deduplicating
//! filenames (`report (1).pdf`, `archive (1).tar.gz`) against both disk and in-flight
//! downloads, emits throttled `download` events to the shell, and supports `download-cancel`.

use cef::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::control::emit;
use crate::protocol::{DownloadState, Event};

/// Set once in main from `--downloads` / the profile.
pub static DIR: OnceLock<String> = OnceLock::new();

fn dir() -> String {
    DIR.get().cloned().unwrap_or_else(|| "downloads".into())
}

/// Minimum interval between `progress` events for the same download.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Multi-part archive extensions preserved when inserting ` (N)` before the extension.
const COMPOUND_EXTS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz", ".tar.lzma", ".tar.br"];

/// Sanitizes a server-controlled suggested filename to a single safe path component.
pub fn sanitize_name(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "download.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Splits `name` into `(stem, ext)` where `ext` includes the leading `.` (or is `""`).
/// Leading-dot hidden files without another extension (`.bashrc`) keep the whole name as stem.
pub fn split_stem_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for ext in COMPOUND_EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            let cut = name.len() - ext.len();
            if cut > 1 || !name.starts_with('.') {
                return (&name[..cut], &name[cut..]);
            }
        }
    }
    if let Some(dot) = name.rfind('.') {
        if dot > 0 && dot + 1 < name.len() {
            return (&name[..dot], &name[dot..]);
        }
    }
    (name, "")
}

fn crdownload_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".crdownload");
    PathBuf::from(os)
}

/// Picks a non-colliding destination path inside `dir` for `name`, appending ` (1)`, ` (2)`, ...
/// before the extension while a file, symlink, `.crdownload` partial, or in-flight reservation
/// occupies the candidate path.
pub fn unique_path(dir: &Path, name: &str, reserved: &BTreeSet<PathBuf>) -> PathBuf {
    let is_taken =
        |p: &Path| reserved.contains(p) || std::fs::symlink_metadata(p).is_ok() || std::fs::symlink_metadata(crdownload_path(p)).is_ok();
    let first = dir.join(name);
    if !is_taken(&first) {
        return first;
    }
    let (stem, ext) = split_stem_ext(name);
    for n in 1u64.. {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    unreachable!("u64 counter exhausted")
}

/// Pure per-download tracking state, generic over the cancel callback so it can be unit-tested
/// without CEF.
pub struct Tracker<C> {
    active: BTreeMap<u32, Active<C>>,
    reserved: BTreeSet<PathBuf>,
}

struct Active<C> {
    url: String,
    path: PathBuf,
    last_emit: Instant,
    last_tenth: i32,
    callback: Option<C>,
    cancel_pending: bool,
}

impl<C> Default for Tracker<C> {
    fn default() -> Self {
        Self {
            active: BTreeMap::new(),
            reserved: BTreeSet::new(),
        }
    }
}

/// Outcome of `Tracker::update` for an in-progress tick.
#[derive(Debug, PartialEq, Eq)]
pub enum UpdateAction {
    /// Cancel was requested before the first `on_download_updated` arrived: cancel immediately.
    CancelNow,
    /// Emit a `progress` event to the shell (and optionally log if a 10% step crossed).
    Emit { log: bool },
    /// Throttled: skip event emission (and optionally log if a 10% step crossed).
    Skip { log: bool },
}

impl<C> Tracker<C> {
    /// Reserves a deduplicated path for a new download and records it as active.
    pub fn start(&mut self, id: u32, dir: &Path, suggested: &str, url: String, now: Instant) -> PathBuf {
        let name = sanitize_name(suggested);
        let path = unique_path(dir, &name, &self.reserved);
        self.reserved.insert(path.clone());
        self.active.insert(
            id,
            Active {
                url,
                path: path.clone(),
                last_emit: now,
                last_tenth: -1,
                callback: None,
                cancel_pending: false,
            },
        );
        path
    }

    /// Updates an in-progress download, storing the latest cancel callback and deciding whether
    /// to cancel or emit a throttled `progress` event.
    pub fn update(&mut self, id: u32, pct: i32, cb: Option<C>, now: Instant) -> (String, String, UpdateAction) {
        let Some(entry) = self.active.get_mut(&id) else {
            return (String::new(), String::new(), UpdateAction::Skip { log: false });
        };
        if entry.cancel_pending {
            entry.cancel_pending = false;
            return (
                entry.url.clone(),
                entry.path.to_string_lossy().into_owned(),
                UpdateAction::CancelNow,
            );
        }
        if let Some(c) = cb {
            entry.callback = Some(c);
        }
        let step = pct / 10;
        let log = pct >= 0 && step != entry.last_tenth;
        if log {
            entry.last_tenth = step;
        }
        let action = if now.saturating_duration_since(entry.last_emit) >= PROGRESS_INTERVAL {
            entry.last_emit = now;
            UpdateAction::Emit { log }
        } else {
            UpdateAction::Skip { log }
        };
        (entry.url.clone(), entry.path.to_string_lossy().into_owned(), action)
    }

    /// Marks download `id` finished (complete, canceled, or interrupted) and releases its
    /// reserved path and callback. Returns `(url, path)` recorded at start if known.
    pub fn finish(&mut self, id: u32) -> Option<(String, String)> {
        let entry = self.active.remove(&id)?;
        self.reserved.remove(&entry.path);
        Some((entry.url, entry.path.to_string_lossy().into_owned()))
    }

    /// Requests cancellation of download `id`. Returns `Some(cb)` when a callback is already
    /// held so the caller can cancel immediately; otherwise marks `cancel_pending` for the next
    /// update. Returns `None` if `id` is unknown or awaiting its first update.
    pub fn request_cancel(&mut self, id: u32) -> Option<C> {
        let entry = self.active.get_mut(&id)?;
        if let Some(cb) = entry.callback.take() {
            Some(cb)
        } else {
            entry.cancel_pending = true;
            None
        }
    }

    /// Takes every held callback and clears active state (used when the shell disconnects).
    pub fn take_all(&mut self) -> Vec<(u32, C)> {
        self.reserved.clear();
        std::mem::take(&mut self.active)
            .into_iter()
            .filter_map(|(id, e)| e.callback.map(|cb| (id, cb)))
            .collect()
    }
}

thread_local! {
    static TRACKER: RefCell<Tracker<DownloadItemCallback>> = RefCell::new(Tracker::default());
}

/// The shell's `download-cancel` command (UI thread).
pub fn cancel(id: u32) {
    let cb = TRACKER.with(|t| t.borrow_mut().request_cancel(id));
    match cb {
        Some(cb) => {
            log!("download #{id}: cancel requested by shell");
            cb.cancel();
        }
        None => log!("download #{id}: cancel queued or unknown"),
    }
}

/// The shell is gone (or the host quits): cancel every active download callback so no CEF
/// reference outlives shutdown.
pub fn cancel_all() {
    for (id, cb) in TRACKER.with(|t| t.borrow_mut().take_all()) {
        log!("download #{id}: shell gone, canceled");
        cb.cancel();
    }
}

fn clean_interrupt_reason(raw: &str) -> String {
    raw.strip_prefix("CEF_DOWNLOAD_INTERRUPT_REASON_").unwrap_or(raw).to_string()
}

wrap_download_handler! {
    pub struct HostDownloadHandler {}

    impl DownloadHandler {
        fn can_download(&self, _browser: Option<&mut Browser>, url: Option<&CefString>, method: Option<&CefString>) -> i32 {
            log!(
                "download allowed: {} {}",
                method.map(|m| m.to_string()).unwrap_or_default(),
                url.map(|u| u.to_string()).unwrap_or_default()
            );
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let (Some(item), Some(callback)) = (item, callback) else { return 0 };
            let id = item.id();
            let url = CefString::from(&item.url()).to_string();
            let total = item.total_bytes();
            let mime = CefString::from(&item.mime_type()).to_string();
            let suggested = suggested_name.map(|n| n.to_string()).unwrap_or_default();
            let d = dir();
            let _ = std::fs::create_dir_all(&d);
            let path = TRACKER.with(|t| t.borrow_mut().start(id, Path::new(&d), &suggested, url.clone(), Instant::now()));
            let path_str = path.to_string_lossy().into_owned();
            log!("download #{id} start: {url} -> {path_str} ({total} bytes announced, type {mime})");
            emit(Event::Download {
                id,
                state: DownloadState::Start,
                url,
                path: path_str.clone(),
                received: 0,
                total,
                speed: 0,
                reason: None,
            });
            callback.cont(Some(&CefString::from(path_str.as_str())), 0); // 0: no dialog
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = item else { return };
            let id = item.id();
            let received = item.received_bytes();
            let total = item.total_bytes();
            let speed = item.current_speed();
            let pct = item.percent_complete();

            let terminal = if item.is_complete() != 0 {
                Some((DownloadState::Complete, "COMPLETE", None))
            } else if item.is_canceled() != 0 {
                Some((DownloadState::Canceled, "CANCELED", None))
            } else if item.is_interrupted() != 0 {
                let raw = format!("{:?}", sys::cef_download_interrupt_reason_t::from(item.interrupt_reason()));
                Some((DownloadState::Interrupted, "INTERRUPTED", Some(clean_interrupt_reason(&raw))))
            } else {
                None
            };

            if let Some((state, label, reason)) = terminal {
                let prev = TRACKER.with(|t| t.borrow_mut().finish(id));
                let item_url = CefString::from(&item.url()).to_string();
                let item_path = CefString::from(&item.full_path()).to_string();
                let (url, path) = match prev {
                    Some((u, p)) => (
                        if item_url.is_empty() { u } else { item_url },
                        if item_path.is_empty() { p } else { item_path },
                    ),
                    None => (item_url, item_path),
                };
                let reason_log = reason.as_ref().map(|r| format!(", reason {r}")).unwrap_or_default();
                log!("download #{id} {label}: {received} of {total} bytes ({pct}%), {speed} B/s{reason_log}");
                emit(Event::Download {
                    id,
                    state,
                    url,
                    path,
                    received,
                    total,
                    speed,
                    reason,
                });
                return;
            }

            let cb_clone = callback.as_ref().map(|cb| (**cb).clone());
            let (url, path, action) = TRACKER.with(|t| t.borrow_mut().update(id, pct, cb_clone, Instant::now()));
            match action {
                UpdateAction::CancelNow => {
                    if let Some(cb) = callback {
                        log!("download #{id}: applying queued cancel");
                        cb.cancel();
                    }
                }
                UpdateAction::Emit { log: should_log } => {
                    if should_log {
                        log!("download #{id} in progress: {received} of {total} bytes ({pct}%), {speed} B/s");
                    }
                    let item_path = CefString::from(&item.full_path()).to_string();
                    let path = if item_path.is_empty() { path } else { item_path };
                    emit(Event::Download {
                        id,
                        state: DownloadState::Progress,
                        url,
                        path,
                        received,
                        total,
                        speed,
                        reason: None,
                    });
                }
                UpdateAction::Skip { log: should_log } => {
                    if should_log {
                        log!("download #{id} in progress: {received} of {total} bytes ({pct}%), {speed} B/s");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_and_split_names() {
        assert_eq!(sanitize_name("report.pdf"), "report.pdf");
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("dir\\sub\\file.txt"), "file.txt");
        assert_eq!(sanitize_name(".."), "download.bin");
        assert_eq!(sanitize_name("."), "download.bin");
        assert_eq!(sanitize_name("   \n\t "), "download.bin");
        assert_eq!(sanitize_name("a\x07b.txt"), "ab.txt");

        assert_eq!(split_stem_ext("report.pdf"), ("report", ".pdf"));
        assert_eq!(split_stem_ext("archive.tar.gz"), ("archive", ".tar.gz"));
        assert_eq!(split_stem_ext("ARCHIVE.TAR.XZ"), ("ARCHIVE", ".TAR.XZ"));
        assert_eq!(split_stem_ext("README"), ("README", ""));
        assert_eq!(split_stem_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_stem_ext(".env.local"), (".env", ".local"));
        assert_eq!(split_stem_ext("trailing."), ("trailing.", ""));
    }

    #[test]
    fn deduplicates_against_disk_crdownload_and_reserved() {
        let tmp = std::env::temp_dir().join(format!("web-host-dl-dedup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let empty = BTreeSet::new();
        assert_eq!(unique_path(&tmp, "report.pdf", &empty), tmp.join("report.pdf"));

        // Existing file -> (1)
        std::fs::write(tmp.join("report.pdf"), b"a").unwrap();
        assert_eq!(unique_path(&tmp, "report.pdf", &empty), tmp.join("report (1).pdf"));

        // Existing .crdownload partial -> skips (1) to (2)
        std::fs::write(tmp.join("report (1).pdf.crdownload"), b"part").unwrap();
        assert_eq!(unique_path(&tmp, "report.pdf", &empty), tmp.join("report (2).pdf"));

        // In-flight reservation -> skips (2) to (3)
        let mut reserved = BTreeSet::new();
        reserved.insert(tmp.join("report (2).pdf"));
        assert_eq!(unique_path(&tmp, "report.pdf", &reserved), tmp.join("report (3).pdf"));

        // Multi-part archive extension preserved
        std::fs::write(tmp.join("pkg.tar.gz"), b"x").unwrap();
        assert_eq!(unique_path(&tmp, "pkg.tar.gz", &empty), tmp.join("pkg (1).tar.gz"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tracker_throttles_cancels_and_releases_reservations() {
        let tmp = std::env::temp_dir().join(format!("web-host-dl-track-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let t0 = Instant::now();
        let mut tr: Tracker<&'static str> = Tracker::default();

        // Concurrent starts with the same filename get distinct paths.
        let p1 = tr.start(1, &tmp, "a.bin", "https://e.test/a.bin".into(), t0);
        let p2 = tr.start(2, &tmp, "a.bin", "https://e.test/a.bin".into(), t0);
        assert_eq!(p1, tmp.join("a.bin"));
        assert_eq!(p2, tmp.join("a (1).bin"));

        // Throttled within 250ms, emitted at >= 250ms.
        let (_, _, a) = tr.update(1, 10, Some("cb1"), t0 + Duration::from_millis(50));
        assert_eq!(a, UpdateAction::Skip { log: true });
        let (_, _, a) = tr.update(1, 25, Some("cb1b"), t0 + Duration::from_millis(260));
        assert_eq!(a, UpdateAction::Emit { log: true });

        // Cancel after callback is held returns the callback immediately.
        assert_eq!(tr.request_cancel(1), Some("cb1b"));

        // Cancel before first update sets cancel_pending -> CancelNow on next update.
        assert_eq!(tr.request_cancel(2), None);
        let (_, _, a) = tr.update(2, 5, Some("cb2"), t0 + Duration::from_millis(10));
        assert_eq!(a, UpdateAction::CancelNow);

        // Finishing releases reservations.
        assert!(tr.finish(1).is_some());
        assert!(tr.finish(2).is_some());
        let p3 = tr.start(3, &tmp, "a.bin", "https://e.test/a.bin".into(), t0);
        assert_eq!(p3, tmp.join("a.bin"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
