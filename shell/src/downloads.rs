//! C-DL: session-only downloads tracker, status bar badge, and `:downloads` picker.
//!
//! Pure: the engine host sends `download` events (`protocol.rs`), and the shell shows an ambient
//! `[↓...]` badge in the status bar while downloads run, transition messages in the bar/`:messages`,
//! and a live-updating `:downloads` picker (`Enter` opens the containing folder, `Ctrl-d` cancels
//! an active download or removes a finished one, `Ctrl-y` copies the file path). Nothing is
//! persisted between sessions.

use std::path::Path;

use crate::config::DOWNLOAD_LIST_MAX;
use crate::keys::{Effect, Keys};
use crate::picker::{PickAction, Row};
use crate::protocol::{Command, DownloadState};

/// What `:downloads` says with nothing to list.
pub const NONE_YET: &str = "web: no downloads this session";

/// One download recorded in this session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub id: u32,
    pub state: DownloadState,
    pub url: String,
    pub path: String,
    pub received: i64,
    pub total: i64,
    pub speed: i64,
    pub reason: Option<String>,
}

impl Download {
    /// Display name: the destination file's basename, else the URL's tail, else `"download"`.
    pub fn filename(&self) -> &str {
        if let Some(name) = Path::new(&self.path).file_name().and_then(|s| s.to_str()) {
            if !name.is_empty() {
                return name;
            }
        }
        let tail = self.url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
        if !tail.is_empty() {
            tail
        } else {
            "download"
        }
    }

    /// Directory containing this download's file, if a path was given.
    pub fn folder(&self) -> Option<&Path> {
        if self.path.is_empty() {
            return None;
        }
        let p = Path::new(&self.path);
        p.parent().filter(|d| !d.as_os_str().is_empty())
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, DownloadState::Start | DownloadState::Progress)
    }

    /// Completion percentage (0..=100) when total size is known.
    pub fn percent(&self) -> Option<u8> {
        if self.total <= 0 {
            return None;
        }
        let clamped = self.received.clamp(0, self.total);
        Some(((clamped as i128 * 100) / self.total as i128) as u8)
    }
}

/// Human-readable byte count (`512 B`, `12.4 KB`, `1.2 MB`, `3.4 GB`).
pub fn format_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if b < KB {
        format!("{} B", bytes.max(0))
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.1} GB", b / GB)
    }
}

/// This session's downloads, oldest first, capped at `DOWNLOAD_LIST_MAX`.
#[derive(Debug, Default, Clone)]
pub struct Downloads {
    pub list: Vec<Download>,
}

impl Downloads {
    /// Applies one `download` event from the host and returns a status-bar transition message
    /// (None for in-progress updates so progress does not spam messages).
    pub fn update(&mut self, incoming: Download) -> Option<String> {
        let state = incoming.state;
        let idx = if let Some(pos) = self.list.iter().position(|d| d.id == incoming.id) {
            let d = &mut self.list[pos];
            d.state = incoming.state;
            if !incoming.url.is_empty() {
                d.url = incoming.url;
            }
            if !incoming.path.is_empty() {
                d.path = incoming.path;
            }
            d.received = incoming.received;
            if incoming.total > 0 || d.total <= 0 {
                d.total = incoming.total;
            }
            d.speed = incoming.speed;
            d.reason = incoming.reason;
            pos
        } else {
            self.list.push(incoming);
            self.enforce_cap();
            self.list.len() - 1
        };
        let d = &self.list[idx];
        let name = d.filename();
        match state {
            DownloadState::Start => {
                if d.total > 0 {
                    Some(format!("downloading {name} ({})", format_bytes(d.total)))
                } else {
                    Some(format!("downloading {name}"))
                }
            }
            DownloadState::Progress => None,
            DownloadState::Complete => {
                if d.path.is_empty() {
                    Some(format!("downloaded {name}"))
                } else {
                    Some(format!("downloaded {name} -> {}", d.path))
                }
            }
            DownloadState::Canceled => Some(format!("download canceled: {name}")),
            DownloadState::Interrupted => match &d.reason {
                Some(r) if !r.is_empty() => Some(format!("download failed: {name} ({r})")),
                _ => Some(format!("download failed: {name}")),
            },
        }
    }

    fn enforce_cap(&mut self) {
        while self.list.len() > DOWNLOAD_LIST_MAX {
            if let Some(pos) = self.list.iter().position(|d| !d.is_active()) {
                self.list.remove(pos);
            } else {
                self.list.remove(0);
            }
        }
    }

    pub fn get(&self, id: u32) -> Option<&Download> {
        self.list.iter().find(|d| d.id == id)
    }

    pub fn remove(&mut self, id: u32) -> Option<Download> {
        let pos = self.list.iter().position(|d| d.id == id)?;
        Some(self.list.remove(pos))
    }

