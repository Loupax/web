//! Control protocol v1 (PROTOCOL.md; v1 = v0 plus several pages, C4): one JSON object per line, shell -> host
//! commands tagged by "cmd", host -> shell events tagged by "event". No CEF types
//! here, so all of it is unit tested.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

/// A page's id in events and commands: the CEF browser identifier (positive, never reused
/// in a run, not contiguous).
pub type TabId = i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindDir {
    Next,
    Prev,
}

/// shell -> host. A page command (open, back, forward, reload, stop, find, find-clear, zoom)
/// may also carry `"tab"`: the page it acts on (default: the shown one); `parse_command_tab`
/// reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    Open {
        url: String,
    },
    Back,
    Forward,
    Reload {
        /// Bypass the HTTP cache (`:refresh hard`).
        #[serde(default, skip_serializing_if = "is_false")]
        hard: bool,
    },
    Stop,
    Find {
        /// Request id, echoed in the `find-result` that answers (C5-STALE); 0 when absent.
        #[serde(default)]
        id: u64,
        query: String,
        dir: FindDir,
        /// Match upper and lower case apart (the shell's smartcase decides, C5; literal only).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        match_case: bool,
        /// C5b (T23): start from the first match at or below the top of the screen, not where
        /// the engine would (the shell sets it for `/` Enter and `:regex`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_top: bool,
        /// C-REGEX: `query` is a raw JS RegExp pattern; `flags` holds the JS RegExp flags.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        regex: bool,
        /// C-REGEX: JS RegExp flags when `regex` is true (e.g. `"i"`, `"im"`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        flags: String,
        /// C-INCSEARCH: live incremental preview while typing `/` or `:regex` (scrolls from the
        /// starting viewport without changing selection; `find-cancel` restores scroll/highlights).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        preview: bool,
    },
    FindClear,
    /// C-INCSEARCH: cancel a live search preview, restoring the starting scroll position and any
    /// prior committed search highlights without focusing any link or control.
    FindCancel,
    /// Page zoom as a factor: 1.0 = 100 %.
    Zoom {
        factor: f64,
    },
    /// Forget a site (STASH.md "Forget site"): `site` is a site, host or URL; its
    /// registrable domain and every host under it are forgotten. Answered by `forgot`.
    ForgetSite {
        site: String,
    },
    /// Caret browsing on/off (`:set caret`, C-CARETCMD): the engine's own text caret in the
    /// page. Off at every start; not kept between runs.
    Caret {
        on: bool,
    },
    /// C-FOCUSEXISTING-POPUP: `web.buffers.focusExisting` on/off (off at every start). On: a gesture
    /// `window.open` new tab from the page shown, to a URL a page already shows, is cancelled and
    /// reported as `blank-link` (PROTOCOL.md "Popups").
    SetFocusExisting {
        on: bool,
    },
    /// C4: a new page (`url`, default about:blank), hidden until `show-tab`; answered by
    /// `tab-created` with the same `req`.
    NewTab {
        req: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// C4: show page `tab` (visible, focused) and hide the one shown before.
    ShowTab {
        tab: TabId,
    },
    /// C-FLOATPAGE: keep page `tab` drawing while it is not the shown page (`visible` true: the
    /// shell previews it in a floating window; no keyboard focus), or hide it again (false).
    /// `show-tab` does not hide a page kept visible.
    SetVisible {
        tab: TabId,
        visible: bool,
    },
    /// C4: close page `tab` (no beforeunload prompt); answered by `tab-closed`. Closing the
    /// last page does not end the host (only `quit` does).
    CloseTab {
        tab: TabId,
    },
    /// C-POPUPS: open blocked popup `popup` of page `tab` (a `popup-blocked` number): its
    /// `window.open` runs again in the frame that asked, let through once (`window.opener` kept);
    /// frame gone: its URL in a new page. Answered by `tab-created` (`cause` `popup-open` or
    /// `popup-fresh`) or an `error`.
    PopupOpen {
        tab: TabId,
        popup: u32,
    },
    /// C-AUTOFOCUS: blur the page's focused field (in the frame of the last `editable-focused true`,
    /// else the main frame); the page keeps it as its last field. Answered by `field-result` `blur`.
    BlurField,
    /// C-AUTOFOCUS: focus the page's last text field (`last`: that frame's, if still connected and
    /// rendered) or its first visible one (`first`: the main frame's, in the viewport first).
    /// Answered by `field-result`.
    FocusField {
        which: FieldWhich,
    },
    /// C-YANK: the page's selected text, in its focused frame (else its main frame). Answered by a
    /// `selection` event with the same `req`.
    Selection {
        req: u64,
    },
    /// C-FIELDEDIT: the focused text field of the page's focused frame (else its main frame), read
    /// for `:fieldEdit` and kept as `id` (password, disabled, read-only and non-text fields refused;
    /// at most `max_bytes` UTF-8 bytes). Answered by `field-read-result` with the same `id`.
    FieldRead {
        id: u64,
        max_bytes: u64,
    },
    /// C-FIELDEDIT: write `text` into field `id` (the same element, in the same frame) and let it
    /// go. Answered by `field-write-result`. The text is never logged.
    FieldWrite {
        id: u64,
        text: String,
    },
    /// C-FIELDEDIT: let field `id` go without writing. No answer.
    FieldCancel {
        id: u64,
    },
    /// C-BUFSEARCH: search the visible text of page `tab` (no `tab`: of every page) for `query`.
    /// Each page searched answers with one `search-result` with the same `req`. Neither the query
    /// nor any snippet is ever logged.
    SearchText {
        req: u64,
        query: String,
        #[serde(default)]
        mode: SearchMode,
        #[serde(default = "one")]
        max_per_tab: u32,
        #[serde(default = "snippet_len_default")]
        snippet_len: u32,
    },
    /// C-CLOSE-POLITE: closes every page politely (each runs `beforeunload`; a page whose user
    /// chose to stay stays open); the host exits once the last page has closed.
    CloseAll,
    /// Closes every page without waiting for `beforeunload` answers, then the host exits.
    Quit,
    /// C-FILEPICK: the shell's answer to a `file-dialog` event: the chosen paths (empty: cancelled).
    /// Needs no page; an unknown (already answered, or cancelled by a closed page) `id` is ignored.
    FileDialogResult {
        id: u64,
        #[serde(default)]
        paths: Vec<String>,
    },
    /// C-CTXMENU: trigger the engine's context menu on the current selection (or caret / focused
    /// element) of this page — or directly at viewport `(x, y)` when given — and return all items
    /// without showing a native menu popup. Answered by a `context-menu` event with the same `req`.
    ContextMenu {
        req: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<i32>,
    },
    /// C-CTXMENU: run item `item` of the open context menu `id` (ends that menu session). Unknown
    /// or already-ended `id` is ignored.
    ContextMenuPick {
        id: u64,
        item: i32,
    },
    /// C-CTXMENU: cancel the open context menu `id` without running an item. Unknown or
    /// already-ended `id` is ignored.
    ContextMenuCancel {
        id: u64,
    },
    /// C-HINTS: query visible elements matching CSS `selector` on this page. Answered by a
    /// `targets` event with the same `req`.
    QueryTargets {
        req: u64,
        selector: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_size: Option<u32>,
    },
    /// C-HINTS: send a synthetic pointer click at viewport `(x, y)` (left click by default, or
    /// middle click when `middle` is true).
    ClickAt {
        x: i32,
        y: i32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        middle: bool,
    },
    /// C-DL: cancel an in-progress download `id`. Unknown or already-ended `id` is ignored.
    DownloadCancel {
        id: u32,
    },
}

fn one() -> u32 {
    1
}

fn snippet_len_default() -> u32 {
    120
}

/// C-BUFSEARCH: how `search-text` matches (PROTOCOL.md "Searching page text").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchMode {
    /// Every whitespace-separated term is a substring of the line, case ignored.
    #[default]
    Literal,
    /// The same, case-sensitive.
    Case,
    /// Every term matches the line fuzzily (the pickers' algorithm, smartcase).
    Fuzzy,
}

impl SearchMode {
    pub fn name(self) -> &'static str {
        match self {
            SearchMode::Literal => "literal",
            SearchMode::Case => "case",
            SearchMode::Fuzzy => "fuzzy",
        }
    }

    pub fn parse(s: &str) -> Option<SearchMode> {
        match s {
            "literal" => Some(SearchMode::Literal),
            "case" => Some(SearchMode::Case),
            "fuzzy" => Some(SearchMode::Fuzzy),
            _ => None,
        }
    }
}

/// C-BUFSEARCH: one matching snippet of a page's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub snippet: String,
    pub score: i32,
}

/// C-FILEPICK: what a file chooser asks for (CEF's `cef_file_dialog_mode_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DialogMode {
    Open,
    OpenMultiple,
    OpenFolder,
    Save,
}

pub fn dialog_mode_name(m: DialogMode) -> &'static str {
    match m {
        DialogMode::Open => "open",
        DialogMode::OpenMultiple => "open-multiple",
        DialogMode::OpenFolder => "open-folder",
        DialogMode::Save => "save",
    }
}

/// C-FILEPICK: one entry of a chooser's accept list (`<input accept>`): a lower-cased MIME type
/// (`image/*`) or extension (`.png`), what CEF expands it to (`.png;.jpg`, "" if unknown) and its
/// description ("Image Files", "" if unknown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accept {
    pub filter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extensions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// C-FILEPICK: pairs CEF's three parallel accept lists (same size; a short one is padded with "").
/// Entries with an empty filter are dropped.
pub fn accept_list(filters: &[String], extensions: &[String], descriptions: &[String]) -> Vec<Accept> {
    let at = |v: &[String], i: usize| v.get(i).cloned().unwrap_or_default();
    filters
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.trim().is_empty())
        .map(|(i, f)| Accept {
            filter: f.trim().to_string(),
            extensions: at(extensions, i),
            description: at(descriptions, i),
        })
        .collect()
}

/// C-HINTS: CSS viewport dimensions of the page that answered `query-targets`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: i32,
    pub height: i32,
}

/// C-HINTS: one visible element target in CSS viewport pixels, plus an unoccluded hit point `(cx, cy)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageTarget {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub cx: i32,
    pub cy: i32,
    pub tag: String,
}

/// C-CTXMENU: whether a context menu item is a plain action, a checkbox, or a radio option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextMenuItemKind {
    #[default]
    Command,
    Check,
    Radio,
}

impl ContextMenuItemKind {
    pub fn is_command(&self) -> bool {
        *self == ContextMenuItemKind::Command
    }
}

/// C-CTXMENU: one actionable item of a `context-menu` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextMenuItem {
    pub id: i32,
    pub label: String,
    #[serde(default, skip_serializing_if = "ContextMenuItemKind::is_command")]
    pub kind: ContextMenuItemKind,
    #[serde(default, skip_serializing_if = "is_false")]
    pub checked: bool,
}

