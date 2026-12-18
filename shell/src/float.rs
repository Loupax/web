//! C-FLOATWIN: scratch text buffers and floating windows (SCRIPTING.md "Floating windows", KEYS.md
//! "Floating windows"; DECISIONS.md 2026-12-04 "Text buffers and floating windows").
//!
//! Neovim's model: a **text buffer** (`web.buffers.create`, `nvim_create_buf`) holds lines, an optional
//! one-line prompt editor and a selection; a **floating window** (`web.win.open`, `nvim_open_win`) shows a
//! buffer in a rectangle over the page, given as ratios of the page area (so it follows a resize or a scale
//! change). Several windows may be open; at most one has the keyboard (the top of `Floats::focus`), and then
//! every key goes to it and none to the page (`Keys::float_key`).
//!
//! Three parts:
//! - `Floats`, the pure model (buffers, windows, focus, geometry, what a window shows). It is shared
//!   (`Rc<RefCell<_>>`) between `Keys` and the script runtime: `web.buffers.create` and the handle methods
//!   change it directly, so `getText()` reads what is typed now. Nothing in it is JS: it outlives a
//!   `:source`, and the shell itself uses it (C-PICK-MIGRATE, below).
//! - The script side (`install_create`, `install_win`, `Callbacks`): the handles and the script's callbacks
//!   (`onKey`, `onChange`, `onClose`, `onOutsideClick`), kept by `Scripts` so they go with the runtime.
//! - The shell side (`impl Keys`): the key dispatch, `:q`, clicks, and the drawing (`Overlays`, one memory
//!   buffer per window).
//!
//! C-PICK-MIGRATE: the shell uses it too. The built-in pickers' list is a shell-owned buffer in a window
//! docked above the status bar (`FloatWin::dock`, `Look::Picker`; `picker.rs`), and `:help` is the help page
//! in an unlisted page buffer shown in an interactive window over the page area (`Keys::help_open`). The
//! shell's buffers are not the scripts' to show, and the scripts' limits do not count them.
//!
//! C-PICK-MIGRATE (review of #818): a page buffer's window is **interactive** by default: the compositor maps
//! the page's own window in the window's interior (`State::sync_float_pages`), and while the window has the
//! keyboard its buffer is the current one (`Keys::view_sync`, `View`), so keys are as on any page.
//!
//! C-FLOATPAGE: a window may show a **page buffer** instead (`Content::Page`, its number from
//! `web.buffers.list()`; `interactive: false`): a read-only picture of the page, scaled and cut as its `Preview` says
//! (`preview.rs` draws it). Nothing typed or clicked reaches that page; a page with no picture gets a
//! placeholder (`placeholder`).
//!
//! Re-entrancy: a callback is never called while the model is borrowed, and a window closed from inside a
//! call (`win.close()`, `buf.close()`) only queues its id in `Floats::closed`; its `onClose` runs after that
//! call returned (`Keys::float_sync`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use rquickjs::function::Opt;
use rquickjs::{Ctx, Exception, Function, Object, Persistent, Value};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::input::keyboard::Keysym;
use smithay::utils::{Logical, Point, Rectangle, Transform};
use tiny_skia::{Pixmap, PixmapPaint};

use crate::config::{
    FLOAT_BORDER_FOCUSED, FLOAT_MAX_BUFFERS, FLOAT_MAX_LINES, FLOAT_MAX_WINDOWS, GHOST_FG, PICKER_BG, PICKER_ROW_H, PICKER_SEL_BG,
    PREVIEW_MAX_SCALE, STATUS_BAR_FG, STATUS_BAR_GAP, STATUS_BAR_MODE_FG, STATUS_BAR_PAD_X,
};
use crate::keys::{is_modifier_sym, KeyInput, KeyMode, Keys, TextEditBuffer, VimMode};
use crate::layout::Layout;
use crate::preview::{Fit, Preview};
use crate::statusbar::Painter;

// ---------- the model ----------

pub type Rgb = (u8, u8, u8);

/// A run of text in one style (`{ text, fg?, bg? }`); no colour: the window's own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub text: String,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
}

/// One line of a text buffer: its spans, left to right.
pub type Line = Vec<Span>;

/// A line of plain text (control characters, a newline too, become spaces: a line is one row).
pub fn plain(text: &str) -> Line {
    vec![Span {
        text: one_row(text),
        fg: None,
        bg: None,
    }]
}

fn one_row(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// `web.buffers.create`'s options (the callbacks are the script side's).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BufOpts {
    pub editable: bool,
    pub prompt: String,
}

/// A scratch text buffer: never in `:ls` or `web.buffers.list()`.
#[derive(Debug, Clone)]
pub struct TextBuf {
    pub lines: Vec<Line>,
    /// The highlighted row (may be past the end: then nothing is highlighted).
    pub selected: Option<usize>,
    /// A first row pinned by `setScroll`; None: the window scrolls to keep `selected` visible.
    pub scroll: Option<usize>,
    /// The prompt editor is on (drawn as the first row under the title, `prompt` before the text).
    pub editable: bool,
    pub prompt: String,
    /// The prompt's text and cursor (the `:` line's editor).
    pub edit: TextEditBuffer,
    /// Made by a script: `:source` removes it.
    pub script: bool,
    /// C-PICK-MIGRATE: how its lines are drawn (the shell's own buffers only; a script's are `Spans`).
    pub look: Look,
}

/// C-PICK-MIGRATE: how a text buffer's lines are drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Look {
    /// Each line is its spans, clipped at the right edge (every script buffer).
    #[default]
    Spans,
    /// A built-in picker's list (`picker.rs`): `head` is the header row, its spans `STATUS_BAR_GAP` apart
    /// (`PICK`, the source's name, `matches/total`); each line is a label (span 0) and a dimmed detail (span 1),
    /// the label elided at its end, the detail in its middle; the rows tile the window at any scale when
    /// docked, or stack at `PICKER_ROW_H` inside a border when floating.
    Picker { head: Line },
    /// C-FILEPREVIEW: the floating file chooser's preview pane (title, metadata bar, image/text/dir/meta body).
    FilePreview(crate::file_preview::FilePreview),
}

/// A window's rectangle as ratios (0.0..=1.0) of the page area (`Layout::page`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geom {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Default for Geom {
    /// A window opened without a geometry: centred, 80% of the page each way.
    fn default() -> Geom {
        Geom {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        }
    }
}

/// What a window shows: a text buffer (`web.buffers.create`'s id) or, C-FLOATPAGE, a page buffer (its
/// number, `:ls`'s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Text(u64),
    Page(u32),
}

impl From<u64> for Content {
    fn from(id: u64) -> Content {
        Content::Text(id)
    }
}

/// `web.win.open`'s options (the callbacks are the script side's).
#[derive(Debug, Clone, PartialEq)]
pub struct WinOpts {
    pub geom: Geom,
    pub title: String,
    pub border: bool,
    pub z: i32,
    pub focusable: bool,
    /// Focus it now (default: when focusable).
    pub enter: bool,
    /// C-FLOATPAGE: how a page buffer is drawn in it.
    pub preview: Preview,
    /// C-PICK-MIGRATE: a page buffer is shown live (default) or as a read-only picture.
    pub interactive: bool,
}

impl Default for WinOpts {
    fn default() -> WinOpts {
        WinOpts {
            geom: Geom::default(),
            title: String::new(),
            border: true,
            z: 0,
            focusable: true,
            enter: true,
            preview: Preview::default(),
            interactive: true,
        }
    }
}

/// `win.update`'s options: what is given changes, the rest stays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WinUpdate {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub title: Option<String>,
    pub border: Option<bool>,
    pub z: Option<i32>,
    pub focusable: Option<bool>,
    /// C-FLOATPAGE: `preview.fit` and `preview.scale`.
    pub fit: Option<Fit>,
    pub scale: Option<f64>,
}

/// A floating window: a buffer shown in a rectangle over the page.
#[derive(Debug, Clone)]
pub struct FloatWin {
    pub id: u64,
    pub content: Content,
    /// C-FLOATPAGE: how a page buffer is drawn.
    pub preview: Preview,
    pub geom: Geom,
    pub title: String,
    pub border: bool,
    pub z: i32,
    pub focusable: bool,
    /// Made by a script: `:source` removes it.
    pub script: bool,
    /// C-PICK-MIGRATE: docked at the page's bottom edge (right above the status bar), the page's width and
    /// this many `PICKER_ROW_H` rows tall, instead of `geom` (the built-in pickers).
    pub dock: Option<usize>,
    /// When it was opened (ties of `z`: the later one is on top).
    seq: u64,
    /// The first line shown while the buffer's scroll is not pinned (kept so the list moves as little as
    /// possible, as the picker's).
    top: usize,
    /// C-PICK-MIGRATE: a page buffer's window shows the live page (`true`, the default: the buffer is current
    /// while the window has the keyboard) or a read-only picture of it (`false`, C-FLOATPAGE's preview).
    pub interactive: bool,
}

/// Every text buffer and floating window, and which window has the keyboard.
#[derive(Debug, Default)]
pub struct Floats {
    next_buf: u64,
    next_win: u64,
    seq: u64,
    bufs: BTreeMap<u64, TextBuf>,
    /// In the order opened.
    wins: Vec<FloatWin>,
    /// Focus history, the focused window last. Closing or blurring the focused one gives the keyboard
    /// to the one before it, else back to the page (NORMAL).
    focus: Vec<u64>,
    /// Windows closed whose `onClose` has not run yet (`Keys::float_sync`).
    pub closed: Vec<u64>,
    /// C-FLOATPAGE: the page buffers' numbers as scripts see them (`web.buffers.list()`), set before every
    /// call into JS (`Keys::script_sync`): what `web.win.open(n)` accepts.
    pub pages: Vec<u32>,
    /// C-PICK-MIGRATE: the buffer on screen under the floating windows, as of the last call into JS: an
    /// interactive window cannot show it (the same page cannot be in two places).
    pub on_screen: u32,
}

impl FloatWin {
    /// The text buffer it shows (None: a page buffer).
    #[cfg(test)]
    pub fn text_buf(&self) -> Option<u64> {
        match self.content {
            Content::Text(b) => Some(b),
            Content::Page(_) => None,
        }
    }
}

impl Floats {
    pub fn create_buf(&mut self, opts: BufOpts, script: bool) -> Result<u64, String> {
        // The limits are the scripts': the shell's own buffers and windows (a picker, `:help`) always open.
        if script && self.bufs.values().filter(|b| b.script).count() >= FLOAT_MAX_BUFFERS {
            return Err(format!("at most FLOAT_MAX_BUFFERS ({FLOAT_MAX_BUFFERS}) text buffers"));
        }
        self.next_buf += 1;
        let id = self.next_buf;
        self.bufs.insert(
            id,
            TextBuf {
                lines: Vec::new(),
                selected: None,
                scroll: None,
                editable: opts.editable,
                prompt: one_row(&opts.prompt),
                edit: TextEditBuffer::default(),
                script,
                look: Look::Spans,
            },
        );
        Ok(id)
    }

