//! C-HINTS (`web.overlay`, SCRIPTING.md "Badge overlay"): a single lightweight compositor layer
//! for drawing hint badges and small labels over the page area without creating per-label floating
//! windows or mutating the page DOM.
//!
//! Coordinates are ratios (`0.0..=1.0`) of the page area (`Layout::page`), matching `web.win.open`
//! so badges track window resizes and HiDPI scale changes automatically. When empty, the layer
//! allocates and draws nothing.

use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::{Ctx, Exception, Function, Object, Value};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Rectangle, Transform};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Rect};

use crate::config::{
    OVERLAY_BADGE_BG, OVERLAY_BADGE_BORDER, OVERLAY_BADGE_FG, OVERLAY_BADGE_MATCH_FG, OVERLAY_BADGE_PAD_X, OVERLAY_BADGE_PAD_Y,
    OVERLAY_MAX_BADGES, STATUS_BAR_FONT_PX,
};
use crate::float::Rgb;
use crate::layout::Layout;
use crate::statusbar::Painter;

/// One badge drawn over the page area (`web.overlay.set`).
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    /// Horizontal anchor as a ratio (`0.0..=1.0`) of the page area.
    pub x: f64,
    /// Vertical anchor as a ratio (`0.0..=1.0`) of the page area.
    pub y: f64,
    /// Label text (single line; control characters turned into spaces).
    pub text: String,
    /// Number of leading characters already matched (drawn in `match_fg`).
    pub matched: usize,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub match_fg: Option<Rgb>,
    pub border: Option<Rgb>,
}

/// Pure badge model shared (`Rc<RefCell<_>>`) between `Keys` and the script runtime.
#[derive(Debug, Default)]
pub struct BadgeOverlay {
    badges: Vec<Badge>,
    version: u64,
}

impl BadgeOverlay {
    pub fn set(&mut self, badges: Vec<Badge>) {
        self.badges = badges;
        self.version = self.version.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        if !self.badges.is_empty() {
            self.badges.clear();
            self.version = self.version.wrapping_add(1);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.badges.is_empty()
    }

    pub fn badges(&self) -> &[Badge] {
        &self.badges
    }

    pub fn version(&self) -> u64 {
        self.version
    }
}

pub type SharedOverlay = Rc<RefCell<BadgeOverlay>>;

// ---------- script side ----------

fn type_error(ctx: &Ctx<'_>, msg: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, msg)
}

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

fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn parse_badges(ctx: &Ctx<'_>, v: Value<'_>) -> rquickjs::Result<Vec<Badge>> {
    const WHAT: &str = "web.overlay.set";
    let Some(arr) = v.as_array() else {
        return Err(type_error(ctx, &format!("{WHAT}: badges must be an array")));
    };
    if arr.len() > OVERLAY_MAX_BADGES {
        return Err(Exception::throw_range(
            ctx,
            &format!("{WHAT}: more than OVERLAY_MAX_BADGES ({OVERLAY_MAX_BADGES}) badges"),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for i in 0..arr.len() {
        let item: Value = arr.get(i)?;
        let Some(o) = item.as_object().filter(|_| !item.is_array() && !item.is_function()) else {
            return Err(type_error(ctx, &format!("{WHAT}: badge {i} must be an object")));
        };
        for key in o.keys::<String>() {
            let key = key?;
            if !matches!(key.as_str(), "x" | "y" | "text" | "matched" | "fg" | "bg" | "matchFg" | "border") {
                return Err(type_error(
                    ctx,
                    &format!("{WHAT}: unknown option {key:?} (known: x, y, text, matched, fg, bg, matchFg, border)"),
                ));
            }
        }
        let xv: Value = o.get("x")?;
        let x = xv
            .as_number()
            .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
            .ok_or_else(|| type_error(ctx, &format!("{WHAT}: badge {i}: x must be a number from 0 to 1")))?;
        let yv: Value = o.get("y")?;
        let y = yv
            .as_number()
            .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
            .ok_or_else(|| type_error(ctx, &format!("{WHAT}: badge {i}: y must be a number from 0 to 1")))?;
        let tv: Value = o.get("text")?;
        let Some(ts) = tv.as_string() else {
            return Err(type_error(ctx, &format!("{WHAT}: badge {i}: text must be a string")));
        };
        let text = one_line(&ts.to_string()?);
        let mv: Value = o.get("matched")?;
        let matched = if mv.is_undefined() {
            0
        } else {
            mv.as_number()
                .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= 1024.0)
                .map(|n| n as usize)
                .ok_or_else(|| type_error(ctx, &format!("{WHAT}: badge {i}: matched must be a non-negative integer")))?
        };
        let fg = color_of(ctx, &o.get::<_, Value>("fg")?, WHAT)?;
        let bg = color_of(ctx, &o.get::<_, Value>("bg")?, WHAT)?;
        let match_fg = color_of(ctx, &o.get::<_, Value>("matchFg")?, WHAT)?;
        let border = color_of(ctx, &o.get::<_, Value>("border")?, WHAT)?;
        out.push(Badge {
            x,
            y,
            text,
            matched,
            fg,
            bg,
            match_fg,
            border,
        });
    }
    Ok(out)
}

/// Installs frozen `web.overlay` (`set`, `clear`) on `web`.
pub fn install<'js>(ctx: &Ctx<'js>, web: &Object<'js>, overlay: &SharedOverlay) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;
    let ov = overlay.clone();
    obj.set(
        "set",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, badges: Value<'js>| -> rquickjs::Result<()> {
            let parsed = parse_badges(&ctx, badges)?;
            ov.borrow_mut().set(parsed);
            Ok(())
        })?,
    )?;
    let ov = overlay.clone();
    obj.set("clear", Function::new(ctx.clone(), move || ov.borrow_mut().clear())?)?;
    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    freeze.call::<_, Value>((obj.clone(),))?;
    web.set("overlay", obj)
}