/// `focus-field`'s field (C-AUTOFOCUS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldWhich {
    Last,
    First,
}

/// What a `field-result` answers (C-AUTOFOCUS): `blur-field`, `focus-field last`, `focus-field first`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldOp {
    Blur,
    Last,
    First,
}

impl FieldOp {
    /// The name field.js and the renderer messages use (the same as in JSON).
    pub fn name(self) -> &'static str {
        match self {
            FieldOp::Blur => "blur",
            FieldOp::Last => "last",
            FieldOp::First => "first",
        }
    }

    pub fn from_name(s: &str) -> Option<FieldOp> {
        [FieldOp::Blur, FieldOp::Last, FieldOp::First].into_iter().find(|op| op.name() == s)
    }
}

impl From<FieldWhich> for FieldOp {
    fn from(w: FieldWhich) -> FieldOp {
        match w {
            FieldWhich::Last => FieldOp::Last,
            FieldWhich::First => FieldOp::First,
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoadPhase {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoadKind {
    New,
    Reload,
    Traverse,
    SameDocument,
}

/// C-POPUPS: why a page was created (`tab-created`'s `cause`; none for the first page and for
/// `new-tab`, which carry no `opener`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The page opened it with a user gesture (`window.open`, a `target=_blank` link or form;
    /// the engine does not tell them apart).
    Popup,
    /// `popup-open` re-ran a blocked `window.open` in its frame (`window.opener` kept).
    PopupOpen,
    /// `popup-open` found the frame gone and loaded the URL in a new page (no opener).
    PopupFresh,
}

pub fn cause_name(c: Cause) -> &'static str {
    match c {
        Cause::Popup => "popup",
        Cause::PopupOpen => "popup-open",
        Cause::PopupFresh => "popup-fresh",
    }
}

/// C-POPUPS: which frame asked for a blocked popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FrameKind {
    Main,
    Sub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ForgetResult {
    Ok,
    Partial,
}

/// host -> shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    /// First line on every connection.
    Hello {
        protocol: u32,
        engine: String,
    },
    /// Sent once per page, before its window is mapped. `req`: the `new-tab` it answers
    /// (none for the first page).
    TabCreated {
        tab: TabId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        /// C-POPUPS: the page it came from (a popup; `popup-open`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opener: Option<TabId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<Cause>,
    },
    /// Sent once, when the page's browser has closed (`close-tab`, `quit`).
    TabClosed {
        tab: TabId,
    },
    /// The page's current URL. `original`: the URL it was requested as before redirects
    /// (the navigation entry's original URL); only when it differs from `url`.
    Url {
        tab: TabId,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<String>,
    },
    Title {
        tab: TabId,
        title: String,
    },
    /// Main-frame loads. `status`: HTTP status on `end` (0 on `start`, for
    /// same-document loads and when no response arrived); `error`: the engine's
    /// error name when the load failed or was stopped.
    Load {
        tab: TabId,
        phase: LoadPhase,
        status: i32,
        kind: LoadKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A main-frame load failed at the network level (or was stopped). `code`: the
    /// engine's error number (-105), `name`: its name (ERR_NAME_NOT_RESOLVED),
    /// `text`: the engine's description. Sent before the `load end` carrying `name`.
    LoadError {
        tab: TabId,
        code: i32,
        name: String,
        text: String,
    },
    EditableFocused {
        tab: TabId,
        focused: bool,
    },
    /// C-AUDIBLE: whether page `tab` is currently playing audible sound.
    Audible {
        tab: TabId,
        audible: bool,
    },
    /// C-AUTOFOCUS: the answer to `blur-field` / `focus-field`: `ok` = a field was blurred / has the
    /// focus now.
    FieldResult {
        tab: TabId,
        op: FieldOp,
        ok: bool,
    },
    /// C-YANK: the answer to `selection`: the selected text ("" when nothing is selected). `fallback`
    /// is true when the DOM selection was empty (not a password field) and the host fell back to the
    /// engine's native copy (`frame.copy()`), which delivers any copied data through the clipboard
    /// bridge. Its text form shows only the length, never the text (the log must not hold a copied
    /// password).
    Selection {
        tab: TabId,
        req: u64,
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fallback: bool,
    },
    /// C-CTXMENU: the answer to `context-menu` `req`: the open menu handle `id` (0 when `items` is
    /// empty and no menu is open) and all actionable items the engine provided. Its text form logs
    /// only the count, never item labels (Chrome embeds selected text in "Search Google for ...").
    ContextMenu {
        tab: TabId,
        req: u64,
        id: u64,
        items: Vec<ContextMenuItem>,
    },
    /// C-HINTS: the answer to `query-targets` `req`: visible viewport targets and viewport size.
    Targets {
        tab: TabId,
        req: u64,
        viewport: Viewport,
        targets: Vec<PageTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// C-FIELDEDIT: the answer to `field-read`: the field's `kind` (`input`, `textarea`) and `text`,
    /// or `reason` (`no-field`, `password`, `type`, `disabled`, `read-only`, `too-large`, ...). Its
    /// text form shows only the length.
    FieldReadResult {
        tab: TabId,
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// C-FIELDEDIT: the answer to `field-write`; `reason` when it failed (`gone`, `disconnected`,
    /// `frame-gone`, `tab-closed`, `password`, `type`, `disabled`, `read-only`, ...).
    FieldWriteResult {
        tab: TabId,
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// C-BUFSEARCH: page `tab`'s answer to `search-text` `req`: its best snippets and how many
    /// lines matched (`total`), or why it was not searched (`skipped`: `crashed`, `closed`;
    /// `unloaded` for hosts that discard pages). Its text form holds neither snippet nor query.
    SearchResult {
        tab: TabId,
        req: u64,
        matches: Vec<SearchMatch>,
        total: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skipped: Option<String>,
    },
    /// `index`: 1-based active match (0 when there is none), `count`: matches.
    FindResult {
        tab: TabId,
        /// The `find` request this answers.
        id: u64,
        index: i32,
        count: i32,
        /// C5b: a find that asked for `screen_top` had no match at or below the top of the
        /// screen: the active match is the first one, after a wrap.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wrapped: bool,
        /// C-REGEX: non-empty when the find failed (invalid JS RegExp syntax, PDF regex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Crashed {
        tab: TabId,
        reason: String,
    },
    /// C-POPUPS: a popup without a user gesture was cancelled (`window.open` returned null) and
    /// recorded as blocked popup `popup` of the page (numbered per page, never reused; the
    /// records go when the page starts a cross-document load). `url` "" when it had none;
    /// `name` the target name; `frame` main or sub; `features` as `window.open` took them,
    /// rebuilt (`popup,width=400,height=300`).
    PopupBlocked {
        tab: TabId,
        popup: u32,
        url: String,
        name: String,
        frame: FrameKind,
        features: String,
    },
    /// C-MIDCLICK: the user middle-clicked a link in page `tab` (no modifier held); `url` is its
    /// absolute target. The click's own navigation was cancelled in the renderer; the shell opens
    /// the URL as `:new <url>` does.
    OpenLink {
        tab: TabId,
        url: String,
    },
    /// C-FOCUSEXISTING: the user left-clicked (or pressed Enter on) a `target=_blank` link in page
    /// `tab` (no modifier held, a trusted click the page did not cancel); `url` is its absolute
    /// target. Its popup was cancelled in the renderer; the shell opens the URL in a new buffer, or
    /// switches to a buffer already showing it (`web.buffers.focusExisting`).
    BlankLink {
        tab: TabId,
        url: String,
    },
    /// C-BELL: page `tab` showed a Web Notification (`new Notification`, `showNotification`; notify.rs).
    /// The host capped the lengths (control characters became spaces) and rate-limits per page;
    /// `origin` is the notifying frame's (`https://chat.example.com`, `null` when opaque).
    Notify {
        tab: TabId,
        title: String,
        body: String,
        tag: String,
        origin: String,
    },
    /// C-FILEPICK: page `tab` asked for a file chooser (`<input type=file>`, a save). `id` numbers
    /// the dialog; the shell answers with `file-dialog-result` (CEF waits for it). `title` and
    /// `default` (a directory and/or file name) may be "".
    FileDialog {
        tab: TabId,
        id: u64,
        mode: DialogMode,
        title: String,
        default: String,
        accept: Vec<Accept>,
    },
    /// The answer to `forget-site`. `site`: the argument as the shell sent it;
    /// `domain`: the registrable domain that was forgotten (with every host under it);
    /// `result`: `ok`, or `partial` with `failed` naming what could not be cleared;
    /// `cookies`: cookies deleted; `origins`: origins whose storage was cleared.
    Forgot {
        site: String,
        domain: String,
        result: ForgetResult,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<String>,
        cookies: u32,
        origins: Vec<String>,
    },
    /// C-DL: a download's lifecycle and throttled progress.
    Download {
        id: u32,
        state: DownloadState,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        url: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(default)]
        received: i64,
        #[serde(default)]
        total: i64,
        #[serde(default)]
        speed: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A command line the host could not use (not JSON, unknown command, bad value).
    Error {
        message: String,
    },
}

/// C-DL: lifecycle state of a `download` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadState {
    Start,
    Progress,
    Complete,
    Canceled,
    Interrupted,
}

pub fn download_state_name(s: DownloadState) -> &'static str {
    match s {
        DownloadState::Start => "start",
        DownloadState::Progress => "progress",
        DownloadState::Complete => "complete",
        DownloadState::Canceled => "canceled",
        DownloadState::Interrupted => "interrupted",
    }
}

#[cfg(test)]
pub fn parse_command(line: &str) -> Result<Command, String> {
    parse_command_tab(line).map(|(c, _)| c)
}

/// A command and the page it names with `"tab"` (None: the shown page). `show-tab` and
/// `close-tab` carry their page in the command itself.
pub fn parse_command_tab(line: &str) -> Result<(Command, Option<TabId>), String> {
    let bad = |e: serde_json::Error| format!("bad command {:?}: {e}", line.trim());
    let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(bad)?;
    let tab = match v.get("tab") {
        None => None,
        Some(t) => Some(
            t.as_i64()
                .and_then(|t| TabId::try_from(t).ok())
                .ok_or_else(|| format!("bad command {:?}: tab is not a page id", line.trim()))?,
        ),
    };
    let cmd: Command = serde_json::from_value(v).map_err(bad)?;
    Ok((cmd, tab))
}

/// C-FIELDEDIT: a command line as the host's log shows it: as received, except `field-write`, whose
/// text is replaced by its length (`field-write 1 3 45 chars`; `-` for no `tab`).
pub fn command_log_text(line: &str) -> String {
    match parse_command_tab(line) {
        Ok((Command::FieldWrite { id, text }, tab)) => {
            let tab = tab.map(|t| t.to_string()).unwrap_or_else(|| "-".into());
            format!("field-write {tab} {id} {} chars", text.chars().count())
        }
        // C-BUFSEARCH: the query never goes to the log.
        Ok((
            Command::SearchText {
                req, mode, max_per_tab, ..
            },
            tab,
        )) => {
            let tab = tab.map(|t| t.to_string()).unwrap_or_else(|| "-".into());
            format!("search-text {tab} {req} {} max {max_per_tab}", mode.name())
        }
        // A line that is no command but mentions field-write may hold a field's text: not logged.
        Err(_) if line.contains("field-write") => "(an unreadable field-write line, not logged)".to_string(),
        Err(_) if line.contains("search-text") => "(an unreadable search-text line, not logged)".to_string(),
        _ => line.to_string(),
    }
}

pub fn encode_event(ev: &Event) -> String {
    serde_json::to_string(ev).expect("events always serialize")
}

pub fn kind_name(k: LoadKind) -> &'static str {
    match k {
        LoadKind::New => "new",
        LoadKind::Reload => "reload",
        LoadKind::Traverse => "traverse",
        LoadKind::SameDocument => "same-document",
    }
}

/// The short text form used in logs and PROTOCOL.md (`load 3 end 200 new`).
pub fn event_text(ev: &Event) -> String {
    match ev {
        Event::Hello { protocol, engine } => format!("hello {protocol} {engine}"),
        Event::TabCreated { tab, req, opener, cause } => {
            let mut s = format!("tab-created {tab}");
            if let Some(r) = req {
                s += &format!(" (req {r})");
            }
            if let (Some(o), Some(c)) = (opener, cause) {
                s += &format!(" ({} from {o})", cause_name(*c));
            }
            s
        }
        Event::PopupBlocked { tab, popup, url, .. } => format!("popup-blocked {tab} {popup} {url}"),
        Event::OpenLink { tab, url } => format!("open-link {tab} {url}"),
        Event::BlankLink { tab, url } => format!("blank-link {tab} {url}"),
        Event::Notify { tab, title, body, .. } => format!("notify {tab} {title} {body}"),
        Event::FileDialog {
            tab,
            id,
            mode,
            title,
            default,
            ..
        } => {
            format!("file-dialog {tab} {id} {} {title} {default}", dialog_mode_name(*mode))
        }
        Event::TabClosed { tab } => format!("tab-closed {tab}"),
        Event::Url { tab, url, original } => match original {
            Some(o) => format!("url {tab} {url} (from {o})"),
            None => format!("url {tab} {url}"),
        },
        Event::Title { tab, title } => format!("title {tab} {title}"),
        Event::Load {
            tab,
            phase,
            status,
            kind,
            error,
        } => {
            let p = if *phase == LoadPhase::Start { "start" } else { "end" };
            let e = error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default();
            format!("load {tab} {p} {status} {}{e}", kind_name(*kind))
        }
        Event::LoadError { tab, code, name, text } => format!("load-error {tab} {code} {name} {text}"),
        Event::EditableFocused { tab, focused } => format!("editable-focused {tab} {focused}"),
        Event::Audible { tab, audible } => format!("audible {tab} {audible}"),
        Event::FieldResult { tab, op, ok } => format!("field-result {tab} {} {ok}", op.name()),
        Event::Selection { tab, req, text, fallback } => {
            let fb = if *fallback { " fallback" } else { "" };
            format!("selection {tab} {req} {} chars{fb}", text.chars().count())
        }
        Event::ContextMenu { tab, req, id, items } => {
            format!("context-menu {tab} {req} id={id} {} items", items.len())
        }
        Event::Targets {
            tab,
            req,
            targets,
            error: Some(err),
            ..
        } => format!("targets {tab} {req} {} targets ({err})", targets.len()),
        Event::Targets { tab, req, targets, .. } => format!("targets {tab} {req} {} targets", targets.len()),
        // C-FIELDEDIT: as `selection`, never the field's text.
        Event::FieldReadResult {
            tab,
            id,
            ok: true,
            kind,
            text,
            ..
        } => format!(
            "field-read-result {tab} {id} ok {} {} chars",
            kind.as_deref().unwrap_or(""),
            text.as_deref().unwrap_or("").chars().count()
        ),
        Event::FieldReadResult { tab, id, reason, .. } => {
            format!("field-read-result {tab} {id} failed {}", reason.as_deref().unwrap_or(""))
        }
        Event::FieldWriteResult { tab, id, ok: true, .. } => format!("field-write-result {tab} {id} ok"),
        Event::FieldWriteResult { tab, id, reason, .. } => {
            format!("field-write-result {tab} {id} failed {}", reason.as_deref().unwrap_or(""))
        }
        // C-BUFSEARCH: the number of matches only, never a snippet.
        Event::SearchResult {
            tab,
            req,
            skipped: Some(why),
            ..
        } => format!("search-result {tab} {req} skipped {why}"),
        Event::SearchResult { tab, req, matches, .. } => format!("search-result {tab} {req} {} matches", matches.len()),
        Event::FindResult {
            tab,
            id,
            index,
            count,
            error: Some(err),
            ..
        } => format!("find-result {tab} {id} {index} {count} ({err})"),
        Event::FindResult { tab, id, index, count, .. } => format!("find-result {tab} {id} {index} {count}"),
        Event::Crashed { tab, reason } => format!("crashed {tab} ({reason})"),
        Event::Forgot { site, result, failed, .. } => match result {
            ForgetResult::Ok => format!("forgot {site} ok"),
            ForgetResult::Partial => format!("forgot {site} partial {}", failed.join(",")),
        },
        Event::Download {
            id,
            state,
            path,
            received,
            total,
            reason,
            ..
        } => {
            let s = download_state_name(*state);
            match state {
                DownloadState::Progress => format!("download #{id} {s} {received}/{total}"),
                DownloadState::Interrupted => match reason {
                    Some(r) => format!("download #{id} {s} {path} ({r})"),
                    None => format!("download #{id} {s} {path}"),
                },
                _ => format!("download #{id} {s} {path}"),
            }
        }
        Event::Error { message } => format!("error {message}"),
    }
}

// cef_transition_type_t values (include/internal/cef_types.h).
const TT_SOURCE_MASK: u32 = 0xff;
const TT_RELOAD: u32 = 8;
const TT_FORWARD_BACK_FLAG: u32 = 0x0100_0000;

/// The load kind of a cross-document main-frame load from CEF's transition type.
pub fn kind_from_transition(t: u32) -> LoadKind {
    if t & TT_FORWARD_BACK_FLAG != 0 {
        LoadKind::Traverse
    } else if t & TT_SOURCE_MASK == TT_RELOAD {
        LoadKind::Reload
    } else {
        LoadKind::New
    }
}

pub const ZOOM_MIN: f64 = 0.25;
pub const ZOOM_MAX: f64 = 5.0;

/// CEF's zoom level is logarithmic: factor = 1.2 ^ level.
pub fn zoom_level(factor: f64) -> Result<f64, String> {
    if !factor.is_finite() || !(ZOOM_MIN..=ZOOM_MAX).contains(&factor) {
        return Err(format!("zoom factor {factor} is outside {ZOOM_MIN}..{ZOOM_MAX}"));
    }
    Ok(factor.ln() / 1.2f64.ln())
}

/// What the user typed -> a URL CEF can load: no scheme means https.
pub fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return "about:blank".to_string();
    }
    if s.contains("://") || s.starts_with("about:") || s.starts_with("data:") || s.starts_with("chrome:") {
        s.to_string()
    } else {
        format!("https://{s}")
    }
}

