//! C-BARCOPY (issue #800; KEYS.md "Copying from the status bar", T230-T239; DECISIONS.md 2026-12-04):
//! text selected with the mouse on the status bar, `:messages`, and `<C-y>` in a picker.
//!
//! - The bar is painted into a pixmap (`statusbar.rs`), so the painter keeps where it drew the URL and
//!   the message and the caret positions in each (`statusbar::SegHit`); the compositor (`input.rs`) maps
//!   the pointer to a segment and a byte offset and calls `Keys::bar_press` / `bar_drag` / `bar_release`.
//!   A drag selects a range, a double click an alphanumeric word (`is_token_char`), a triple click the whole segment
//!   and copies the full, unelided URL or message. The release writes the desktop's PRIMARY; `y` and
//!   Ctrl-C copy the selection to `+` (`bar_key`, `Keys::yank`).
//! - `:messages [filter]`: the picker over this session's status-bar messages (memory only,
//!   `MESSAGE_LIST_MAX`), full text.
//! - `<C-y>` in PICK copies the selected row's value to `+` (`pick_yank`).
//!
//! Pure: no Wayland. Copied text is never logged (as C-YANK).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use crate::clipboard::Which;
use crate::config::{MESSAGE_LIST_MAX, MULTI_CLICK_MS, MULTI_CLICK_SLOP};
use crate::keys::{Effect, KeyInput, KeyMode, Keys, VimMode};
use crate::picker::{PickAction, Row};
use crate::registers::{yank_message, COPIED};

/// A part of the normal status bar that can be selected (the mode indicator cannot).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Url,
    Message,
}

impl Seg {
    fn name(self) -> &'static str {
        match self {
            Seg::Url => "url",
            Seg::Message => "message",
        }
    }
}

