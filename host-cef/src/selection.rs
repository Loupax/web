//! Native page selection and copy commands (`select-all`, `copy`, `clear-selection`; PROTOCOL.md):
//! - `select-all`: `CefFrame::SelectAll` on the page's focused frame (else its main frame).
//! - `copy`: `CefFrame::Copy` on the focused frame (else its main frame), delivering rich MIME
//!   types (`text/html`, `text/plain`, custom app formats) through the Wayland clipboard bridge.
//! - `clear-selection`: best-effort DOM `getSelection().removeAllRanges()` via the hardened
//!   `selection.js` closure installed in every frame before any page script (renderer.rs step 6).

use std::cell::RefCell;

use cef::*;

/// Browser -> renderer: clear the frame's DOM selection.
pub const CLEAR_SELECTION_MSG: &str = "web-host.clear-selection";

const SELECTION_JS: &str = include_str!("selection.js");

thread_local! {
    /// Renderer: per frame (CEF's frame identifier), its current context and selection.js's clearer.
    static CLEARERS: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

fn target_frame(browser: &Browser) -> Option<Frame> {
    browser.focused_frame().or_else(|| browser.main_frame())
}

/// Renderer, OnContextCreated: install selection.js in this context; its clearer replaces the frame's old one.
pub fn install(frame: &Frame, context: &mut V8Context) {
    let Some(f) = crate::renderer::call_with(context, "selection", SELECTION_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    CLEARERS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

/// Renderer, OnContextReleased: forget that context's clearer.
pub fn released(context: &mut V8Context) {
    CLEARERS.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

/// Renderer: handles `CLEAR_SELECTION_MSG` for `frame`. Returns false for other messages.
pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != CLEAR_SELECTION_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let id = frame_id(frame);
    let found = CLEARERS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    if let Some((mut context, f)) = found {
        let _ = f.execute_function_with_context(Some(&mut context), None, Some(&[]));
    }
    true
}

/// Browser: select all content in `browser`'s focused frame (else its main frame).
pub fn select_all(browser: &Browser) {
    if let Some(frame) = target_frame(browser) {
        frame.select_all();
    }
}

/// Browser: trigger native copy in `browser`'s focused frame (else its main frame).
pub fn copy(browser: &Browser) {
    if let Some(frame) = target_frame(browser) {
        frame.copy();
    }
}

/// Browser: best-effort clear the DOM selection in `browser`'s focused frame (else its main frame).
pub fn clear_selection(browser: &Browser) {
    let Some(frame) = target_frame(browser) else { return };
    if let Some(mut msg) = process_message_create(Some(&CefString::from(CLEAR_SELECTION_MSG))) {
        frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
    }
}
