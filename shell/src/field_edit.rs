//! C-FIELDEDIT `:fieldEdit` (KEYS.md ":fieldEdit", SCRIPTING.md "web.settings"; issue #799): the
//! focused text field of the page goes to a private temporary file, the user's editor
//! (`web.settings.editor`, an argv) runs on it, and when it exits with status 0 the file's text is
//! written back into that same field.
//!
//! One session per `:fieldEdit`, numbered `id` (never reused in a run): `field-read` asks the page
//! (the host keeps the element as `id`), the file is made and the editor runs on a thread of its own
//! (`spawn`; its exit comes back through `ExitSink`, a calloop channel in the real shell), then
//! `field-write` (or `field-cancel`) ends the page's side. Sessions are independent: several may run
//! at once, also on the same field (the last one written wins).
//!
//! Files: `$XDG_RUNTIME_DIR/web/edit/` (else `<state dir>/edit/`), a directory of mode 0700 owned by
//! the user, and in it `web-edit-<pid>-<id>-<random>.txt`, created with `O_CREAT|O_EXCL|O_NOFOLLOW`
//! and mode 0600; nothing in the name comes from the page. A file is removed once its session ended
//! without needing it (written back, unchanged, cancelled); it is kept, and its path shown, when the
//! edit could not be written back (the field or its page is gone, the file grew past
//! `EDIT_FIELD_MAX`). Nothing here ever deletes another session's or another instance's file.
//!
//! Field text is never logged (protocol.rs `log_text`, `log_line_for`).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::EDIT_FIELD_MAX;
use crate::keys::{Effect, Keys};
use crate::protocol::Command;

/// The error of `:fieldEdit` with `web.settings.editor` unset (sticky in the bar).
pub const NO_EDITOR: &str =
    "web: :fieldEdit: no editor configured (set web.settings.editor in init.js, e.g. [\"foot\", \"-e\", \"nvim\", \"%s\"])";

/// What a successful write-back says.
pub const UPDATED: &str = "field updated";

/// An editor's end: `Ok(Some(code))`, `Ok(None)` killed by a signal, `Err` it could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exited {
    pub id: u64,
    pub status: Result<Option<i32>, String>,
}

/// Where an editor's end goes (the shell: a calloop channel to the main loop).
pub type ExitSink = Arc<dyn Fn(Exited) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// `field-read` sent, its answer awaited.
    Reading,
    /// The editor runs on `path`.
    Editing,
    /// `field-write` sent, its answer awaited.
    Writing,
}

#[derive(Debug)]
struct Session {
    tab: u64,
    phase: Phase,
    /// The argv template as it was when `:fieldEdit` ran (a later change affects later sessions only).
    editor: Vec<String>,
    path: Option<PathBuf>,
    /// The field's text as read (to see an unchanged edit, and for the trailing newline rule).
    original: String,
}

/// Every `:fieldEdit` session of this shell.
pub struct FieldEdits {
    next: u64,
    sessions: HashMap<u64, Session>,
    /// Where the files go (None: no `$XDG_RUNTIME_DIR` and no state dir).
    pub dir: Option<PathBuf>,
    /// Where editors' ends go (None: nothing is ever spawned, the unit tests).
    pub sink: Option<ExitSink>,
}

impl FieldEdits {
    /// `$XDG_RUNTIME_DIR/web/edit` (an absolute `$XDG_RUNTIME_DIR` only), else `<state_dir>/edit`.
    pub fn new(state_dir: Option<&Path>) -> FieldEdits {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        FieldEdits {
            next: 0,
            sessions: HashMap::new(),
            dir: edit_dir(runtime.as_deref(), state_dir),
            sink: None,
        }
    }

    /// How many sessions are running (tests).
    #[cfg(test)]
    pub fn running(&self) -> usize {
        self.sessions.len()
    }
}

