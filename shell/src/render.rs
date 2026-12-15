//! Drawing the shell window: the page and its dialogs and popups (smithay's Space), the
//! status bar (C3: `statusbar.rs` draws its pixels), and a cursor the page gave as a surface.

use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::utils::IsAlive;
use smithay::wayland::compositor::with_states;

use crate::protocol::Command;
use crate::state::State;

smithay::backend::renderer::element::render_elements! {
    pub ShellElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Bar=MemoryRenderBufferRenderElement<GlesRenderer>,
    Preview=crate::preview::PreviewElement,
}

impl State {
    pub fn render(&mut self) {
        let mut elements: Vec<ShellElement> = Vec::new();
        let age = self.backend.buffer_age().unwrap_or(0);
        // C6b: the output's scale (the shell window's); the Space renders the page at it.
        let scale = self.layout.scale;
        let mut probe_line = None;
        let fb = self.backend.window_size();
        // C-FLICKER: buffers of renders the GPU has finished go back to the page.
        self.held.collect();
        let mut sync = None;
        // C-FLOATPAGE: the pages a floating window may show (none when no window shows a page).
        // C-PICK-MIGRATE: the interactive floating windows' pages where their windows are now.
        self.sync_float_pages();
        self.sync_previews();
        let pages = self.float_pages();
        // C-PICK-MIGRATE: the open picker's floating window shows its rows in this layout.
        self.keys.pick_float_sync(&self.layout);
        let mut float_log = Vec::new();
        let damage = {
            let Ok((renderer, mut framebuffer)) = self.backend.bind() else {
                return;
            };
            // Topmost first: the cursor, then the bar.
            if let CursorImageStatus::Surface(surface) = &self.cursor {
                if surface.alive() && !self.over_bar {
                    let hotspot = with_states(surface, |s| {
                        s.data_map
                            .get::<CursorImageSurfaceData>()
                            .map(|d| d.lock().unwrap().hotspot)
                            .unwrap_or_default()
                    });
                    let pos = (self.pointer_loc - hotspot.to_f64()).to_physical(scale).to_i32_round();
                    elements.extend(
                        render_elements_from_surface_tree(renderer, surface, pos, scale, 1.0, Kind::Cursor)
                            .into_iter()
                            .map(ShellElement::Surface),
                    );
                }
            }
            if let (Some(bar), Some((loc, px))) = (self.layout.bar(), self.layout.bar_physical()) {
                // C6b: painted at the framebuffer's resolution (`px` physical pixels) and drawn
                // 1:1 into the bar's logical strip: `src` is the whole buffer (buffer scale 1),
                // `size` the strip's logical size, which smithay scales back to `px`.
                self.bar.update(&self.keys.bar_view(), px.w as u32, px.h as u32, scale);
                match MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    loc.to_f64(),
                    &self.bar.buffer,
                    None,
                    Some(smithay::utils::Rectangle::from_size((px.w as f64, px.h as f64).into())),
                    Some(bar.size),
                    Kind::Unspecified,
                ) {
                    Ok(e) => elements.push(ShellElement::Bar(e)),
                    Err(e) => eprintln!("[web] status bar: {e:?}"),
                }
            }
            // C-FLOATWIN: the floating windows over the page, topmost first (C-FLOATPAGE: with the pictures
            // of the pages they show; C-PICK-MIGRATE: the picker's list is one of them, docked right above
            // the bar and on top, `Keys::pick_float_sync` above).
            let floats = self
                .float_overlays
                .elements(renderer, &self.keys, &self.layout, &mut self.bar, &pages, &mut float_log);
            elements.extend(floats);
            // C-HINTS: lightweight badge overlay above the page and below floating windows / picker / bar.
            if let Some(badges) = self.badge_layer.element(renderer, &self.keys.overlay, &self.layout, &mut self.bar) {
                elements.push(badges);
            }
            let tracker = self.damage_tracker.as_mut().unwrap();
            match smithay::desktop::space::render_output(
                &self.output,
                renderer,
                &mut framebuffer,
                1.0,
                age,
                [&self.space],
                &elements,
                tracker,
                [0.1, 0.1, 0.1, 1.0],
            ) {
                Ok(r) => {
                    // C-FLICKER: the probe reads back what this frame shows (checks only).
                    if let Some((rects, n)) = &mut self.probe {
                        *n += 1;
                        probe_line = Some(probe_frame(renderer, &mut framebuffer, rects, *n, scale, fb));
                    }
                    sync = Some(r.sync.clone());
                    r.damage.cloned()
                }
                Err(e) => {
                    eprintln!("[web] render: {e:?}");
                    None
                }
            }
        };
        for line in float_log {
            self.log(&line);
        }
        if let Some(line) = probe_line {
            self.log(&line);
        }
        self.pacer.rendered(std::time::Instant::now());
        if let Some((since, n)) = &mut self.frame_stats {
            *n += 1;
            if since.elapsed() >= Duration::from_secs(5) {
                let line = format!("frames: {} renders in {:.1} s", n, since.elapsed().as_secs_f64());
                *since = std::time::Instant::now();
                *n = 0;
                self.log(&line);
            }
        }
        if let Some(damage) = damage {
            if let Err(e) = self.backend.submit(Some(&damage)) {
                self.log(&format!("submit: {e:?}"));
            }
        }
        // C-FLICKER: the page's dmabufs this render read stay ours until the GPU is done with it
        // (`sync.rs`): a new commit then does not release a buffer the GPU still samples.
        if let (Some(sync), true) = (sync, self.buffer_sync) {
            let buffers = self.drawn_dmabufs(&self.previewed_hidden());
            self.held.push(sync, buffers);
            self.poll_held();
        }
        // C6h: presentation feedback: the page's `presented` events say when and at which refresh
        // the frame was shown; Chromium derives its BeginFrame interval from them (without
        // wp_presentation it assumes 60 Hz).
        {
            use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
            use smithay::wayland::presentation::Refresh;
            let mut feedback = smithay::desktop::utils::OutputPresentationFeedback::new(&self.output);
            let out = self.output.clone();
            for w in self.space.elements() {
                w.take_presentation_feedback(&mut feedback, |_, _| Some(out.clone()), |_, _| Kind::Vsync);
            }
            let refresh = Refresh::fixed(self.pacer.interval());
            feedback.presented(self.presentation_clock.now(), refresh, 0, Kind::Vsync);
        }
        // Frame callbacks: the page draws its next frame now.
        let time = self.start.elapsed();
        let output = self.output.clone();
        for w in self.space.elements() {
            w.send_frame(&output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor {
            send_frames_surface_tree(surface, &output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
        // C-FLOATPAGE: a page previewed but not mapped draws on too.
        for s in self.previewed_hidden() {
            send_frames_surface_tree(&s, &output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
    }
}

impl State {
    /// C-FLOATPAGE: the pages the floating windows show: per page buffer its tab and root surface when it has
    /// a committed buffer, and the buffers' state (the current one's URL and title as `Keys` has them).
    fn float_pages(&self) -> crate::float::Pages {
        let shown = self.keys.floats.borrow().shown_pages();
        let mut pages = crate::float::Pages {
            surfaces: Default::default(),
            infos: Vec::new(),
        };
        if shown.is_empty() {
            return pages;
        }
        pages.infos = crate::buffers::infos(&self.keys.buffers);
        if let Some(b) = pages.infos.iter_mut().find(|b| b.current) {
            b.url = self.keys.url.clone();
            b.title = self.keys.title.clone();
        }
        for n in shown {
            let Some(tab) = self.keys.buffers.get(n).and_then(|b| b.tab) else {
                continue;
            };
            let Some((_, w)) = self.pages.iter().find(|(t, _)| *t == tab) else {
                continue;
            };
            if crate::state::has_buffer(w) {
                if let Some(t) = w.toplevel() {
                    pages.surfaces.insert(n, (tab, t.wl_surface().clone()));
                }
            }
        }
        pages
    }

    /// C-FLOATPAGE: asks the host to keep drawing exactly the pages some floating window shows (`set-visible`;
    /// PROTOCOL.md): a page the host hides commits a blank frame (live, CEF 156), and one hidden at once
    /// after `new-tab` may never have drawn. Called before every render.
    fn sync_previews(&mut self) {
        // C-PICK-MIGRATE: and the page area's while an interactive window that does not cover it all has the
        // keyboard (the host shows only the page with the keyboard).
        let page = self.layout.page();
        let under = self.keys.view_window().and_then(|v| {
            let covers = self.view_pages.iter().any(|(id, _, r)| *id == v && *r == page);
            (!covers)
                .then(|| self.keys.buffers.get(self.keys.main_buffer()).and_then(|b| b.tab))
                .flatten()
        });
        let want: std::collections::BTreeSet<u64> = self
            .keys
            .floats
            .borrow()
            .shown_pages()
            .into_iter()
            .filter_map(|n| self.keys.buffers.get(n).and_then(|b| b.tab))
            .chain(under)
            .filter(|t| self.pages.iter().any(|(p, _)| p == t))
            .collect();
        if want == self.preview_tabs {
            return;
        }
        let gone: Vec<u64> = self
            .preview_tabs
            .difference(&want)
            .copied()
            // A killed buffer's page is being closed (`close-tab`): nothing to hide.
            .filter(|t| self.keys.buffers.list.iter().any(|b| b.tab == Some(*t)))
            .collect();
        let new: Vec<u64> = want.difference(&self.preview_tabs).copied().collect();
        for tab in gone {
            self.send(Command::SetVisible { tab, visible: false });
        }
        for tab in new {
            self.send(Command::SetVisible { tab, visible: true });
        }
        self.preview_tabs = want;
    }

    /// C-FLOATPAGE: the previewed pages' root surfaces that are not mapped (not the current page): they get
    /// frame callbacks (the host keeps them drawing) and their buffers are held as the mapped ones' are.
    fn previewed_hidden(&self) -> Vec<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
        self.pages
            .iter()
            .filter(|(t, w)| self.preview_tabs.contains(t) && !self.space.elements().any(|e| e == w))
            .filter_map(|(_, w)| w.toplevel().map(|t| t.wl_surface().clone()))
            .collect()
    }

    /// C-FLICKER: the dmabuf-backed buffers of every surface drawn (the page's window trees,
    /// popups included, and a cursor surface; C-FLOATPAGE: and the `previewed` pages not mapped).
    fn drawn_dmabufs(
        &self,
        previewed: &[smithay::reexports::wayland_server::protocol::wl_surface::WlSurface],
    ) -> Vec<smithay::backend::renderer::utils::Buffer> {
        use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
        use smithay::wayland::compositor::{with_surface_tree_downward, TraversalAction};
        let mut out = Vec::new();
        let mut visit = |root: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface| {
            with_surface_tree_downward(
                root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                // The tree walk holds the surface's lock: read its states as given (no with_states).
                |_, states, _| {
                    let data = states.data_map.get::<RendererSurfaceStateUserData>();
                    if let Some(b) = data.and_then(|d| d.lock().unwrap().buffer().cloned()) {
                        if smithay::wayland::dmabuf::get_dmabuf(&b).is_ok() {
                            out.push(b);
                        }
                    }
                },
                |_, _, _| true,
            );
        };
        for w in self.space.elements() {
            if let Some(t) = w.toplevel() {
                visit(t.wl_surface());
                for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(t.wl_surface()) {
                    visit(popup.wl_surface());
                }
            }
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor {
            visit(surface);
        }
        for s in previewed {
            visit(s);
        }
        out
    }

    /// C-FLICKER: while renders are held, look again every millisecond (a GPU frame is done
    /// in well under one outer frame), so the page gets its buffers back without waiting for
    /// the next render.
    fn poll_held(&mut self) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if self.held_timer || self.held.pending() == 0 {
            return;
        }
        let armed = self
            .loop_handle
            .insert_source(Timer::from_duration(Duration::from_millis(1)), |_, _, state| {
                state.held.collect();
                if state.held.pending() == 0 {
                    state.held_timer = false;
                    TimeoutAction::Drop
                } else {
                    TimeoutAction::ToDuration(Duration::from_millis(1))
                }
            });
        self.held_timer = armed.is_ok();
    }
}

/// C-FLICKER: `probe.rs`'s rectangles of the frame just drawn, read back from the window's back
/// buffer inside a frame of its own (plain glReadPixels into memory: no surfaceless
/// make_current and no mapped pixel buffer around the swap, which NVIDIA's EGL fails with
/// EGLCreateSurface BadAlloc). Synchronous, so checks only.
fn probe_frame(
    renderer: &mut GlesRenderer,
    framebuffer: &mut smithay::backend::renderer::gles::GlesTarget<'_>,
    rects: &[crate::probe::Rect],
    n: u64,
    scale: f64,
    fb: smithay::utils::Size<i32, smithay::utils::Physical>,
) -> String {
    use smithay::backend::renderer::gles::ffi;
    use smithay::backend::renderer::{Frame, Renderer};
    let mut line = format!("probe: frame {n}");
    let mut frame = match renderer.render(framebuffer, fb, smithay::utils::Transform::Normal) {
        Ok(f) => f,
        Err(e) => return format!("{line} | frame: {e:?}"),
    };
    for r in rects {
        line.push_str(" | ");
        let Some((x, y, w, h)) = crate::probe::to_gl(*r, scale, fb.w, fb.h) else {
            line.push_str("outside");
            continue;
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let read = frame.with_context(|gl| unsafe {
            gl.BindBuffer(ffi::PIXEL_PACK_BUFFER, 0);
            gl.PixelStorei(ffi::PACK_ALIGNMENT, 4);
            gl.ReadPixels(x, y, w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, px.as_mut_ptr().cast());
            gl.GetError()
        });
        match read {
            Ok(ffi::NO_ERROR) => {
                let (lo, hi) = crate::probe::min_max(&px);
                line.push_str(&crate::probe::entry(lo, hi));
            }
            other => line.push_str(&format!("read: {other:?}")),
        }
    }
    let _ = frame.finish();
    line
}
