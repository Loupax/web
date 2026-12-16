//! The shell's side of the engine-host control protocol v0 (PROTOCOL.md): JSON lines,
//! events tagged by "event", commands by "cmd". Unknown fields and unknown events are
//! ignored (both sides ignore what they do not know).

use serde::{Deserialize, Serialize};

/// An event from the engine host. Fields the shell does not use yet are still parsed, so a
/// malformed event is caught here and C3 can use them without touching the parser.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
#[allow(dead_code)] // C3 (status bar, history, INPUT mode) reads the fields
pub enum Event {
    Hello {
        protocol: u32,
        #[serde(default)]
        engine: String,
    },
    /// A page exists (C4: one per buffer); `req` names the `new-tab` it answers. C-POPUPS: a popup
    /// names the page it came from (`opener`) and why (`cause`: `popup`, `popup-open`, `popup-fresh`).
    TabCreated {
        tab: u64,
        #[serde(default)]
        req: Option<u64>,
        #[serde(default)]
        opener: Option<u64>,
        #[serde(default)]
        cause: Option<String>,
    },
    TabClosed {
        tab: u64,
    },
    Url {
        tab: u64,
        url: String,
        /// The URL the page was requested as before redirects; absent when there were none.
        #[serde(default)]
        original: Option<String>,
    },
    Title {
        tab: u64,
        title: String,
    },
    Load {
        tab: u64,
        phase: String,
        #[serde(default)]
        status: u32,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        error: Option<String>,
    },
    LoadError {
        tab: u64,
        code: i64,
        #[serde(default)]
        name: String,
        #[serde(default)]
        text: String,
    },
    EditableFocused {
        tab: u64,
        focused: bool,
    },
    /// C-AUDIBLE: whether page `tab` is currently playing audible sound.
    Audible {
        tab: u64,
        audible: bool,
    },
    FindResult {
        tab: u64,
        /// The `find` request this answers (0: a host that does not echo ids).
        #[serde(default)]
        id: u64,
        index: u32,
        count: u32,
        /// C5b: the find asked for `screen_top` and no match is at or below it: the match is
        /// the first one, after a wrap.
        #[serde(default)]
        wrapped: bool,
        /// C-REGEX: non-empty when the find failed (invalid JS RegExp syntax, PDF regex).
        #[serde(default)]
        error: Option<String>,
    },
    Crashed {
        tab: u64,
        #[serde(default)]
        reason: String,
    },
    /// C-POPUPS: the page's popup without a user gesture was blocked; `popup` numbers it for
    /// `popup-open`. `url` "" when it had none; `frame` `main` or `sub`.
    PopupBlocked {
        tab: u64,
        popup: u32,
        #[serde(default)]
        url: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        frame: String,
        #[serde(default)]
        features: String,
    },
    /// C-MIDCLICK: a middle-click on a link of page `tab`: open `url` as `:new <url>` does.
    OpenLink {
        tab: u64,
        url: String,
    },
    /// C-FOCUSEXISTING: a plain left-click (or Enter) on a `target=_blank` link of page `tab`: a new
    /// buffer for `url`, or (`web.buffers.focusExisting`) the buffer already showing it.
    BlankLink {
        tab: u64,
        url: String,
    },
    /// C-AUTOFOCUS: the answer to `blur-field` (`op` `blur`) or `focus-field` (`op` `last`/`first`):
    /// `ok` = a field was blurred / has the focus now.
    FieldResult {
        tab: u64,
        op: String,
        ok: bool,
    },
    /// C-YANK: the answer to `selection` `req`: page `tab`'s selected text ("" when nothing is
    /// selected). `fallback` is true when the DOM selection was empty and the host fell back to the
    /// engine's native copy (`frame.copy()`). Never logged as is (`log_text`).
    Selection {
        tab: u64,
        req: u64,
        text: String,
        #[serde(default)]
        fallback: bool,
    },
    /// C-CTXMENU: the answer to `context-menu` `req`: open handle `id` (0 when empty) and the
    /// engine's actionable menu items. Never logged as is (`log_text`).
    ContextMenu {
        tab: u64,
        req: u64,
        id: u64,
        #[serde(default)]
        items: Vec<ContextMenuItem>,
    },
    /// C-HINTS: the answer to `query-targets` `req`: visible viewport targets and viewport size.
    Targets {
        tab: u64,
        req: u64,
        #[serde(default)]
        viewport: Viewport,
        #[serde(default)]
        targets: Vec<PageTarget>,
        #[serde(default)]
        error: Option<String>,
    },
    /// C-FIELDEDIT: the answer to `field-read` `id`: the field's `kind` and `text`, or why not
    /// (`reason`). Never logged as is (`log_text`).
    FieldReadResult {
        tab: u64,
        id: u64,
        ok: bool,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        reason: String,
    },
    /// C-FIELDEDIT: the answer to `field-write` `id`; `reason` when it failed.
    FieldWriteResult {
        tab: u64,
        id: u64,
        ok: bool,
        #[serde(default)]
        reason: String,
    },
    /// C-BUFSEARCH: page `tab`'s answer to `search-text` `req`: its best snippets and how many
    /// lines matched, or why it was not searched (`skipped`). Never logged as is (`log_text`).
    SearchResult {
        tab: u64,
        req: u64,
        #[serde(default)]
        matches: Vec<SearchMatch>,
        #[serde(default)]
        total: u32,
        #[serde(default)]
        skipped: Option<String>,
    },
    /// C-BELL: page `tab` showed a Web Notification (lengths capped and rate-limited by the host).
    Notify {
        tab: u64,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        tag: String,
        #[serde(default)]
        origin: String,
    },
    /// C-FILEPICK: page `tab` asked for a file chooser; answer it with `file-dialog-result` `id`.
    FileDialog {
        tab: u64,
        id: u64,
        mode: DialogMode,
        #[serde(default)]
        title: String,
        #[serde(default)]
        default: String,
        #[serde(default)]
        accept: Vec<Accept>,
    },
    /// C-DL: a download's lifecycle and throttled progress.
    Download {
        id: u32,
        state: DownloadState,
        #[serde(default)]
        url: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        received: i64,
        #[serde(default)]
        total: i64,
        #[serde(default)]
        speed: i64,
        #[serde(default)]
        reason: Option<String>,
    },
    Error {
        message: String,
    },
    /// The answer to `forget-site` (P-FORGET-SHELL).
    Forgot {
        site: String,
        #[serde(default)]
        domain: String,
        result: String,
        #[serde(default)]
        failed: Vec<String>,
        #[serde(default)]
        cookies: u32,
    },
    /// An event this shell does not know (a newer host).
    #[serde(other)]
    Unknown,
}

