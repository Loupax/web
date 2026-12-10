//! The status bar's contents (KEYS.md "Status bar"), ported from scratchy's
//! `paint_status_bar` / `status_layout`: the mode, the page's URL (elided in the middle)
//! and the last message on the right; while the `:` line is open it takes the whole strip
//! with a caret and the dimmed ghost. cosmic-text shapes and rasterizes the text,
//! tiny-skia fills the strip, and the pixels go to the compositor as a memory buffer
//! drawn in C2's reserved strip.

use cosmic_text::{Attrs, Buffer, Color as TextColor, FontSystem, Metrics, Shaping, SwashCache, Wrap};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Rectangle, Transform};
use tiny_skia::{Paint, Pixmap, Rect};

use crate::barcopy::{BarHit, Seg};
use crate::config::{
    BELL_BG, BELL_FG, GHOST_FG, SELECTION_BG, SELECTION_FG, STATUS_BAR_BG, STATUS_BAR_FG, STATUS_BAR_FONT_PX, STATUS_BAR_GAP,
    STATUS_BAR_MIN_URL_W, STATUS_BAR_MODE_FG, STATUS_BAR_PAD_X,
};
use crate::keys::BarView;

/// The strings the normal (non-`:`) strip shows.
#[derive(Debug, PartialEq)]
pub struct StatusLayout {
    pub mode: String,
    pub url: String,
    pub message: String,
}

/// Keeps the head of `text` and ends it with `…` so that it measures at most `max_w`.
pub fn elide_end(text: &str, max_w: f32, measure: &mut dyn FnMut(&str) -> f32) -> String {
    if measure(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let build = |keep: usize| chars[..keep].iter().collect::<String>() + "\u{2026}";
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&build(mid)) <= max_w {
            lo = mid
        } else {
            hi = mid - 1
        }
    }
    if lo == 0 && measure("\u{2026}") > max_w {
        return String::new();
    }
    build(lo)
}

/// Keeps the start (scheme + host) and the end (path tail) of `text` with `…` between,
/// measuring at most `max_w`; the head gets the larger half.
pub fn elide_middle(text: &str, max_w: f32, measure: &mut dyn FnMut(&str) -> f32) -> String {
    if measure(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let build = |keep: usize| -> String {
        let tail = keep / 2;
        let head = keep - tail;
        chars[..head].iter().collect::<String>() + "\u{2026}" + &chars[n - tail..].iter().collect::<String>()
    };
    let (mut lo, mut hi) = (0usize, n.saturating_sub(1));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&build(mid)) <= max_w {
            lo = mid
        } else {
            hi = mid - 1
        }
    }
    if lo == 0 && measure("\u{2026}") > max_w {
        return String::new();
    }
    build(lo)
}

/// Pure layout of the normal strip: the mode is fixed; a message gets the width it needs,
/// at most `avail - mode - gap - gap - min_url`; the URL gets the rest, elided in the
/// middle; with no message it gets all the room. `measure` is the text advance.
pub fn status_layout(
    avail: f32,
    gap: f32,
    min_url_w: f32,
    mode: &str,
    url: &str,
    message: &str,
    measure: &mut dyn FnMut(&str) -> f32,
) -> StatusLayout {
    let mode_w = measure(mode);
    let rest = (avail - mode_w - gap).max(0.0);
    let mut msg = String::new();
    let mut msg_w = 0.0;
    if !message.is_empty() {
        let cap = (rest - gap - min_url_w).max(0.0);
        msg = elide_end(message, cap, measure);
        msg_w = measure(&msg);
    }
    let url_max = if msg.is_empty() { rest } else { (rest - msg_w - gap).max(0.0) };
    StatusLayout {
        mode: mode.to_string(),
        url: elide_middle(url, url_max, measure),
        message: msg,
    }
}