    /// Compact status-bar badge while downloads are active (`[↓1 42%]`, `[↓2]`); None when idle.
    pub fn badge(&self) -> Option<String> {
        let active: Vec<&Download> = self.list.iter().filter(|d| d.is_active()).collect();
        let n = active.len();
        if n == 0 {
            return None;
        }
        if n == 1 {
            let d = active[0];
            if let Some(pct) = d.percent() {
                return Some(format!("[↓1 {pct}%]"));
            }
            if d.received > 0 {
                return Some(format!("[↓1 {}]", format_bytes(d.received)));
            }
            return Some("[↓1]".to_string());
        }
        if active.iter().all(|d| d.total > 0) {
            let received: i128 = active.iter().map(|d| d.received.clamp(0, d.total) as i128).sum();
            let total: i128 = active.iter().map(|d| d.total as i128).sum();
            if total > 0 {
                let pct = ((received * 100) / total) as u8;
                return Some(format!("[↓{n} {pct}%]"));
            }
        }
        Some(format!("[↓{n}]"))
    }
}

/// `:downloads` rows: active downloads first (newest first), then finished/canceled/failed
/// downloads (newest first).
pub fn rows(downloads: &Downloads) -> Vec<Row> {
    let active = downloads.list.iter().rev().filter(|d| d.is_active());
    let done = downloads.list.iter().rev().filter(|d| !d.is_active());
    active.chain(done).map(row_of).collect()
}

fn row_of(d: &Download) -> Row {
    let name = d.filename();
    let (label, state_word, parts): (String, &str, Vec<String>) = match d.state {
        DownloadState::Start | DownloadState::Progress => {
            let label = match d.percent() {
                Some(pct) => format!("{pct}% {name}"),
                None => format!("↓ {name}"),
            };
            let size = if d.total > 0 {
                format!("{} / {}", format_bytes(d.received), format_bytes(d.total))
            } else {
                format_bytes(d.received)
            };
            let mut parts = vec![size];
            if d.speed > 0 {
                parts.push(format!("{}/s", format_bytes(d.speed)));
            }
            if !d.path.is_empty() {
                parts.push(d.path.clone());
            }
            (label, "downloading", parts)
        }
        DownloadState::Complete => {
            let bytes = if d.received > 0 { d.received } else { d.total };
            let mut parts = Vec::new();
            if bytes > 0 {
                parts.push(format_bytes(bytes));
            }
            if !d.path.is_empty() {
                parts.push(d.path.clone());
            }
            (format!("done {name}"), "done", parts)
        }
        DownloadState::Canceled => {
            let mut parts = Vec::new();
            if !d.path.is_empty() {
                parts.push(d.path.clone());
            } else if !d.url.is_empty() {
                parts.push(d.url.clone());
            }
            (format!("canceled {name}"), "canceled", parts)
        }
        DownloadState::Interrupted => {
            let mut parts = Vec::new();
            if let Some(r) = &d.reason {
                if !r.is_empty() {
                    parts.push(r.clone());
                }
            }
            if !d.path.is_empty() {
                parts.push(d.path.clone());
            } else if !d.url.is_empty() {
                parts.push(d.url.clone());
            }
            (format!("failed {name}"), "failed", parts)
        }
    };
    Row {
        label,
        detail: parts.join(" · "),
        fields: vec![name.to_string(), d.path.clone(), d.url.clone(), state_word.to_string()],
        action: PickAction::Download(d.id),
    }
}

impl Keys {
    /// `:downloads [filter]`: the picker over this session's downloads.
    pub fn downloads(&mut self, filter: &str) {
        let rows = rows(&self.downloads);
        self.open_picker("downloads", rows, filter, NONE_YET);
    }

    /// Processes a `download` event from the host, updating the badge, transition message, and
    /// any open `:downloads` picker in place.
    pub fn download_event(&mut self, incoming: Download) {
        if let Some(msg) = self.downloads.update(incoming) {
            self.message = msg;
        }
        if self.picker.as_ref().is_some_and(|p| p.name == "downloads") {
            self.refresh_picker();
        }
    }

    /// Enter on a download row: open its containing folder via `xdg-open` (or `config::FILE_MANAGER`).
    pub fn download_open(&mut self, id: u32) {
        let Some(d) = self.downloads.get(id) else {
            return;
        };
        match d.folder() {
            Some(dir) => self.effects.push(Effect::OpenFolder(dir.to_path_buf())),
            None => self.fail("web: download has no folder".to_string()),
        }
    }

    /// Ctrl-d on a download row: cancel an active download, or remove a finished/failed one from
    /// this session's list.
    pub fn download_delete_or_cancel(&mut self, id: u32) {
        let Some(d) = self.downloads.get(id) else {
            return;
        };
        let name = d.filename().to_string();
        if d.is_active() {
            self.effects.push(Effect::Send(Command::DownloadCancel { id }));
            let msg = format!("canceling download: {name}");
            self.message = msg.clone();
            self.pick_msg = msg;
        } else {
            self.downloads.remove(id);
            let msg = format!("removed download: {name}");
            self.message = msg.clone();
            self.pick_msg = msg;
        }
    }
}