impl Event {
    pub fn parse(line: &str) -> Result<Event, String> {
        serde_json::from_str(line).map_err(|e| format!("bad event {line:?}: {e}"))
    }

    /// The page a page event is about (`url`, `title`, `load`, `load-error`, `editable-focused`,
    /// `find-result`, `crashed`, `popup-blocked`, `field-result`); None for the others, `tab-created`/`tab-closed` included.
    pub fn page_tab(&self) -> Option<u64> {
        match self {
            Event::Url { tab, .. }
            | Event::Title { tab, .. }
            | Event::Load { tab, .. }
            | Event::LoadError { tab, .. }
            | Event::EditableFocused { tab, .. }
            | Event::Audible { tab, .. }
            | Event::FindResult { tab, .. }
            | Event::Crashed { tab, .. }
            | Event::PopupBlocked { tab, .. }
            | Event::FieldResult { tab, .. }
            | Event::Selection { tab, .. } => Some(*tab),
            _ => None,
        }
    }
}

/// C-CTXMENU: whether a context menu item is a plain action, a checkbox, or a radio option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextMenuItemKind {
    Check,
    Radio,
    #[default]
    #[serde(other)]
    Command,
}

/// C-CTXMENU: one item of a `context-menu` event.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ContextMenuItem {
    pub id: i32,
    pub label: String,
    #[serde(default)]
    pub kind: ContextMenuItemKind,
    #[serde(default)]
    pub checked: bool,
}

/// C-HINTS: CSS viewport dimensions of the page that answered `query-targets`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Viewport {
    pub width: i32,
    pub height: i32,
}

/// C-HINTS: one visible element target in CSS viewport pixels, plus an unoccluded hit point `(cx, cy)`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PageTarget {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub cx: i32,
    pub cy: i32,
    pub tag: String,
}

/// C-BUFSEARCH: one matching snippet of a page's text (`search-result`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SearchMatch {
    pub snippet: String,
    #[serde(default)]
    pub score: i32,
}