/// C-BARCOPY: where the normal strip drew the URL or the message, in px of the strip (physical at a
/// scale): the text drawn, its left edge, the width drawn and the caret positions (byte offset, x from
/// the left edge), ascending, the end included.
#[derive(Clone, Debug, PartialEq)]
pub struct SegHit {
    pub seg: Seg,
    pub x: f32,
    pub w: f32,
    pub shown: String,
    pub edges: Vec<(usize, f32)>,
}

/// C-BARCOPY: the caret position (byte offset) nearest to `x`.
pub fn caret_at(edges: &[(usize, f32)], x: f32) -> usize {
    edges
        .iter()
        .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
        .map_or(0, |e| e.0)
}

/// C-BARCOPY: the byte offset where the character under `x` starts (the end past the last one).
pub fn char_at(edges: &[(usize, f32)], x: f32) -> usize {
    let Some((&(end, end_x), chars)) = edges.split_last() else {
        return 0;
    };
    if x >= end_x {
        return end;
    }
    chars.iter().take_while(|e| e.1 <= x).last().map_or(0, |e| e.0)
}

/// C-BARCOPY: the segment under `x` (px of the strip) and the offsets there.
pub fn hit(segs: &[SegHit], x: f32) -> Option<BarHit> {
    let s = segs.iter().find(|s| x >= s.x && x <= s.x + s.w)?;
    let rel = x - s.x;
    Some((s.seg, s.shown.clone(), caret_at(&s.edges, rel), char_at(&s.edges, rel)))
}

/// C-BARCOPY: the caret position in segment `seg` nearest to `x`, clamped to the segment (a drag that
/// leaves it selects to its edge).
pub fn caret_in(segs: &[SegHit], seg: Seg, x: f32) -> Option<usize> {
    let s = segs.iter().find(|s| s.seg == seg)?;
    Some(caret_at(&s.edges, (x - s.x).clamp(0.0, s.w)))
}

/// C-BARCOPY: a pointer's logical x as px of the strip painted at `scale` (C6b), the strip's left edge
/// at logical `bar_x`.
pub fn bar_x(pos_x: f64, bar_x: i32, scale: f64) -> f32 {
    ((pos_x - bar_x as f64) * scale) as f32
}

/// C-BARCOPY: caret positions from glyphs (byte start, x), plus the end: sorted by byte, one per byte.
pub fn edges_from(glyphs: impl Iterator<Item = (usize, f32)>, len: usize, line_w: f32) -> Vec<(usize, f32)> {
    let mut e: Vec<(usize, f32)> = glyphs.filter(|g| g.0 < len).collect();
    e.sort_by_key(|g| g.0);
    e.dedup_by_key(|g| g.0);
    if e.first().is_none_or(|g| g.0 != 0) {
        e.insert(0, (0, 0.0));
    }
    e.push((len, line_w));
    e
}

fn rgb(c: (u8, u8, u8)) -> TextColor {
    TextColor::rgb(c.0, c.1, c.2)
}

/// Draws the status bar into pixmaps; keeps the font system (loaded once, on first use).
pub struct Painter {
    fonts: FontSystem,
    swash: SwashCache,
    /// C6b: the scale of the strip being painted (sizes in config.rs are logical px).
    pub(crate) scale: f32,
    /// C-BARCOPY: where the last normal strip drew its URL and message (none while a line is open).
    pub(crate) segs: Vec<SegHit>,
}

impl Painter {
    pub fn new() -> Painter {
        Painter {
            fonts: FontSystem::new(),
            swash: SwashCache::new(),
            scale: 1.0,
            segs: Vec::new(),
        }
    }

    /// Whether any font was found (CI machines may have none; text then draws nothing).
    #[cfg(test)]
    pub fn has_fonts(&self) -> bool {
        self.fonts.db().faces().next().is_some()
    }

