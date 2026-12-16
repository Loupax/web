//! C-PICK: the picker (KEYS.md "Picker", T58-T68; DECISIONS.md "A picker, bookmarks, buffers as tabs,
//! popups like Chrome").
//!
//! A list the shell draws over the page, just above the status bar (the page is not resized), opened
//! only by dedicated commands (`:historySearch` here; `:bookmarkSearch`, `:bufferList`, `:popupSearch`
//! in their modules). Its own mode, PICK (`VimMode::Pick`): the bar shows the filter being typed, the page gets no
//! keys, Ctrl-n/Down and Ctrl-p/Up move the selection, Enter runs the selected row's action and closes,
//! Esc closes.
//!
//! **Adding a source** (C-BOOKMARKS, C4, C-POPUPS): write a function that returns `Vec<Row>` in the
//! source's own order (that order breaks ties between equally good matches), give each row the texts
//! the filter is matched against (`fields`), and the action Enter runs (a `PickAction`; add a variant
//! and its arm in `Keys::run_pick_action` if none fits). Then open it from a command with
//! `Keys::open_picker(name, rows, filter, empty_message)`. Matching, ranking, keys, drawing and the
//! scale are shared by every source.
//!
//! Pure parts (matching, ranking, selection, geometry) are tested in `tests/c_pick_tests.rs`.
//! C-PICK-MIGRATE: the list is drawn by the floating windows (`float.rs`): `Keys::pick_float_sync` puts the
//! rows shown into a shell-owned text buffer in a window docked above the status bar, painted in the
//! picker's look (`float::Look::Picker`) with the status bar's `Painter` at the window's scale.

use std::path::Path;

use smithay::utils::{Logical, Physical, Point, Rectangle, Size};

use crate::config::{GHOST_FG, PICKER_HEADER_FG, PICKER_MAX_ROWS, PICKER_ROW_H, STATUS_BAR_MODE_FG};
use crate::float::{Line, Look, Span, WinOpts};
use crate::keys::{Effect, KeyInput, Keys, VimMode};
use crate::layout::Layout;
use crate::protocol::Command;

// ---------- rows and sources ----------

/// What Enter does with a row (T62). Later sources add variants (a buffer to show, a blocked popup
/// to open) and their arm in `Keys::run_pick_action`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickAction {
    /// Load this URL in the current page (history, bookmarks).
    Open(String),
    /// Show this buffer (C4, `:bufferList`).
    Buffer(u32),
    /// Open the current buffer's blocked popup with this number (C-POPUPS, `:popupSearch`).
    Popup(u32),
    /// Show the buffer of notification `id` (or reopen its page) and mark it read (C-NOTIFLIST).
    Notice(u64),
    /// C-FILEPICK (`filepick.rs`): a directory entry of a file chooser: Enter descends into a directory
    /// or chooses a file.
    FileEntry { path: String, dir: bool },
    /// C-FILEPICK: "choose this folder" (open-folder).
    FileHere(String),
    /// C-BARCOPY (`:messages`): copy this status-bar message, in full, to the clipboard.
    Message(String),
    /// C-CTXMENU (`:contextMenu`): run item `item` of the open context menu `id`.
    ContextMenu { id: u64, item: i32, label: String },
    /// C-DL (`:downloads`): open the containing folder of download `id` (Ctrl-d cancels or removes).
    Download(u32),
}

/// One row of a source: what is drawn (the label, then the dimmed detail), what the filter is
/// matched against (`fields`, the source's choice) and what Enter runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub fields: Vec<String>,
    pub action: PickAction,
}

/// `:historySearch`'s rows from the history file's text (STASH.md "History"): the `:go` ranking
/// (`completion::rank_pages`, C-HISTREAL: only URLs that have a line in the file, by their own
/// visits, ties newest first; no made-up site roots). Label: the newest non-empty title recorded for
/// exactly that URL; a page with no title shows its URL as the label. Detail: the URL.
/// Matched on the URL without `https://`/`http://`/`www.`, and the title.
pub fn history_rows(text: &str) -> Vec<Row> {
    history_pages(text)
        .into_iter()
        .map(|p| {
            let bare = p.url[p.skip..].to_string();
            let (label, detail) = if p.title.is_empty() {
                (p.url.clone(), String::new())
            } else {
                (p.title.clone(), p.url.clone())
            };
            Row {
                label,
                detail,
                fields: vec![bare, p.title],
                action: PickAction::Open(p.url),
            }
        })
        .collect()
}

/// C-SEARCH-API: one page of the history in `:historySearch`'s order (`history_pages`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    pub url: String,
    /// Where the URL's text without `https://`/`http://`/`www.` starts.
    pub skip: usize,
    /// The newest non-empty title recorded for exactly that URL ("" when none).
    pub title: String,
    pub visits: u32,
    /// The newest visit, unix ms.
    pub last: u64,
}