/// What a double click selects: a run of these characters around the click, i.e. an alphanumeric word
/// (letters, digits and `_`). Decided by the user on issue #800 (2026-12-04): "Go with alphanumeric
/// words"; punctuation and spaces are not word characters, so a click on them selects nothing.
pub fn is_token_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The byte range of the token around the character starting at byte `at` of `text` (empty when that
/// character is not a token character, or `at` is past the end).
pub fn token_at(text: &str, at: usize) -> (usize, usize) {
    let Some(c) = text.get(at..).and_then(|r| r.chars().next()) else {
        return (at.min(text.len()), at.min(text.len()));
    };
    if !is_token_char(c) {
        return (at, at);
    }
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_token_char(c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .find(|&(_, c)| !is_token_char(c))
        .map_or(text.len(), |(i, _)| at + i);
    (start, end)
}

/// A selection on the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarSel {
    pub seg: Seg,
    /// The segment's text as drawn when the selection began (elided with `…` when long).
    pub shown: String,
    /// The segment's text as `Keys` had it then: when it changes, the selection goes.
    pub source: String,
    /// A triple click: what is copied is this (the full, unelided URL or message), not `shown`'s range.
    pub full: Option<String>,
    anchor: usize,
    /// The selected byte range of `shown`.
    pub start: usize,
    pub end: usize,
    /// The button is still down after a single press: motion extends the range from `anchor`.
    pub dragging: bool,
}

impl BarSel {
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// The text a copy gives.
    pub fn text(&self) -> String {
        match &self.full {
            Some(t) => t.clone(),
            None => self.shown.get(self.start..self.end).unwrap_or("").to_string(),
        }
    }
}

/// What the painter needs to highlight a selection: the segment, the text it was made on, the range.
pub type BarSelView = (Seg, String, usize, usize);

/// What a press on the bar hit: the segment, its drawn text, the nearest caret position (byte) and the
/// byte where the character under the pointer starts.
pub type BarHit = (Seg, String, usize, usize);

/// Counts a press as a single, double or triple click (then single again).
#[derive(Debug, Default)]
pub struct Clicks {
    last: Option<(Instant, f64, f64)>,
    count: u8,
}

impl Clicks {
    /// A press at (`x`, `y`) logical px: 1, 2 or 3.
    pub fn press(&mut self, now: Instant, x: f64, y: f64) -> u8 {
        let near = self.last.is_some_and(|(t, lx, ly)| {
            now.saturating_duration_since(t) <= Duration::from_millis(MULTI_CLICK_MS)
                && (x - lx).abs() <= MULTI_CLICK_SLOP
                && (y - ly).abs() <= MULTI_CLICK_SLOP
        });
        self.count = if near { self.count % 3 + 1 } else { 1 };
        self.last = Some((now, x, y));
        self.count
    }
}

/// This session's status-bar messages, newest first, at most `MESSAGE_LIST_MAX` (memory only).
#[derive(Debug, Default)]
pub struct Messages {
    list: VecDeque<String>,
    /// The bar's message and the picker's (C-PICKMSG) as last seen: a message is recorded once.
    seen: [String; 2],
}

impl Messages {
    /// Slot 0 is `Keys::message`, slot 1 `Keys::pick_msg`.
    pub fn note(&mut self, slot: usize, text: &str) {
        if self.seen[slot] == text {
            return;
        }
        self.seen[slot] = text.to_string();
        if text.is_empty() {
            return;
        }
        self.list.push_front(text.to_string());
        self.list.truncate(MESSAGE_LIST_MAX);
    }

    /// Newest first.
    pub fn list(&self) -> impl Iterator<Item = &String> {
        self.list.iter()
    }
}

/// C-BARCOPY's state in `Keys`.
#[derive(Debug, Default)]
pub struct BarCopy {
    pub sel: Option<BarSel>,
    pub clicks: Clicks,
    pub messages: Messages,
    /// The left button went down on the bar (`bar_press`) and is not up yet: its release is the bar's.
    pub pressed: bool,
}

/// What `:messages` says with nothing recorded.
pub const NO_MESSAGES: &str = "web: no messages";
/// `<C-y>` on a row with nothing to copy (a file chooser's "[open N selected]").
pub const NOTHING_TO_COPY: &str = "web: nothing to copy";

/// `:messages`' rows, newest first: the full message (elided only when drawn), matched on it; Enter
/// copies it.
pub fn rows(m: &Messages) -> Vec<Row> {
    m.list()
        .map(|t| Row {
            label: t.clone(),
            detail: String::new(),
            fields: vec![t.clone()],
            action: PickAction::Message(t.clone()),
        })
        .collect()
}

impl Keys {
    /// The text of `seg` as the bar has it now, and what a triple click copies; None when the bar does
    /// not show it (a line is open, or there is no message).
    fn bar_source(&self, seg: Seg) -> Option<(String, String)> {
        if self.vim_mode != VimMode::Normal {
            return None;
        }
        match seg {
            Seg::Url => Some((self.bar_url(), self.url.clone())),
            Seg::Message if !self.message.is_empty() => Some((self.message.clone(), self.message.clone())),
            Seg::Message => None,
        }
    }

    /// T230-T232: a left press on the bar. `hit`: the segment under it (None: the mode or the empty
    /// part); `clicks`: 1, 2 or 3 (`Clicks::press`).
    pub fn bar_press(&mut self, hit: Option<BarHit>, clicks: u8) {
        self.barcopy.sel = None;
        self.barcopy.pressed = true;
        let Some((seg, shown, caret, ch)) = hit else { return };
        let Some((source, full)) = self.bar_source(seg) else { return };
        let (start, end, full, dragging) = match clicks {
            1 => (caret, caret, None, true),
            2 => {
                let (a, b) = token_at(&shown, ch);
                (a, b, None, false)
            }
            _ => (0, shown.len(), Some(full), false),
        };
        if !dragging && start >= end {
            return;
        }
        self.barcopy.sel = Some(BarSel {
            seg,
            shown,
            source,
            full,
            anchor: start,
            start,
            end,
            dragging,
        });
    }

    /// Whether the left button went down on the bar and is still down (its release is `bar_release`'s).
    pub fn bar_pressed(&self) -> bool {
        self.barcopy.pressed
    }

    /// Whether a drag on the bar is going on (the button that began it is still down).
    pub fn bar_dragging(&self) -> Option<Seg> {
        self.barcopy.sel.as_ref().filter(|s| s.dragging).map(|s| s.seg)
    }

    /// T230: the pointer moved to caret position `caret` of the dragged segment.
    pub fn bar_drag(&mut self, caret: usize) {
        if let Some(s) = self.barcopy.sel.as_mut().filter(|s| s.dragging) {
            let caret = caret.min(s.shown.len());
            s.start = s.anchor.min(caret);
            s.end = s.anchor.max(caret);
        }
    }

    /// T230-T232: the button is let go. An empty selection (a plain click) goes; any other is written to
    /// the desktop's PRIMARY selection (`+` is untouched).
    pub fn bar_release(&mut self) {
        self.barcopy.pressed = false;
        let Some(s) = self.barcopy.sel.as_mut() else { return };
        s.dragging = false;
        if s.is_empty() {
            self.barcopy.sel = None;
            return;
        }
        let (text, seg, a, b, full) = (s.text(), s.seg, s.start, s.end, s.full.is_some());
        let ok = self.clipboard.as_mut().is_some_and(|cb| cb.write(Which::Primary, &text).is_ok());
        // The range, never the text (as C-YANK).
        self.effects.push(Effect::Log(format!(
            "bar-select {} {a}..{b}{} ({} chars){}",
            seg.name(),
            if full { " full" } else { "" },
            text.chars().count(),
            if ok { "" } else { ", primary unreachable" }
        )));
    }

    /// Drops the bar's selection (T234).
    pub fn bar_clear(&mut self) {
        self.barcopy.sel = None;
    }

    /// Whether the bar has a selection (`y` copies it, T233).
    pub fn bar_selected(&self) -> bool {
        self.barcopy.sel.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// T233: the selection to `+`; it goes and the bar says `Copied to clipboard`.
    pub fn bar_copy(&mut self) {
        let Some(s) = self.barcopy.sel.take() else { return };
        let m = yank_message(&s.text(), self.clipboard.as_deref_mut());
        self.copied(m);
    }

    /// The message of a copy: `COPIED`, else an error.
    fn copied(&mut self, m: String) {
        if m == COPIED {
            self.message = m;
        } else {
            self.fail(m);
        }
    }

    /// T233/T234, before anything else of a key press: with a selection on the bar, Ctrl-C (NORMAL or
    /// INPUT) and plain `y` (NORMAL) copy it, and Esc (NORMAL) drops it; none reach the page or run
    /// mappings. Returns whether the key was taken.
    pub(crate) fn bar_key(&mut self, key: &KeyInput) -> bool {
        if !self.bar_selected() || self.vim_mode != VimMode::Normal || self.float_focused() {
            return false;
        }
        if key.ctrl && !key.alt && !key.logo && key.ch.is_some_and(|c| c.eq_ignore_ascii_case(&'c')) {
            self.bar_copy();
            return true;
        }
        if self.key_mode == KeyMode::Normal && !key.ctrl && !key.alt && !key.logo && key.ch == Some('y') {
            self.bar_copy();
            return true;
        }
        if self.key_mode == KeyMode::Normal && key.sym == Keysym::Escape && !key.ctrl && !key.alt && !key.logo {
            self.bar_clear();
            return true;
        }
        false
    }

    /// After every event (a key, the compositor's redraw): the selection goes when a line or the picker
    /// opened or its segment's text changed (T234); the messages shown are recorded for `:messages`.
    pub fn bar_after_event(&mut self) {
        if let Some(s) = &self.barcopy.sel {
            if self.bar_source(s.seg).is_none_or(|(src, _)| src != s.source) {
                self.barcopy.sel = None;
            }
        }
        let (m, p) = (self.message.clone(), self.pick_msg.clone());
        self.barcopy.messages.note(0, &m);
        self.barcopy.messages.note(1, &p);
    }

    /// The selection as the painter highlights it (NORMAL's strip only).
    pub fn bar_sel_view(&self) -> Option<BarSelView> {
        let s = self.barcopy.sel.as_ref().filter(|s| !s.is_empty())?;
        (self.vim_mode == VimMode::Normal).then(|| (s.seg, s.shown.clone(), s.start, s.end))
    }

    /// `:messages [filter]` (T235).
    pub fn messages(&mut self, filter: &str) {
        self.bar_after_event();
        let rows = rows(&self.barcopy.messages);
        self.open_picker("messages", rows, filter, NO_MESSAGES);
    }

    /// T236: Enter on a `:messages` row.
    pub(crate) fn copy_text(&mut self, text: &str) {
        let m = yank_message(text, self.clipboard.as_deref_mut());
        self.copied(m);
    }

    /// What `<C-y>` copies of a row of picker `name` (T237).
    pub fn pick_row_text(&self, row: &Row) -> String {
        let or_label = |s: &str| if s.is_empty() { row.label.clone() } else { s.to_string() };
        match &row.action {
            PickAction::Open(u) => u.clone(),
            PickAction::Buffer(n) => {
                let url = if *n == self.buffers.current {
                    self.url.clone()
                } else {
                    self.buffers.get(*n).map(|b| b.url.clone()).unwrap_or_default()
                };
                or_label(&url)
            }
            PickAction::Popup(n) => {
                let url = self
                    .buffers
                    .current()
                    .blocked
                    .iter()
                    .find(|b| b.popup == *n)
                    .map(|b| b.url.clone())
                    .unwrap_or_default();
                or_label(&url)
            }
            PickAction::Notice(id) => self
                .notices
                .list
                .iter()
                .find(|n| n.id == *id)
                .map(|n| match (n.note.title.is_empty(), n.note.body.is_empty()) {
                    (false, false) => format!("{}: {}", n.note.title, n.note.body),
                    (false, true) => n.note.title.clone(),
                    _ => n.note.body.clone(),
                })
                .unwrap_or_default(),
            PickAction::Message(m) => m.clone(),
            PickAction::FileEntry { path, .. } | PickAction::FileHere(path) => path.clone(),
            PickAction::ContextMenu { label, .. } => label.clone(),
            PickAction::Download(id) => self
                .downloads
                .get(*id)
                .map(|d| if !d.path.is_empty() { d.path.clone() } else { d.url.clone() })
                .unwrap_or_default(),
        }
    }

    /// T237: `<C-y>` in PICK: the selected row's value to `+`; the picker stays open and the message
    /// shows beside the filter line (T169). No row: nothing.
    pub(crate) fn pick_yank(&mut self) {
        let Some(row) = self.picker.as_ref().and_then(|p| p.selected_row()).cloned() else {
            return;
        };
        let text = self.pick_row_text(&row);
        if text.is_empty() {
            return self.fail(NOTHING_TO_COPY.to_string());
        }
        self.copy_text(&text);
    }
}