    pub fn buf(&self, id: u64) -> Option<&TextBuf> {
        self.bufs.get(&id)
    }

    pub fn buf_mut(&mut self, id: u64) -> Option<&mut TextBuf> {
        self.bufs.get_mut(&id)
    }

    /// Removes a buffer and closes every window showing it. False: there was none.
    pub fn close_buf(&mut self, id: u64) -> bool {
        if self.bufs.remove(&id).is_none() {
            return false;
        }
        let showing: Vec<u64> = self.wins.iter().filter(|w| w.content == Content::Text(id)).map(|w| w.id).collect();
        for w in showing {
            self.close_win(w);
        }
        true
    }

    /// Whether `c` can be shown now: an open text buffer, or a page buffer scripts know.
    fn check(&self, c: Content) -> Result<(), String> {
        match c {
            Content::Text(b) if !self.bufs.contains_key(&b) => Err(format!("text buffer {b} is closed")),
            Content::Page(n) if !self.pages.contains(&n) => Err(format!("no page buffer {n}")),
            _ => Ok(()),
        }
    }

    /// Opens a window on `content` (a text buffer's id, or a page buffer); focused at once when `enter` and
    /// `focusable`.
    pub fn open_win(&mut self, content: impl Into<Content>, opts: WinOpts, script: bool) -> Result<u64, String> {
        let content = content.into();
        // The shell's own windows (`:help`'s unlisted page) are not checked against what scripts can list.
        if script {
            self.check(content)?;
        }
        if script && self.wins.iter().filter(|w| w.script).count() >= FLOAT_MAX_WINDOWS {
            return Err(format!("at most FLOAT_MAX_WINDOWS ({FLOAT_MAX_WINDOWS}) floating windows"));
        }
        self.next_win += 1;
        self.seq += 1;
        let id = self.next_win;
        self.wins.push(FloatWin {
            id,
            content,
            preview: opts.preview,
            geom: opts.geom,
            title: one_row(&opts.title),
            border: opts.border,
            z: opts.z,
            focusable: opts.focusable,
            script,
            dock: None,
            seq: self.seq,
            top: 0,
            interactive: opts.interactive,
        });
        if opts.focusable && opts.enter {
            self.focus.push(id);
        }
        Ok(id)
    }

    pub fn win(&self, id: u64) -> Option<&FloatWin> {
        self.wins.iter().find(|w| w.id == id)
    }

    fn win_mut(&mut self, id: u64) -> Result<&mut FloatWin, String> {
        self.wins
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or_else(|| format!("floating window {id} is closed"))
    }

    /// `win.setBuffer`: the window shows `content` (a text buffer from its first line).
    pub fn set_win_buf(&mut self, win: u64, content: impl Into<Content>) -> Result<(), String> {
        let content = content.into();
        self.check(content)?;
        let on_screen = self.on_screen;
        let w = self.win_mut(win)?;
        // C-PICK-MIGRATE: one page, one place (as `web.win.open`).
        if let Content::Page(n) = content {
            if w.interactive && n == on_screen {
                return Err(format!("buffer {n} is on screen: an interactive window cannot show it"));
            }
        }
        w.content = content;
        w.top = 0;
        Ok(())
    }

    /// `win.update`. A window made unfocusable loses the keyboard.
    pub fn update_win(&mut self, id: u64, u: WinUpdate) -> Result<(), String> {
        let w = self.win_mut(id)?;
        let g = &mut w.geom;
        g.x = u.x.unwrap_or(g.x);
        g.y = u.y.unwrap_or(g.y);
        g.w = u.w.unwrap_or(g.w);
        g.h = u.h.unwrap_or(g.h);
        if let Some(t) = u.title {
            w.title = one_row(&t);
        }
        w.border = u.border.unwrap_or(w.border);
        w.z = u.z.unwrap_or(w.z);
        w.preview.fit = u.fit.unwrap_or(w.preview.fit);
        w.preview.scale = u.scale.unwrap_or(w.preview.scale);
        if let Some(f) = u.focusable {
            w.focusable = f;
            if !f {
                self.focus.retain(|&x| x != id);
            }
        }
        Ok(())
    }

    /// Closes a window (its `onClose` is queued in `closed`). False: there was none.
    pub fn close_win(&mut self, id: u64) -> bool {
        let Some(i) = self.wins.iter().position(|w| w.id == id) else {
            return false;
        };
        self.wins.remove(i);
        self.focus.retain(|&x| x != id);
        self.closed.push(id);
        true
    }

    /// C-FILEPREVIEW: positions a shell-owned picker/preview window (docked or floating, with border).
    pub fn set_shell_layout(&mut self, id: u64, geom: Geom, dock: Option<usize>, border: bool) {
        if let Ok(w) = self.win_mut(id) {
            w.geom = geom;
            w.dock = dock;
            w.border = border;
        }
    }

    /// C-PICK-MIGRATE: removes one of the shell's own windows and its buffer at once: no `onClose` is queued
    /// (the shell has none) and the keyboard goes back as for any closed window.
    pub fn remove_shell(&mut self, win: u64, buf: u64) {
        self.wins.retain(|w| w.id != win);
        self.focus.retain(|&x| x != win);
        if self.bufs.get(&buf).is_some_and(|b| !b.script) {
            self.bufs.remove(&buf);
        }
    }

    /// C-PICK-MIGRATE: the page buffer window `id` shows live (an interactive page window), if it is one.
    pub fn interactive_page(&self, id: u64) -> Option<u32> {
        let w = self.win(id)?;
        match w.content {
            Content::Page(n) if w.interactive => Some(n),
            _ => None,
        }
    }

    /// C-PICK-MIGRATE: the interactive page windows, bottom to top, with their page buffers.
    pub fn page_views(&self) -> Vec<(u64, u32)> {
        self.stacking()
            .into_iter()
            .filter_map(|id| self.interactive_page(id).map(|n| (id, n)))
            .collect()
    }

    /// C-PICK-MIGRATE: window `win` shows page buffer `num` (the shell's own switch: no check).
    pub fn show_page(&mut self, win: u64, num: u32) {
        if let Ok(w) = self.win_mut(win) {
            w.content = Content::Page(num);
        }
    }

    /// C-PICK-MIGRATE: where an interactive page window's page goes: its rectangle less the border (1 px)
    /// and the title row. None: closed, or no room left.
    pub fn inner_rect(&self, layout: &Layout, id: u64) -> Option<Rectangle<i32, Logical>> {
        let w = self.win(id)?;
        let r = self.rect(layout, id)?;
        let b = w.border as i32;
        let t = if w.title.is_empty() { 0 } else { PICKER_ROW_H };
        let (iw, ih) = (r.size.w - 2 * b, r.size.h - 2 * b - t);
        (iw > 0 && ih > 0).then(|| Rectangle::new((r.loc.x + b, r.loc.y + b + t).into(), (iw, ih).into()))
    }

    /// Gives window `id` the keyboard.
    pub fn focus(&mut self, id: u64) -> Result<(), String> {
        let w = self.win_mut(id)?;
        if !w.focusable {
            return Err(format!("floating window {id} is not focusable"));
        }
        self.focus.retain(|&x| x != id);
        self.focus.push(id);
        Ok(())
    }

    /// Takes the keyboard from window `id` (if it had it, the window focused before it gets it back).
    pub fn blur(&mut self, id: u64) {
        self.focus.retain(|&x| x != id);
    }

    /// The window with the keyboard, if any.
    pub fn focused(&self) -> Option<u64> {
        self.focus.last().copied()
    }

    #[cfg(test)]
    pub fn window_count(&self) -> usize {
        self.wins.len()
    }

    #[cfg(test)]
    pub fn buffer_count(&self) -> usize {
        self.bufs.len()
    }

    /// The windows bottom to top: by `z`, ties in the order opened.
    pub fn stacking(&self) -> Vec<u64> {
        let mut v: Vec<(i32, u64, u64)> = self.wins.iter().map(|w| (w.z, w.seq, w.id)).collect();
        v.sort();
        v.into_iter().map(|(_, _, id)| id).collect()
    }

    /// C-FLOATPAGE: the page buffers some window shows.
    pub fn shown_pages(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .wins
            .iter()
            .filter_map(|w| match w.content {
                Content::Page(n) => Some(n),
                Content::Text(_) => None,
            })
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Window `id`'s rectangle in this layout (None: closed, or nothing of it is on the page).
    pub fn rect(&self, layout: &Layout, id: u64) -> Option<Rectangle<i32, Logical>> {
        rect_of(layout, self.win(id)?)
    }

    /// The topmost window under `p`.
    pub fn hit(&self, layout: &Layout, p: Point<f64, Logical>) -> Option<u64> {
        self.stacking()
            .into_iter()
            .rev()
            .find(|&id| self.rect(layout, id).is_some_and(|r| r.to_f64().contains(p)))
    }

    /// What window `id` shows in this layout, and where (a page buffer: as if it had a picture).
    #[cfg(test)]
    pub fn view(&mut self, layout: &Layout, id: u64) -> Option<(Rectangle<i32, Logical>, WinView)> {
        self.view_with(layout, id, &|_| None)
    }

    /// What window `id` shows in this layout, and where. Keeps the selected line visible (unless the
    /// buffer's scroll is pinned), moving the first line shown as little as possible. A page buffer:
    /// `look(n)` is its placeholder's lines, None when its picture is drawn.
    pub fn view_with(
        &mut self,
        layout: &Layout,
        id: u64,
        look: &dyn Fn(u32) -> Option<Vec<Line>>,
    ) -> Option<(Rectangle<i32, Logical>, WinView)> {
        let focused = self.focused() == Some(id);
        let i = self.wins.iter().position(|w| w.id == id)?;
        let rect = rect_of(layout, &self.wins[i])?;
        let w = &self.wins[i];
        let buf = match w.content {
            Content::Text(b) => b,
            Content::Page(n) => {
                // C-PICK-MIGRATE: an interactive window's page is drawn by the compositor in its interior.
                let rows = if w.interactive { Vec::new() } else { look(n).unwrap_or_default() };
                let view = WinView {
                    interactive: w.interactive,
                    title: w.title.clone(),
                    border: w.border,
                    focused,
                    prompt: None,
                    rows: rows.into_iter().map(|l| (l, false)).collect(),
                    top: 0,
                    page: Some(n),
                    look: Look::Spans,
                };
                return Some((rect, view));
            }
        };
        let b = self.bufs.get(&buf)?;
        let head = !w.title.is_empty() || matches!(b.look, Look::Picker { .. });
        let room = line_rows(rect.size.h, head, b.editable, w.border);
        let n = b.lines.len();
        let top = match b.scroll {
            Some(s) => s.min(n.saturating_sub(1)),
            None => {
                let mut t = w.top;
                if let Some(sel) = b.selected.filter(|&s| s < n) {
                    t = crate::picker::scroll_top(t, sel, room);
                }
                t.min(n.saturating_sub(room))
            }
        };
        let rows = b
            .lines
            .iter()
            .enumerate()
            .skip(top)
            .take(room)
            .map(|(j, l)| (l.clone(), b.selected == Some(j)))
            .collect();
        let view = WinView {
            title: w.title.clone(),
            border: w.border,
            focused,
            prompt: b.editable.then(|| (b.prompt.clone(), b.edit.text.clone(), b.edit.cursor)),
            rows,
            top,
            page: None,
            look: b.look.clone(),
            interactive: false,
        };
        self.wins[i].top = top;
        Some((rect, view))
    }

    /// `:source`: every window and buffer a script made goes, without `onClose` (the runtime that would
    /// run it is being replaced). The shell's own stay.
    pub fn close_script_owned(&mut self) {
        self.wins.retain(|w| !w.script);
        self.bufs.retain(|_, b| !b.script);
        let wins = &self.wins;
        self.focus.retain(|id| wins.iter().any(|w| w.id == *id));
        self.closed.clear();
    }

    /// The windows for the shell's log (the live check reads it): bottom to top, `*` the focused one.
    /// Empty when none is open. Built-in picker/preview windows are not listed (`Keys::pick_log` says it).
    pub fn log(&self) -> String {
        let picker = |id: u64| self.win(id).is_some_and(|w| w.dock.is_some() || (!w.script && !w.focusable));
        let order: Vec<u64> = self.stacking().into_iter().filter(|&id| !picker(id)).collect();
        if order.is_empty() {
            return String::new();
        }
        let f = self.focused();
        let ids: Vec<String> = order
            .into_iter()
            .map(|id| if Some(id) == f { format!("{id}*") } else { id.to_string() })
            .collect();
        format!(" floats [{}]", ids.join(","))
    }
}

/// What a window shows (compared to skip repainting an unchanged one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinView {
    pub title: String,
    pub border: bool,
    pub focused: bool,
    /// An editable buffer's prompt, text and cursor (byte offset in the text).
    pub prompt: Option<(String, String, usize)>,
    /// The lines shown, top to bottom, and whether each is the selected one.
    pub rows: Vec<(Line, bool)>,
    /// The buffer line the first row is.
    pub top: usize,
    /// C-FLOATPAGE: the page buffer shown (`rows` is then its placeholder, empty when its picture is drawn).
    pub page: Option<u32>,
    /// C-PICK-MIGRATE: how the rows are drawn.
    pub look: Look,
    /// C-PICK-MIGRATE: an interactive page window: only its border and title are painted, its interior is
    /// left clear (the live page is under it).
    pub interactive: bool,
}