/// The pages `history_rows` shows, in its order, with their visits (`web.history.search` reads the
/// same list, so the two never disagree).
pub fn history_pages(text: &str) -> Vec<HistoryPage> {
    let mut titles: std::collections::HashMap<&str, (u64, &str)> = std::collections::HashMap::new();
    for line in text.lines() {
        let mut f = line.splitn(3, '\t');
        let (Some(ms), Some(url), title) = (f.next(), f.next(), f.next().unwrap_or("").trim()) else {
            continue;
        };
        let Ok(ms) = ms.trim().parse::<u64>() else { continue };
        if title.is_empty() {
            continue;
        }
        let e = titles.entry(url).or_insert((0, ""));
        if ms >= e.0 {
            *e = (ms, title);
        }
    }
    crate::completion::rank_pages(text)
        .into_iter()
        .map(|(e, visits, last)| HistoryPage {
            title: titles.get(e.url.as_str()).map(|(_, t)| t.to_string()).unwrap_or_default(),
            url: e.url,
            skip: e.skip,
            visits,
            last,
        })
        .collect()
}

/// `history_rows` of `DIR/history` (nothing without a state directory or file).
pub fn history_source(dir: Option<&Path>) -> Vec<Row> {
    let data = dir.and_then(|d| std::fs::read(d.join("history")).ok()).unwrap_or_default();
    history_rows(&String::from_utf8_lossy(&data))
}

// ---------- fuzzy matching (T59) ----------

/// Score of a matched character.
const SCORE_MATCH: i32 = 16;
/// Bonus for a match at the start of the text or of a word (after a separator).
const BONUS_BOUNDARY: i32 = 8;
/// Bonus for a capital after a lower-case letter (camelCase).
const BONUS_CAMEL: i32 = 7;
/// Least bonus for a match right after the previous one (a run otherwise keeps the bonus of its
/// first character).
const BONUS_CONSECUTIVE: i32 = 4;
/// Penalty for the first skipped character between two matches, and for each one after it.
const GAP_START: i32 = 3;
const GAP_EXTENSION: i32 = 1;
/// Texts are matched on their first this many characters (a long URL's tail never decides).
const MAX_TEXT: usize = 512;

fn is_separator(c: char) -> bool {
    !c.is_alphanumeric()
}

/// The bonus for a match at `i` (`text` as chars): word starts and camel humps score higher.
fn position_bonus(text: &[char], i: usize) -> i32 {
    let Some(prev) = i.checked_sub(1).map(|p| text[p]) else {
        return BONUS_BOUNDARY;
    };
    let c = text[i];
    if is_separator(prev) && !is_separator(c) {
        BONUS_BOUNDARY
    } else if prev.is_lowercase() && c.is_uppercase() {
        BONUS_CAMEL
    } else {
        0
    }
}

/// fzf-style fuzzy score of `pattern` in `text`: the pattern's characters must appear in `text` in
/// order (not necessarily together); `None` when they do not. Higher is better: each matched
/// character scores, matches at word starts and right after the previous match score more, gaps
/// between matches cost. Smartcase as in Search: case matters only when the pattern has a capital.
/// The best placement of the pattern is found (dynamic programming over the text).
pub fn fuzzy_score(pattern: &str, text: &str) -> Option<i32> {
    let case = pattern.chars().any(char::is_uppercase);
    let fold = |c: char| if case { c } else { c.to_lowercase().next().unwrap_or(c) };
    let p: Vec<char> = pattern.chars().map(fold).collect();
    if p.is_empty() {
        return Some(0);
    }
    let orig: Vec<char> = text.chars().take(MAX_TEXT).collect();
    let t: Vec<char> = orig.iter().map(|&c| fold(c)).collect();
    // Quick rejection: a greedy left-to-right scan finds a placement iff one exists.
    let mut k = 0;
    for &c in &t {
        if k < p.len() && c == p[k] {
            k += 1;
        }
    }
    if k < p.len() {
        return None;
    }
    let n = t.len();
    const NONE: i32 = i32::MIN / 2;
    // prev[j]: best score with p[..i] placed and p[i-1] at t[j]; prev_chunk[j]: the bonus of the
    // first character of the run of consecutive matches ending there (fzf: a run keeps the bonus of
    // its start, so "docs" after a `/` beats d-o-c spread over three word starts).
    let mut prev = vec![NONE; n];
    let mut prev_chunk = vec![0; n];
    for (i, &pc) in p.iter().enumerate() {
        let mut cur = vec![NONE; n];
        let mut cur_chunk = vec![0; n];
        // Best `prev[k] - gap(j - 1 - k)` over k < j - 1 (at least one character skipped).
        let mut gapped = NONE;
        for j in 0..n {
            if j >= 2 && prev[j - 2] > NONE {
                gapped = gapped.max(prev[j - 2] - GAP_START);
            }
            if t[j] == pc {
                let bonus = position_bonus(&orig, j);
                if i == 0 {
                    cur[j] = SCORE_MATCH + 2 * bonus;
                    cur_chunk[j] = bonus;
                } else {
                    let from_gap = if gapped > NONE { gapped + SCORE_MATCH + bonus } else { NONE };
                    let (from_run, run_bonus) = if j >= 1 && prev[j - 1] > NONE {
                        let b = bonus.max(prev_chunk[j - 1]).max(BONUS_CONSECUTIVE);
                        (prev[j - 1] + SCORE_MATCH + b, if bonus >= BONUS_BOUNDARY { bonus } else { b })
                    } else {
                        (NONE, 0)
                    };
                    if from_run >= from_gap && from_run > NONE {
                        cur[j] = from_run;
                        cur_chunk[j] = run_bonus;
                    } else if from_gap > NONE {
                        cur[j] = from_gap;
                        cur_chunk[j] = bonus;
                    }
                }
            }
            if gapped > NONE {
                gapped -= GAP_EXTENSION;
            }
        }
        prev = cur;
        prev_chunk = cur_chunk;
    }
    prev.into_iter().filter(|&s| s > NONE).max()
}