/// The host's own options. Everything else on the command line is passed to Chromium.
#[derive(Debug, Default, PartialEq)]
pub struct HostOptions {
    /// Unix socket the shell listens on; the host connects to it. None: standalone.
    pub control: Option<String>,
    /// HTTP forward proxy `host:port`; None: direct connections.
    pub proxy: Option<String>,
    pub profile: Option<String>,
    pub url: Option<String>,
    pub downloads: Option<String>,
    /// `--forget-site <site>`: forget it at start (with `--no-window`: and exit).
    pub forget_site: Option<String>,
    /// `--no-window`: show no page; only with `--forget-site`.
    pub no_window: bool,
    /// `--allow-third-party-cookies`: leave Chromium's third-party cookie default
    /// (testing only; the host blocks them otherwise, STASH.md "Cookies").
    pub allow_third_party_cookies: bool,
    /// `--allow-background-traffic`: leave Chromium's own background requests on
    /// (testing only, e.g. to measure them; the host switches them off otherwise).
    pub allow_background_traffic: bool,
    /// C-BELL `--notify-sites a.example,b.example`: Web Notifications only from these hostnames
    /// (empty value: from none). None: from every site.
    pub notify_sites: Option<Vec<String>>,
}

/// Chromium features the host turns off (C-BGNET; README "Chromium's own traffic" says
/// what each one stops). Names are `base::Feature` names, without the `k` of the
/// C++ constant.
pub const QUIET_FEATURES: [&str; 4] = [
    "NetworkTimeServiceQuerying",
    "AimEnabled",
    "PreconnectToSearch",
    "AutofillServerCommunication",
];

/// `--component-updater=url-source=...`: where the component updater sends its checks.
/// Nothing listens on port 9 of loopback (Chromium never uses a proxy for loopback), so
/// every check fails at once and nothing leaves the machine. `--disable-component-update`
/// and `--disable-background-networking` do not stop the check made at start.
pub const COMPONENT_UPDATER_SINK: &str = "url-source=http://127.0.0.1:9/";

/// The switches (name, value) that keep Chromium quiet, given the command line's own
/// `--disable-features` value (merged, not replaced) and whether it already has
/// `--component-updater` (kept as the caller wrote it).
pub fn quiet_switches(disable_features: &str, has_component_updater: bool) -> Vec<(&'static str, String)> {
    let mut features: Vec<&str> = disable_features.split(',').filter(|f| !f.is_empty()).collect();
    for f in QUIET_FEATURES {
        if !features.contains(&f) {
            features.push(f);
        }
    }
    let mut out = vec![
        ("disable-sync", String::new()),
        ("disable-background-networking", String::new()),
        ("disable-features", features.join(",")),
    ];
    if !has_component_updater {
        out.push(("component-updater", COMPONENT_UPDATER_SINK.to_string()));
    }
    out
}

/// Chromium's caret browsing preference (Chrome's `prefs::kCaretBrowsingEnabled`, F7 in
/// Chrome). The host sets it to false at start, so `:set caret` never outlives a run.
pub const CARET_PREF: &str = "settings.a11y.caretbrowsing.enabled";

/// Value of Chromium's `profile.cookie_controls_mode` preference
/// (`content_settings::CookieControlsMode`: 0 off, 1 block third-party, 2 incognito
/// only, which is Chromium's default). The host blocks third-party cookies in every
/// profile unless the testing flag turns that off.
pub fn cookie_controls_mode(allow_third_party: bool) -> i32 {
    if allow_third_party {
        2
    } else {
        1
    }
}