/// C-FLOATPAGE: what a window showing page buffer `num` paints itself, None when the page's picture is drawn
/// instead. `buf` is the buffer (None: closed); `picture` whether its page has a committed surface. A
/// crashed page shows its placeholder even with an old picture.
pub fn placeholder(num: u32, buf: Option<&crate::buffers::BufferInfo>, picture: bool) -> Option<Vec<Line>> {
    let Some(b) = buf else {
        return Some(vec![plain(&format!("[buffer {num} is closed]"))]);
    };
    if picture && !b.crashed {
        return None;
    }
    let status = if b.crashed {
        "crashed (:refresh reloads it)"
    } else if b.loading {
        "loading"
    } else {
        "no picture yet"
    };
    let name = if !b.title.is_empty() {
        b.title.clone()
    } else if !b.url.is_empty() {
        b.url.clone()
    } else {
        "[No Name]".to_string()
    };
    let dim = |t: String| {
        vec![Span {
            text: one_row(&t),
            fg: Some(GHOST_FG),
            bg: None,
        }]
    };
    Some(vec![
        plain(&format!("{num} {name}")),
        dim(b.url.clone()),
        dim(format!("[{status}]")),
    ])
}

// ---------- geometry (logical px; drawn at the window's scale as the picker is) ----------

/// The rectangle of a window with geometry `g`: ratios of the page area, each edge rounded on its own, cut
/// at the page's right and bottom edges. None when nothing of it is left.
pub fn win_rect(layout: &Layout, g: Geom) -> Option<Rectangle<i32, Logical>> {
    let page = layout.page();
    let (pw, ph) = (page.size.w as f64, page.size.h as f64);
    let x0 = (g.x * pw).round() as i32;
    let y0 = (g.y * ph).round() as i32;
    let x1 = ((g.x + g.w).min(1.0) * pw).round() as i32;
    let y1 = ((g.y + g.h).min(1.0) * ph).round() as i32;
    if x1 - x0 < 1 || y1 - y0 < 1 {
        return None;
    }
    Some(Rectangle::new((page.loc.x + x0, page.loc.y + y0).into(), (x1 - x0, y1 - y0).into()))
}

/// A window's rectangle in this layout: C-PICK-MIGRATE a docked one's (`dock_rect`), else its `geom`'s.
fn rect_of(layout: &Layout, w: &FloatWin) -> Option<Rectangle<i32, Logical>> {
    match w.dock {
        Some(rows) => dock_rect(layout, rows),
        None => win_rect(layout, w.geom),
    }
}

/// C-PICK-MIGRATE (the picker's rectangle since C-PICK): the page's width, `rows` `PICKER_ROW_H` rows tall,
/// its bottom on the page's bottom edge (right above the status bar). None when it is taller than the page.
pub fn dock_rect(layout: &Layout, rows: usize) -> Option<Rectangle<i32, Logical>> {
    let page = layout.page();
    let h = rows as i32 * PICKER_ROW_H;
    if h > page.size.h || rows == 0 {
        return None;
    }
    Some(Rectangle::new(
        (page.loc.x, page.loc.y + page.size.h - h).into(),
        (page.size.w, h).into(),
    ))
}

/// How many buffer lines fit in a window `h` logical px tall: whole `PICKER_ROW_H` rows inside the border,
/// less the title row and the prompt row.
pub fn line_rows(h: i32, title: bool, editable: bool, border: bool) -> usize {
    let inner = h - if border { 2 } else { 0 };
    let total = (inner / PICKER_ROW_H).max(0) as usize;
    total.saturating_sub(title as usize + editable as usize)
}

// ---------- keys ----------

/// A key press in Vim's notation, as `onKey` gets it: `j`, `J`, `<lt>`, `<Space>`, `<CR>`, `<Esc>`,
/// `<Tab>`, `<S-Tab>`, `<BS>`, `<Del>`, `<Up>`, `<Down>`, `<Left>`, `<Right>`, `<Home>`, `<End>`,
/// `<PageUp>`, `<PageDown>`, `<Insert>`, `<F1>`..`<F12>`, and with modifiers `<C-n>`, `<A-x>`,
/// `<C-Down>`, `<S-Up>` (Shift is named only on keys that type nothing; a letter under Ctrl is lower case).
/// None: a modifier's own press, a key with Super, or a key that is none of these.
pub fn key_notation(key: &KeyInput) -> Option<String> {
    use Keysym as K;
    if is_modifier_sym(key.sym) || key.logo {
        return None;
    }
    let s = key.sym;
    let f = [
        K::F1,
        K::F2,
        K::F3,
        K::F4,
        K::F5,
        K::F6,
        K::F7,
        K::F8,
        K::F9,
        K::F10,
        K::F11,
        K::F12,
    ];
    let fname;
    let named = match s {
        _ if s == K::Return || s == K::KP_Enter => Some("CR"),
        _ if s == K::Escape => Some("Esc"),
        _ if s == K::Tab => Some("Tab"),
        _ if s == K::ISO_Left_Tab => Some("Tab"),
        _ if s == K::BackSpace => Some("BS"),
        _ if s == K::Delete || s == K::KP_Delete => Some("Del"),
        _ if s == K::Up || s == K::KP_Up => Some("Up"),
        _ if s == K::Down || s == K::KP_Down => Some("Down"),
        _ if s == K::Left || s == K::KP_Left => Some("Left"),
        _ if s == K::Right || s == K::KP_Right => Some("Right"),
        _ if s == K::Home || s == K::KP_Home => Some("Home"),
        _ if s == K::End || s == K::KP_End => Some("End"),
        _ if s == K::Page_Up || s == K::KP_Page_Up => Some("PageUp"),
        _ if s == K::Page_Down || s == K::KP_Page_Down => Some("PageDown"),
        _ if s == K::Insert || s == K::KP_Insert => Some("Insert"),
        _ if s == K::space => Some("Space"),
        _ => match f.iter().position(|&k| k == s) {
            Some(i) => {
                fname = format!("F{}", i + 1);
                Some(fname.as_str())
            }
            None => None,
        },
    };
    let mut mods = String::new();
    if key.ctrl {
        mods.push_str("C-");
    }
    if key.alt {
        mods.push_str("A-");
    }
    if let Some(name) = named {
        if key.shift || s == K::ISO_Left_Tab {
            mods.push_str("S-");
        }
        return Some(format!("<{mods}{name}>"));
    }
    let c = key.ch?;
    let c = if key.ctrl { c.to_ascii_lowercase() } else { c };
    let text = if c == '<' { "lt".to_string() } else { c.to_string() };
    if mods.is_empty() {
        return Some(if c == '<' { "<lt>".to_string() } else { text });
    }
    Some(format!("<{mods}{text}>"))
}

fn plain_esc(key: &KeyInput) -> bool {
    key.sym == Keysym::Escape && !key.ctrl && !key.alt && !key.logo
}

impl Keys {
    /// A floating window has the keyboard and takes the keys itself. C-PICK-MIGRATE: an interactive page
    /// window does not: its buffer is the current one and keys are as on any page (`Keys::view_sync`).
    pub fn float_focused(&self) -> bool {
        let f = self.floats.borrow();
        f.focused().is_some_and(|id| f.interactive_page(id).is_none())
    }

    /// A key press while a floating window has the keyboard (KEYS.md "Floating windows", T200-T206):
    /// 1. the buffer's `onKey(key)`; `true` back: done;
    /// 2. a buffer that is not editable: `:` opens the `:` line (`:q` there closes this window);
    /// 3. Esc (not taken by `onKey`) closes the window, whatever the script did (T203);
    /// 4. an editable buffer: the prompt's editing keys (the `:` line's), then `onChange(text)`;
    /// 5. anything else is swallowed: the page never gets a key.
    pub(crate) fn float_key(&mut self, key: &KeyInput) {
        if is_modifier_sym(key.sym) {
            return;
        }
        let Some(win) = self.floats.borrow().focused() else { return };
        let Some(content) = self.floats.borrow().win(win).map(|w| w.content) else {
            return;
        };
        // C-FLOATPAGE: a page buffer's window has no onKey and no editor: Esc and `:` only; nothing typed
        // reaches that page.
        let Content::Text(buf) = content else {
            if plain_esc(key) {
                self.close_float(win);
            } else if !key.ctrl && !key.alt && !key.logo && key.ch == Some(':') {
                self.open_line_with("");
            }
            return;
        };
        if let Some(notation) = key_notation(key) {
            let cb = self.scripts.as_ref().and_then(|s| s.float_callbacks().borrow().on_key(buf));
            if let Some(f) = cb {
                self.script_sync();
                if let Some(s) = self.scripts.as_mut() {
                    let (taken, r) = s.call_float(f, Some(notation));
                    self.finish_script_call(r);
                    if taken {
                        return;
                    }
                }
                // The callback moved the keyboard (closed this window, focused another): the key is spent.
                if self.floats.borrow().focused() != Some(win) {
                    return;
                }
            }
        }
        let editable = self.floats.borrow().buf(buf).is_some_and(|b| b.editable);
        let plain = !key.ctrl && !key.alt && !key.logo;
        if plain_esc(key) {
            self.close_float(win);
        } else if !editable && plain && key.ch == Some(':') {
            self.open_line_with("");
        } else if editable {
            self.float_edit(buf, key);
        }
    }