    fn shaped(&mut self, text: &str, h: f32, color: TextColor) -> Buffer {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(STATUS_BAR_FONT_PX * self.scale, h));
        buffer.set_size(None, Some(h));
        buffer.set_wrap(Wrap::None);
        buffer.set_text(text, &Attrs::new().color(color), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    /// The advance of `text`, px of the strip being painted (physical at a scale).
    pub fn measure(&mut self, text: &str) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let b = self.shaped(text, 24.0 * self.scale, rgb(STATUS_BAR_FG));
        b.layout_runs().next().map_or(0.0, |r| r.line_w)
    }

    /// Draws `text` at `x` (clipped at `x + max_w`); returns its width.
    pub(crate) fn text(&mut self, pm: &mut Pixmap, text: &str, x: f32, max_w: f32, color: TextColor) -> f32 {
        if text.is_empty() || max_w <= 0.0 {
            return 0.0;
        }
        let h = pm.height() as f32;
        let mut buffer = self.shaped(text, h, color);
        let w = buffer.layout_runs().next().map_or(0.0, |r| r.line_w);
        let clip = x + max_w;
        let mut paint = Paint {
            anti_alias: false,
            ..Paint::default()
        };
        buffer.draw(&mut self.fonts, &mut self.swash, color, |gx, gy, gw, gh, c| {
            let px = x + gx as f32;
            if c.a() == 0 || px + gw as f32 > clip + 0.5 {
                return;
            }
            paint.set_color_rgba8(c.r(), c.g(), c.b(), c.a());
            if let Some(r) = Rect::from_xywh(px, gy as f32, gw as f32, gh as f32) {
                pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
            }
        });
        w.min(max_w)
    }

    /// C-BARCOPY: the caret positions of `text` drawn at 0 (`edges_from`).
    pub fn edges(&mut self, text: &str) -> Vec<(usize, f32)> {
        let b = self.shaped(text, 24.0 * self.scale, rgb(STATUS_BAR_FG));
        let run = b.layout_runs().next();
        let w = run.as_ref().map_or(0.0, |r| r.line_w);
        let glyphs = run
            .map(|r| r.glyphs.iter().map(|g| (g.start, g.x)).collect::<Vec<_>>())
            .unwrap_or_default();
        edges_from(glyphs.into_iter(), text.len(), w)
    }

    /// C-BARCOPY: draws segment `seg` (`text` at `x`, at most `max_w` wide), keeps where it went, and
    /// highlights the selection on it, if any.
    fn segment(&mut self, pm: &mut Pixmap, view: &BarView, seg: Seg, text: &str, x: f32, max_w: f32) {
        let fg = rgb(if view.flash { BELL_FG } else { STATUS_BAR_FG });
        let w = self.text(pm, text, x, max_w, fg);
        if text.is_empty() {
            return;
        }
        let edges = self.edges(text);
        if let Some((_, _, a, b)) = view.bar_sel.as_ref().filter(|(s, shown, _, _)| *s == seg && shown == text) {
            let at = |i: usize| edges.iter().find(|e| e.0 >= i).map_or(w, |e| e.1).min(w);
            let (x0, x1) = (at(*a), at(*b));
            let scale = self.scale;
            let mut paint = Paint::default();
            paint.set_color_rgba8(SELECTION_BG.0, SELECTION_BG.1, SELECTION_BG.2, 255);
            let h = pm.height() as f32;
            if let Some(r) = Rect::from_xywh(x + x0, 2.0 * scale, (x1 - x0).max(0.0), (h - 4.0 * scale).max(1.0)) {
                pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
                if let Some(sub) = text.get(*a..*b) {
                    self.text(pm, sub, x + x0, (w - x0).max(0.0) + 0.5, rgb(SELECTION_FG));
                }
            }
        }
        self.segs.push(SegHit {
            seg,
            x,
            w,
            shown: text.to_string(),
            edges,
        });
    }