// ---------- drawing ----------

fn color(c: Rgb) -> cosmic_text::Color {
    cosmic_text::Color::rgb(c.0, c.1, c.2)
}

fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.0, c.1, c.2, 255);
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
    }
}

/// Splits `text` at `matched` Unicode scalar values into `(prefix, rest)`.
fn split_prefix(text: &str, matched: usize) -> (&str, &str) {
    if matched == 0 {
        return ("", text);
    }
    match text.char_indices().nth(matched) {
        Some((byte_idx, _)) => (&text[..byte_idx], &text[byte_idx..]),
        None => (text, ""),
    }
}

/// Paints all `badges` onto a transparent `w` x `h` physical-px pixmap at `scale`.
pub fn paint_badges(painter: &mut Painter, badges: &[Badge], w: u32, h: u32, scale: f32) -> Option<Pixmap> {
    if w == 0 || h == 0 {
        return None;
    }
    painter.scale = scale;
    let mut pm = Pixmap::new(w, h)?;
    let border = scale.round().max(1.0);
    let pad_x = (OVERLAY_BADGE_PAD_X * scale).round();
    let pad_y = (OVERLAY_BADGE_PAD_Y * scale).round();
    let text_h = ((STATUS_BAR_FONT_PX + 2.0) * scale).round().max(1.0) as u32;
    let bh = (text_h as f32 + 2.0 * pad_y + 2.0 * border).round().max(1.0);

    for b in badges {
        if b.text.is_empty() {
            continue;
        }
        let (pref, rest) = split_prefix(&b.text, b.matched);
        let pref_w = if pref.is_empty() { 0.0 } else { painter.measure(pref) };
        let rest_w = if rest.is_empty() { 0.0 } else { painter.measure(rest) };
        let text_w = (pref_w + rest_w).ceil().max(1.0);
        let bw = (text_w + 2.0 * pad_x + 2.0 * border).round().min(w as f32).max(1.0);
        let bh_clamped = bh.min(h as f32).max(1.0);

        let max_x = (w as f32 - bw).max(0.0);
        let max_y = (h as f32 - bh_clamped).max(0.0);
        let bx = ((b.x * w as f64).round() as f32).clamp(0.0, max_x);
        let by = ((b.y * h as f64).round() as f32).clamp(0.0, max_y);

        let bg = b.bg.unwrap_or(OVERLAY_BADGE_BG);
        let fg = b.fg.unwrap_or(OVERLAY_BADGE_FG);
        let match_fg = b.match_fg.unwrap_or(OVERLAY_BADGE_MATCH_FG);
        let brd = b.border.unwrap_or(OVERLAY_BADGE_BORDER);

        fill_rect(&mut pm, bx, by, bw, bh_clamped, brd);
        let iw = (bw - 2.0 * border).max(0.0);
        let ih = (bh_clamped - 2.0 * border).max(0.0);
        if iw > 0.0 && ih > 0.0 {
            fill_rect(&mut pm, bx + border, by + border, iw, ih, bg);
        }

        let inner_w = (iw as u32).max(1);
        let inner_h = (ih as u32).max(1);
        if let Some(mut row) = Pixmap::new(inner_w, inner_h) {
            row.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
            let mut tx = pad_x;
            let avail = (inner_w as f32 - 2.0 * pad_x).max(0.0);
            if !pref.is_empty() {
                tx += painter.text(&mut row, pref, tx, avail, color(match_fg));
            }
            if !rest.is_empty() {
                let rem = (inner_w as f32 - pad_x - tx).max(0.0);
                painter.text(&mut row, rest, tx, rem + 0.5, color(fg));
            }
            pm.draw_pixmap(
                (bx + border).round() as i32,
                (by + border).round() as i32,
                row.as_ref(),
                &PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
    }
    Some(pm)
}

/// Compositor-side cached texture for the badge overlay (`State::badge_layer`).
pub struct BadgeLayer {
    buffer: MemoryRenderBuffer,
    drawn: Option<(u64, u32, u32, u32)>,
}

impl Default for BadgeLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgeLayer {
    pub fn new() -> BadgeLayer {
        BadgeLayer {
            buffer: MemoryRenderBuffer::new(Fourcc::Abgr8888, (1, 1), 1, Transform::Normal, None),
            drawn: None,
        }
    }

    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        overlay: &SharedOverlay,
        layout: &Layout,
        bar: &mut crate::statusbar::Bar,
    ) -> Option<crate::render::ShellElement> {
        let ov = overlay.borrow();
        if ov.is_empty() {
            self.drawn = None;
            return None;
        }
        let rect = layout.page();
        if rect.size.w <= 0 || rect.size.h <= 0 {
            return None;
        }
        let (loc, px) = crate::picker::to_physical(rect, layout.scale);
        let (w, h) = (px.w as u32, px.h as u32);
        let s120 = (layout.scale * 120.0).round() as u32;
        let ver = ov.version();

        if self.drawn != Some((ver, w, h, s120)) {
            let pm = paint_badges(bar.painter(), ov.badges(), w, h, layout.scale as f32)?;
            let (pw, ph) = (pm.width() as i32, pm.height() as i32);
            let mut ctx = self.buffer.render();
            ctx.resize((pw, ph));
            let _ = ctx.draw(|mem| {
                mem.copy_from_slice(pm.data());
                Ok::<_, ()>(vec![Rectangle::from_size((pw, ph).into())])
            });
            // Transparent outside the badges so the live page shows through.
            ctx.update_opaque_regions(None);
            drop(ctx);
            self.drawn = Some((ver, w, h, s120));
        }

        match MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            loc.to_f64(),
            &self.buffer,
            None,
            Some(Rectangle::from_size((px.w as f64, px.h as f64).into())),
            Some(rect.size),
            Kind::Unspecified,
        ) {
            Ok(e) => Some(crate::render::ShellElement::Bar(e)),
            Err(e) => {
                eprintln!("[web] badge overlay: {e:?}");
                None
            }
        }
    }
}