/// The directory for the files: `<runtime>/web/edit` when `runtime` is absolute, else `<state>/edit`.
pub fn edit_dir(runtime: Option<&Path>, state_dir: Option<&Path>) -> Option<PathBuf> {
    match runtime.filter(|r| r.is_absolute()) {
        Some(r) => Some(r.join("web").join("edit")),
        None => state_dir.map(|s| s.join("edit")),
    }
}

/// Makes `dir` (mode 0700, its missing parents too) or checks the one there: a real directory (not
/// a symlink) owned by this user; group/other bits are taken away.
pub fn ensure_dir(dir: &Path) -> Result<(), String> {
    let show = |e: std::io::Error| format!("{}: {e}", dir.display());
    if std::fs::symlink_metadata(dir).is_err() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(show)?;
    }
    let m = std::fs::symlink_metadata(dir).map_err(show)?;
    if !m.file_type().is_dir() {
        return Err(format!("{}: not a directory", dir.display()));
    }
    // SAFETY: getuid cannot fail.
    if m.uid() != unsafe { libc::getuid() } {
        return Err(format!("{}: owned by another user", dir.display()));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(show)?;
    }
    Ok(())
}

fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    // SAFETY: getrandom writes at most `b.len()` bytes into `b`.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    if n == b.len() as isize {
        return u64::from_ne_bytes(b);
    }
    // No getrandom: still unpredictable enough with O_EXCL behind it.
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (t as u64) ^ ((&b as *const _ as u64).rotate_left(17))
}

/// The name of session `id`'s file: fixed format, nothing from the page.
pub fn file_name(pid: u32, id: u64, random: u64) -> String {
    format!("web-edit-{pid}-{id}-{random:016x}.txt")
}

/// A new file in `dir` (made if missing, `ensure_dir`) holding `text`: `O_CREAT|O_EXCL|O_NOFOLLOW`,
/// mode 0600, a name never used before (`file_name`, tried again on a collision).
pub fn create_file(dir: &Path, id: u64, text: &str) -> Result<PathBuf, String> {
    ensure_dir(dir)?;
    for _ in 0..16 {
        let path = dir.join(file_name(std::process::id(), id, random_u64()));
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path);
        match opened {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()).and_then(|_| f.flush()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("{}: {e}", path.display()));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!("{}: no free file name", dir.display()))
}

/// Why the edited file was not read.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadBack {
    /// Larger than the cap.
    TooLarge,
    /// Not a regular file, not UTF-8, an I/O error.
    Bad(String),
}

/// The edited file's text, at most `max` bytes: opened with `O_NOFOLLOW` (and `O_NONBLOCK`, so a
/// FIFO put in its place cannot hang the shell), only if it is a regular file.
pub fn read_back(path: &Path, max: u64) -> Result<String, ReadBack> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| ReadBack::Bad(e.to_string()))?;
    let m = f.metadata().map_err(|e| ReadBack::Bad(e.to_string()))?;
    if !m.file_type().is_file() {
        return Err(ReadBack::Bad("not a regular file".into()));
    }
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf).map_err(|e| ReadBack::Bad(e.to_string()))?;
    if buf.len() as u64 > max {
        return Err(ReadBack::TooLarge);
    }
    String::from_utf8(buf).map_err(|_| ReadBack::Bad("not UTF-8 text".into()))
}

/// Editors (vim, nvim) end a saved file with a newline. When the field's text did not end with one
/// and the edited text does, one is taken off; an extra blank line the user added stays.
pub fn normalize(original: &str, edited: String) -> String {
    if !original.ends_with('\n') && edited.ends_with('\n') {
        let mut e = edited;
        e.pop();
        e
    } else {
        edited
    }
}

/// Runs `argv` (never through a shell; stdio on /dev/null; a session of its own, so it outlives web
/// and a signal to web's group does not reach it) on a thread that waits for it, then hands its end
/// to `sink`. A spawn failure goes to `sink` too.
pub fn spawn(id: u64, argv: Vec<String>, sink: ExitSink) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command as Proc, Stdio};
    std::thread::spawn(move || {
        let mut cmd = Proc::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe and runs between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let status = match cmd.spawn() {
            Ok(mut child) => child.wait().map(|s| s.code()).map_err(|e| format!("{}: {e}", argv[0])),
            Err(e) => Err(format!("{}: {e}", argv[0])),
        };
        sink(Exited { id, status });
    });
}