/// A row's score for a filter: every whitespace-separated term must match one of the row's fields
/// fuzzily (each term in its best field); the score is the sum. An empty filter matches with 0.
pub fn row_score(filter: &str, fields: &[String]) -> Option<i32> {
    let mut total = 0;
    for term in filter.split_whitespace() {
        total += fields.iter().filter_map(|f| fuzzy_score(term, f)).max()?;
    }
    Some(total)
}

/// T59: the indices of the rows that match `filter`, best score first, ties in the source's order.
pub fn rank(rows: &[Row], filter: &str) -> Vec<usize> {
    let mut scored: Vec<(i32, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| row_score(filter, &r.fields).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

// ---------- the picker's state ----------

/// One open picker: the source's rows, the matches for the filter and the selection.
#[derive(Debug, Clone)]
pub struct Picker {
    /// The source's name, shown in the list's header (`history`).
    pub name: String,
    rows: Vec<Row>,
    /// Indices into `rows`, best first.
    matches: Vec<usize>,
    /// Position in `matches` (meaningless when there are none).
    pub selected: usize,
    /// The first match shown (the list scrolls to keep the selection visible).
    top: usize,
    /// C-PICKDEL: the row Ctrl-d asked about, while the bar waits for `y` (T158).
    pub confirm: Option<Row>,
    /// Discreet hint shown dimmed in the header after the count (empty for most pickers).
    pub hint: String,
}

impl Picker {
    pub fn new(name: &str, rows: Vec<Row>) -> Picker {
        let matches = (0..rows.len()).collect();
        Picker {
            name: name.to_string(),
            rows,
            matches,
            selected: 0,
            top: 0,
            confirm: None,
            hint: String::new(),
        }
    }

    /// T163: the source's rows were read again (a row was deleted): re-rank with `filter`, keep the
    /// selection at the same position (clamped to the new last match) and the list scrolled to it.
    pub fn replace_rows(&mut self, rows: Vec<Row>, filter: &str) {
        self.rows = rows;
        self.matches = rank(&self.rows, filter);
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        self.top = scroll_top(self.top, self.selected, PICKER_MAX_ROWS).min(self.matches.len().saturating_sub(1));
    }

    /// T59: the filter changed: re-rank, select the best match.
    pub fn set_filter(&mut self, filter: &str) {
        self.matches = rank(&self.rows, filter);
        self.selected = 0;
        self.top = 0;
    }

    /// How many rows the source has.
    pub fn total(&self) -> usize {
        self.rows.len()
    }

    /// The matching rows, best first.
    #[cfg(test)]
    pub fn matches(&self) -> impl Iterator<Item = &Row> {
        self.matches.iter().map(|&i| &self.rows[i])
    }

    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// The position among the matches of the first match for which `f` holds.
    pub fn rows_position(&self, f: impl Fn(&Row) -> bool) -> Option<usize> {
        self.matches.iter().position(|&i| f(&self.rows[i]))
    }

    /// The row Enter would run, if any matches.
    pub fn selected_row(&self) -> Option<&Row> {
        self.matches.get(self.selected).map(|&i| &self.rows[i])
    }

    /// T60/T61: moves the selection by `by` rows, stopping at the first and last match (no wrap).
    /// The list scrolls so the selection stays among the `PICKER_MAX_ROWS` shown.
    pub fn move_by(&mut self, by: isize) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + by).clamp(0, n as isize - 1) as usize;
        self.top = scroll_top(self.top, self.selected, PICKER_MAX_ROWS);
    }

    /// What is drawn with room for `room` rows: the header and the rows shown (the selection kept
    /// visible).
    pub fn view(&self, room: usize) -> PickView {
        let shown = room.min(self.matches.len());
        let top = scroll_top(self.top, self.selected, shown.max(1)).min(self.matches.len().saturating_sub(shown));
        let rows = self.matches[top..top + shown]
            .iter()
            .map(|&i| (self.rows[i].label.clone(), self.rows[i].detail.clone()))
            .collect();
        PickView {
            name: self.name.clone(),
            count: format!("{}/{}", self.matches.len(), self.rows.len()),
            hint: self.hint.clone(),
            rows,
            selected: (shown > 0).then(|| self.selected - top),
        }
    }
}