    /// The prompt editor of buffer `buf`: the `:` line's editing keys (Left/Right, Home/End, Backspace,
    /// Ctrl-w, Ctrl-u, the paste chords, typed characters) on the buffer's text; `onChange` when it changed.
    fn float_edit(&mut self, buf: u64, key: &KeyInput) {
        let Some(edit) = self.floats.borrow().buf(buf).map(|b| b.edit.clone()) else {
            return;
        };
        let before = edit.text.clone();
        let saved = std::mem::replace(&mut self.line, edit);
        let s = key.sym;
        if s == Keysym::Right || s == Keysym::KP_Right {
            self.line.move_right();
        } else if s == Keysym::End || s == Keysym::KP_End {
            self.line.cursor = self.line.text.len();
        } else if !matches!(s, Keysym::Return | Keysym::KP_Enter | Keysym::Tab | Keysym::ISO_Left_Tab) {
            self.line_edit_key(key);
        }
        let edit = std::mem::replace(&mut self.line, saved);
        let text = edit.text.clone();
        if let Some(b) = self.floats.borrow_mut().buf_mut(buf) {
            b.edit = edit;
        }
        if text == before {
            return;
        }
        let cb = self.scripts.as_ref().and_then(|s| s.float_callbacks().borrow().on_change(buf));
        if let Some(f) = cb {
            self.script_sync();
            if let Some(s) = self.scripts.as_mut() {
                let (_, r) = s.call_float(f, Some(text));
                self.finish_script_call(r);
            }
        }
    }

    /// Closes floating window `id` and runs its `onClose` (T202).
    pub fn close_float(&mut self, id: u64) {
        self.floats.borrow_mut().close_win(id);
        self.float_sync();
    }

    /// `:q` / `:quit` with a floating window focused closes it (T204). False: none is focused.
    pub(crate) fn close_focused_float(&mut self) -> bool {
        let Some(id) = self.floats.borrow().focused() else {
            return false;
        };
        self.close_float(id);
        true
    }

    /// After a script call or a window closed: the `onClose` of every window closed meanwhile (each may close
    /// more), then the mode: a focused window means NORMAL (the keys are the window's, not a field's).
    pub(crate) fn float_sync(&mut self) {
        loop {
            let closed = std::mem::take(&mut self.floats.borrow_mut().closed);
            for &id in &closed {
                let cb = self
                    .scripts
                    .as_ref()
                    .and_then(|s| s.float_callbacks().borrow_mut().take_on_close(id));
                if let Some(f) = cb {
                    self.effects.push(crate::keys::Effect::Log(format!("float {id}: onClose")));
                    self.script_sync();
                    if let Some(s) = self.scripts.as_mut() {
                        let (_, r) = s.call_float(f, None);
                        self.finish_script_call(r);
                    }
                }
            }
            // C-PICK-MIGRATE: the buffer current is the one the keyboard is on; `:help`'s page goes with
            // its window.
            self.view_sync();
            for &id in &closed {
                self.help_closed(id);
            }
            if self.floats.borrow().closed.is_empty() {
                break;
            }
        }
        if self.key_mode == KeyMode::Input && self.float_focused() && self.vim_mode == VimMode::Normal {
            self.set_key_mode(KeyMode::Normal);
        }
    }

    /// A mouse press at `pos` (T205, T206). Over a floating window: kept from the page (returns true), and a
    /// focusable window gets the keyboard. Elsewhere, with a window focused: its `onOutsideClick`, or without
    /// one the window closes; the click goes on to the page.
    pub fn float_click(&mut self, layout: &Layout, pos: Point<f64, Logical>) -> bool {
        let (hit, focused) = {
            let f = self.floats.borrow();
            (f.hit(layout, pos), f.focused())
        };
        if let Some(id) = hit {
            if focused != Some(id) && self.floats.borrow().win(id).is_some_and(|w| w.focusable) {
                let _ = self.floats.borrow_mut().focus(id);
                self.float_sync();
            }
            // C-PICK-MIGRATE (T254): a press inside an interactive page window is its page's.
            let f = self.floats.borrow();
            let inside = f.interactive_page(id).is_some() && f.inner_rect(layout, id).is_some_and(|r| r.to_f64().contains(pos));
            return !inside;
        }
        let Some(id) = focused else { return false };
        let cb = self.scripts.as_ref().and_then(|s| s.float_callbacks().borrow().on_outside(id));
        // C-PICK-MIGRATE: a click outside an interactive page window takes the keyboard from it (to the page
        // clicked); it stays open.
        if cb.is_none() && self.floats.borrow().interactive_page(id).is_some() {
            self.floats.borrow_mut().blur(id);
            self.float_sync();
            return false;
        }
        match cb {
            Some(f) => {
                self.script_sync();
                if let Some(s) = self.scripts.as_mut() {
                    let (_, r) = s.call_float(f, None);
                    self.finish_script_call(r);
                }
            }
            None => self.close_float(id),
        }
        false
    }

    /// The floating windows for the shell's log (empty when none is open).
    pub fn float_log(&self) -> String {
        self.floats.borrow().log()
    }

    /// C-PICK-MIGRATE: the interactive page window with the keyboard, if any: its buffer is the current one
    /// (`url`, `title`, the search, the mode, every page command are its page's), and `under` is the buffer
    /// on screen under the windows, current again when the keyboard leaves it. Brings `view` in line with
    /// the focus: called after anything that may move it (`float_sync`).
    pub(crate) fn view_sync(&mut self) {
        let want = {
            let f = self.floats.borrow();
            f.focused().and_then(|w| f.interactive_page(w).map(|n| (w, n)))
        };
        // A window on a buffer that is gone closes (its onClose runs in `float_sync`).
        if let Some((w, n)) = want {
            if self.buffers.get(n).is_none() {
                self.floats.borrow_mut().close_win(w);
                return self.view_sync();
            }
        }
        if self.view.map(|v| (v.win, v.num)) == want {
            return;
        }
        let under = match self.view.take() {
            Some(v) => v.under,
            None => self.buffers.current,
        };
        match want {
            Some((win, num)) if num != under => {
                self.switch_view(num);
                self.view = Some(View { win, num, under });
            }
            // The window shows the buffer on screen itself: nothing to switch.
            Some(_) | None => {
                let back = if self.buffers.get(under).is_some() {
                    under
                } else {
                    self.buffers.step(under, 1)
                };
                self.switch_view(back);
            }
        }
    }

    /// C-PICK-MIGRATE: `switch_to` from buffer `left` to `num` while an interactive page window shows `left`
    /// (`:b N`, `:bn` in it): the window shows `num` now, as a Neovim window does; `num` being the buffer under
    /// the windows, the window closes instead (one page cannot be in two places).
    pub(crate) fn view_follow(&mut self, left: u32, num: u32) {
        let Some(v) = self.view.filter(|v| v.num == left) else { return };
        if num == v.under {
            self.view = None;
            self.close_float(v.win);
            return;
        }
        self.floats.borrow_mut().show_page(v.win, num);
        self.view = Some(View { num, ..v });
    }

    /// C-PICK-MIGRATE: the buffer whose page fills the page area: the one under an interactive page window
    /// that has the keyboard, else the current one.
    pub fn main_buffer(&self) -> u32 {
        self.view.map_or(self.buffers.current, |v| v.under)
    }

    /// C-PICK-MIGRATE: the interactive page window with the keyboard, if any.
    pub fn view_window(&self) -> Option<u64> {
        self.view.map(|v| v.win)
    }

    /// `:help` (C-PICK-MIGRATE, KEYS.md T250): the help page in Chromium, in an unlisted buffer shown in an
    /// interactive floating window that covers the whole page area (no border, no title; the status bar
    /// stays), with the keyboard. The buffer under it is left as it is. Open already: it gets the keyboard
    /// again.
    pub fn help_open(&mut self) {
        if let Some((win, _)) = self.help {
            if self.floats.borrow().win(win).is_some() {
                let _ = self.floats.borrow_mut().focus(win);
                self.float_sync();
                return;
            }
        }
        let url = self.help_url.clone();
        if url.is_empty() {
            self.fail("web: no help page (it could not be written at start)".to_string());
            return;
        }
        let (num, req) = self.buffers.open(&url);
        if let Some(b) = self.buffers.get_mut(num) {
            b.unlisted = true;
        }
        let opts = WinOpts {
            geom: Geom {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            border: false,
            ..WinOpts::default()
        };
        let opened = self.floats.borrow_mut().open_win(Content::Page(num), opts, false);
        match opened {
            Ok(win) => {
                self.effects
                    .push(crate::keys::Effect::Send(crate::protocol::Command::NewTab { req, url: Some(url) }));
                self.help = Some((win, num));
                self.float_sync();
            }
            Err(e) => {
                self.buffers.remove(num);
                self.fail(format!("web: :help: {e}"));
            }
        }
    }

    /// C-PICK-MIGRATE (T252): window `win` closed; when it was `:help`'s, its unlisted buffer goes and its
    /// page is closed (`close-tab`).
    pub(crate) fn help_closed(&mut self, win: u64) {
        let Some((w, num)) = self.help else { return };
        if w != win {
            return;
        }
        self.help = None;
        if self.buffers.get(num).is_none_or(|b| !b.unlisted) {
            return;
        }
        if self.buffers.current == num {
            let back = self.buffers.alternate.unwrap_or_else(|| self.buffers.step(num, 1));
            self.switch_view(back);
        }
        if let Some(tab) = self.buffers.remove(num) {
            self.effects
                .push(crate::keys::Effect::Send(crate::protocol::Command::CloseTab { tab }));
        }
    }
}

/// C-PICK-MIGRATE: an interactive page window with the keyboard (`Keys::view_sync`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub win: u64,
    /// The buffer it shows, current while it has the keyboard.
    pub num: u32,
    /// The buffer on screen under the floating windows.
    pub under: u32,
}

// ---------- the script side ----------

type Cb = Persistent<Function<'static>>;

#[derive(Default)]
struct BufCbs {
    on_key: Option<Cb>,
    on_change: Option<Cb>,
}

#[derive(Default)]
struct WinCbs {
    on_close: Option<Cb>,
    on_outside: Option<Cb>,
}

