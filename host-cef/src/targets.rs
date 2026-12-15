//! C-HINTS (`query-targets`, PROTOCOL.md "Target queries"): queries visible viewport targets
//! (images, links, inputs, all, or a CSS selector) in a page's main frame and returns their
//! viewport rects and unoccluded hit points to the shell.

use std::cell::RefCell;

use cef::*;
use serde::Deserialize;

use crate::control::emit;
use crate::protocol::{Event, PageTarget, TabId, TargetKind, Viewport};

/// Browser -> renderer: arg 0 = req (int), arg 1 = kind name, arg 2 = selector ("" if none),
/// arg 3 = min_size (-1 for default).
pub const QUERY_MSG: &str = "web-host.targets-query";
/// Renderer -> browser: arg 0 = req (int), arg 1 = JSON payload from `targets.js`.
pub const RESULT_MSG: &str = "web-host.targets-result";

const TARGETS_JS: &str = include_str!("targets.js");

/// Hard cap on returned targets (also enforced in `targets.js`).
pub const MAX_TARGETS: usize = 500;

#[derive(Debug, Default, Deserialize)]
struct JsResult {
    #[serde(default)]
    viewport: Viewport,
    #[serde(default)]
    targets: Vec<PageTarget>,
    #[serde(default)]
    error: Option<String>,
}

pub fn parse_js_result(raw: &str) -> (Viewport, Vec<PageTarget>, Option<String>) {
    match serde_json::from_str::<JsResult>(raw) {
        Ok(mut r) => {
            r.targets.truncate(MAX_TARGETS);
            (r.viewport, r.targets, r.error)
        }
        Err(e) => (Viewport::default(), Vec::new(), Some(format!("targets: bad result: {e}"))),
    }
}

thread_local! {
    /// Renderer: per main frame (CEF's frame identifier), its V8 context and `targets.js`'s function.
    static QUERIES: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

fn req_to_int(req: u64) -> i32 {
    req as u32 as i32
}

fn req_from_int(i: i32) -> u64 {
    i as u32 as u64
}

// ---------- renderer side ----------

pub fn install(frame: &Frame, context: &mut V8Context) {
    if frame.is_main() == 0 {
        return;
    }
    let Some(f) = crate::renderer::call_with(context, "targets", TARGETS_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    QUERIES.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

pub fn released(context: &mut V8Context) {
    QUERIES.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != QUERY_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let (req, kind, selector, min_size) = match msg.argument_list() {
        Some(a) => (
            a.int(0),
            CefString::from(&a.string(1)).to_string(),
            CefString::from(&a.string(2)).to_string(),
            a.int(3),
        ),
        None => (0, "images".to_string(), String::new(), -1),
    };
    let id = frame_id(frame);
    let found = QUERIES.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    let json = match found {
        Some((context, f)) => {
            if context.enter() != 0 {
                let a_kind = v8_value_create_string(Some(&CefString::from(kind.as_str())));
                let a_sel = v8_value_create_string(Some(&CefString::from(selector.as_str())));
                let a_min = if min_size >= 0 {
                    v8_value_create_int(min_size)
                } else {
                    v8_value_create_undefined()
                };
                let args = [a_kind, a_sel, a_min];
                let res = f
                    .execute_function(None, Some(&args))
                    .filter(|r| r.is_string() != 0)
                    .map(|r| CefString::from(&r.string_value()).to_string())
                    .unwrap_or_else(|| r#"{"viewport":{"width":0,"height":0},"targets":[]}"#.to_string());
                context.exit();
                res
            } else {
                r#"{"viewport":{"width":0,"height":0},"targets":[]}"#.to_string()
            }
        }
        None => r#"{"viewport":{"width":0,"height":0},"targets":[]}"#.to_string(),
    };
    if let Some(mut reply) = process_message_create(Some(&CefString::from(RESULT_MSG))) {
        if let Some(a) = reply.argument_list() {
            a.set_int(0, req);
            a.set_string(1, Some(&CefString::from(json.as_str())));
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut reply));
    }
    true
}

// ---------- browser side ----------

pub fn emit_empty(tab: TabId, req: u64, error: Option<String>) {
    emit(Event::Targets {
        tab,
        req,
        viewport: Viewport::default(),
        targets: Vec::new(),
        error,
    });
}

pub fn request(tab: TabId, browser: &Browser, req: u64, kind: TargetKind, selector: Option<&str>, min_size: Option<u32>) {
    let Some(frame) = browser.main_frame() else {
        emit_empty(tab, req, Some("no main frame".to_string()));
        return;
    };
    let Some(mut msg) = process_message_create(Some(&CefString::from(QUERY_MSG))) else {
        emit_empty(tab, req, Some("ipc message creation failed".to_string()));
        return;
    };
    if let Some(a) = msg.argument_list() {
        a.set_int(0, req_to_int(req));
        a.set_string(1, Some(&CefString::from(kind.name())));
        a.set_string(2, Some(&CefString::from(selector.unwrap_or(""))));
        a.set_int(3, min_size.map(|m| m.min(i32::MAX as u32) as i32).unwrap_or(-1));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
}

pub fn result_message(tab: Option<TabId>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != RESULT_MSG {
        return false;
    }
    let (Some(tab), Some(a)) = (tab, msg.argument_list()) else {
        return true;
    };
    let req = req_from_int(a.int(0));
    let raw = CefString::from(&a.string(1)).to_string();
    let (viewport, targets, error) = parse_js_result(&raw);
    emit(Event::Targets {
        tab,
        req,
        viewport,
        targets,
        error,
    });
    true
}

/// Sends a synthetic left or middle mouse click at viewport `(x, y)` on `browser`.
pub fn click_at(browser: &Browser, x: i32, y: i32, middle: bool) {
    let Some(host) = browser.host() else { return };
    let button = || if middle { MouseButtonType::MIDDLE } else { MouseButtonType::LEFT };
    let ev = MouseEvent { x, y, modifiers: 0 };
    host.send_mouse_move_event(Some(&ev), 0);
    host.send_mouse_click_event(Some(&ev), button(), 0, 1);
    host.send_mouse_click_event(Some(&ev), button(), 1, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_js_result_handles_targets_and_errors() {
        let raw =
            r#"{"viewport":{"width":1280,"height":720},"targets":[{"x":10,"y":20,"width":200,"height":100,"cx":110,"cy":70,"tag":"img"}]}"#;
        let (vp, targets, err) = parse_js_result(raw);
        assert_eq!(vp, Viewport { width: 1280, height: 720 });
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].tag, "img");
        assert_eq!((targets[0].cx, targets[0].cy), (110, 70));
        assert_eq!(err, None);

        let err_raw = r#"{"viewport":{"width":800,"height":600},"targets":[],"error":"bad selector"}"#;
        let (vp, targets, err) = parse_js_result(err_raw);
        assert_eq!(vp, Viewport { width: 800, height: 600 });
        assert!(targets.is_empty());
        assert_eq!(err.as_deref(), Some("bad selector"));

        let (_, targets, err) = parse_js_result("not json");
        assert!(targets.is_empty());
        assert!(err.unwrap().contains("bad result"));
    }

    #[test]
    fn script_keeps_its_own_references() {
        assert!(TARGETS_JS.contains("Document.prototype, \"querySelectorAll\""));
        assert!(TARGETS_JS.contains("elementFromPoint"));
        assert!(TARGETS_JS.contains("getBoundingClientRect"));
    }
}