/// The first row shown so that `selected` is among `shown` rows starting there, moving `top` as
/// little as possible.
pub fn scroll_top(top: usize, selected: usize, shown: usize) -> usize {
    let shown = shown.max(1);
    if selected < top {
        selected
    } else if selected >= top + shown {
        selected + 1 - shown
    } else {
        top
    }
}

/// What the overlay shows (compared to skip redrawing an unchanged list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickView {
    pub name: String,
    /// `matches/total`.
    pub count: String,
    /// Discreet header hint, drawn dimmed after `count` when non-empty.
    pub hint: String,
    /// (label, detail) of the rows shown, top to bottom.
    pub rows: Vec<(String, String)>,
    /// Which of `rows` is selected.
    pub selected: Option<usize>,
}

// ---------- geometry (logical px; the physical rectangle at the window's scale) ----------

/// How many rows fit over the page: at most `PICKER_MAX_ROWS`, and the header plus the rows never
/// taller than the page.
pub fn room(layout: &Layout) -> usize {
    let fit = (layout.page().size.h / PICKER_ROW_H - 1).max(0) as usize;
    PICKER_MAX_ROWS.min(fit)
}

/// The list's rectangle for `rows` rows shown: the page's width, the header plus the rows tall, its
/// bottom on the page's bottom edge (right above the status bar). None when nothing fits. C-PICK-MIGRATE:
/// the floating window it is drawn in is docked so (`float::dock_rect`).
#[cfg(test)]
pub fn overlay_rect(layout: &Layout, rows: usize) -> Option<Rectangle<i32, Logical>> {
    crate::float::dock_rect(layout, rows + 1)
}

/// Where a list's (or a floating window's) pixels go in the framebuffer at `scale`: each edge rounded on
/// its own, as the status bar's (`Layout::bar_physical`), so it meets the bar with no gap or overlap.
pub fn to_physical(rect: Rectangle<i32, Logical>, scale: f64) -> (Point<i32, Physical>, Size<i32, Physical>) {
    let r = |v: i32| (v as f64 * scale).round() as i32;
    let (x0, y0) = (r(rect.loc.x), r(rect.loc.y));
    let (x1, y1) = (r(rect.loc.x + rect.size.w), r(rect.loc.y + rect.size.h));
    ((x0, y0).into(), ((x1 - x0).max(1), (y1 - y0).max(1)).into())
}

// ---------- keys (T58-T68) ----------

impl Keys {
    /// T58: opens a picker over `rows` with `filter` typed. No rows: stays where it was and the
    /// status bar says `empty`.
    pub fn open_picker(&mut self, name: &str, rows: Vec<Row>, filter: &str, empty: &str) {
        if rows.is_empty() {
            self.fail(empty.to_string());
            return;
        }
        let mut p = Picker::new(name, rows);
        self.line.clear();
        self.line.insert_str(filter);
        p.set_filter(&self.line.text);
        self.ghost = None;
        self.picker = Some(p);
        self.pick_msg.clear();
        self.vim_mode = VimMode::Pick;
    }

    /// `:historySearch [filter]` (C-PICK).
    pub fn history_search(&mut self, filter: &str) {
        let rows = history_source(self.state_dir().as_deref());
        self.open_picker("history", rows, filter, "web: the history is empty");
    }

    /// `:bookmarkAdd` (T69): the current page, with the host's title (none when the host gave only
    /// the URL, as the history does); a URL already there gets its title updated.
    pub fn bookmark_add(&mut self) {
        let url = self.url.clone();
        let Some(dir) = self.state_dir() else {
            self.fail("web: no state directory: bookmarks are off".to_string());
            return;
        };
        if url.is_empty() || url == "about:blank" {
            self.fail("web: no page to bookmark".to_string());
            return;
        }
        let bare = |u: &str| u.split_once("://").map_or(u, |(_, r)| r).to_string();
        let title = if self.title == url || self.title == bare(&url) {
            ""
        } else {
            self.title.as_str()
        };
        match crate::bookmarks::add(&dir, &url, title) {
            Ok(crate::bookmarks::Added::New) => self.message = format!("bookmarked: {url}"),
            Ok(crate::bookmarks::Added::Updated) => self.message = format!("bookmark updated: {url}"),
            Err(e) => self.fail(format!("web: bookmark failed: {e}")),
        }
    }

    /// `:bookmarkDelete [url]` (T70, T71).
    pub fn bookmark_delete(&mut self, url: &str) {
        let Some(dir) = self.state_dir() else {
            self.fail("web: no state directory: bookmarks are off".to_string());
            return;
        };
        if url.is_empty() {
            self.fail("web: no page: give the bookmark's URL".to_string());
            return;
        }
        match crate::bookmarks::delete(&dir, url) {
            Ok(true) => self.message = format!("bookmark removed: {url}"),
            Ok(false) => self.fail(format!("web: not bookmarked: {url}")),
            Err(e) => self.fail(format!("web: bookmark failed: {e}")),
        }
    }

    /// `:historyDelete [url]` (T164).
    pub fn history_delete(&mut self, url: &str) {
        let Some(dir) = self.state_dir() else {
            self.fail("web: no state directory: history is off".to_string());
            return;
        };
        match crate::history::delete(&dir, url) {
            Ok(0) => self.fail(format!("web: not in the history: {url}")),
            Ok(n) => self.message = format!("history entry removed: {url} ({n} visits)"),
            Err(e) => self.fail(format!("web: history delete failed: {e}")),
        }
    }