const HOST_OPTS: [&str; 7] = ["control", "proxy", "profile", "url", "downloads", "forget-site", "notify-sites"];

/// Rewrites `--opt value` to `--opt=value` for the host's own options, so Chromium's
/// command-line parser (which only knows `--opt=value`) does not see `value` as a
/// positional argument (a URL to open, for Chrome).
pub fn normalize_argv(argv: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut it = argv.iter();
    if let Some(prog) = it.next() {
        out.push(prog.clone());
    }
    while let Some(a) = it.next() {
        let name = a.strip_prefix("--").unwrap_or("");
        if HOST_OPTS.contains(&name) {
            match it.next() {
                Some(v) if !v.starts_with("--") => out.push(format!("--{name}={v}")),
                _ => return Err(format!("--{name} needs a value")),
            }
        } else if a.starts_with('-') {
            out.push(a.clone());
        } else {
            return Err(format!("unexpected argument {a:?} (use --url=<url>)"));
        }
    }
    Ok(out)
}

/// Picks the host's options out of a normalized argv.
pub fn host_options(argv: &[String]) -> Result<HostOptions, String> {
    let mut o = HostOptions::default();
    for a in argv.iter().skip(1) {
        if a == "--no-window" {
            o.no_window = true;
            continue;
        }
        if a == "--allow-background-traffic" {
            o.allow_background_traffic = true;
            continue;
        }
        if a == "--allow-third-party-cookies" {
            o.allow_third_party_cookies = true;
            continue;
        }
        let Some((name, value)) = a.strip_prefix("--").and_then(|s| s.split_once('=')) else {
            continue;
        };
        if name == "notify-sites" {
            // An empty value is a list too: no site may notify.
            o.notify_sites = Some(crate::notify::parse_sites(value));
            continue;
        }
        let slot = match name {
            "control" => &mut o.control,
            "proxy" => &mut o.proxy,
            "profile" => &mut o.profile,
            "url" => &mut o.url,
            "downloads" => &mut o.downloads,
            "forget-site" => &mut o.forget_site,
            _ => continue,
        };
        if value.is_empty() {
            return Err(format!("--{name} needs a value"));
        }
        *slot = Some(value.to_string());
    }
    if let Some(p) = &o.proxy {
        o.proxy = Some(check_proxy(p)?);
    }
    if let Some(site) = &o.forget_site {
        forget_domain(site).map_err(|e| format!("--forget-site: {e}"))?;
    }
    if o.no_window && o.forget_site.is_none() {
        return Err("--no-window needs --forget-site (there is nothing else to do without a window)".into());
    }
    Ok(o)
}

/// `host:port` or `http://host:port` -> `host:port` (Chromium's `--proxy-server` takes
/// that for an HTTP proxy). Other schemes are refused: web's proxy contract is an HTTP
/// forward proxy (plain requests and CONNECT).
pub fn check_proxy(p: &str) -> Result<String, String> {
    let hp = p.strip_prefix("http://").unwrap_or(p).trim_end_matches('/');
    let bad = || format!("--proxy {p:?}: expected host:port (an HTTP forward proxy)");
    if hp.contains("://") || hp.contains([';', ',', ' ', '=', '/']) {
        return Err(bad());
    }
    let (host, port) = hp.rsplit_once(':').ok_or_else(bad)?;
    if host.is_empty() || port.parse::<u16>().map(|p| p == 0).unwrap_or(true) {
        return Err(bad());
    }
    Ok(hp.to_string())
}

// ---- forget-site: which hosts and origins a site covers (STASH.md "Forget site").

/// Common multi-label public suffixes. COPY of scratchy's `MULTI_SUFFIXES`
/// (scratchy/src/net_policy.rs, itself a copy of wire's). Not the full Public Suffix
/// List: a missing suffix makes `forget-site` coarser (every sibling site under that
/// suffix is forgotten too), never finer.
#[rustfmt::skip]
const MULTI_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "ltd.uk", "plc.uk", "net.uk", "sch.uk", "com.au", "net.au", "org.au",
    "edu.au", "gov.au", "asn.au", "id.au", "co.nz", "org.nz", "net.nz", "govt.nz", "ac.nz", "co.jp", "ne.jp", "or.jp",
    "ac.jp", "go.jp", "com.br", "net.br", "org.br", "gov.br", "com.cn", "net.cn", "org.cn", "gov.cn", "edu.cn", "co.in",
    "net.in", "org.in", "ac.in", "gov.in", "co.za", "org.za", "com.mx", "com.ar", "com.tr", "com.tw", "com.hk", "com.sg",
    "co.kr", "or.kr", "co.il", "com.ua", "com.pl", "co.id", "com.my", "com.ph", "com.vn", "com.co", "com.pe", "com.ng",
    "co.th", "com.eg", "com.sa", "github.io", "gitlab.io", "herokuapp.com", "blogspot.com", "appspot.com", "netlify.app",
    "vercel.app", "pages.dev", "workers.dev", "cloudfront.net", "s3.amazonaws.com", "azurewebsites.net", "web.app",
    "firebaseapp.com", "myshopify.com", "wordpress.com", "fly.dev", "onrender.com",
];

/// eTLD+1 of a lowercase host, as scratchy's `registrable_domain`. An IP address or a
/// single-label host is its own site.
pub fn registrable_domain(host: &str) -> String {
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    for i in 0..labels.len() {
        let suffix = labels[i..].join(".");
        if !suffix.contains('.') || MULTI_SUFFIXES.contains(&suffix.as_str()) {
            return if i == 0 { host.to_string() } else { labels[i - 1..].join(".") };
        }
    }
    host.to_string()
}

/// The authority part of `scheme://authority/...` (or of a bare `host[:port]/...`),
/// lowercased, without userinfo. Err for a scheme other than http(s).
fn authority_of(input: &str) -> Result<String, String> {
    let s = input.trim();
    let rest = match s.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(format!("{s:?}: only http and https sites can be forgotten"));
            }
            rest
        }
        None => s,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    Ok(authority.to_ascii_lowercase())
}

/// The host of an authority (`host`, `host:port`, `[v6]:port`), checked.
fn host_of_authority(authority: &str) -> Option<String> {
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("").to_string()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    let host = host.trim_end_matches('.').to_string();
    let ok_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':');
    if host.is_empty() || !host.chars().all(ok_char) || host.starts_with('.') || host.contains("..") {
        return None;
    }
    Some(host)
}

/// The registrable domain `forget-site <arg>` forgets: `https://mail.example.co.uk/x`
/// -> `example.co.uk`; `example.com` -> `example.com`. Both schemes go (cookies do not
/// keep the scheme apart either).
pub fn forget_domain(arg: &str) -> Result<String, String> {
    let host = host_of_authority(&authority_of(arg)?).ok_or_else(|| format!("{:?} is not a site, host or http(s) URL", arg.trim()))?;
    if MULTI_SUFFIXES.contains(&host.as_str()) || (!host.contains('.') && host.parse::<std::net::IpAddr>().is_err() && host != "localhost")
    {
        return Err(format!("{:?} is a top-level domain or public suffix, not a site", arg.trim()));
    }
    Ok(registrable_domain(&host))
}

/// `host` is `domain` or a host under it. A cookie domain may start with a dot.
pub fn host_in_site(host: &str, domain: &str) -> bool {
    let h = host.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    h == domain || h.strip_suffix(domain).map(|p| p.ends_with('.')).unwrap_or(false)
}

/// The origin (`scheme://host[:port]`, default port left out) and host of an http(s)
/// URL; None for other schemes.
pub fn origin_of(url: &str) -> Option<(String, String)> {
    let (scheme, _) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = authority_of(url).ok()?;
    let host = host_of_authority(&authority)?;
    let default_port = if scheme == "http" { ":80" } else { ":443" };
    let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
    Some((format!("{scheme}://{authority}"), host))
}