/// C-FILEPICK: what a file chooser asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DialogMode {
    Open,
    OpenMultiple,
    OpenFolder,
    Save,
}

/// C-FILEPICK: one entry of a chooser's accept list: a lower-cased MIME type (`image/*`) or an
/// extension (`.png`), the extensions the host expanded a MIME type to (`.png;.jpg`) and its
/// description.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Accept {
    pub filter: String,
    #[serde(default)]
    pub extensions: String,
    #[serde(default)]
    pub description: String,
}

/// A command to the engine host (the ones the shell sends so far; `zoom` and
/// `forget-site` come with their items).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    Open {
        url: String,
    },
    Back,
    Forward,
    Reload {
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        hard: bool,
    },
    /// Find in the page (`dir` as in PROTOCOL.md; the same query again steps).
    Find {
        /// Request id (C5-STALE): the host echoes it in the `find-result` that answers.
        id: u64,
        query: String,
        dir: FindDir,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        match_case: bool,
        /// C5b (T23): the engine starts at the first match at or below the top of the screen
        /// (`/` Enter and `:regex`); without it, where the engine picks.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        screen_top: bool,
        /// C-REGEX: `query` is a raw JS RegExp pattern; `flags` holds the JS RegExp flags.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        regex: bool,
        /// C-REGEX: JS RegExp flags when `regex` is true (e.g. `"i"`, `"im"`).
        #[serde(skip_serializing_if = "String::is_empty")]
        flags: String,
        /// C-INCSEARCH: live incremental preview while typing `/` or `:regex`.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        preview: bool,
    },
    FindClear,
    /// C-INCSEARCH: cancel a live search preview, restoring scroll and any prior committed
    /// highlights without focusing any link or control.
    FindCancel,
    /// Caret browsing on/off (`:set caret` / `:set nocaret`, C-CARETCMD).
    Caret {
        on: bool,
    },
    /// C-FOCUSEXISTING-POPUP: `web.buffers.focusExisting` for the host's popups (PROTOCOL.md
    /// "Popups"): on, a click's `window.open` new tab to a URL a page already shows becomes `blank-link`.
    SetFocusExisting {
        on: bool,
    },
    /// Forget a site's cookies and storage (P-FORGET-SHELL; `:forget-site`, `web --forget-site`).
    ForgetSite {
        site: String,
    },
    /// C4: a new page for a buffer (hidden until `show-tab`); `tab-created` answers with `req`.
    NewTab {
        req: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// C4: show this page (the current buffer's), hide the others.
    ShowTab {
        tab: u64,
    },
    /// C-FLOATPAGE: keep this page drawing though not shown (a floating window previews it), or not.
    SetVisible {
        tab: u64,
        visible: bool,
    },
    /// C4: close this page (`:bufferKill`).
    CloseTab {
        tab: u64,
    },
    /// C-POPUPS: open blocked popup `popup` of page `tab` (`:popupOpen`, `:popupSearch`).
    PopupOpen {
        tab: u64,
        popup: u32,
    },
    /// C-AUTOFOCUS: blur the focused field (the page keeps it as its last field); `field-result`.
    BlurField,
    /// C-AUTOFOCUS: focus the page's last text field or its first visible one; `field-result`.
    FocusField {
        which: FieldWhich,
    },
    /// C-YANK: the page's selected text (its focused frame's, else its main frame's); answered by
    /// a `selection` event with the same `req`.
    Selection {
        req: u64,
    },
    /// C-FIELDEDIT: read the focused text field (`:fieldEdit`), kept by the page as `id`;
    /// answered by `field-read-result`.
    FieldRead {
        id: u64,
        max_bytes: u64,
    },
    /// C-FIELDEDIT: write the edited text into field `id`; answered by `field-write-result`.
    /// Never logged as is (`log_line_for`).
    FieldWrite {
        id: u64,
        text: String,
    },
    /// C-FIELDEDIT: let field `id` go unchanged.
    FieldCancel {
        id: u64,
    },
    /// C-BUFSEARCH: search every page's visible text (`web.buffers.searchContents`); each page
    /// answers with one `search-result` with the same `req`. Never logged as is (`log_line`).
    SearchText {
        req: u64,
        query: String,
        /// `literal`, `case` or `fuzzy`.
        mode: String,
        max_per_tab: u32,
        snippet_len: u32,
    },
    /// C-CLOSE-POLITE: close every page politely (each page may ask with `beforeunload`; a page
    /// whose user stays stays open); the host exits after the last one has closed.
    CloseAll,
    /// Close every page without waiting for `beforeunload` answers; the host exits.
    Quit,
    /// C-FILEPICK: the answer to a `file-dialog` event: the chosen paths, none = cancelled.
    FileDialogResult {
        id: u64,
        paths: Vec<String>,
    },
    /// C-CTXMENU: trigger the context menu on the current selection / caret / focused element,
    /// or directly at viewport `(x, y)` when given; answered by a `context-menu` event with `req`.
    ContextMenu {
        req: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        x: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        y: Option<i32>,
    },
    /// C-CTXMENU: run item `item` of the open context menu `id`.
    ContextMenuPick {
        id: u64,
        item: i32,
    },
    /// C-CTXMENU: cancel the open context menu `id` without running an item.
    ContextMenuCancel {
        id: u64,
    },
    /// C-HINTS: query visible elements matching CSS `selector` on a page; answered by `targets`.
    QueryTargets {
        req: u64,
        selector: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_size: Option<u32>,
    },
    /// C-HINTS: send a synthetic pointer click at viewport `(x, y)`.
    ClickAt {
        x: i32,
        y: i32,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        middle: bool,
    },
    /// C-DL: cancel an in-progress download `id`.
    DownloadCancel {
        id: u32,
    },
}