    /// `:bookmarkSearch [filter]` (T72).
    pub fn bookmark_search(&mut self, filter: &str) {
        let rows = crate::bookmarks::rows(&crate::bookmarks::load(self.state_dir().as_deref()));
        self.open_picker("bookmarks", rows, filter, "web: no bookmarks (:bookmarkAdd adds the page)");
    }

    /// A key in PICK (T59-T65).
    pub(crate) fn pick_key(&mut self, key: &KeyInput) {
        // C-PICKMSG: a message this key press sets is shown beside the filter line until a key
        // changes the filter or moves the selection; the bar's own message stays as it was.
        let old = std::mem::take(&mut self.message);
        self.pick_key_inner(key);
        if self.message.is_empty() {
            self.message = old;
        } else {
            self.pick_msg = self.message.clone();
        }
    }

    fn pick_key_inner(&mut self, key: &KeyInput) {
        use smithay::input::keyboard::Keysym as K;
        let s = key.sym;
        let plain = !key.ctrl && !key.alt && !key.logo;
        if self.picker.as_ref().is_some_and(|p| p.confirm.is_some()) {
            // T160/T161: the question is open. A modifier alone is not an answer.
            if crate::keys::is_modifier_sym(s) {
                return;
            }
            let row = self.picker.as_mut().and_then(|p| p.confirm.take());
            match row {
                Some(row) if plain && matches!(key.ch, Some('y') | Some('Y')) => self.pick_delete(&row),
                _ => self.message = "not deleted".to_string(),
            }
            return;
        }
        if self.filedlg.is_some() && self.file_key(key) {
            // C-FILEPICK: Enter, Tab, Backspace and the typed text of a file chooser.
            return;
        }
        if self.pick_mapped(key) {
            // T167/T168: a script's "p" mapping, before every built-in key.
            return;
        }
        // C-FIELDEDIT: a built-in Ctrl/Alt key switched off by `web.map("p", keys, null)` does nothing.
        let off = (key.ctrl || key.alt)
            && crate::keys::MapKey::from_input(key).is_some_and(|k| self.scripts.as_ref().is_some_and(|sc| sc.is_disabled('p', &[k])));
        if off {
            return;
        }
        if key.ctrl && !key.alt && !key.logo && !key.shift && key.ch == Some('d') {
            // T158, T159, T162.
            self.pick_ctrl_d();
        } else if key.ctrl && !key.alt && !key.logo && !key.shift && key.ch == Some('y') {
            // C-BARCOPY T237: the selected row's value to `+`; the picker stays.
            self.pick_yank();
        } else if s == K::Escape {
            // T64.
            let return_mode = self.ctxmenu.map(|m| m.return_mode);
            self.close_line();
            if return_mode == Some(crate::keys::KeyMode::Input) {
                self.set_key_mode(crate::keys::KeyMode::Input);
            }
        } else if s == K::Return || s == K::KP_Enter {
            // T62/T63.
            if let Some(action) = self.picker.as_ref().and_then(|p| p.selected_row()).map(|r| r.action.clone()) {
                // C-CTXMENU: take the open handle before `close_line()` so it does not cancel the
                // menu right before `run_pick_action` picks the item.
                let ctx_return = if matches!(action, PickAction::ContextMenu { .. }) {
                    self.ctxmenu.take().map(|m| m.return_mode)
                } else {
                    None
                };
                self.close_line();
                if let PickAction::ContextMenu { id, item, .. } = action {
                    self.context_menu_pick(id, item, ctx_return);
                } else {
                    self.run_pick_action(action);
                }
            }
        } else if (plain && (s == K::Down || s == K::KP_Down)) || (key.ctrl && !key.alt && !key.logo && !key.shift && key.ch == Some('n')) {
            // T60.
            self.pick_msg.clear();
            if let Some(p) = &mut self.picker {
                p.move_by(1);
            }
        } else if (plain && (s == K::Up || s == K::KP_Up)) || (key.ctrl && !key.alt && !key.logo && !key.shift && key.ch == Some('p')) {
            // T61.
            self.pick_msg.clear();
            if let Some(p) = &mut self.picker {
                p.move_by(-1);
            }
        } else if plain && (s == K::Page_Down || s == K::KP_Page_Down) {
            // T61a: a screenful (the rows shown) down.
            self.pick_msg.clear();
            if let Some(p) = &mut self.picker {
                p.move_by(PICKER_MAX_ROWS as isize);
            }
        } else if plain && (s == K::Page_Up || s == K::KP_Page_Up) {
            // T61a.
            self.pick_msg.clear();
            if let Some(p) = &mut self.picker {
                p.move_by(-(PICKER_MAX_ROWS as isize));
            }
        } else if s == K::Right || s == K::End || s == K::KP_Right || s == K::KP_End {
            if s == K::End || s == K::KP_End {
                self.line.cursor = self.line.text.len();
            } else {
                self.line.move_right();
            }
        } else if s != K::Tab && s != K::ISO_Left_Tab && s != K::Delete && s != K::KP_Delete {
            // T59 (T65: Tab, Shift-Tab and Delete do nothing).
            let before = self.line.text.clone();
            self.line_edit_key(key);
            if self.line.text != before {
                self.pick_msg.clear();
                let filter = self.line.text.clone();
                if let Some(p) = &mut self.picker {
                    p.set_filter(&filter);
                }
            }
        }
    }