    /// The x of the caret before byte `target` of `text` drawn at 0.
    fn caret_x(&mut self, text: &str, target: usize) -> f32 {
        let b = self.shaped(text, 24.0 * self.scale, rgb(STATUS_BAR_FG));
        b.layout_runs()
            .next()
            .map(|run| {
                run.glyphs
                    .iter()
                    .find(|g| g.start >= target)
                    .map(|g| g.x)
                    .unwrap_or_else(|| run.glyphs.last().map(|g| g.x + g.w).unwrap_or(0.0))
            })
            .unwrap_or(0.0)
    }

    /// The whole strip for `view`, `w` x `h` px (premultiplied RGBA), at scale 1.
    #[cfg(test)]
    pub fn paint(&mut self, view: &BarView, w: u32, h: u32) -> Option<Pixmap> {
        self.paint_scaled(view, w, h, 1.0)
    }

    /// The whole strip for `view`, `w` x `h` physical px at `scale` (C6b): the font size,
    /// paddings, gaps and caret are the logical sizes times `scale`, so text is rasterized
    /// at the output's resolution, not stretched.
    pub fn paint_scaled(&mut self, view: &BarView, w: u32, h: u32, scale: f32) -> Option<Pixmap> {
        self.scale = scale;
        self.segs.clear();
        let (pad, gap, min_url) = (STATUS_BAR_PAD_X * scale, STATUS_BAR_GAP * scale, STATUS_BAR_MIN_URL_W * scale);
        let mut pm = Pixmap::new(w.max(1), h.max(1))?;
        // C-BELL: the visual bell inverts the bar (config.rs BELL_BG/BELL_FG) while it is lit.
        let (bg, fg_rgb, mode_rgb) = if view.flash {
            (BELL_BG, BELL_FG, BELL_FG)
        } else {
            (STATUS_BAR_BG, STATUS_BAR_FG, STATUS_BAR_MODE_FG)
        };
        pm.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
        let avail = (w as f32 - 2.0 * pad).max(0.0);
        let fg = rgb(fg_rgb);
        if let Some((prompt, text, cursor, sel)) = &view.line {
            let display = format!("{prompt}{text}");
            let text_w = self.text(&mut pm, &display, pad, avail, fg);
            if let Some((a, b)) = *sel {
                // C-EDITURL: the selected range over the text, in the selection colours.
                let off = prompt.len_utf8();
                let x0 = self.caret_x(&display, a + off);
                let x1 = self.caret_x(&display, b + off).min(avail);
                let mut paint = Paint::default();
                paint.set_color_rgba8(SELECTION_BG.0, SELECTION_BG.1, SELECTION_BG.2, 255);
                if let Some(r) = Rect::from_xywh(pad + x0, 2.0 * scale, (x1 - x0).max(0.0), (h as f32 - 4.0 * scale).max(1.0)) {
                    pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
                    let selected = &display[a + off..b + off];
                    self.text(&mut pm, selected, pad + x0, (avail - x0).max(0.0), rgb(SELECTION_FG));
                }
            }
            let caret = self.caret_x(&display, cursor + prompt.len_utf8());
            let mut paint = Paint::default();
            paint.set_color_rgba8(fg_rgb.0, fg_rgb.1, fg_rgb.2, 255);
            if let Some(r) = Rect::from_xywh(
                pad + caret,
                3.0 * scale,
                (1.5 * scale).round().max(1.0),
                (h as f32 - 6.0 * scale).max(1.0),
            ) {
                pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
            }
            if !view.ghost.is_empty() {
                let x = pad + text_w;
                self.text(&mut pm, &view.ghost, x, (avail - text_w).max(0.0), rgb(GHOST_FG));
            }
            if matches!(*prompt, '>' | '/' | ':') && !view.message.is_empty() {
                // C-PICKMSG / C-INCSEARCH: the message, right-aligned, in the room the line leaves.
                let ghost_w = if view.ghost.is_empty() { 0.0 } else { self.measure(&view.ghost) };
                let room = (avail - text_w - ghost_w - gap).max(0.0);
                let msg = elide_end(&view.message, room, &mut |t| self.measure(t));
                let mw = self.measure(&msg);
                if mw > 0.0 {
                    self.text(&mut pm, &msg, w as f32 - pad - mw, mw + 0.5, fg);
                }
            }
            return Some(pm);
        }
        // C-MAPTIMEOUT-EACH T197: the keys waiting for a mapping take the right end; the message
        // and the URL give way.
        let pend_w = self.measure(&view.pending);
        let pend_room = if pend_w > 0.0 { pend_w + gap } else { 0.0 };
        let lay = status_layout(
            (avail - pend_room).max(0.0),
            gap,
            min_url,
            &view.mode,
            &view.url,
            &view.message,
            &mut |t| self.measure(t),
        );
        let mode_w = self.text(&mut pm, &lay.mode, pad, avail, rgb(mode_rgb));
        let url_x = pad + mode_w + gap;
        let msg_w = self.measure(&lay.message);
        let url_max = (w as f32 - pad - pend_room - msg_w - if msg_w > 0.0 { gap } else { 0.0 } - url_x).max(0.0);
        self.segment(&mut pm, view, Seg::Url, &lay.url, url_x, url_max + 0.5);
        if msg_w > 0.0 {
            let x = w as f32 - pad - pend_room - msg_w;
            self.segment(&mut pm, view, Seg::Message, &lay.message, x, msg_w + 0.5);
        }
        if pend_w > 0.0 {
            self.text(&mut pm, &view.pending, w as f32 - pad - pend_w, pend_w + 0.5, fg);
        }
        Some(pm)
    }
}