/// The script's callbacks per buffer and window. Kept by `Scripts` (persistent JS values must go before the
/// runtime does; `clear` in its `Drop`).
#[derive(Default)]
pub struct Callbacks {
    bufs: HashMap<u64, BufCbs>,
    wins: HashMap<u64, WinCbs>,
}

impl Callbacks {
    pub fn clear(&mut self) {
        self.bufs.clear();
        self.wins.clear();
    }

    pub fn on_key(&self, buf: u64) -> Option<Cb> {
        self.bufs.get(&buf).and_then(|b| b.on_key.clone())
    }

    pub fn on_change(&self, buf: u64) -> Option<Cb> {
        self.bufs.get(&buf).and_then(|b| b.on_change.clone())
    }

    pub fn on_outside(&self, win: u64) -> Option<Cb> {
        self.wins.get(&win).and_then(|w| w.on_outside.clone())
    }

    /// The window is gone: its callbacks go, `onClose` is handed back to be called.
    pub fn take_on_close(&mut self, win: u64) -> Option<Cb> {
        self.wins.remove(&win).and_then(|w| w.on_close)
    }
}

type Shared = Rc<RefCell<Floats>>;
type SharedCbs = Rc<RefCell<Callbacks>>;

fn type_error(ctx: &Ctx<'_>, msg: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, msg)
}

/// An options argument: undefined or a plain object.
fn options<'js>(ctx: &Ctx<'js>, v: Option<Value<'js>>, what: &str) -> rquickjs::Result<Option<Object<'js>>> {
    match v {
        None => Ok(None),
        Some(v) if v.is_undefined() => Ok(None),
        Some(v) if v.is_object() && !v.is_array() && !v.is_function() => Ok(v.as_object().cloned()),
        Some(v) => Err(type_error(
            ctx,
            &format!("{what}: options must be an object, not {}", v.type_name()),
        )),
    }
}

/// Property `key` of `o`, undefined when missing.
fn prop<'js>(o: &Object<'js>, key: &str) -> rquickjs::Result<Value<'js>> {
    o.get::<_, Value>(key)
}

fn opt_bool(ctx: &Ctx<'_>, o: &Object<'_>, key: &str, what: &str) -> rquickjs::Result<Option<bool>> {
    let v = prop(o, key)?;
    if v.is_undefined() {
        return Ok(None);
    }
    v.as_bool()
        .map(Some)
        .ok_or_else(|| type_error(ctx, &format!("{what}: {key} must be true or false")))
}

fn opt_string(ctx: &Ctx<'_>, o: &Object<'_>, key: &str, what: &str) -> rquickjs::Result<Option<String>> {
    let v = prop(o, key)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_string() {
        Some(s) => Ok(Some(s.to_string()?)),
        None => Err(type_error(ctx, &format!("{what}: {key} must be a string"))),
    }
}

fn opt_func<'js>(ctx: &Ctx<'js>, o: &Object<'js>, key: &str, what: &str) -> rquickjs::Result<Option<Cb>> {
    let v = prop(o, key)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_function() {
        Some(f) => Ok(Some(Persistent::save(ctx, f.clone()))),
        None => Err(type_error(ctx, &format!("{what}: {key} must be a function"))),
    }
}

/// A geometry ratio: a number from 0 to 1.
fn opt_ratio(ctx: &Ctx<'_>, o: &Object<'_>, key: &str, what: &str) -> rquickjs::Result<Option<f64>> {
    let v = prop(o, key)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_number().filter(|n| (0.0..=1.0).contains(n)) {
        Some(n) => Ok(Some(n)),
        None => Err(type_error(
            ctx,
            &format!("{what}: {key} must be a number from 0 to 1 (a ratio of the page area)"),
        )),
    }
}

fn opt_int(ctx: &Ctx<'_>, o: &Object<'_>, key: &str, what: &str) -> rquickjs::Result<Option<i32>> {
    let v = prop(o, key)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_number().filter(|n| n.fract() == 0.0 && n.abs() <= 1_000_000.0) {
        Some(n) => Ok(Some(n as i32)),
        None => Err(type_error(ctx, &format!("{what}: {key} must be an integer"))),
    }
}

/// A row index argument: a non-negative integer, or null (none).
fn index_or_null(ctx: &Ctx<'_>, v: &Value<'_>, what: &str) -> rquickjs::Result<Option<usize>> {
    if v.is_null() || v.is_undefined() {
        return Ok(None);
    }
    match v.as_number().filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= u32::MAX as f64) {
        Some(n) => Ok(Some(n as usize)),
        None => Err(type_error(ctx, &format!("{what}: a line index (an integer from 0) or null"))),
    }
}

/// A colour: `[r, g, b]` (integers 0-255) or `"#rrggbb"`.
fn color_of(ctx: &Ctx<'_>, v: &Value<'_>, what: &str) -> rquickjs::Result<Option<Rgb>> {
    if v.is_undefined() || v.is_null() {
        return Ok(None);
    }
    let bad = || type_error(ctx, &format!("{what}: a colour is [r, g, b] (0-255) or \"#rrggbb\""));
    if let Some(s) = v.as_string() {
        let s = s.to_string()?;
        let hex = s
            .strip_prefix('#')
            .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(h) = hex else { return Err(bad()) };
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
        return Ok(Some((byte(0), byte(2), byte(4))));
    }
    let Some(a) = v.as_array() else { return Err(bad()) };
    if a.len() != 3 {
        return Err(bad());
    }
    let mut c = [0u8; 3];
    for (i, slot) in c.iter_mut().enumerate() {
        let n: Value = a.get(i)?;
        let n = n
            .as_number()
            .filter(|n| n.fract() == 0.0 && (0.0..=255.0).contains(n))
            .ok_or_else(bad)?;
        *slot = n as u8;
    }
    Ok(Some((c[0], c[1], c[2])))
}

/// `setLines`/`appendLines`'s argument: an array of lines, each a string or an array of spans
/// `{ text, fg?, bg? }`.
fn lines_of(ctx: &Ctx<'_>, v: &Value<'_>, what: &str) -> rquickjs::Result<Vec<Line>> {
    let Some(arr) = v.as_array() else {
        return Err(type_error(ctx, &format!("{what}: lines must be an array")));
    };
    if arr.len() > FLOAT_MAX_LINES {
        return Err(Exception::throw_range(
            ctx,
            &format!("{what}: more than FLOAT_MAX_LINES ({FLOAT_MAX_LINES}) lines"),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for i in 0..arr.len() {
        let line: Value = arr.get(i)?;
        if let Some(s) = line.as_string() {
            out.push(plain(&s.to_string()?));
            continue;
        }
        let bad_line = || {
            type_error(
                ctx,
                &format!("{what}: line {i} must be a string or an array of {{ text, fg?, bg? }} spans"),
            )
        };
        let Some(spans) = line.as_array() else { return Err(bad_line()) };
        let mut l = Vec::with_capacity(spans.len());
        for j in 0..spans.len() {
            let span: Value = spans.get(j)?;
            let Some(o) = span.as_object().filter(|_| !span.is_array() && !span.is_function()) else {
                return Err(bad_line());
            };
            let text = match prop(o, "text")?.as_string() {
                Some(s) => one_row(&s.to_string()?),
                None => return Err(type_error(ctx, &format!("{what}: line {i} span {j}: text must be a string"))),
            };
            let fg = color_of(ctx, &prop(o, "fg")?, what)?;
            let bg = color_of(ctx, &prop(o, "bg")?, what)?;
            l.push(Span { text, fg, bg });
        }
        out.push(l);
    }
    Ok(out)
}

/// Runs `f` on text buffer `id`, or throws when it is closed.
fn with_buf<T>(ctx: &Ctx<'_>, floats: &Shared, id: u64, what: &str, f: impl FnOnce(&mut TextBuf) -> T) -> rquickjs::Result<T> {
    let mut fl = floats.borrow_mut();
    match fl.buf_mut(id) {
        Some(b) => Ok(f(b)),
        None => Err(type_error(ctx, &format!("{what}: text buffer {id} is closed"))),
    }
}

/// What a `web.win` argument names: a text buffer's handle from `web.buffers.create` (an object with its
/// `id`), or C-FLOATPAGE a page buffer's number (`web.buffers.list()`'s `number`).
fn buf_arg(ctx: &Ctx<'_>, floats: &Shared, v: &Value<'_>, what: &str) -> rquickjs::Result<Content> {
    if let Some(n) = v.as_number() {
        let Some(num) = Some(n).filter(|n| n.fract() == 0.0 && *n >= 1.0 && *n <= u32::MAX as f64) else {
            return Err(type_error(
                ctx,
                &format!("{what}: a page buffer number is an integer from 1 (web.buffers.list()), not {n}"),
            ));
        };
        let num = num as u32;
        if !floats.borrow().pages.contains(&num) {
            return Err(type_error(ctx, &format!("{what}: no page buffer {num}")));
        }
        return Ok(Content::Page(num));
    }
    let id = v
        .as_object()
        .map(|o| prop(o, "id"))
        .transpose()?
        .and_then(|id| id.as_number())
        .filter(|n| n.fract() == 0.0 && *n >= 1.0)
        .ok_or_else(|| {
            type_error(
                ctx,
                &format!("{what}: not a buffer (pass a text buffer from web.buffers.create() or a page buffer's number)"),
            )
        })? as u64;
    // The shell's own buffers (a picker's, `:help`'s) are not the scripts' to show.
    if !floats.borrow().buf(id).is_some_and(|b| b.script) {
        return Err(type_error(ctx, &format!("{what}: text buffer {id} is closed")));
    }
    Ok(Content::Text(id))
}

/// C-FLOATPAGE: the `preview` option, `{ fit?, scale? }`: `fit` `"crop"` or `"contain"`, `scale` a number
/// above 0 and at most `PREVIEW_MAX_SCALE`.
fn opt_preview(ctx: &Ctx<'_>, o: &Object<'_>, what: &str) -> rquickjs::Result<(Option<Fit>, Option<f64>)> {
    let v = prop(o, "preview")?;
    if v.is_undefined() {
        return Ok((None, None));
    }
    let Some(p) = v.as_object().filter(|_| !v.is_array() && !v.is_function()) else {
        return Err(type_error(
            ctx,
            &format!("{what}: preview must be an object {{ fit?, scale? }}, not {}", v.type_name()),
        ));
    };
    let fit = match opt_string(ctx, p, "fit", &format!("{what}: preview"))?.as_deref() {
        None => None,
        Some("crop") => Some(Fit::Crop),
        Some("contain") => Some(Fit::Contain),
        Some(other) => {
            return Err(type_error(
                ctx,
                &format!("{what}: preview.fit must be \"crop\" or \"contain\", not {other:?}"),
            ))
        }
    };
    let s = prop(p, "scale")?;
    let scale = if s.is_undefined() {
        None
    } else {
        match s.as_number().filter(|n| *n > 0.0 && *n <= PREVIEW_MAX_SCALE) {
            Some(n) => Some(n),
            None => {
                return Err(type_error(
                    ctx,
                    &format!("{what}: preview.scale must be a number above 0 and at most {PREVIEW_MAX_SCALE}"),
                ))
            }
        }
    };
    Ok((fit, scale))
}

/// `web.buffers.create` on the `web.buffers` object (before it is frozen).
pub fn install_create<'js>(ctx: &Ctx<'js>, buffers: &Object<'js>, floats: &Shared, cbs: &SharedCbs) -> rquickjs::Result<()> {
    let (fl, cb) = (floats.clone(), cbs.clone());
    let create = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, opts: Opt<Value<'js>>| -> rquickjs::Result<Object<'js>> {
            const WHAT: &str = "web.buffers.create";
            let o = options(&ctx, opts.0, WHAT)?;
            let mut bo = BufOpts::default();
            let mut bcb = BufCbs::default();
            if let Some(o) = &o {
                bo.editable = opt_bool(&ctx, o, "editable", WHAT)?.unwrap_or(false);
                bo.prompt = opt_string(&ctx, o, "prompt", WHAT)?.unwrap_or_default();
                bcb.on_change = opt_func(&ctx, o, "onChange", WHAT)?;
                bcb.on_key = opt_func(&ctx, o, "onKey", WHAT)?;
            }
            let id = fl
                .borrow_mut()
                .create_buf(bo, true)
                .map_err(|m| Exception::throw_range(&ctx, &format!("{WHAT}: {m}")))?;
            cb.borrow_mut().bufs.insert(id, bcb);
            buf_handle(&ctx, id, &fl, &cb)
        },
    )?;
    buffers.set("create", create)
}

/// A text buffer's handle: `id` and its methods, frozen.
fn buf_handle<'js>(ctx: &Ctx<'js>, id: u64, floats: &Shared, cbs: &SharedCbs) -> rquickjs::Result<Object<'js>> {
    let h = Object::new(ctx.clone())?;
    h.set("id", id as f64)?;
    let fl = floats.clone();
    h.set(
        "setLines",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, lines: Value<'js>| {
            let lines = lines_of(&ctx, &lines, "setLines")?;
            with_buf(&ctx, &fl, id, "setLines", |b| b.lines = lines)
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "appendLines",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, lines: Value<'js>| {
            let lines = lines_of(&ctx, &lines, "appendLines")?;
            let room = with_buf(&ctx, &fl, id, "appendLines", |b| FLOAT_MAX_LINES.saturating_sub(b.lines.len()))?;
            if lines.len() > room {
                return Err(Exception::throw_range(
                    &ctx,
                    &format!("appendLines: more than FLOAT_MAX_LINES ({FLOAT_MAX_LINES}) lines"),
                ));
            }
            with_buf(&ctx, &fl, id, "appendLines", |b| b.lines.extend(lines))
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "clear",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            with_buf(&ctx, &fl, id, "clear", |b| b.lines.clear())
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "setSelected",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, v: Opt<Value<'js>>| {
            let v = v.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
            let sel = index_or_null(&ctx, &v, "setSelected")?;
            with_buf(&ctx, &fl, id, "setSelected", |b| b.selected = sel)
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "setScroll",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, v: Opt<Value<'js>>| {
            let v = v.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
            let top = index_or_null(&ctx, &v, "setScroll")?;
            with_buf(&ctx, &fl, id, "setScroll", |b| b.scroll = top)
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "setEditable",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, v: Value<'js>| {
            let Some(on) = v.as_bool() else {
                return Err(type_error(&ctx, "setEditable: true or false"));
            };
            with_buf(&ctx, &fl, id, "setEditable", |b| b.editable = on)
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "getText",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            with_buf(&ctx, &fl, id, "getText", |b| b.edit.text.clone())
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "setText",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, v: Value<'js>| {
            let Some(s) = v.as_string() else {
                return Err(type_error(&ctx, "setText: a string"));
            };
            let s = s.to_string()?;
            with_buf(&ctx, &fl, id, "setText", |b| {
                b.edit.clear();
                b.edit.insert_str(&s);
            })
        })?,
    )?;
    let (fl, cb) = (floats.clone(), cbs.clone());
    h.set(
        "close",
        Function::new(ctx.clone(), move || {
            // Closing twice is nothing (an onClose tearing down its siblings may race another).
            if fl.borrow_mut().close_buf(id) {
                cb.borrow_mut().bufs.remove(&id);
            }
        })?,
    )?;
    freeze(ctx, &h)?;
    Ok(h)
}