    /// T167/T168: a "p" mapping for this press: with a row selected its function runs on the row,
    /// then its `web.cmd` lines, then the list is read again. No row: the key does nothing.
    /// Returns whether the press was a mapped key.
    fn pick_mapped(&mut self, key: &KeyInput) -> bool {
        let Some(mk) = crate::keys::MapKey::from_input(key) else {
            return false;
        };
        let Some((notation, f)) = self.scripts.as_ref().and_then(|s| s.pick_map(&mk)) else {
            return false;
        };
        let Some(p) = &self.picker else { return true };
        let Some(r) = p.selected_row() else { return true };
        let row = crate::script::PickRow {
            source: p.name.clone(),
            label: r.label.clone(),
            detail: r.detail.clone(),
            action: r.action.clone(),
        };
        self.effects.push(Effect::Log(format!("pick-map {notation}")));
        self.script_sync();
        if let Some(s) = self.scripts.as_mut() {
            let r = s.call_pick_map(f, row);
            self.finish_script_call(r);
        }
        if self.vim_mode == VimMode::Pick {
            self.refresh_picker();
        }
        true
    }

    /// T158/T159/T162: Ctrl-d on the selected row.
    fn pick_ctrl_d(&mut self) {
        let Some(p) = &self.picker else { return };
        let Some(row) = p.selected_row().cloned() else { return };
        let name = p.name.clone();
        if !matches!(name.as_str(), "history" | "bookmarks" | "buffers" | "downloads") {
            self.fail(format!("web: nothing to delete in {name}"));
            return;
        }
        if !matches!(name.as_str(), "buffers" | "downloads") && self.scripts.as_ref().is_none_or(|s| s.delete_confirmation(&name)) {
            if let Some(p) = &mut self.picker {
                p.confirm = Some(row);
            }
        } else {
            self.pick_delete(&row);
        }
    }

    /// The delete itself (T159, T160): what `:historyDelete`, `:bookmarkDelete` or `:bufferKill` do
    /// for the row, then the list is read again (T163).
    fn pick_delete(&mut self, row: &Row) {
        let Some(name) = self.picker.as_ref().map(|p| p.name.clone()) else {
            return;
        };
        match (name.as_str(), &row.action) {
            ("history", PickAction::Open(url)) => self.history_delete(url),
            ("bookmarks", PickAction::Open(url)) => self.bookmark_delete(url),
            ("buffers", PickAction::Buffer(n)) => self.buffer_kill(&[&n.to_string()]),
            ("downloads", PickAction::Download(id)) => self.download_delete_or_cancel(*id),
            _ => return,
        }
        self.refresh_picker();
    }

    /// T163: reloads the open picker's rows by its name; no rows left: it closes and the message
    /// the delete set stays.
    pub fn refresh_picker(&mut self) {
        let Some(name) = self.picker.as_ref().map(|p| p.name.clone()) else {
            return;
        };
        let rows = match name.as_str() {
            "history" => history_source(self.state_dir().as_deref()),
            "bookmarks" => crate::bookmarks::rows(&crate::bookmarks::load(self.state_dir().as_deref())),
            "buffers" => crate::buffers::rows(&self.buffers),
            "downloads" => crate::downloads::rows(&self.downloads),
            _ => return,
        };
        if rows.is_empty() {
            self.close_line();
            return;
        }
        let filter = self.line.text.clone();
        if let Some(p) = &mut self.picker {
            p.replace_rows(rows, &filter);
        }
    }

    /// T62: what Enter on a row does.
    fn run_pick_action(&mut self, action: PickAction) {
        match action {
            PickAction::Open(url) => self.effects.push(Effect::Send(Command::Open { url })),
            PickAction::Buffer(n) => {
                if self.buffers.get(n).is_some() {
                    self.switch_to(n)
                }
            }
            PickAction::Popup(n) => self.popup_open_n(n),
            PickAction::Notice(id) => self.notice_open(id),
            // C-BARCOPY T236.
            PickAction::Message(m) => self.copy_text(&m),
            // A file chooser's rows are run by `file_key` before this is reached.
            PickAction::FileEntry { .. } | PickAction::FileHere(_) => {}
            // C-CTXMENU: handled directly in `pick_key_inner` with `return_mode`.
            PickAction::ContextMenu { id, item, .. } => self.context_menu_pick(id, item, None),
            // C-DL: open the folder containing the downloaded file.
            PickAction::Download(id) => self.download_open(id),
        }
    }