/// The bar as the compositor draws it: a memory buffer redrawn when its view or size changes.
pub struct Bar {
    painter: Option<Painter>,
    pub buffer: MemoryRenderBuffer,
    drawn: Option<(BarView, u32, u32, u32)>,
    /// C-BARCOPY: where the drawn strip has its URL and message (`Painter::segs` of the last paint).
    segs: Vec<SegHit>,
}

impl Bar {
    pub fn new() -> Bar {
        Bar {
            painter: None,
            buffer: MemoryRenderBuffer::new(Fourcc::Abgr8888, (1, 1), 1, Transform::Normal, None),
            drawn: None,
            segs: Vec::new(),
        }
    }

    /// C-BARCOPY: where the strip on screen has its URL and message, px of the strip.
    pub fn segments(&self) -> &[SegHit] {
        &self.segs
    }

    /// The painter (its fonts are loaded once and shared with the picker's overlay, C-PICK).
    pub fn painter(&mut self) -> &mut Painter {
        self.painter.get_or_insert_with(Painter::new)
    }

    /// Redraws the buffer if `view`, the size (physical px) or the scale changed.
    pub fn update(&mut self, view: &BarView, w: u32, h: u32, scale: f64) {
        let s120 = (scale * 120.0).round() as u32;
        if self
            .drawn
            .as_ref()
            .is_some_and(|(v, dw, dh, ds)| v == view && *dw == w && *dh == h && *ds == s120)
        {
            return;
        }
        let painter = self.painter.get_or_insert_with(Painter::new);
        let Some(pm) = painter.paint_scaled(view, w, h, scale as f32) else {
            return;
        };
        self.segs = std::mem::take(&mut painter.segs);
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let mut ctx = self.buffer.render();
        ctx.resize((pw, ph));
        let _ = ctx.draw(|mem| {
            // tiny-skia's premultiplied RGBA bytes are DRM's ABGR8888 (little endian).
            mem.copy_from_slice(pm.data());
            Ok::<_, ()>(vec![Rectangle::from_size((pw, ph).into())])
        });
        ctx.update_opaque_regions(Some(vec![Rectangle::from_size((pw, ph).into())]));
        drop(ctx);
        self.drawn = Some((view.clone(), w, h, s120));
    }
}