fn freeze<'js>(ctx: &Ctx<'js>, o: &Object<'js>) -> rquickjs::Result<()> {
    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    freeze.call::<_, Value>((o.clone(),))?;
    Ok(())
}

/// The geometry and look options shared by `web.win.open` and `win.update`.
fn win_update(ctx: &Ctx<'_>, o: &Object<'_>, what: &str) -> rquickjs::Result<WinUpdate> {
    let (fit, scale) = opt_preview(ctx, o, what)?;
    Ok(WinUpdate {
        fit,
        scale,
        x: opt_ratio(ctx, o, "x", what)?,
        y: opt_ratio(ctx, o, "y", what)?,
        w: opt_ratio(ctx, o, "width", what)?,
        h: opt_ratio(ctx, o, "height", what)?,
        title: opt_string(ctx, o, "title", what)?,
        border: opt_bool(ctx, o, "border", what)?,
        z: opt_int(ctx, o, "zIndex", what)?,
        focusable: opt_bool(ctx, o, "focusable", what)?,
    })
}

/// `web.win` (frozen, with `open`) on the `web` object (before it is frozen).
pub fn install_win<'js>(ctx: &Ctx<'js>, web: &Object<'js>, floats: &Shared, cbs: &SharedCbs) -> rquickjs::Result<()> {
    let win = Object::new(ctx.clone())?;
    let (fl, cb) = (floats.clone(), cbs.clone());
    win.set(
        "open",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, buf: Value<'js>, opts: Opt<Value<'js>>| -> rquickjs::Result<Object<'js>> {
                const WHAT: &str = "web.win.open";
                let buf = buf_arg(&ctx, &fl, &buf, WHAT)?;
                let o = options(&ctx, opts.0, WHAT)?;
                let mut wo = WinOpts::default();
                let mut wcb = WinCbs::default();
                let mut enter = None;
                if let Some(o) = &o {
                    let u = win_update(&ctx, o, WHAT)?;
                    let g = &mut wo.geom;
                    g.x = u.x.unwrap_or(g.x);
                    g.y = u.y.unwrap_or(g.y);
                    g.w = u.w.unwrap_or(g.w);
                    g.h = u.h.unwrap_or(g.h);
                    wo.title = u.title.unwrap_or_default();
                    wo.border = u.border.unwrap_or(true);
                    wo.z = u.z.unwrap_or(0);
                    wo.focusable = u.focusable.unwrap_or(true);
                    wo.preview.fit = u.fit.unwrap_or(wo.preview.fit);
                    wo.preview.scale = u.scale.unwrap_or(wo.preview.scale);
                    wo.interactive = opt_bool(&ctx, o, "interactive", WHAT)?.unwrap_or(true);
                    enter = opt_bool(&ctx, o, "enter", WHAT)?;
                    wcb.on_close = opt_func(&ctx, o, "onClose", WHAT)?;
                    wcb.on_outside = opt_func(&ctx, o, "onOutsideClick", WHAT)?;
                }
                wo.enter = enter.unwrap_or(wo.focusable);
                if let Content::Page(n) = buf {
                    if wo.interactive && fl.borrow().on_screen == n {
                        return Err(type_error(
                            &ctx,
                            &format!("{WHAT}: buffer {n} is on screen: show it with interactive: false (a picture), or another buffer"),
                        ));
                    }
                }
                if wo.enter && !wo.focusable {
                    return Err(type_error(
                        &ctx,
                        &format!("{WHAT}: enter: a window that is not focusable cannot be entered"),
                    ));
                }
                let id = fl
                    .borrow_mut()
                    .open_win(buf, wo, true)
                    .map_err(|m| Exception::throw_range(&ctx, &format!("{WHAT}: {m}")))?;
                cb.borrow_mut().wins.insert(id, wcb);
                win_handle(&ctx, id, &fl)
            },
        )?,
    )?;
    freeze(ctx, &win)?;
    web.set("win", win)
}

/// A floating window's handle: `id` and its methods, frozen.
fn win_handle<'js>(ctx: &Ctx<'js>, id: u64, floats: &Shared) -> rquickjs::Result<Object<'js>> {
    let h = Object::new(ctx.clone())?;
    h.set("id", id as f64)?;
    let err = |ctx: &Ctx<'js>, what: &str, m: String| type_error(ctx, &format!("{what}: {m}"));
    let fl = floats.clone();
    h.set(
        "setBuffer",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, buf: Value<'js>| {
            let buf = buf_arg(&ctx, &fl, &buf, "setBuffer")?;
            fl.borrow_mut().set_win_buf(id, buf).map_err(|m| err(&ctx, "setBuffer", m))
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "update",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, opts: Value<'js>| {
            let Some(o) = options(&ctx, Some(opts), "update")? else {
                return Ok(());
            };
            let u = win_update(&ctx, &o, "update")?;
            fl.borrow_mut().update_win(id, u).map_err(|m| err(&ctx, "update", m))
        })?,
    )?;
    let fl = floats.clone();
    h.set(
        "focus",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            fl.borrow_mut().focus(id).map_err(|m| err(&ctx, "focus", m))
        })?,
    )?;
    let fl = floats.clone();
    h.set("blur", Function::new(ctx.clone(), move || fl.borrow_mut().blur(id))?)?;
    let fl = floats.clone();
    h.set(
        "close",
        Function::new(ctx.clone(), move || {
            // Its onClose runs after this call returns (`Keys::float_sync`); closing twice is nothing.
            fl.borrow_mut().close_win(id);
        })?,
    )?;
    freeze(ctx, &h)?;
    Ok(h)
}

// ---------- drawing ----------

fn color(c: Rgb) -> cosmic_text::Color {
    cosmic_text::Color::rgb(c.0, c.1, c.2)
}

fn fill(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(c.0, c.1, c.2, 255);
    if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
    }
}