    /// T66/T67: a mouse press while the picker is open closes it. Returns whether the press (and
    /// its release) must be kept from the page: it was over the list.
    pub fn pick_click(&mut self, over_list: bool) -> bool {
        if self.vim_mode != VimMode::Pick {
            return false;
        }
        self.close_line();
        over_list
    }

    /// The picker's state for the shell's log (the live check reads it): empty when closed.
    pub fn pick_log(&self) -> String {
        let Some(p) = &self.picker else { return String::new() };
        let sel = p
            .selected_row()
            .map(|r| match &r.action {
                PickAction::Open(u) => u.clone(),
                PickAction::Buffer(n) => format!("buffer {n}"),
                PickAction::Popup(n) => format!("popup {n}"),
                PickAction::Notice(id) => format!("notice {id}"),
                PickAction::Message(m) => format!("message ({} chars)", m.chars().count()),
                PickAction::FileEntry { path, .. } | PickAction::FileHere(path) => path.clone(),
                PickAction::ContextMenu { item, .. } => format!("item {item} {}", r.label),
                PickAction::Download(id) => format!("download {id}"),
            })
            .unwrap_or_default();
        let at = if p.match_count() == 0 { 0 } else { p.selected + 1 };
        let ask = if p.confirm.is_some() { " confirm" } else { "" };
        format!(" pick {} [{at}/{} of {}] {sel}{ask}", p.name, p.match_count(), p.total())
    }
}

// ---------- drawn by the floating windows (C-PICK-MIGRATE) ----------

/// A picker's view as a text buffer's content: the header row (`PICK`, the source's name, `matches/total`,
/// in their colours) and one line per row shown (its label span, then its detail span).
pub fn pick_lines(view: &PickView) -> (Line, Vec<Line>) {
    let span = |text: &str, fg| Span {
        text: text.to_string(),
        fg: Some(fg),
        bg: None,
    };
    let mut head = vec![
        span("PICK", STATUS_BAR_MODE_FG),
        span(&view.name, PICKER_HEADER_FG),
        span(&view.count, GHOST_FG),
    ];
    if !view.hint.is_empty() {
        head.push(span(&view.hint, GHOST_FG));
    }
    let lines = view
        .rows
        .iter()
        .map(|(label, detail)| {
            let mut l = crate::float::plain(label);
            l.extend(crate::float::plain(detail));
            l
        })
        .collect();
    (head, lines)
}

/// C-FILEPREVIEW: geometry of the centered floating file chooser (list pane, optional preview pane).
/// Below `FILE_PICKER_MIN_PREVIEW_W` logical px the preview pane auto-hides so filenames stay legible.
pub fn file_picker_floating_geoms(layout: &Layout) -> (crate::float::Geom, Option<crate::float::Geom>) {
    use crate::float::Geom;
    if layout.page().size.w >= crate::config::FILE_PICKER_MIN_PREVIEW_W {
        (
            Geom {
                x: 0.08,
                y: 0.08,
                w: 0.41,
                h: 0.84,
            },
            Some(Geom {
                x: 0.50,
                y: 0.08,
                w: 0.42,
                h: 0.84,
            }),
        )
    } else {
        (
            Geom {
                x: 0.06,
                y: 0.08,
                w: 0.88,
                h: 0.84,
            },
            None,
        )
    }
}