/// The origins whose storage `forget-site` clears for `domain`: the origins the host
/// recorded (frames it loaded) that are under the site, plus http and https of the
/// domain itself, its `www.` and every host a cookie of the site names. Sorted.
pub fn forget_origins<'a>(
    domain: &str,
    recorded: impl IntoIterator<Item = &'a String>,
    cookie_hosts: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for o in recorded {
        if let Some((origin, host)) = origin_of(o) {
            if host_in_site(&host, domain) {
                out.insert(origin);
            }
        }
    }
    let mut hosts = vec![domain.to_string()];
    if domain.parse::<std::net::IpAddr>().is_err() {
        hosts.push(format!("www.{domain}"));
    }
    hosts.extend(
        cookie_hosts
            .into_iter()
            .map(|h| h.trim_start_matches('.').to_ascii_lowercase())
            .filter(|h| host_in_site(h, domain)),
    );
    for h in hosts {
        let h = if h.contains(':') { format!("[{h}]") } else { h };
        out.insert(format!("http://{h}"));
        out.insert(format!("https://{h}"));
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_every_command() {
        let cases: Vec<(&str, Command)> = vec![
            (
                r#"{"cmd":"open","url":"https://a.test/"}"#,
                Command::Open {
                    url: "https://a.test/".into(),
                },
            ),
            (r#"{"cmd":"back"}"#, Command::Back),
            (r#"{"cmd":"forward"}"#, Command::Forward),
            (r#"{"cmd":"reload"}"#, Command::Reload { hard: false }),
            (r#"{"cmd":"reload","hard":true}"#, Command::Reload { hard: true }),
            (r#"{"cmd":"stop"}"#, Command::Stop),
            (
                r#"{"cmd":"find","id":1,"query":"needle","dir":"next"}"#,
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
            ),
            (
                r#"{"cmd":"find","id":2,"query":"Needle","dir":"next","match_case":true}"#,
                Command::Find {
                    id: 2,
                    query: "Needle".into(),
                    dir: FindDir::Next,
                    match_case: true,
                    screen_top: false,
                    regex: false,
                    flags: String::new(),
                    preview: false,
                },
            ),
            (
                r#"{"cmd":"find","query":"n","dir":"prev"}"#,
                Command::Find {
                    id: 0,
                    query: "n".into(),
                    dir: FindDir::Prev,
                    match_case: false,
                    screen_top: false,
                    regex: false,
                    flags: String::new(),
                    preview: false,
                },
            ),
            (
                r#"{"cmd":"find","id":3,"query":"x","dir":"next","screen_top":true}"#,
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
            ),
            (
                r#"{"cmd":"find","id":4,"query":"foo\\d+","dir":"next","screen_top":true,"regex":true,"flags":"i"}"#,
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
            ),
            (
                r#"{"cmd":"find","id":5,"query":"foo","dir":"next","screen_top":true,"preview":true}"#,
                Command::Find {
                    id: 5,
                    query: "foo".into(),
                    dir: FindDir::Next,
                    match_case: false,
                    screen_top: true,
                    regex: false,
                    flags: String::new(),
                    preview: true,
                },
            ),
            (r#"{"cmd":"find-clear"}"#, Command::FindClear),
            (r#"{"cmd":"find-cancel"}"#, Command::FindCancel),
            // C-AUTOFOCUS.
            (r#"{"cmd":"blur-field"}"#, Command::BlurField),
            (
                r#"{"cmd":"focus-field","which":"last"}"#,
                Command::FocusField { which: FieldWhich::Last },
            ),
            (
                r#"{"cmd":"focus-field","which":"first"}"#,
                Command::FocusField { which: FieldWhich::First },
            ),
            // C-YANK.
            (r#"{"cmd":"selection","req":7}"#, Command::Selection { req: 7 }),
            (r#"{"cmd":"zoom","factor":1.5}"#, Command::Zoom { factor: 1.5 }),
            (r#"{"cmd":"caret","on":true}"#, Command::Caret { on: true }),
            (r#"{"cmd":"caret","on":false}"#, Command::Caret { on: false }),
            // C-FOCUSEXISTING-POPUP.
            (r#"{"cmd":"set-focus-existing","on":true}"#, Command::SetFocusExisting { on: true }),
            (
                r#"{"cmd":"set-focus-existing","on":false}"#,
                Command::SetFocusExisting { on: false },
            ),
            (r#"{"cmd":"quit"}"#, Command::Quit),
            (r#"{"cmd":"close-all"}"#, Command::CloseAll),
        ];
        for (line, want) in cases {
            assert_eq!(parse_command(line).unwrap(), want, "{line}");
            // Encoding and parsing again gives the same command.
            let again = serde_json::to_string(&want).unwrap();
            assert_eq!(parse_command(&again).unwrap(), want, "{again}");
        }
    }

    #[test]
    fn several_pages_commands() {
        let cases: Vec<(&str, Command, Option<TabId>)> = vec![
            (
                r#"{"cmd":"new-tab","req":3,"url":"example.com"}"#,
                Command::NewTab {
                    req: 3,
                    url: Some("example.com".into()),
                },
                None,
            ),
            (r#"{"cmd":"new-tab","req":4}"#, Command::NewTab { req: 4, url: None }, None),
            (r#"{"cmd":"show-tab","tab":4}"#, Command::ShowTab { tab: 4 }, Some(4)),
            (r#"{"cmd":"close-tab","tab":5}"#, Command::CloseTab { tab: 5 }, Some(5)),
            // C-FLOATPAGE.
            (
                r#"{"cmd":"set-visible","tab":3,"visible":true}"#,
                Command::SetVisible { tab: 3, visible: true },
                Some(3),
            ),
            (
                r#"{"cmd":"set-visible","tab":3,"visible":false}"#,
                Command::SetVisible { tab: 3, visible: false },
                Some(3),
            ),
            // C-POPUPS.
            (
                r#"{"cmd":"popup-open","tab":3,"popup":2}"#,
                Command::PopupOpen { tab: 3, popup: 2 },
                Some(3),
            ),
            // Every page command takes an optional tab; without it, the shown page.
            (r#"{"cmd":"reload","tab":7}"#, Command::Reload { hard: false }, Some(7)),
            (
                r#"{"cmd":"open","url":"a.test","tab":2}"#,
                Command::Open { url: "a.test".into() },
                Some(2),
            ),
            (r#"{"cmd":"find-clear","tab":2}"#, Command::FindClear, Some(2)),
            (r#"{"cmd":"find-cancel","tab":2}"#, Command::FindCancel, Some(2)),
            (r#"{"cmd":"blur-field","tab":3}"#, Command::BlurField, Some(3)),
            (r#"{"cmd":"selection","tab":4,"req":7}"#, Command::Selection { req: 7 }, Some(4)),
            (r#"{"cmd":"back"}"#, Command::Back, None),
        ];
        for (line, want, tab) in cases {
            assert_eq!(parse_command_tab(line).unwrap(), (want.clone(), tab), "{line}");
            let again = serde_json::to_string(&want).unwrap();
            assert_eq!(parse_command(&again).unwrap(), want, "{again}");
        }
    }

    #[test]
    fn tolerates_whitespace_and_unknown_fields() {
        assert_eq!(parse_command("  {\"cmd\":\"quit\",\"x\":1}\n").unwrap(), Command::Quit);
        assert_eq!(parse_command("{\"cmd\":\"close-all\",\"x\":1}").unwrap(), Command::CloseAll);
    }

    #[test]
    fn rejects_bad_commands() {
        for bad in [
            "",
            "open https://a.test/",
            r#"{"cmd":"fly"}"#,
            r#"{"cmd":"open"}"#,
            r#"{"cmd":"new-tab"}"#,
            r#"{"cmd":"close-tab"}"#,
            r#"{"cmd":"show-tab","tab":"x"}"#,
            r#"{"cmd":"set-visible","tab":3}"#,
            r#"{"cmd":"set-visible","visible":true}"#,
            r#"{"cmd":"set-visible","tab":3,"visible":"yes"}"#,
            r#"{"cmd":"back","tab":-99999999999}"#,
            r#"{"cmd":"back","tab":"1"}"#,
            r#"{"cmd":"find","query":"x","dir":"up"}"#,
            r#"{"cmd":"zoom","factor":"big"}"#,
            r#"{"cmd":"caret"}"#,
            r#"{"cmd":"caret","on":"yes"}"#,
            r#"{"cmd":"set-focus-existing"}"#,
            r#"{"cmd":"set-focus-existing","on":1}"#,
            r#"{"cmd":"selection"}"#,
            r#"{"cmd":"selection","req":"7"}"#,
            r#"{"url":"x"}"#,
        ] {
            assert!(parse_command(bad).is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn encodes_every_event() {
        let cases: Vec<(Event, &str)> = vec![
            (
                Event::Hello {
                    protocol: 1,
                    engine: "cef".into(),
                },
                r#"{"event":"hello","protocol":1,"engine":"cef"}"#,
            ),
            (
                Event::TabCreated {
                    tab: 1,
                    req: None,
                    opener: None,
                    cause: None,
                },
                r#"{"event":"tab-created","tab":1}"#,
            ),
            (
                Event::TabCreated {
                    tab: 6,
                    req: None,
                    opener: Some(1),
                    cause: Some(Cause::Popup),
                },
                r#"{"event":"tab-created","tab":6,"opener":1,"cause":"popup"}"#,
            ),
            (
                Event::TabCreated {
                    tab: 7,
                    req: None,
                    opener: Some(1),
                    cause: Some(Cause::PopupFresh),
                },
                r#"{"event":"tab-created","tab":7,"opener":1,"cause":"popup-fresh"}"#,
            ),
            (
                Event::PopupBlocked {
                    tab: 1,
                    popup: 3,
                    url: "https://idp.test/auth".into(),
                    name: "login".into(),
                    frame: FrameKind::Sub,
                    features: "popup,width=400".into(),
                },
                r#"{"event":"popup-blocked","tab":1,"popup":3,"url":"https://idp.test/auth","name":"login","frame":"sub","features":"popup,width=400"}"#,
            ),
            (
                Event::TabCreated {
                    tab: 5,
                    req: Some(3),
                    opener: None,
                    cause: None,
                },
                r#"{"event":"tab-created","tab":5,"req":3}"#,
            ),
            (
                Event::OpenLink {
                    tab: 2,
                    url: "https://a.test/x".into(),
                },
                r#"{"event":"open-link","tab":2,"url":"https://a.test/x"}"#,
            ),
            (
                Event::BlankLink {
                    tab: 2,
                    url: "https://a.test/x#y".into(),
                },
                r#"{"event":"blank-link","tab":2,"url":"https://a.test/x#y"}"#,
            ),
            (Event::TabClosed { tab: 3 }, r#"{"event":"tab-closed","tab":3}"#),
            (
                Event::Url {
                    tab: 1,
                    url: "https://a.test/\"q\"".into(),
                    original: None,
                },
                r#"{"event":"url","tab":1,"url":"https://a.test/\"q\""}"#,
            ),
            (
                Event::Url {
                    tab: 1,
                    url: "https://a.test/pull/1".into(),
                    original: Some("https://a.test/issues/1".into()),
                },
                r#"{"event":"url","tab":1,"url":"https://a.test/pull/1","original":"https://a.test/issues/1"}"#,
            ),
            (
                Event::Title {
                    tab: 1,
                    title: "A\nB ü".into(),
                },
                r#"{"event":"title","tab":1,"title":"A\nB ü"}"#,
            ),
            (
                Event::Load {
                    tab: 1,
                    phase: LoadPhase::Start,
                    status: 0,
                    kind: LoadKind::New,
                    error: None,
                },
                r#"{"event":"load","tab":1,"phase":"start","status":0,"kind":"new"}"#,
            ),
            (
                Event::Load {
                    tab: 2,
                    phase: LoadPhase::End,
                    status: 404,
                    kind: LoadKind::SameDocument,
                    error: Some("ERR_ABORTED".into()),
                },
                r#"{"event":"load","tab":2,"phase":"end","status":404,"kind":"same-document","error":"ERR_ABORTED"}"#,
            ),
            (
                Event::EditableFocused { tab: 1, focused: true },
                r#"{"event":"editable-focused","tab":1,"focused":true}"#,
            ),
            (
                Event::Audible { tab: 1, audible: true },
                r#"{"event":"audible","tab":1,"audible":true}"#,
            ),
            (
                Event::FieldResult {
                    tab: 2,
                    op: FieldOp::First,
                    ok: false,
                },
                r#"{"event":"field-result","tab":2,"op":"first","ok":false}"#,
            ),
            (
                Event::Selection {
                    tab: 4,
                    req: 7,
                    text: "hello\nw\u{f6}rld \"q\"".into(),
                    fallback: false,
                },
                r#"{"event":"selection","tab":4,"req":7,"text":"hello\nwörld \"q\""}"#,
            ),
            (
                Event::Selection {
                    tab: 4,
                    req: 8,
                    text: String::new(),
                    fallback: true,
                },
                r#"{"event":"selection","tab":4,"req":8,"text":"","fallback":true}"#,
            ),
            (
                Event::FindResult {
                    tab: 1,
                    id: 5,
                    index: 2,
                    count: 3,
                    wrapped: false,
                    error: None,
                },
                r#"{"event":"find-result","tab":1,"id":5,"index":2,"count":3}"#,
            ),
            (
                Event::FindResult {
                    tab: 1,
                    id: 6,
                    index: 1,
                    count: 3,
                    wrapped: true,
                    error: None,
                },
                r#"{"event":"find-result","tab":1,"id":6,"index":1,"count":3,"wrapped":true}"#,
            ),
            (
                Event::FindResult {
                    tab: 1,
                    id: 7,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: Some("regex: bad".into()),
                },
                r#"{"event":"find-result","tab":1,"id":7,"index":0,"count":0,"error":"regex: bad"}"#,
            ),
            (
                Event::Crashed {
                    tab: 1,
                    reason: "crashed".into(),
                },
                r#"{"event":"crashed","tab":1,"reason":"crashed"}"#,
            ),
            (
                Event::LoadError {
                    tab: 1,
                    code: -105,
                    name: "ERR_NAME_NOT_RESOLVED".into(),
                    text: "net::ERR_NAME_NOT_RESOLVED".into(),
                },
                r#"{"event":"load-error","tab":1,"code":-105,"name":"ERR_NAME_NOT_RESOLVED","text":"net::ERR_NAME_NOT_RESOLVED"}"#,
            ),
            (Event::Error { message: "bad".into() }, r#"{"event":"error","message":"bad"}"#),
        ];
        for (ev, want) in cases {
            let line = encode_event(&ev);
            assert_eq!(line, want);
            assert!(!line.contains('\n'), "one line per event");
            let back: Event = serde_json::from_str(&line).unwrap();
            assert_eq!(back, ev);
        }
    }

    #[test]
    fn event_text_form() {
        let ev = Event::Load {
            tab: 3,
            phase: LoadPhase::End,
            status: 200,
            kind: LoadKind::Traverse,
            error: None,
        };
        assert_eq!(event_text(&ev), "load 3 end 200 traverse");
        let ev = Event::Load {
            tab: 3,
            phase: LoadPhase::End,
            status: 0,
            kind: LoadKind::New,
            error: Some("ERR_ABORTED".into()),
        };
        assert_eq!(event_text(&ev), "load 3 end 0 new (ERR_ABORTED)");
        let tc = |req, opener, cause| Event::TabCreated {
            tab: 4,
            req,
            opener,
            cause,
        };
        assert_eq!(event_text(&tc(None, None, None)), "tab-created 4");
        assert_eq!(event_text(&tc(Some(2), None, None)), "tab-created 4 (req 2)");
        assert_eq!(
            event_text(&tc(None, Some(1), Some(Cause::PopupOpen))),
            "tab-created 4 (popup-open from 1)"
        );
        assert_eq!(
            event_text(&Event::FindResult {
                tab: 1,
                id: 4,
                index: 1,
                count: 3,
                wrapped: false,
                error: None,
            }),
            "find-result 1 4 1 3"
        );
        assert_eq!(
            event_text(&Event::FindResult {
                tab: 1,
                id: 4,
                index: 0,
                count: 0,
                wrapped: false,
                error: Some("regex: bad".into()),
            }),
            "find-result 1 4 0 0 (regex: bad)"
        );
        assert_eq!(
            event_text(&Event::FieldResult {
                tab: 2,
                op: FieldOp::Last,
                ok: true
            }),
            "field-result 2 last true"
        );
        // C-YANK: the length in characters, never the text.
        let sel = event_text(&Event::Selection {
            tab: 4,
            req: 7,
            text: "hunter2\nw\u{f6}rld".into(),
            fallback: false,
        });
        assert_eq!(sel, "selection 4 7 13 chars");
        assert!(!sel.contains("hunter2"));
        assert_eq!(
            event_text(&Event::Selection {
                tab: 4,
                req: 8,
                text: String::new(),
                fallback: true,
            }),
            "selection 4 8 0 chars fallback"
        );
        assert_eq!(
            event_text(&Event::BlankLink {
                tab: 2,
                url: "https://a.test/x".into()
            }),
            "blank-link 2 https://a.test/x"
        );
    }

    #[test]
    fn field_ops_by_name() {
        for op in [FieldOp::Blur, FieldOp::Last, FieldOp::First] {
            assert_eq!(FieldOp::from_name(op.name()), Some(op));
            assert_eq!(serde_json::to_string(&op).unwrap(), format!("\"{}\"", op.name()));
        }
        assert_eq!(FieldOp::from_name("focus"), None);
        assert_eq!(FieldOp::from(FieldWhich::First), FieldOp::First);
    }

    #[test]
    fn transition_kinds() {
        assert_eq!(kind_from_transition(0), LoadKind::New); // TT_LINK
        assert_eq!(kind_from_transition(1 | 0x0200_0000 | 0x0800_0000), LoadKind::New); // explicit, direct load, from API
        assert_eq!(kind_from_transition(7), LoadKind::New); // form submit
        assert_eq!(kind_from_transition(8), LoadKind::Reload);
        assert_eq!(kind_from_transition(8 | 0x0800_0000), LoadKind::Reload);
        assert_eq!(kind_from_transition(0x0100_0000), LoadKind::Traverse);
        assert_eq!(kind_from_transition(1 | 0x0100_0000 | 0x0800_0000), LoadKind::Traverse);
    }

    #[test]
    fn zoom_levels() {
        assert!((zoom_level(1.0).unwrap()).abs() < 1e-12);
        assert!((zoom_level(1.2).unwrap() - 1.0).abs() < 1e-12);
        assert!((zoom_level(1.44).unwrap() - 2.0).abs() < 1e-9);
        assert!(zoom_level(0.5).unwrap() < 0.0);
        for bad in [0.0, -1.0, 0.1, 6.0, f64::NAN, f64::INFINITY] {
            assert!(zoom_level(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_url(""), "about:blank");
        assert_eq!(normalize_url(" example.com "), "https://example.com");
        assert_eq!(normalize_url("http://a.test/x"), "http://a.test/x");
        assert_eq!(normalize_url("about:blank"), "about:blank");
        assert_eq!(normalize_url("chrome://version"), "chrome://version");
    }

    #[test]
    fn argv_rewrites_host_options_only() {
        let argv = s(&[
            "web-host-cef",
            "--proxy",
            "127.0.0.1:8080",
            "--control",
            "/s/c.sock",
            "--ozone-platform=wayland",
            "--url=https://a.test/",
        ]);
        let n = normalize_argv(&argv).unwrap();
        assert_eq!(
            n,
            s(&[
                "web-host-cef",
                "--proxy=127.0.0.1:8080",
                "--control=/s/c.sock",
                "--ozone-platform=wayland",
                "--url=https://a.test/"
            ])
        );
        let o = host_options(&n).unwrap();
        assert_eq!(o.proxy.as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(o.control.as_deref(), Some("/s/c.sock"));
        assert_eq!(o.url.as_deref(), Some("https://a.test/"));
        assert_eq!(o.profile, None);
    }

    #[test]
    fn notify_sites_option() {
        assert_eq!(
            host_options(&s(&["h", "--profile=/p"])).unwrap().notify_sites,
            None,
            "default: every site"
        );
        let n = normalize_argv(&s(&["h", "--notify-sites", "Chat.Example.com,b.test"])).unwrap();
        assert_eq!(n, s(&["h", "--notify-sites=Chat.Example.com,b.test"]));
        let o = host_options(&n).unwrap();
        assert_eq!(o.notify_sites, Some(s(&["chat.example.com", "b.test"])));
        let o = host_options(&s(&["h", "--notify-sites="])).unwrap();
        assert_eq!(o.notify_sites, Some(vec![]), "empty: no site");
    }

    #[test]
    fn notify_event_encoding() {
        let ev = Event::Notify {
            tab: 2,
            title: "New message".into(),
            body: "hi".into(),
            tag: "m1".into(),
            origin: "https://chat.example.com".into(),
        };
        assert_eq!(
            encode_event(&ev),
            r#"{"event":"notify","tab":2,"title":"New message","body":"hi","tag":"m1","origin":"https://chat.example.com"}"#
        );
        assert_eq!(event_text(&ev), "notify 2 New message hi");
    }

    #[test]
    fn third_party_cookies_blocked_unless_flag() {
        let o = host_options(&s(&["h", "--profile=/p"])).unwrap();
        assert!(!o.allow_third_party_cookies);
        assert_eq!(cookie_controls_mode(o.allow_third_party_cookies), 1);
        let o = host_options(&s(&["h", "--profile=/p", "--allow-third-party-cookies"])).unwrap();
        assert!(o.allow_third_party_cookies);
        assert_eq!(cookie_controls_mode(true), 2);
    }

    #[test]
    fn quiet_switches_merge_features() {
        let q = quiet_switches("", false);
        assert!(q.contains(&("disable-sync", String::new())));
        assert!(q.contains(&("component-updater", COMPONENT_UPDATER_SINK.to_string())));
        let f = &q.iter().find(|(n, _)| *n == "disable-features").unwrap().1;
        assert_eq!(f.split(',').collect::<Vec<_>>(), QUIET_FEATURES);
        // The caller's own list is kept, nothing is listed twice, their component-updater wins.
        let q = quiet_switches("Foo,AimEnabled", true);
        let f = &q.iter().find(|(n, _)| *n == "disable-features").unwrap().1;
        assert!(f.starts_with("Foo,AimEnabled,"));
        assert_eq!(f.matches("AimEnabled").count(), 1);
        assert!(!q.iter().any(|(n, _)| *n == "component-updater"));
    }

    #[test]
    fn background_traffic_flag() {
        assert!(!host_options(&s(&["h", "--profile=/p"])).unwrap().allow_background_traffic);
        assert!(
            host_options(&s(&["h", "--profile=/p", "--allow-background-traffic"]))
                .unwrap()
                .allow_background_traffic
        );
    }

    #[test]
    fn no_proxy_is_fine() {
        let o = host_options(&s(&["web-host-cef", "--profile=/p"])).unwrap();
        assert_eq!(o.proxy, None);
        assert_eq!(o.control, None);
        assert_eq!(o.profile.as_deref(), Some("/p"));
    }

    #[test]
    fn argv_errors() {
        assert!(normalize_argv(&s(&["h", "--proxy"])).is_err());
        assert!(normalize_argv(&s(&["h", "--proxy", "--url=x"])).is_err());
        assert!(normalize_argv(&s(&["h", "https://a.test/"])).is_err());
        assert!(host_options(&s(&["h", "--proxy="])).is_err());
    }

    #[test]
    fn proxies() {
        assert_eq!(check_proxy("127.0.0.1:3128").unwrap(), "127.0.0.1:3128");
        assert_eq!(check_proxy("http://proxy.test:8080/").unwrap(), "proxy.test:8080");
        assert_eq!(check_proxy("[::1]:3128").unwrap(), "[::1]:3128");
        for bad in ["proxy.test", ":80", "a:0", "a:99999", "socks5://a:1080", "a:1;b:2", "a:1,b:2"] {
            assert!(check_proxy(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn forget_site_command_and_event() {
        assert_eq!(
            parse_command(r#"{"cmd":"forget-site","site":"https://mail.example.com/x"}"#).unwrap(),
            Command::ForgetSite {
                site: "https://mail.example.com/x".into()
            }
        );
        assert!(parse_command(r#"{"cmd":"forget-site"}"#).is_err());
        let ok = Event::Forgot {
            site: "example.com".into(),
            domain: "example.com".into(),
            result: ForgetResult::Ok,
            failed: vec![],
            cookies: 2,
            origins: vec!["http://example.com".into(), "https://example.com".into()],
        };
        let line = encode_event(&ok);
        assert_eq!(
            line,
            r#"{"event":"forgot","site":"example.com","domain":"example.com","result":"ok","cookies":2,"origins":["http://example.com","https://example.com"]}"#
        );
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), ok);
        assert_eq!(event_text(&ok), "forgot example.com ok");
        let partial = Event::Forgot {
            site: "https://a.test/".into(),
            domain: "a.test".into(),
            result: ForgetResult::Partial,
            failed: vec!["storage https://a.test (timeout)".into(), "http-cache".into()],
            cookies: 0,
            origins: vec![],
        };
        let line = encode_event(&partial);
        assert!(
            line.contains(r#""result":"partial","failed":["storage https://a.test (timeout)","http-cache"]"#),
            "{line}"
        );
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), partial);
        assert_eq!(
            event_text(&partial),
            "forgot https://a.test/ partial storage https://a.test (timeout),http-cache"
        );
    }

    #[test]
    fn forget_domains() {
        for (arg, want) in [
            ("example.com", "example.com"),
            ("https://mail.example.co.uk/x?y#z", "example.co.uk"),
            ("HTTP://User@Sub.Example.COM:8080/", "example.com"),
            ("sub.site-a.test", "site-a.test"),
            ("site-a.test.", "site-a.test"),
            ("me.github.io", "me.github.io"),
            ("x.me.github.io/a", "me.github.io"),
            ("127.0.0.1:8000", "127.0.0.1"),
            ("http://[::1]:80/", "::1"),
            ("localhost", "localhost"),
        ] {
            assert_eq!(forget_domain(arg).as_deref(), Ok(want), "{arg}");
        }
        for bad in [
            "",
            "com",
            "co.uk",
            "github.io",
            "ftp://example.com",
            "file:///etc",
            "exa mple.com",
            ".com",
            "a..b",
            "https:///x",
        ] {
            assert!(forget_domain(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn hosts_in_site() {
        assert!(host_in_site("example.com", "example.com"));
        assert!(host_in_site(".example.com", "example.com"));
        assert!(host_in_site("a.b.EXAMPLE.com", "example.com"));
        assert!(!host_in_site("badexample.com", "example.com"));
        assert!(!host_in_site("example.com.evil.test", "example.com"));
        assert!(!host_in_site("com", "example.com"));
    }

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://a.test/x"), Some(("https://a.test".into(), "a.test".into())));
        assert_eq!(origin_of("https://a.test:443/x"), Some(("https://a.test".into(), "a.test".into())));
        assert_eq!(
            origin_of("http://A.test:8080/#f"),
            Some(("http://a.test:8080".into(), "a.test".into()))
        );
        assert_eq!(origin_of("http://[::1]:80/"), Some(("http://[::1]".into(), "::1".into())));
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("data:text/html,x"), None);
        assert_eq!(origin_of("chrome://version"), None);

        let rec: Vec<String> = [
            "https://sub.site-a.test",
            "http://site-a.test:8080",
            "https://site-b.test",
            "https://xsite-a.test",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let cookies: Vec<String> = [".login.site-a.test", "site-b.test"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            forget_origins("site-a.test", &rec, &cookies),
            vec![
                "http://login.site-a.test",
                "http://site-a.test",
                "http://site-a.test:8080",
                "http://www.site-a.test",
                "https://login.site-a.test",
                "https://site-a.test",
                "https://sub.site-a.test",
                "https://www.site-a.test",
            ]
        );
        assert_eq!(forget_origins("127.0.0.1", &[], &[]), vec!["http://127.0.0.1", "https://127.0.0.1"]);
    }

    #[test]
    fn forget_options() {
        let n = normalize_argv(&s(&["h", "--profile", "/p", "--forget-site", "a.test", "--no-window"])).unwrap();
        assert_eq!(n, s(&["h", "--profile=/p", "--forget-site=a.test", "--no-window"]));
        let o = host_options(&n).unwrap();
        assert_eq!(o.forget_site.as_deref(), Some("a.test"));
        assert!(o.no_window);
        assert!(host_options(&s(&["h", "--no-window"])).is_err());
        assert!(host_options(&s(&["h", "--forget-site=com"])).is_err());
        assert!(normalize_argv(&s(&["h", "--forget-site"])).is_err());
        assert!(!host_options(&s(&["h", "--forget-site=a.test"])).unwrap().no_window);
    }

    #[test]
    fn file_dialog_event_and_result_command() {
        let ev = Event::FileDialog {
            tab: 2,
            id: 7,
            mode: DialogMode::OpenMultiple,
            title: "".into(),
            default: "/home/u".into(),
            accept: accept_list(&s(&["image/*", ".pdf", " "]), &s(&[".png;.jpg"]), &s(&["Image Files"])),
        };
        assert_eq!(
            encode_event(&ev),
            r#"{"event":"file-dialog","tab":2,"id":7,"mode":"open-multiple","title":"","default":"/home/u","accept":[{"filter":"image/*","extensions":".png;.jpg","description":"Image Files"},{"filter":".pdf"}]}"#
        );
        assert_eq!(event_text(&ev), "file-dialog 2 7 open-multiple  /home/u");
        assert_eq!(
            parse_command(r#"{"cmd":"file-dialog-result","id":7,"paths":["/a b/c.txt","/d"]}"#).unwrap(),
            Command::FileDialogResult {
                id: 7,
                paths: vec!["/a b/c.txt".into(), "/d".into()]
            }
        );
        // No paths: cancelled.
        assert_eq!(
            parse_command(r#"{"cmd":"file-dialog-result","id":8}"#).unwrap(),
            Command::FileDialogResult { id: 8, paths: vec![] }
        );
        assert!(parse_command(r#"{"cmd":"file-dialog-result"}"#).is_err());
    }

    #[test]
    fn field_edit_commands_and_events() {
        let cases: Vec<(&str, Command, Option<TabId>)> = vec![
            (
                r#"{"cmd":"field-read","tab":1,"id":1,"max_bytes":4194304}"#,
                Command::FieldRead { id: 1, max_bytes: 4194304 },
                Some(1),
            ),
            (
                r#"{"cmd":"field-write","tab":1,"id":2,"text":"a\nb"}"#,
                Command::FieldWrite {
                    id: 2,
                    text: "a\nb".into(),
                },
                Some(1),
            ),
            (r#"{"cmd":"field-cancel","tab":3,"id":4}"#, Command::FieldCancel { id: 4 }, Some(3)),
        ];
        for (line, want, tab) in cases {
            assert_eq!(parse_command_tab(line).unwrap(), (want.clone(), tab), "{line}");
            let again = serde_json::to_string(&want).unwrap();
            assert_eq!(parse_command(&again).unwrap(), want, "{again}");
        }
        for bad in [
            r#"{"cmd":"field-read","id":1}"#,
            r#"{"cmd":"field-write","id":1}"#,
            r#"{"cmd":"field-cancel"}"#,
            r#"{"cmd":"field-write","id":"1","text":"x"}"#,
        ] {
            assert!(parse_command(bad).is_err(), "{bad:?} parsed");
        }
        let ok = Event::FieldReadResult {
            tab: 1,
            id: 1,
            ok: true,
            kind: Some("textarea".into()),
            text: Some("hunter2 w\u{f6}rld".into()),
            reason: None,
        };
        assert_eq!(
            encode_event(&ok),
            r#"{"event":"field-read-result","tab":1,"id":1,"ok":true,"kind":"textarea","text":"hunter2 wörld"}"#
        );
        let failed = Event::FieldReadResult {
            tab: 1,
            id: 1,
            ok: false,
            kind: None,
            text: None,
            reason: Some("password".into()),
        };
        assert_eq!(
            encode_event(&failed),
            r#"{"event":"field-read-result","tab":1,"id":1,"ok":false,"reason":"password"}"#
        );
        let w = Event::FieldWriteResult {
            tab: 1,
            id: 1,
            ok: false,
            reason: Some("disconnected".into()),
        };
        assert_eq!(
            encode_event(&w),
            r#"{"event":"field-write-result","tab":1,"id":1,"ok":false,"reason":"disconnected"}"#
        );
        let w_ok = Event::FieldWriteResult {
            tab: 1,
            id: 1,
            ok: true,
            reason: None,
        };
        assert_eq!(encode_event(&w_ok), r#"{"event":"field-write-result","tab":1,"id":1,"ok":true}"#);
        for ev in [&ok, &failed, &w, &w_ok] {
            let back: Event = serde_json::from_str(&encode_event(ev)).unwrap();
            assert_eq!(&back, ev);
        }
    }

    #[test]
    fn field_edit_logs_never_hold_the_text() {
        let ok = Event::FieldReadResult {
            tab: 1,
            id: 1,
            ok: true,
            kind: Some("input".into()),
            text: Some("hunter2 w\u{f6}rld".into()),
            reason: None,
        };
        let t = event_text(&ok);
        assert_eq!(t, "field-read-result 1 1 ok input 13 chars");
        assert!(!t.contains("hunter2"));
        let failed = Event::FieldReadResult {
            tab: 1,
            id: 2,
            ok: false,
            kind: None,
            text: None,
            reason: Some("password".into()),
        };
        assert_eq!(event_text(&failed), "field-read-result 1 2 failed password");
        let w = Event::FieldWriteResult {
            tab: 1,
            id: 3,
            ok: false,
            reason: Some("gone".into()),
        };
        assert_eq!(event_text(&w), "field-write-result 1 3 failed gone");
        // The command log: field-write's text never, every other line as received.
        let line = r#"{"cmd":"field-write","tab":1,"id":1,"text":"hunter2\nsecret"}"#;
        let t = command_log_text(line);
        assert_eq!(t, "field-write 1 1 14 chars");
        assert!(!t.contains("hunter2"));
        assert_eq!(
            command_log_text(r#"{"cmd":"field-write","id":5,"text":"x"}"#),
            "field-write - 5 1 chars"
        );
        let broken = r#"{"cmd":"field-write","tab":1,"id":1,"text":"hunter2"#;
        assert!(!command_log_text(broken).contains("hunter2"));
        let other = r#"{"cmd":"field-read","tab":1,"id":1,"max_bytes":10}"#;
        assert_eq!(command_log_text(other), other);
    }

    #[test]
    fn search_text_command_and_result() {
        let line = r#"{"cmd":"search-text","req":7,"query":"deploy","mode":"literal","max_per_tab":1,"snippet_len":120}"#;
        let want = Command::SearchText {
            req: 7,
            query: "deploy".into(),
            mode: SearchMode::Literal,
            max_per_tab: 1,
            snippet_len: 120,
        };
        assert_eq!(parse_command_tab(line).unwrap(), (want.clone(), None));
        // Defaults: literal, 1 per page, 120 characters; one page with `tab`.
        assert_eq!(
            parse_command_tab(r#"{"cmd":"search-text","tab":4,"req":7,"query":"deploy"}"#).unwrap(),
            (want.clone(), Some(4))
        );
        let fuzzy = r#"{"cmd":"search-text","req":8,"query":"dply","mode":"fuzzy","max_per_tab":20,"snippet_len":80}"#;
        assert_eq!(
            parse_command(fuzzy).unwrap(),
            Command::SearchText {
                req: 8,
                query: "dply".into(),
                mode: SearchMode::Fuzzy,
                max_per_tab: 20,
                snippet_len: 80,
            }
        );
        assert!(matches!(
            parse_command(r#"{"cmd":"search-text","req":1,"query":"x","mode":"case"}"#).unwrap(),
            Command::SearchText {
                mode: SearchMode::Case,
                ..
            }
        ));
        for bad in [
            r#"{"cmd":"search-text","req":1}"#,
            r#"{"cmd":"search-text","query":"x"}"#,
            r#"{"cmd":"search-text","req":1,"query":"x","mode":"regex"}"#,
            r#"{"cmd":"search-text","req":1,"query":"x","max_per_tab":-1}"#,
        ] {
            assert!(parse_command(bad).is_err(), "{bad:?} parsed");
        }
        let again = serde_json::to_string(&want).unwrap();
        assert_eq!(parse_command(&again).unwrap(), want);

        let found = Event::SearchResult {
            tab: 4,
            req: 7,
            matches: vec![SearchMatch {
                snippet: "run the deploy".into(),
                score: 42,
            }],
            total: 3,
            skipped: None,
        };
        assert_eq!(
            encode_event(&found),
            r#"{"event":"search-result","tab":4,"req":7,"matches":[{"snippet":"run the deploy","score":42}],"total":3}"#
        );
        let skipped = Event::SearchResult {
            tab: 5,
            req: 7,
            matches: vec![],
            total: 0,
            skipped: Some("crashed".into()),
        };
        assert_eq!(
            encode_event(&skipped),
            r#"{"event":"search-result","tab":5,"req":7,"matches":[],"total":0,"skipped":"crashed"}"#
        );
        for ev in [&found, &skipped] {
            let back: Event = serde_json::from_str(&encode_event(ev)).unwrap();
            assert_eq!(&back, ev);
        }
    }

    #[test]
    fn search_logs_never_hold_the_query_or_a_snippet() {
        let found = Event::SearchResult {
            tab: 4,
            req: 7,
            matches: vec![
                SearchMatch {
                    snippet: "hunter2 deploy".into(),
                    score: 0,
                },
                SearchMatch {
                    snippet: "secret deploy".into(),
                    score: 0,
                },
            ],
            total: 9,
            skipped: None,
        };
        let t = event_text(&found);
        assert_eq!(t, "search-result 4 7 2 matches");
        assert!(!t.contains("hunter2") && !t.contains("deploy"));
        let skipped = Event::SearchResult {
            tab: 5,
            req: 7,
            matches: vec![],
            total: 0,
            skipped: Some("crashed".into()),
        };
        assert_eq!(event_text(&skipped), "search-result 5 7 skipped crashed");
        let line = r#"{"cmd":"search-text","req":7,"query":"my secret words","mode":"fuzzy","max_per_tab":5,"snippet_len":120}"#;
        let t = command_log_text(line);
        assert_eq!(t, "search-text - 7 fuzzy max 5");
        assert!(!t.contains("secret"));
        let line = r#"{"cmd":"search-text","tab":3,"req":8,"query":"my secret words"}"#;
        assert_eq!(command_log_text(line), "search-text 3 8 literal max 1");
        let broken = r#"{"cmd":"search-text","req":7,"query":"my secret"#;
        assert!(!command_log_text(broken).contains("secret"));
    }

    #[test]
    fn context_menu_commands_and_event() {
        assert_eq!(
            parse_command_tab(r#"{"cmd":"context-menu","tab":2,"req":5}"#).unwrap(),
            (Command::ContextMenu { req: 5, x: None, y: None }, Some(2))
        );
        assert_eq!(
            parse_command_tab(r#"{"cmd":"context-menu","tab":2,"req":6,"x":120,"y":80}"#).unwrap(),
            (
                Command::ContextMenu {
                    req: 6,
                    x: Some(120),
                    y: Some(80)
                },
                Some(2)
            )
        );
        assert_eq!(
            parse_command(r#"{"cmd":"context-menu-pick","id":9,"item":113}"#).unwrap(),
            Command::ContextMenuPick { id: 9, item: 113 }
        );
        assert_eq!(
            parse_command(r#"{"cmd":"context-menu-cancel","id":9}"#).unwrap(),
            Command::ContextMenuCancel { id: 9 }
        );
        for bad in [
            r#"{"cmd":"context-menu"}"#,
            r#"{"cmd":"context-menu-pick","id":9}"#,
            r#"{"cmd":"context-menu-cancel"}"#,
        ] {
            assert!(parse_command(bad).is_err(), "{bad:?} parsed");
        }
        let ev = Event::ContextMenu {
            tab: 2,
            req: 5,
            id: 9,
            items: vec![
                ContextMenuItem {
                    id: 113,
                    label: "Copy".into(),
                    kind: ContextMenuItemKind::Command,
                    checked: false,
                },
                ContextMenuItem {
                    id: 50191,
                    label: "Search Google for \"hunter2\"".into(),
                    kind: ContextMenuItemKind::Command,
                    checked: false,
                },
                ContextMenuItem {
                    id: 50200,
                    label: "Spellcheck > Check spelling".into(),
                    kind: ContextMenuItemKind::Check,
                    checked: true,
                },
                ContextMenuItem {
                    id: 50201,
                    label: "Writing direction > Left to right".into(),
                    kind: ContextMenuItemKind::Check,
                    checked: false,
                },
                ContextMenuItem {
                    id: 50202,
                    label: "Spellcheck > English".into(),
                    kind: ContextMenuItemKind::Radio,
                    checked: true,
                },
                ContextMenuItem {
                    id: 50203,
                    label: "Spellcheck > French".into(),
                    kind: ContextMenuItemKind::Radio,
                    checked: false,
                },
            ],
        };
        assert_eq!(
            encode_event(&ev),
            concat!(
                r#"{"event":"context-menu","tab":2,"req":5,"id":9,"items":["#,
                r#"{"id":113,"label":"Copy"},"#,
                r#"{"id":50191,"label":"Search Google for \"hunter2\""},"#,
                r#"{"id":50200,"label":"Spellcheck > Check spelling","kind":"check","checked":true},"#,
                r#"{"id":50201,"label":"Writing direction > Left to right","kind":"check"},"#,
                r#"{"id":50202,"label":"Spellcheck > English","kind":"radio","checked":true},"#,
                r#"{"id":50203,"label":"Spellcheck > French","kind":"radio"}"#,
                r#"]}"#
            )
        );
        let back: Event = serde_json::from_str(&encode_event(&ev)).unwrap();
        assert_eq!(back, ev);
        let logged = event_text(&ev);
        assert_eq!(logged, "context-menu 2 5 id=9 6 items");
        assert!(!logged.contains("hunter2"));
    }

    #[test]
    fn query_targets_and_click_at_protocol() {
        assert_eq!(
            parse_command_tab(r#"{"cmd":"query-targets","tab":3,"req":1,"selector":"img, canvas"}"#).unwrap(),
            (
                Command::QueryTargets {
                    req: 1,
                    selector: "img, canvas".into(),
                    min_size: None,
                },
                Some(3)
            )
        );
        assert_eq!(
            parse_command(r#"{"cmd":"query-targets","req":2,"selector":"img.hero","min_size":24}"#).unwrap(),
            Command::QueryTargets {
                req: 2,
                selector: "img.hero".into(),
                min_size: Some(24),
            }
        );
        assert!(parse_command(r#"{"cmd":"query-targets","req":3}"#).is_err());
        assert_eq!(
            parse_command(r#"{"cmd":"click-at","x":100,"y":200}"#).unwrap(),
            Command::ClickAt {
                x: 100,
                y: 200,
                middle: false,
            }
        );
        assert_eq!(
            parse_command(r#"{"cmd":"click-at","x":10,"y":20,"middle":true}"#).unwrap(),
            Command::ClickAt {
                x: 10,
                y: 20,
                middle: true,
            }
        );
        let ev = Event::Targets {
            tab: 3,
            req: 1,
            viewport: Viewport { width: 1280, height: 720 },
            targets: vec![PageTarget {
                x: 10,
                y: 20,
                width: 200,
                height: 150,
                cx: 110,
                cy: 95,
                tag: "img".into(),
            }],
            error: None,
        };
        let encoded = encode_event(&ev);
        let back: Event = serde_json::from_str(&encoded).unwrap();
        assert_eq!(back, ev);
        assert_eq!(event_text(&ev), "targets 3 1 1 targets");
        let err_ev = Event::Targets {
            tab: 3,
            req: 2,
            viewport: Viewport::default(),
            targets: vec![],
            error: Some("bad selector".into()),
        };
        assert_eq!(event_text(&err_ev), "targets 3 2 0 targets (bad selector)");
    }

    #[test]
    fn download_command_and_events() {
        assert_eq!(
            parse_command(r#"{"cmd":"download-cancel","id":7}"#).unwrap(),
            Command::DownloadCancel { id: 7 }
        );
        assert!(parse_command(r#"{"cmd":"download-cancel"}"#).is_err());

        let start = Event::Download {
            id: 1,
            state: DownloadState::Start,
            url: "https://example.com/report.pdf".into(),
            path: "/home/u/Downloads/report.pdf".into(),
            received: 0,
            total: 1024,
            speed: 0,
            reason: None,
        };
        let encoded = encode_event(&start);
        assert_eq!(serde_json::from_str::<Event>(&encoded).unwrap(), start);
        assert_eq!(event_text(&start), "download #1 start /home/u/Downloads/report.pdf");

        let progress = Event::Download {
            id: 1,
            state: DownloadState::Progress,
            url: "https://example.com/report.pdf".into(),
            path: "/home/u/Downloads/report.pdf".into(),
            received: 512,
            total: 1024,
            speed: 256,
            reason: None,
        };
        assert_eq!(event_text(&progress), "download #1 progress 512/1024");

        let failed = Event::Download {
            id: 1,
            state: DownloadState::Interrupted,
            url: "https://example.com/report.pdf".into(),
            path: "/home/u/Downloads/report.pdf".into(),
            received: 512,
            total: 1024,
            speed: 0,
            reason: Some("NETWORK_FAILED".into()),
        };
        assert_eq!(
            event_text(&failed),
            "download #1 interrupted /home/u/Downloads/report.pdf (NETWORK_FAILED)"
        );
    }
}
