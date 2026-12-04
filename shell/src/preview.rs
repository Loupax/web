//! C-FLOATPAGE: a page buffer shown in a floating window, as a read-only, GPU-scaled picture of its
//! page (SCRIPTING.md "Page buffers in a floating window"; DECISIONS.md 2026-12-04 "Page previews in floating
//! windows").
//!
//! The shell is the page's compositor: every page buffer's window is a `WlSurface` in `State::pages`, its
//! last committed buffer (a dmabuf) kept by smithay. A preview draws that surface tree a second time, scaled
//! (`RescaleRenderElement`) and cut to the window's interior (`CropRenderElement`): no reflow, no resize,
//! no readback. The current buffer's page is drawn full size behind and scaled in the window from the same
//! buffer. A background page's last buffer is not its page once the host hid it (CEF commits a blank
//! frame), so the shell asks the host to keep a previewed page drawing (`set-visible`, `render.rs`
//! `sync_previews`).
//!
//! Engine-neutral: nothing here knows the engine. A page with no committed picture (not painted yet,
//! loading its first document, crashed, closed, or dropped by an engine host that discards hidden pages)
//! gets a placeholder the window paints itself (`float::placeholder`).

use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::utils::{CropRenderElement, RescaleRenderElement};
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform};

use crate::config::{PICKER_ROW_H, PREVIEW_SCALE};

/// How a page fits in a window (`preview.fit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// The page at `scale` from the interior's top-left corner; what does not fit is cut.
    Crop,
    /// The whole page, as large as fits, centred (aspect ratio kept; `scale` is not used).
    Contain,
}

/// A window's preview style (`web.win.open(n, { preview: { fit, scale } })`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preview {
    pub fit: Fit,
    /// The page's size in the window as a factor of its size on screen (`Fit::Crop`): above 0, at most
    /// `PREVIEW_MAX_SCALE`.
    pub scale: f64,
}

impl Default for Preview {
    fn default() -> Preview {
        Preview {
            fit: Fit::Crop,
            scale: PREVIEW_SCALE,
        }
    }
}

/// Where a page picture goes inside a window drawn at `loc` with `px` physical pixels at output `scale`: the
/// window less its border (as `float::paint` draws it, one `scale`-rounded pixel) and its title row. None
/// when nothing is left.
pub fn interior(
    loc: Point<i32, Physical>,
    px: Size<i32, Physical>,
    scale: f64,
    border: bool,
    title: bool,
) -> Option<Rectangle<i32, Physical>> {
    let b = if border { (scale.round() as i32).max(1) } else { 0 };
    let t = if title {
        ((PICKER_ROW_H as f64 * scale).round() as i32).max(1)
    } else {
        0
    };
    let (w, h) = (px.w - 2 * b, px.h - 2 * b - t);
    if w < 1 || h < 1 {
        return None;
    }
    Some(Rectangle::new((loc.x + b, loc.y + b + t).into(), (w, h).into()))
}

/// Where the page's top-left corner goes and by how much it is scaled, for a page of `page` physical pixels
/// (its size on screen) in `inner`. Crop: at the corner, by `p.scale`. Contain: the largest factor that shows
/// the whole page, centred. None for an empty page or interior.
pub fn place(inner: Rectangle<i32, Physical>, page: Size<i32, Physical>, p: Preview) -> Option<(Point<i32, Physical>, f64)> {
    if inner.is_empty() || page.w < 1 || page.h < 1 {
        return None;
    }
    match p.fit {
        Fit::Crop => Some((inner.loc, p.scale)),
        Fit::Contain => {
            let (iw, ih) = (inner.size.w as f64, inner.size.h as f64);
            let s = (iw / page.w as f64).min(ih / page.h as f64);
            let (w, h) = (page.w as f64 * s, page.h as f64 * s);
            let dx = ((iw - w) / 2.0).round() as i32;
            let dy = ((ih - h) / 2.0).round() as i32;
            Some((inner.loc + Point::from((dx, dy)), s))
        }
    }
}

type Inner = CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>;

/// One surface of a previewed page, scaled and cut. It carries an id of its own: the same surface is also
/// drawn full size when its page is the current one (or in another window), and the damage tracker keeps
/// one state per id.
pub struct PreviewElement {
    id: Id,
    inner: Inner,
}

impl Element for PreviewElement {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }
    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for PreviewElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        self.inner.draw(frame, src, dst, damage, opaque_regions)
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.inner.underlying_storage(renderer)
    }
}

/// The ids one window's preview uses, kept while it shows the same page (a new page gets new ids, so the
/// damage tracker never compares two surfaces' commits).
#[derive(Default)]
pub struct Ids {
    tab: Option<u64>,
    ids: Vec<Id>,
}

impl Ids {
    fn get(&mut self, tab: u64, i: usize) -> Id {
        if self.tab != Some(tab) {
            self.tab = Some(tab);
            self.ids.clear();
        }
        while self.ids.len() <= i {
            self.ids.push(Id::new());
        }
        self.ids[i].clone()
    }
}

/// The page `surface` (of tab `tab`) as preview elements in `inner`, topmost first; empty when it has
/// nothing committed. `scale` is the output's.
pub fn elements(
    renderer: &mut GlesRenderer,
    ids: &mut Ids,
    tab: u64,
    surface: &WlSurface,
    inner: Rectangle<i32, Physical>,
    scale: f64,
    p: Preview,
) -> Vec<PreviewElement> {
    let bbox = smithay::desktop::utils::bbox_from_surface_tree(surface, (0, 0));
    let page = bbox.size.to_f64().to_physical(scale).to_i32_round();
    let Some((origin, factor)) = place(inner, page, p) else {
        return Vec::new();
    };
    let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        render_elements_from_surface_tree(renderer, surface, origin, scale, 1.0, Kind::Unspecified);
    surfaces
        .into_iter()
        .filter_map(|e| CropRenderElement::from_element(RescaleRenderElement::from_element(e, origin, factor), scale, inner))
        .enumerate()
        .map(|(i, inner)| PreviewElement {
            id: ids.get(tab, i),
            inner,
        })
        .collect()
}