impl Keys {
    /// C-PICK-MIGRATE / C-FILEPREVIEW: syncs the open picker's floating window(s).
    /// Standard pickers (and file choosers with `web.settings.filePicker === "docked"`) use a single
    /// window docked above the status bar. File choosers with `web.settings.filePicker === "floating"`
    /// use a centered two-pane floating modal (list left, async preview right; preview auto-hides on
    /// narrow pages). Called before every render and before a click is placed. Returns the list window.
    pub fn pick_float_sync(&mut self, layout: &Layout) -> Option<u64> {
        let Some(p) = &self.picker else {
            if let Some((win, buf)) = self.pick_win.take() {
                self.floats.borrow_mut().remove_shell(win, buf);
            }
            if let Some((win, buf)) = self.pick_preview_win.take() {
                self.floats.borrow_mut().remove_shell(win, buf);
            }
            self.file_preview.clear();
            return None;
        };

        let floating_file = self.filedlg.is_some() && self.file_picker_layout() == crate::config::FilePickerLayout::Floating;

        if !floating_file {
            if let Some((win, buf)) = self.pick_preview_win.take() {
                self.floats.borrow_mut().remove_shell(win, buf);
            }
            self.file_preview.clear();
            let view = p.view(room(layout));
            let (head, lines) = pick_lines(&view);
            let mut fl = self.floats.borrow_mut();
            let ids = ensure_shell_win(&mut fl, self.pick_win, false)?;
            self.pick_win = Some(ids);
            let (win, buf) = ids;
            fl.set_shell_layout(win, Default::default(), Some(view.rows.len() + 1), false);
            if let Some(b) = fl.buf_mut(buf) {
                b.look = Look::Picker { head };
                b.lines = lines;
                b.selected = view.selected;
                b.scroll = Some(0);
            }
            return Some(win);
        }

        let (list_geom, preview_geom) = file_picker_floating_geoms(layout);
        let list_room = crate::float::win_rect(layout, list_geom)
            .map(|r| crate::float::line_rows(r.size.h.saturating_sub(1), true, false, true).max(1))
            .unwrap_or_else(|| room(layout).max(1));
        let view = p.view(list_room);
        let (head, lines) = pick_lines(&view);
        let selected_action = p.selected_row().map(|r| r.action.clone());

        let list_win = {
            let mut fl = self.floats.borrow_mut();
            let ids = ensure_shell_win(&mut fl, self.pick_win, true)?;
            self.pick_win = Some(ids);
            let (win, buf) = ids;
            fl.set_shell_layout(win, list_geom, None, true);
            if let Some(b) = fl.buf_mut(buf) {
                b.look = Look::Picker { head };
                b.lines = lines;
                b.selected = view.selected;
                b.scroll = Some(0);
            }
            win
        };

        if let Some(pgeom) = preview_geom {
            if let Some(prect) = crate::float::win_rect(layout, pgeom) {
                let (max_w, max_h) = crate::float::preview_body_physical(prect, layout.scale, true);
                self.sync_file_preview_target(selected_action, max_w, max_h, layout.scale);
                let preview = self
                    .file_preview
                    .current
                    .clone()
                    .unwrap_or_else(|| crate::file_preview::FilePreview::empty("Preview", ""));
                let mut fl = self.floats.borrow_mut();
                if let Some(ids) = ensure_shell_win(&mut fl, self.pick_preview_win, true) {
                    self.pick_preview_win = Some(ids);
                    let (pwin, pbuf) = ids;
                    fl.set_shell_layout(pwin, pgeom, None, true);
                    if let Some(b) = fl.buf_mut(pbuf) {
                        b.look = Look::FilePreview(preview);
                        b.lines.clear();
                        b.selected = None;
                        b.scroll = Some(0);
                    }
                }
            }
        } else {
            if let Some((win, buf)) = self.pick_preview_win.take() {
                self.floats.borrow_mut().remove_shell(win, buf);
            }
            self.file_preview.clear();
        }

        Some(list_win)
    }

    fn sync_file_preview_target(&mut self, action: Option<PickAction>, max_w: u32, max_h: u32, scale: f64) {
        use crate::file_preview::FilePreview;
        match action {
            Some(PickAction::FileEntry { path, .. }) => {
                self.file_preview.request(path.into(), max_w, max_h, scale);
            }
            Some(PickAction::FileHere(path)) if !path.is_empty() => {
                self.file_preview.request(path.into(), max_w, max_h, scale);
            }
            Some(PickAction::FileHere(_)) => {
                let marked = self.filedlg.as_ref().map(|d| d.marked.as_slice()).unwrap_or(&[]);
                self.file_preview.set_instant(FilePreview::marked_summary(marked));
            }
            None => {
                let typed = self.line.text.trim();
                if crate::filepick::looks_like_path(typed) {
                    if let Some(d) = &self.filedlg {
                        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|h| h.is_dir());
                        let target = crate::filepick::resolve(&d.dir, typed, home.as_deref());
                        self.file_preview.request(target, max_w, max_h, scale);
                        return;
                    }
                }
                self.file_preview
                    .set_instant(FilePreview::empty("No match", "No files match the current filter"));
            }
            _ => {
                self.file_preview.set_instant(FilePreview::empty("Preview", ""));
            }
        }
    }

    /// The open picker's rectangle in this layout, as the floating windows place it (T66: a press over
    /// it is kept from the page). None: no picker, or no room for it.
    #[cfg(test)]
    pub fn pick_rect(&mut self, layout: &Layout) -> Option<Rectangle<i32, Logical>> {
        let win = self.pick_float_sync(layout)?;
        self.floats.borrow().rect(layout, win)
    }

    /// Whether `pos` lies over any open picker window (the list or the floating file preview pane).
    pub fn pick_contains(&mut self, layout: &Layout, pos: Point<f64, Logical>) -> bool {
        let Some(list_win) = self.pick_float_sync(layout) else {
            return false;
        };
        let fl = self.floats.borrow();
        let over_list = fl.rect(layout, list_win).is_some_and(|r| r.to_f64().contains(pos));
        let over_prev = self
            .pick_preview_win
            .and_then(|(w, _)| fl.rect(layout, w))
            .is_some_and(|r| r.to_f64().contains(pos));
        over_list || over_prev
    }
}

fn ensure_shell_win(fl: &mut crate::float::Floats, existing: Option<(u64, u64)>, border: bool) -> Option<(u64, u64)> {
    match existing {
        Some((w, b)) if fl.win(w).is_some() && fl.buf(b).is_some() => Some((w, b)),
        stale => {
            if let Some((w, b)) = stale {
                fl.remove_shell(w, b);
            }
            let buf = fl.create_buf(Default::default(), false).ok()?;
            let opts = WinOpts {
                border,
                z: i32::MAX,
                focusable: false,
                enter: false,
                ..WinOpts::default()
            };
            let Ok(win) = fl.open_win(buf, opts, false) else {
                fl.close_buf(buf);
                return None;
            };
            Some((win, buf))
        }
    }
}