/// The bar's text for a refused `field-read`.
pub fn read_refusal(reason: &str) -> String {
    let why = match reason {
        "no-field" | "no-page" | "gone" => "no text field focused".to_string(),
        "password" => "refused: a password field".to_string(),
        "disabled" => "the field is disabled".to_string(),
        "read-only" => "the field is read-only".to_string(),
        "too-large" => format!("the field is larger than {} MiB", EDIT_FIELD_MAX / (1024 * 1024)),
        "type" => "not a plain text field (only <textarea> and <input> text, search, url, email, tel, number)".to_string(),
        other => format!("cannot read the field ({other})"),
    };
    format!("web: :fieldEdit: {why}")
}

impl Keys {
    /// An error of `:fieldEdit` the user must see: kept in the bar until the next key (as a script's
    /// error, `page_loaded`).
    fn field_error(&mut self, m: String) {
        self.sticky = m.clone();
        self.message = m;
    }

    /// `:fieldEdit` (no arguments): asks the current page for its focused text field.
    pub(crate) fn field_edit(&mut self) {
        let Some(editor) = self.scripts.as_ref().and_then(|s| s.editor()) else {
            self.cmd_failed = true;
            return self.field_error(NO_EDITOR.to_string());
        };
        let Some(tab) = self.buffers.current_tab() else {
            self.cmd_failed = true;
            return self.field_error(read_refusal("no-page"));
        };
        let f = &mut self.field_edits;
        f.next += 1;
        let id = f.next;
        f.sessions.insert(
            id,
            Session {
                tab,
                phase: Phase::Reading,
                editor,
                path: None,
                original: String::new(),
            },
        );
        self.effects.push(Effect::SendTo(
            tab,
            Command::FieldRead {
                id,
                max_bytes: EDIT_FIELD_MAX,
            },
        ));
    }

    /// The session `id` of page `tab` in `phase`, if it is one (any other answer is ignored).
    fn field_session(&mut self, tab: u64, id: u64, phase: Phase) -> Option<&mut Session> {
        self.field_edits.sessions.get_mut(&id).filter(|s| s.tab == tab && s.phase == phase)
    }

    /// Ends session `id` without writing: the page lets its field go, the file goes.
    fn field_cancel(&mut self, id: u64) {
        if let Some(s) = self.field_edits.sessions.remove(&id) {
            if let Some(p) = &s.path {
                let _ = std::fs::remove_file(p);
            }
            self.effects.push(Effect::SendTo(s.tab, Command::FieldCancel { id }));
        }
    }

    /// Ends session `id` keeping its file (the edit could not go back): its path in the bar and the log.
    fn field_keep(&mut self, id: u64, why: &str) {
        let Some(s) = self.field_edits.sessions.remove(&id) else { return };
        let path = s.path.as_deref().map(|p| p.display().to_string()).unwrap_or_default();
        let m = format!("web: :fieldEdit: {why}; saved at {path}");
        self.effects.push(Effect::Log(m.clone()));
        self.field_error(m);
    }