/// C-DL: lifecycle state of a `download` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadState {
    Start,
    Progress,
    Complete,
    Canceled,
    Interrupted,
}

/// Which field `focus-field` focuses (C-AUTOFOCUS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldWhich {
    /// The last text field focused in the document (a parked one too), if still there and rendered.
    Last,
    /// The first visible text field: in the viewport first, else the first in the document.
    First,
}

/// Which way a `find` steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindDir {
    Next,
    Prev,
}

impl Command {
    /// One JSON line, `\n`-terminated.
    pub fn line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("a command always serializes");
        s.push('\n');
        s
    }

    /// A page command for page `tab` rather than the shown one (C4: `"tab"` added).
    pub fn line_for(&self, tab: u64) -> String {
        let mut v = serde_json::to_value(self).expect("a command always serializes");
        if let Some(o) = v.as_object_mut() {
            o.insert("tab".into(), tab.into());
        }
        let mut s = v.to_string();
        s.push('\n');
        s
    }

    /// C-FIELDEDIT: `line_for` as the log shows it: a `field-write`'s text is replaced by its length.
    pub fn log_line_for(&self, tab: u64) -> String {
        match self {
            Command::FieldWrite { id, text } => format!("field-write {tab} {id} {} chars", text.chars().count()),
            Command::SearchText {
                req, mode, max_per_tab, ..
            } => format!("search-text {tab} {req} {mode} max {max_per_tab}"),
            _ => self.line_for(tab).trim_end().to_string(),
        }
    }

    /// C-BUFSEARCH: `line` as the log shows it: a `search-text`'s query never goes to the log.
    pub fn log_line(&self) -> String {
        match self {
            Command::SearchText {
                req, mode, max_per_tab, ..
            } => format!("search-text - {req} {mode} max {max_per_tab}"),
            Command::FieldWrite { id, text } => format!("field-write - {id} {} chars", text.chars().count()),
            _ => self.line().trim_end().to_string(),
        }
    }
}

impl Event {
    /// C-YANK, C-FIELDEDIT: the event as the log shows it; page text (a selection, a field's
    /// contents) only as its length. None: log the line as received.
    pub fn log_text(&self) -> Option<String> {
        match self {
            Event::Selection { tab, req, text, fallback } => {
                let fb = if *fallback { " fallback" } else { "" };
                Some(format!("selection {tab} {req} {} chars{fb}", text.chars().count()))
            }
            Event::ContextMenu { tab, req, id, items } => Some(format!("context-menu {tab} {req} id={id} {} items", items.len())),
            Event::Targets {
                tab,
                req,
                targets,
                error: Some(err),
                ..
            } => Some(format!("targets {tab} {req} {} targets ({err})", targets.len())),
            Event::Targets { tab, req, targets, .. } => Some(format!("targets {tab} {req} {} targets", targets.len())),
            Event::FieldReadResult {
                tab,
                id,
                ok: true,
                kind,
                text,
                ..
            } => Some(format!("field-read-result {tab} {id} ok {kind} {} chars", text.chars().count())),
            Event::FieldReadResult { tab, id, reason, .. } => Some(format!("field-read-result {tab} {id} failed {reason}")),
            // C-BUFSEARCH: the number of matches, never a snippet.
            Event::SearchResult {
                tab,
                req,
                skipped: Some(why),
                ..
            } => Some(format!("search-result {tab} {req} skipped {why}")),
            Event::SearchResult { tab, req, matches, .. } => Some(format!("search-result {tab} {req} {} matches", matches.len())),
            _ => None,
        }
    }
}