/// A window's pixels, `w` x `h` physical px at `scale`: the border (the focused window's in
/// `FLOAT_BORDER_FOCUSED`), the title row, the prompt row (with the caret when focused), then the lines,
/// the selected one on `PICKER_SEL_BG`; spans in their colours, clipped at the right edge.
pub fn paint(painter: &mut Painter, view: &WinView, w: u32, h: u32, scale: f32) -> Option<Pixmap> {
    if let Look::Picker { head } = &view.look {
        return paint_picker(painter, head, &view.rows, w, h, scale, view.border);
    }
    if let Look::FilePreview(preview) = &view.look {
        return paint_file_preview(painter, preview, w, h, scale, view.border);
    }
    if view.interactive {
        return paint_frame(painter, view, w, h, scale);
    }
    painter.scale = scale;
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let b = if view.border { scale.round().max(1.0) as u32 } else { 0 };
    let edge = if view.focused { FLOAT_BORDER_FOCUSED } else { GHOST_FG };
    pm.fill(tiny_skia::Color::from_rgba8(edge.0, edge.1, edge.2, 255));
    let (iw, ih) = (w.saturating_sub(2 * b), h.saturating_sub(2 * b));
    if iw == 0 || ih == 0 {
        return Some(pm);
    }
    fill(&mut pm, b as f32, b as f32, iw as f32, ih as f32, PICKER_BG);
    let row_h = ((PICKER_ROW_H as f32 * scale).round() as u32).max(1);
    let pad = STATUS_BAR_PAD_X * scale;
    let avail = (iw as f32 - 2.0 * pad).max(0.0);
    let bottom = b + ih;
    let mut y = b;
    // One row: drawn into its own pixmap (the painter's text is as tall as the pixmap), then copied in.
    let put = |pm: &mut Pixmap, y: &mut u32, row: Pixmap| {
        pm.draw_pixmap(
            b as i32,
            *y as i32,
            row.as_ref(),
            &PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
        *y += row_h;
    };
    let new_row = |y: u32, bg: Rgb| -> Option<Pixmap> {
        let rh = row_h.min(bottom.saturating_sub(y));
        let mut row = Pixmap::new(iw, rh.max(1))?;
        row.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
        Some(row)
    };
    if !view.title.is_empty() && y < bottom {
        let mut row = new_row(y, PICKER_BG)?;
        painter.text(&mut row, &view.title, pad, avail, color(STATUS_BAR_MODE_FG));
        put(&mut pm, &mut y, row);
    }
    if let Some((prompt, text, cursor)) = &view.prompt {
        if y < bottom {
            let mut row = new_row(y, PICKER_BG)?;
            let pw = painter.text(&mut row, prompt, pad, avail, color(GHOST_FG));
            painter.text(&mut row, text, pad + pw, (avail - pw).max(0.0), color(STATUS_BAR_FG));
            if view.focused {
                let cx = pad + pw + painter.measure(&text[..(*cursor).min(text.len())]);
                let rh = row.height() as f32;
                if cx <= pad + avail {
                    fill(
                        &mut row,
                        cx,
                        3.0 * scale,
                        (1.5 * scale).round().max(1.0),
                        (rh - 6.0 * scale).max(1.0),
                        STATUS_BAR_FG,
                    );
                }
            }
            put(&mut pm, &mut y, row);
        }
    }
    for (line, selected) in &view.rows {
        if y >= bottom {
            break;
        }
        let mut row = new_row(y, if *selected { PICKER_SEL_BG } else { PICKER_BG })?;
        let rh = row.height() as f32;
        let mut x = pad;
        for span in line {
            let room = pad + avail - x;
            if room <= 0.0 {
                break;
            }
            let sw = painter.measure(&span.text);
            if let Some(bg) = span.bg {
                fill(&mut row, x, 0.0, sw.min(room), rh, bg);
            }
            painter.text(&mut row, &span.text, x, room + 0.5, color(span.fg.unwrap_or(STATUS_BAR_FG)));
            x += sw;
        }
        put(&mut pm, &mut y, row);
    }
    Some(pm)
}

/// C-PICK-MIGRATE: an interactive page window's pixels: its border and title row as any window's, the
/// interior transparent (the live page is drawn under it).
fn paint_frame(painter: &mut Painter, view: &WinView, w: u32, h: u32, scale: f32) -> Option<Pixmap> {
    let plain = WinView {
        interactive: false,
        rows: Vec::new(),
        ..view.clone()
    };
    let mut pm = paint(painter, &plain, w, h, scale)?;
    let b = if view.border { scale.round().max(1.0) as u32 } else { 0 };
    let t = if view.title.is_empty() {
        0
    } else {
        (PICKER_ROW_H as f32 * scale).round() as u32
    };
    let (x0, y0) = (b, b + t);
    let (x1, y1) = (w.saturating_sub(b), h.saturating_sub(b));
    let stride = w as usize * 4;
    let data = pm.data_mut();
    for y in y0..y1 {
        let row = y as usize * stride;
        data[row + x0 as usize * 4..row + x1 as usize * 4].fill(0);
    }
    Some(pm)
}

/// C-PICK-MIGRATE (C-PICK's drawing, moved here from `picker.rs`): a picker's pixels, `w` x `h` physical px
/// at `scale` (sizes in config.rs are logical): the header row (`head`'s spans, `STATUS_BAR_GAP` apart, in
/// their colours), then the rows, the selected one on `PICKER_SEL_BG`; each row is its label, then its detail
/// dimmed, both elided to fit. Docked (`!border`): row i covers `[edge(i), edge(i + 1))` tiling the window.
/// Floating (`border`): 1 px border in `FLOAT_BORDER_FOCUSED` with fixed `PICKER_ROW_H` rows from the top.
fn paint_picker(painter: &mut Painter, head: &Line, rows: &[(Line, bool)], w: u32, h: u32, scale: f32, border: bool) -> Option<Pixmap> {
    use crate::statusbar::{elide_end, elide_middle};
    painter.scale = scale;
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let (pad, gap) = (STATUS_BAR_PAD_X * scale, STATUS_BAR_GAP * scale);

    let paint_row = |painter: &mut Painter, row: &mut Pixmap, i: usize, avail: f32| {
        if i == 0 {
            let mut x = pad;
            for span in head {
                let room = (pad + avail - x).max(0.0);
                x += painter.text(row, &span.text, x, room, color(span.fg.unwrap_or(STATUS_BAR_FG))) + gap;
            }
        } else {
            let line = &rows[i - 1].0;
            let label = line.first().map(|s| s.text.as_str()).unwrap_or("");
            let detail = line.get(1).map(|s| s.text.as_str()).unwrap_or("");
            let label_max = if detail.is_empty() { avail } else { avail * 0.6 };
            let label = elide_end(label, label_max, &mut |t| painter.measure(t));
            let lw = painter.text(row, &label, pad, label_max, color(STATUS_BAR_FG));
            if !detail.is_empty() {
                let x = pad + lw + gap;
                let room = (pad + avail - x).max(0.0);
                let detail = elide_middle(detail, room, &mut |t| painter.measure(t));
                painter.text(row, &detail, x, room + 0.5, color(GHOST_FG));
            }
        }
    };

    if border {
        let b = scale.round().max(1.0) as u32;
        pm.fill(tiny_skia::Color::from_rgba8(
            FLOAT_BORDER_FOCUSED.0,
            FLOAT_BORDER_FOCUSED.1,
            FLOAT_BORDER_FOCUSED.2,
            255,
        ));
        let (iw, ih) = (w.saturating_sub(2 * b), h.saturating_sub(2 * b));
        if iw == 0 || ih == 0 {
            return Some(pm);
        }
        fill(&mut pm, b as f32, b as f32, iw as f32, ih as f32, PICKER_BG);
        let row_h = ((PICKER_ROW_H as f32 * scale).round() as u32).max(1);
        let avail = (iw as f32 - 2.0 * pad).max(0.0);
        let bottom = b + ih;
        let mut y = b;
        for i in 0..=rows.len() {
            if y >= bottom {
                break;
            }
            let rh = row_h.min(bottom.saturating_sub(y)).max(1);
            let mut row = Pixmap::new(iw, rh)?;
            let selected = i > 0 && rows[i - 1].1;
            let bg = if selected { PICKER_SEL_BG } else { PICKER_BG };
            row.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
            paint_row(painter, &mut row, i, avail);
            pm.draw_pixmap(
                b as i32,
                y as i32,
                row.as_ref(),
                &PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
            y += row_h;
            if i == 0 && y < bottom {
                let div = scale.round().max(1.0);
                fill(&mut pm, b as f32, y as f32, iw as f32, div, (56, 56, 56));
                y += div as u32;
            }
        }
        return Some(pm);
    }

    pm.fill(tiny_skia::Color::from_rgba8(PICKER_BG.0, PICKER_BG.1, PICKER_BG.2, 255));
    let n = rows.len() as u32 + 1;
    let edge = |i: u32| ((i as f32 * h as f32 / n as f32).round()) as u32;
    let avail = (w as f32 - 2.0 * pad).max(0.0);
    for i in 0..n {
        let rh = edge(i + 1).saturating_sub(edge(i)).max(1);
        let mut row = Pixmap::new(w.max(1), rh)?;
        let selected = i > 0 && rows[i as usize - 1].1;
        let bg = if selected { PICKER_SEL_BG } else { PICKER_BG };
        row.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
        paint_row(painter, &mut row, i as usize, avail);
        pm.draw_pixmap(
            0,
            edge(i) as i32,
            row.as_ref(),
            &PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }
    Some(pm)
}

/// C-FILEPREVIEW: available physical pixel dimensions `(w, h)` for the image/body area inside a
/// floating preview pane of logical rectangle `rect` at `scale`.
pub fn preview_body_physical(rect: Rectangle<i32, Logical>, scale: f64, border: bool) -> (u32, u32) {
    let (_, px) = crate::picker::to_physical(rect, scale);
    let s = scale as f32;
    let b = if border { s.round().max(1.0) as u32 } else { 0 };
    let row_h = ((PICKER_ROW_H as f32 * s).round() as u32).max(1);
    let pad = (STATUS_BAR_PAD_X * s).round() as u32;
    let div = s.round().max(1.0) as u32;
    let iw = (px.w.max(1) as u32).saturating_sub(2 * b + 2 * pad);
    let ih = (px.h.max(1) as u32).saturating_sub(2 * b + 2 * row_h + div + 2 * pad);
    (iw.max(1), ih.max(1))
}

/// C-FILEPREVIEW: paints the floating file chooser's preview pane (border, title, metadata bar,
/// divider, and image / text / directory / metadata body).
fn paint_file_preview(
    painter: &mut Painter,
    preview: &crate::file_preview::FilePreview,
    w: u32,
    h: u32,
    scale: f32,
    border: bool,
) -> Option<Pixmap> {
    use crate::file_preview::PreviewBody;
    use crate::statusbar::elide_end;

    painter.scale = scale;
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let b = if border { scale.round().max(1.0) as u32 } else { 0 };
    if border {
        pm.fill(tiny_skia::Color::from_rgba8(GHOST_FG.0, GHOST_FG.1, GHOST_FG.2, 255));
    } else {
        pm.fill(tiny_skia::Color::from_rgba8(PICKER_BG.0, PICKER_BG.1, PICKER_BG.2, 255));
    }
    let (iw, ih) = (w.saturating_sub(2 * b), h.saturating_sub(2 * b));
    if iw == 0 || ih == 0 {
        return Some(pm);
    }
    fill(&mut pm, b as f32, b as f32, iw as f32, ih as f32, PICKER_BG);

    let row_h = ((PICKER_ROW_H as f32 * scale).round() as u32).max(1);
    let pad = STATUS_BAR_PAD_X * scale;
    let gap = STATUS_BAR_GAP * scale;
    let avail = (iw as f32 - 2.0 * pad).max(0.0);
    let bottom = b + ih;
    let mut y = b;

    let draw_line = |pm: &mut Pixmap, painter: &mut Painter, y: &mut u32, text: &str, fg: Rgb| {
        if *y >= bottom {
            return;
        }
        let rh = row_h.min(bottom.saturating_sub(*y)).max(1);
        if let Some(mut row) = Pixmap::new(iw, rh) {
            row.fill(tiny_skia::Color::from_rgba8(PICKER_BG.0, PICKER_BG.1, PICKER_BG.2, 255));
            let s = elide_end(text, avail, &mut |t| painter.measure(t));
            painter.text(&mut row, &s, pad, avail + 0.5, color(fg));
            pm.draw_pixmap(
                b as i32,
                *y as i32,
                row.as_ref(),
                &PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
        *y += row_h;
    };

    draw_line(&mut pm, painter, &mut y, &preview.title, STATUS_BAR_MODE_FG);
    if !preview.meta.is_empty() && y < bottom {
        draw_line(&mut pm, painter, &mut y, &preview.meta, GHOST_FG);
    }
    if y < bottom {
        let div = scale.round().max(1.0);
        fill(&mut pm, b as f32, y as f32, iw as f32, div, (56, 56, 56));
        y += div as u32;
    }

    match &preview.body {
        PreviewBody::Loading => {
            draw_line(&mut pm, painter, &mut y, "Loading preview…", GHOST_FG);
        }
        PreviewBody::Meta { note } => {
            draw_line(&mut pm, painter, &mut y, note, GHOST_FG);
        }
        PreviewBody::Text { lines, truncated } => {
            let body_h = bottom.saturating_sub(y);
            let max_rows = (body_h / row_h) as usize;
            let show_trunc = *truncated || lines.len() > max_rows;
            let take = if show_trunc {
                max_rows.saturating_sub(1).min(lines.len())
            } else {
                max_rows.min(lines.len())
            };
            for line in lines.iter().take(take) {
                draw_line(&mut pm, painter, &mut y, line, STATUS_BAR_FG);
            }
            if show_trunc && y < bottom {
                draw_line(&mut pm, painter, &mut y, "[truncated]", GHOST_FG);
            }
        }
        PreviewBody::Dir { entries, total } => {
            let body_h = bottom.saturating_sub(y);
            let max_rows = (body_h / row_h) as usize;
            let has_more = *total > entries.len().min(max_rows);
            let take = if has_more {
                max_rows.saturating_sub(1).min(entries.len())
            } else {
                max_rows.min(entries.len())
            };
            for (name, is_dir, size) in entries.iter().take(take) {
                if y >= bottom {
                    break;
                }
                let rh = row_h.min(bottom.saturating_sub(y)).max(1);
                if let Some(mut row) = Pixmap::new(iw, rh) {
                    row.fill(tiny_skia::Color::from_rgba8(PICKER_BG.0, PICKER_BG.1, PICKER_BG.2, 255));
                    if *is_dir {
                        let label = elide_end(&format!("{name}/"), avail, &mut |t| painter.measure(t));
                        painter.text(&mut row, &label, pad, avail + 0.5, color(STATUS_BAR_MODE_FG));
                    } else {
                        let detail = crate::filepick::human_size(*size);
                        let label_max = avail * 0.7;
                        let label = elide_end(name, label_max, &mut |t| painter.measure(t));
                        let lw = painter.text(&mut row, &label, pad, label_max, color(STATUS_BAR_FG));
                        let x = pad + lw + gap;
                        let room = (pad + avail - x).max(0.0);
                        if room > 0.0 {
                            let detail = elide_end(&detail, room, &mut |t| painter.measure(t));
                            painter.text(&mut row, &detail, x, room + 0.5, color(GHOST_FG));
                        }
                    }
                    pm.draw_pixmap(
                        b as i32,
                        y as i32,
                        row.as_ref(),
                        &PixmapPaint::default(),
                        tiny_skia::Transform::identity(),
                        None,
                    );
                }
                y += row_h;
            }
            if has_more && y < bottom {
                let rem = total.saturating_sub(take);
                draw_line(&mut pm, painter, &mut y, &format!("… and {rem} more"), GHOST_FG);
            }
        }
        PreviewBody::Image(img) => {
            let pad_px = pad.round() as u32;
            let area_x = b + pad_px;
            let area_y = y + pad_px;
            let area_w = iw.saturating_sub(2 * pad_px);
            let area_h = bottom.saturating_sub(area_y + pad_px);
            if area_w > 0 && area_h > 0 {
                if let Some(src) = tiny_skia::PixmapRef::from_bytes(&img.rgba, img.width, img.height) {
                    let factor = (area_w as f32 / img.width.max(1) as f32)
                        .min(area_h as f32 / img.height.max(1) as f32)
                        .min(1.0);
                    let dw = (img.width as f32 * factor).round() as u32;
                    let dh = (img.height as f32 * factor).round() as u32;
                    let dx = area_x + (area_w.saturating_sub(dw)) / 2;
                    let dy = area_y + (area_h.saturating_sub(dh)) / 2;
                    if (factor - 1.0).abs() < 1e-4 {
                        pm.draw_pixmap(
                            dx as i32,
                            dy as i32,
                            src,
                            &PixmapPaint::default(),
                            tiny_skia::Transform::identity(),
                            None,
                        );
                    } else {
                        let paint = PixmapPaint {
                            quality: tiny_skia::FilterQuality::Bilinear,
                            ..PixmapPaint::default()
                        };
                        let xform = tiny_skia::Transform::from_scale(factor, factor).post_translate(dx as f32, dy as f32);
                        pm.draw_pixmap(0, 0, src, &paint, xform, None);
                    }
                }
            }
        }
    }

    Some(pm)
}

/// One window's memory buffer and what it was painted with.
struct Overlay {
    buffer: MemoryRenderBuffer,
    drawn: Option<(WinView, u32, u32, u32)>,
    /// C-FLOATPAGE: the ids of its page picture's elements.
    ids: crate::preview::Ids,
    /// C-FLOATPAGE: what it showed of a page, as last logged.
    logged: String,
}

/// C-FLOATPAGE: the pages a window may show this frame: per page buffer number its tab and its page's root
/// surface (only pages with a committed buffer), and every buffer's state for the placeholders.
pub struct Pages {
    pub surfaces: HashMap<u32, (u64, smithay::reexports::wayland_server::protocol::wl_surface::WlSurface)>,
    pub infos: Vec<crate::buffers::BufferInfo>,
}

/// The floating windows as the compositor draws them: a memory buffer per window, repainted when its view,
/// size or scale changes (the pickers' too, C-PICK-MIGRATE), and C-FLOATPAGE a page's picture over it.
#[derive(Default)]
pub struct Overlays {
    map: HashMap<u64, Overlay>,
}

impl Overlays {
    pub fn new() -> Overlays {
        Overlays::default()
    }

    /// The render elements of every open window, topmost first, each painted at the framebuffer's resolution
    /// and drawn 1:1 into its logical rectangle; a window showing a page with a picture has that picture's
    /// elements right above its own. `log` gets a line when what a window shows of a page changes.
    pub fn elements(
        &mut self,
        renderer: &mut GlesRenderer,
        keys: &Keys,
        layout: &Layout,
        bar: &mut crate::statusbar::Bar,
        pages: &Pages,
        log: &mut Vec<String>,
    ) -> Vec<crate::render::ShellElement> {
        use crate::render::ShellElement;
        let mut floats = keys.floats.borrow_mut();
        let order = floats.stacking();
        self.map.retain(|id, _| order.contains(id));
        let mut out = Vec::new();
        let look = |n: u32| placeholder(n, pages.infos.iter().find(|b| b.number == n), pages.surfaces.contains_key(&n));
        for id in order.into_iter().rev() {
            let Some((rect, view)) = floats.view_with(layout, id, &look) else {
                continue;
            };
            let preview = floats.win(id).map(|w| w.preview).unwrap_or_default();
            let (loc, px) = crate::picker::to_physical(rect, layout.scale);
            let (w, h) = (px.w as u32, px.h as u32);
            let s120 = (layout.scale * 120.0).round() as u32;
            let o = self.map.entry(id).or_insert_with(|| Overlay {
                buffer: MemoryRenderBuffer::new(Fourcc::Abgr8888, (1, 1), 1, Transform::Normal, None),
                drawn: None,
                ids: Default::default(),
                logged: String::new(),
            });
            // C-FLOATPAGE: the page's picture, cut to the window's interior, above the window's own pixels.
            // C-PICK-MIGRATE: an interactive window's page is the compositor's (mapped in its interior).
            if let (Some(n), true) = (view.page, view.interactive) {
                let line = format!("float {id}: page buffer {n}: interactive");
                if line != o.logged {
                    log.push(line.clone());
                    o.logged = line;
                }
                if !view.border && view.title.is_empty() {
                    continue;
                }
            } else if let Some(n) = view.page {
                let shown = match (view.rows.is_empty(), pages.surfaces.get(&n)) {
                    (true, Some((tab, surface))) => {
                        let inner = crate::preview::interior(loc, px, layout.scale, view.border, !view.title.is_empty());
                        let els = inner
                            .map(|inner| crate::preview::elements(renderer, &mut o.ids, *tab, surface, inner, layout.scale, preview))
                            .unwrap_or_default();
                        let what = format!("picture of tab {tab} ({} surfaces, {:?})", els.len(), preview);
                        out.extend(els.into_iter().map(ShellElement::Preview));
                        what
                    }
                    _ => {
                        let text: Vec<String> = view.rows.iter().map(|(l, _)| l.iter().map(|s| s.text.as_str()).collect()).collect();
                        format!("placeholder {:?}", text.join(" | "))
                    }
                };
                let line = format!("float {id}: page buffer {n}: {shown}");
                if line != o.logged {
                    log.push(line.clone());
                    o.logged = line;
                }
            }
            if !o
                .drawn
                .as_ref()
                .is_some_and(|(v, dw, dh, ds)| v == &view && *dw == w && *dh == h && *ds == s120)
            {
                let Some(pm) = paint(bar.painter(), &view, w, h, layout.scale as f32) else {
                    continue;
                };
                let (pw, ph) = (pm.width() as i32, pm.height() as i32);
                let mut ctx = o.buffer.render();
                ctx.resize((pw, ph));
                let _ = ctx.draw(|mem| {
                    mem.copy_from_slice(pm.data());
                    Ok::<_, ()>(vec![Rectangle::from_size((pw, ph).into())])
                });
                // C-PICK-MIGRATE: an interactive window's clear interior lets its page through.
                ctx.update_opaque_regions((!view.interactive).then(|| vec![Rectangle::from_size((pw, ph).into())]));
                drop(ctx);
                o.drawn = Some((view, w, h, s120));
            }
            match MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                loc.to_f64(),
                &o.buffer,
                None,
                Some(Rectangle::from_size((px.w as f64, px.h as f64).into())),
                Some(rect.size),
                Kind::Unspecified,
            ) {
                Ok(e) => out.push(ShellElement::Bar(e)),
                Err(e) => eprintln!("[web] floating window {id}: {e:?}"),
            }
        }
        out
    }
}