    /// The host's `field-read-result`: the file is made and the editor started, or the refusal shown.
    pub fn field_read_result(&mut self, tab: u64, id: u64, ok: bool, text: &str, reason: &str) {
        let Some(editor) = self.field_session(tab, id, Phase::Reading).map(|s| s.editor.clone()) else {
            return;
        };
        if !ok {
            self.field_edits.sessions.remove(&id);
            return self.field_error(read_refusal(reason));
        }
        if text.len() as u64 > EDIT_FIELD_MAX {
            self.field_cancel(id);
            return self.field_error(read_refusal("too-large"));
        }
        let made = match &self.field_edits.dir {
            Some(dir) => create_file(dir, id, text),
            None => Err("no $XDG_RUNTIME_DIR and no state directory".to_string()),
        };
        let path = match made.and_then(|p| p.to_str().map(str::to_string).ok_or_else(|| format!("{}: not UTF-8", p.display()))) {
            Ok(p) => p,
            Err(e) => {
                self.field_cancel(id);
                return self.field_error(format!("web: :fieldEdit: cannot make the file: {e}"));
            }
        };
        if let Some(s) = self.field_edits.sessions.get_mut(&id) {
            s.original = text.to_string();
            s.path = Some(PathBuf::from(&path));
            s.phase = Phase::Editing;
        }
        let argv = crate::external::argv(&editor, &path);
        self.effects.push(Effect::Log(format!(
            "fieldEdit {id}: {} {} chars, {path}",
            argv[0],
            text.chars().count()
        )));
        self.message = format!("editing the field in {} (save and quit to write it back)", argv[0]);
        self.effects.push(Effect::SpawnEditor { id, argv });
    }

    /// An editor ended (`spawn`): status 0 reads the file and writes it back if it changed;
    /// anything else cancels.
    pub fn field_editor_exited(&mut self, e: Exited) {
        let id = e.id;
        let Some(s) = self.field_edits.sessions.get(&id).filter(|s| s.phase == Phase::Editing) else {
            return;
        };
        let (tab, path, original) = (s.tab, s.path.clone().unwrap_or_default(), s.original.clone());
        let code = match e.status {
            Err(m) => {
                self.field_cancel(id);
                return self.field_error(format!("web: :fieldEdit: cannot run the editor: {m}"));
            }
            Ok(None) => {
                self.field_cancel(id);
                self.message = "field edit cancelled (the editor was killed)".to_string();
                return;
            }
            Ok(Some(c)) => c,
        };
        if code != 0 {
            self.field_cancel(id);
            self.message = format!("field edit cancelled (exit {code})");
            return;
        }
        let text = match read_back(&path, EDIT_FIELD_MAX) {
            Ok(t) => normalize(&original, t),
            Err(r) => {
                let why = match r {
                    ReadBack::TooLarge => format!("the edited text is larger than {} MiB", EDIT_FIELD_MAX / (1024 * 1024)),
                    ReadBack::Bad(m) => format!("cannot read the edited file ({m})"),
                };
                self.effects.push(Effect::SendTo(tab, Command::FieldCancel { id }));
                return self.field_keep(id, &why);
            }
        };
        if text == original {
            self.field_cancel(id);
            self.message = "field unchanged".to_string();
            return;
        }
        if self.buffers.by_tab_mut(tab).is_none() {
            // Its buffer was killed: no page to write to.
            return self.field_keep(id, "field gone");
        }
        if let Some(s) = self.field_edits.sessions.get_mut(&id) {
            s.phase = Phase::Writing;
        }
        self.effects.push(Effect::SendTo(tab, Command::FieldWrite { id, text }));
    }

    /// The host's `field-write-result`: written (the file goes) or the field is gone (the file stays,
    /// its path in the bar).
    pub fn field_write_result(&mut self, tab: u64, id: u64, ok: bool, reason: &str) {
        if self.field_session(tab, id, Phase::Writing).is_none() {
            return;
        }
        if !ok {
            self.effects
                .push(Effect::Log(format!("fieldEdit {id}: write-back failed ({reason})")));
            return self.field_keep(id, "field gone");
        }
        if let Some(p) = self.field_edits.sessions.remove(&id).and_then(|s| s.path) {
            let _ = std::fs::remove_file(p);
        }
        self.message = UPDATED.to_string();
    }

    /// C-FIELDEDIT: carries out `Effect::SpawnEditor` (no sink, as in the unit tests: nothing runs).
    pub fn field_spawn(&self, id: u64, argv: Vec<String>) {
        if let Some(sink) = self.field_edits.sink.clone() {
            spawn(id, argv, sink);
        }
    }
}