/// Splits a byte stream into lines. Bytes after the last `\n` wait for more input.
#[derive(Debug, Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).trim().to_string();
            if !text.is_empty() {
                out.push(text);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_v0_event_from_protocol_md() {
        let cases = [
            (
                r#"{"event":"hello","protocol":0,"engine":"cef"}"#,
                Event::Hello {
                    protocol: 0,
                    engine: "cef".into(),
                },
            ),
            (
                r#"{"event":"tab-created","tab":1}"#,
                Event::TabCreated {
                    tab: 1,
                    req: None,
                    opener: None,
                    cause: None,
                },
            ),
            (
                r#"{"event":"tab-created","tab":4,"req":2}"#,
                Event::TabCreated {
                    tab: 4,
                    req: Some(2),
                    opener: None,
                    cause: None,
                },
            ),
            (
                r#"{"event":"tab-created","tab":5,"opener":1,"cause":"popup"}"#,
                Event::TabCreated {
                    tab: 5,
                    req: None,
                    opener: Some(1),
                    cause: Some("popup".into()),
                },
            ),
            (
                r#"{"event":"popup-blocked","tab":1,"popup":3,"url":"https://idp.test/a","name":"login","frame":"sub","features":"popup"}"#,
                Event::PopupBlocked {
                    tab: 1,
                    popup: 3,
                    url: "https://idp.test/a".into(),
                    name: "login".into(),
                    frame: "sub".into(),
                    features: "popup".into(),
                },
            ),
            (
                r#"{"event":"open-link","tab":2,"url":"https://a.test/x"}"#,
                Event::OpenLink {
                    tab: 2,
                    url: "https://a.test/x".into(),
                },
            ),
            (
                r#"{"event":"blank-link","tab":2,"url":"https://a.test/x#y"}"#,
                Event::BlankLink {
                    tab: 2,
                    url: "https://a.test/x#y".into(),
                },
            ),
            (
                r#"{"event":"notify","tab":2,"title":"New message","body":"hi","tag":"m1","origin":"https://chat.example.com"}"#,
                Event::Notify {
                    tab: 2,
                    title: "New message".into(),
                    body: "hi".into(),
                    tag: "m1".into(),
                    origin: "https://chat.example.com".into(),
                },
            ),
            (
                r#"{"event":"notify","tab":3,"title":"t"}"#,
                Event::Notify {
                    tab: 3,
                    title: "t".into(),
                    body: String::new(),
                    tag: String::new(),
                    origin: String::new(),
                },
            ),
            (r#"{"event":"tab-closed","tab":1}"#, Event::TabClosed { tab: 1 }),
            (
                r#"{"event":"url","tab":1,"url":"https://example.com/"}"#,
                Event::Url {
                    tab: 1,
                    url: "https://example.com/".into(),
                    original: None,
                },
            ),
            (
                r#"{"event":"url","tab":1,"url":"https://example.com/p","original":"https://example.com/q"}"#,
                Event::Url {
                    tab: 1,
                    url: "https://example.com/p".into(),
                    original: Some("https://example.com/q".into()),
                },
            ),
            (
                r#"{"event":"title","tab":1,"title":"Example Domain"}"#,
                Event::Title {
                    tab: 1,
                    title: "Example Domain".into(),
                },
            ),
            (
                r#"{"event":"load","tab":1,"phase":"end","status":200,"kind":"new"}"#,
                Event::Load {
                    tab: 1,
                    phase: "end".into(),
                    status: 200,
                    kind: "new".into(),
                    error: None,
                },
            ),
            (
                r#"{"event":"load","tab":1,"phase":"end","status":0,"kind":"new","error":"ERR_ABORTED"}"#,
                Event::Load {
                    tab: 1,
                    phase: "end".into(),
                    status: 0,
                    kind: "new".into(),
                    error: Some("ERR_ABORTED".into()),
                },
            ),
            (
                r#"{"event":"field-result","tab":2,"op":"last","ok":true}"#,
                Event::FieldResult {
                    tab: 2,
                    op: "last".into(),
                    ok: true,
                },
            ),
            // C-YANK: newlines arrive escaped, on one line.
            (
                r#"{"event":"selection","tab":4,"req":7,"text":"hello\nwörld"}"#,
                Event::Selection {
                    tab: 4,
                    req: 7,
                    text: "hello\nwörld".into(),
                    fallback: false,
                },
            ),
            (
                r#"{"event":"selection","tab":4,"req":8,"text":"","fallback":true}"#,
                Event::Selection {
                    tab: 4,
                    req: 8,
                    text: String::new(),
                    fallback: true,
                },
            ),
            (
                r#"{"event":"load-error","tab":1,"code":-105,"name":"ERR_NAME_NOT_RESOLVED","text":"ERR_NAME_NOT_RESOLVED"}"#,
                Event::LoadError {
                    tab: 1,
                    code: -105,
                    name: "ERR_NAME_NOT_RESOLVED".into(),
                    text: "ERR_NAME_NOT_RESOLVED".into(),
                },
            ),
            (
                r#"{"event":"editable-focused","tab":1,"focused":true}"#,
                Event::EditableFocused { tab: 1, focused: true },
            ),
            (
                r#"{"event":"audible","tab":1,"audible":true}"#,
                Event::Audible { tab: 1, audible: true },
            ),
            (
                r#"{"event":"find-result","tab":1,"id":7,"index":2,"count":5}"#,
                Event::FindResult {
                    tab: 1,
                    id: 7,
                    index: 2,
                    count: 5,
                    wrapped: false,
                    error: None,
                },
            ),
            (
                r#"{"event":"find-result","tab":1,"id":8,"index":1,"count":5,"wrapped":true}"#,
                Event::FindResult {
                    tab: 1,
                    id: 8,
                    index: 1,
                    count: 5,
                    wrapped: true,
                    error: None,
                },
            ),
            (
                r#"{"event":"find-result","tab":1,"id":9,"index":0,"count":0,"error":"regex: Invalid regular expression"}"#,
                Event::FindResult {
                    tab: 1,
                    id: 9,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: Some("regex: Invalid regular expression".into()),
                },
            ),
            (
                r#"{"event":"crashed","tab":1,"reason":"TS_PROCESS_CRASHED (exit code 139)"}"#,
                Event::Crashed {
                    tab: 1,
                    reason: "TS_PROCESS_CRASHED (exit code 139)".into(),
                },
            ),
            (
                r#"{"event":"error","message":"unknown cmd"}"#,
                Event::Error {
                    message: "unknown cmd".into(),
                },
            ),
        ];
        for (line, want) in cases {
            assert_eq!(Event::parse(line).unwrap(), want, "{line}");
        }
    }

    #[test]
    fn unknown_fields_and_events_are_ignored() {
        assert_eq!(
            Event::parse(r#"{"event":"tab-created","tab":3,"later":"field"}"#).unwrap(),
            Event::TabCreated {
                tab: 3,
                req: None,
                opener: None,
                cause: None
            }
        );
        assert_eq!(Event::parse(r#"{"event":"future-thing","x":1}"#).unwrap(), Event::Unknown);
        assert_eq!(
            Event::parse(
                r#"{"event":"forgot","site":"a.test","domain":"a.test","result":"partial","failed":["cookies"],"cookies":2,"origins":[]}"#
            )
            .unwrap(),
            Event::Forgot {
                site: "a.test".into(),
                domain: "a.test".into(),
                result: "partial".into(),
                failed: vec!["cookies".into()],
                cookies: 2
            }
        );
    }

    #[test]
    fn malformed_events_are_errors() {
        assert!(Event::parse("not json").is_err());
        assert!(Event::parse(r#"{"event":"url","tab":1}"#).is_err());
        assert!(Event::parse(r#"{"tab":1}"#).is_err());
    }

    #[test]
    fn quit_is_one_json_line() {
        let l = Command::Quit.line();
        assert!(l.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(l.trim()).unwrap();
        assert_eq!(v["cmd"], "quit");
    }

    #[test]
    fn close_all_is_one_json_line() {
        let l = Command::CloseAll.line();
        assert!(l.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(l.trim()).unwrap();
        assert_eq!(v["cmd"], "close-all");
    }

    #[test]
    fn c3_commands_match_protocol_md() {
        let cases = [
            (
                Command::Open {
                    url: "https://example.com/".into(),
                },
                r#"{"cmd":"open","url":"https://example.com/"}"#,
            ),
            (Command::Back, r#"{"cmd":"back"}"#),
            (Command::Forward, r#"{"cmd":"forward"}"#),
            (Command::Reload { hard: false }, r#"{"cmd":"reload"}"#),
            (Command::Reload { hard: true }, r#"{"cmd":"reload","hard":true}"#),
            (
                Command::Find {
                    id: 1,
                    query: "needle".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: false,
                    regex: false,
                    flags: String::new(),
                    preview: false,
                },
                r#"{"cmd":"find","id":1,"query":"needle","dir":"next"}"#,
            ),
            (
                Command::Find {
                    id: 2,
                    query: "Needle".into(),
                    dir: FindDir::Prev,
                    match_case: true,
                    screen_top: false,
                    regex: false,
                    flags: String::new(),
                    preview: false,
                },
                r#"{"cmd":"find","id":2,"query":"Needle","dir":"prev","match_case":true}"#,
            ),
            (
                Command::Find {
                    id: 3,
                    query: "x".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: true,
                    regex: false,
                    flags: String::new(),
                    preview: false,
                },
                r#"{"cmd":"find","id":3,"query":"x","dir":"next","screen_top":true}"#,
            ),
            (
                Command::Find {
                    id: 4,
                    query: r"foo\d+".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: true,
                    regex: true,
                    flags: "i".into(),
                    preview: false,
                },
                r#"{"cmd":"find","id":4,"query":"foo\\d+","dir":"next","screen_top":true,"regex":true,"flags":"i"}"#,
            ),
            (
                Command::Find {
                    id: 5,
                    query: "a/b".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: false,
                    regex: true,
                    flags: String::new(),
                    preview: false,
                },
                r#"{"cmd":"find","id":5,"query":"a/b","dir":"next","regex":true}"#,
            ),
            (
                Command::Find {
                    id: 6,
                    query: "foo".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: true,
                    regex: false,
                    flags: String::new(),
                    preview: true,
                },
                r#"{"cmd":"find","id":6,"query":"foo","dir":"next","screen_top":true,"preview":true}"#,
            ),
            (Command::FindClear, r#"{"cmd":"find-clear"}"#),
            (Command::FindCancel, r#"{"cmd":"find-cancel"}"#),
            // C-AUTOFOCUS.
            (Command::BlurField, r#"{"cmd":"blur-field"}"#),
            (
                Command::FocusField { which: FieldWhich::Last },
                r#"{"cmd":"focus-field","which":"last"}"#,
            ),
            (
                Command::FocusField { which: FieldWhich::First },
                r#"{"cmd":"focus-field","which":"first"}"#,
            ),
            // C-YANK.
            (Command::Selection { req: 7 }, r#"{"cmd":"selection","req":7}"#),
            (Command::Caret { on: true }, r#"{"cmd":"caret","on":true}"#),
            (Command::Caret { on: false }, r#"{"cmd":"caret","on":false}"#),
            // C-FOCUSEXISTING-POPUP.
            (Command::SetFocusExisting { on: true }, r#"{"cmd":"set-focus-existing","on":true}"#),
            (
                Command::SetFocusExisting { on: false },
                r#"{"cmd":"set-focus-existing","on":false}"#,
            ),
            (
                Command::ForgetSite {
                    site: "https://a.example/".into(),
                },
                r#"{"cmd":"forget-site","site":"https://a.example/"}"#,
            ),
            (Command::Quit, r#"{"cmd":"quit"}"#),
            (Command::CloseAll, r#"{"cmd":"close-all"}"#),
        ];
        for (cmd, want) in cases {
            assert_eq!(cmd.line(), format!("{want}\n"));
        }
    }

    #[test]
    fn line_buffer_splits_and_keeps_partial_lines() {
        let mut b = LineBuffer::default();
        assert!(b.push(b"{\"a\":1").is_empty());
        assert_eq!(b.push(b"}\n{\"b\"").as_slice(), ["{\"a\":1}"]);
        assert_eq!(b.push(b":2}\n\n{\"c\":3}\n").as_slice(), ["{\"b\":2}", "{\"c\":3}"]);
        assert!(b.push(b"").is_empty());
    }
}
