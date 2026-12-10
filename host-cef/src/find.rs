//! C-REGEX (PROTOCOL.md `find` / `find-clear`; KEYS.md Search): unified in-page finder for both
//! literal `/` (smartcase, regex-escaped) and `:regex /pattern/[flags]` (raw JS RegExp).
//!
//! Renderer: every main frame's V8 context gets `find.js` before any page script (`install`,
//! renderer.rs step 10). It returns a single dispatcher function kept per frame in a thread-local
//! (never exposed on `window`). The browser process sends `FIND_MSG` / `FIND_CLEAR_MSG` to the
//! main frame; `find.js` walks visible block-grouped text (plus open shadow DOM and text fields),
//! paints `CSS.highlights`, scrolls and selects the active match (so `:yank` works immediately),
//! and answers with `FIND_RESULT_MSG` carrying a small JSON summary.
//!
//! PDFs: Chromium's built-in PDF viewer renders via PDFium inside an `<embed>` with no DOM text.
//! When `find.js` sees `document.contentType === "application/pdf"`, it answers `{"pdf":true}`:
//! literal `/` falls back to native `CefBrowserHost::Find` (preserving PDF search), while `:regex`
//! answers with an error explaining that regex search is not supported on PDFs.

use std::cell::RefCell;
use std::collections::BTreeMap;

use cef::*;
use serde::Deserialize;

use crate::protocol::{Event, FindDir, TabId};

/// Browser -> renderer: find in main frame.
/// Arguments: 0 req_id (int), 1 query, 2 dir ("next"|"prev"), 3 match_case (bool),
/// 4 screen_top (bool), 5 regex (bool), 6 flags, 7 again (bool).
pub const FIND_MSG: &str = "web-host.find";
/// Browser -> renderer: clear highlights and focus the active match's link/control.
pub const FIND_CLEAR_MSG: &str = "web-host.find-clear";
/// Renderer -> browser: argument 0 req_id (int), argument 1 JSON `RendererReply`.
pub const FIND_RESULT_MSG: &str = "web-host.find-result";

const FIND_JS: &str = include_str!("find.js");

/// JSON reply from `find.js`'s `"find"` operation.
#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
pub struct RendererReply {
    #[serde(default)]
    pub index: i32,
    #[serde(default)]
    pub count: i32,
    #[serde(default)]
    pub wrapped: bool,
    #[serde(default)]
    pub pdf: bool,
    #[serde(default)]
    pub error: Option<String>,
}

pub fn parse_renderer_reply(json: &str) -> RendererReply {
    serde_json::from_str(json).unwrap_or_else(|e| RendererReply {
        error: Some(format!("find: malformed renderer reply: {e}")),
        ..Default::default()
    })
}

/// Identifies a find session so stepping (`n` / `N`) reuses the open session's matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindKey {
    pub query: String,
    pub match_case: bool,
    pub regex: bool,
    pub flags: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFind {
    pub id: u64,
    pub query: String,
    pub dir: FindDir,
    pub match_case: bool,
    pub regex: bool,
    pub flags: String,
    pub again: bool,
}

#[derive(Debug, Default)]
struct TabFind {
    last_key: Option<FindKey>,
    pending: Option<PendingFind>,
    native_pdf: bool,
}

/// What the browser side should do for a `Command::Find`.
#[derive(Debug, PartialEq, Eq)]
pub enum StartPlan {
    /// Send `FIND_MSG` to the renderer with `again`.
    Renderer { again: bool },
    /// Already in a native PDF find session for the same literal query: step natively.
    NativePdfStep,
}

/// What the browser side should do when `FIND_RESULT_MSG` arrives.
#[derive(Debug, PartialEq)]
pub enum ResultAction {
    /// Stale answer (superseded by a newer find, cleared, or navigated away).
    Ignore,
    /// Emit this `FindResult` event to the shell.
    Emit(Event),
    /// Page is a PDF and the query was literal: fall back to native `CefBrowserHost::Find`.
    NativePdfFallback(PendingFind),
}

/// Pure browser-side find state machine, unit tested without CEF.
#[derive(Debug, Default)]
pub struct FindState {
    tabs: BTreeMap<TabId, TabFind>,
}

impl FindState {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        tab: TabId,
        id: u64,
        query: String,
        dir: FindDir,
        match_case: bool,
        screen_top: bool,
        regex: bool,
        flags: String,
    ) -> StartPlan {
        let key = FindKey {
            query: query.clone(),
            match_case,
            regex,
            flags: flags.clone(),
        };
        let entry = self.tabs.entry(tab).or_default();
        let again = !screen_top && entry.last_key.as_ref() == Some(&key);
        entry.last_key = Some(key);
        if entry.native_pdf && again && !regex {
            entry.pending = None;
            return StartPlan::NativePdfStep;
        }
        entry.pending = Some(PendingFind {
            id,
            query,
            dir,
            match_case,
            regex,
            flags,
            again,
        });
        StartPlan::Renderer { again }
    }

    pub fn result(&mut self, tab: TabId, req_id_low: u32, reply: RendererReply) -> ResultAction {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return ResultAction::Ignore;
        };
        let matches_pending = entry.pending.as_ref().is_some_and(|p| (p.id as u32) == req_id_low);
        if !matches_pending {
            return ResultAction::Ignore;
        }
        let pending = entry.pending.take().unwrap();
        if reply.pdf {
            if pending.regex {
                entry.last_key = None;
                return ResultAction::Emit(Event::FindResult {
                    tab,
                    id: pending.id,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: Some("regex search is not supported on PDFs".into()),
                });
            }
            entry.native_pdf = true;
            return ResultAction::NativePdfFallback(pending);
        }
        entry.native_pdf = false;
        if let Some(err) = reply.error.filter(|e| !e.is_empty()) {
            entry.last_key = None;
            return ResultAction::Emit(Event::FindResult {
                tab,
                id: pending.id,
                index: 0,
                count: 0,
                wrapped: false,
                error: Some(err),
            });
        }
        ResultAction::Emit(Event::FindResult {
            tab,
            id: pending.id,
            index: if reply.count == 0 { 0 } else { reply.index },
            count: reply.count,
            wrapped: reply.wrapped,
            error: None,
        })
    }

    /// Ends the tab's find session. Returns true when a native PDF find session must also be
    /// stopped (`stop_finding(0)`).
    pub fn clear(&mut self, tab: TabId) -> bool {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return false;
        };
        entry.last_key = None;
        entry.pending = None;
        std::mem::take(&mut entry.native_pdf)
    }

    /// Drops all find state for `tab` (navigation or tab closed).
    pub fn forget(&mut self, tab: TabId) {
        self.tabs.remove(&tab);
    }
}

thread_local! {
    /// Browser side: per-tab find session state.
    static STATE: RefCell<FindState> = RefCell::new(FindState::default());
    /// Renderer side: per main frame (CEF frame identifier), its V8Context and `find.js` dispatcher.
    static FINDERS: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

fn id_to_int(id: u64) -> i32 {
    id as u32 as i32
}

fn id_from_int(i: i32) -> u32 {
    i as u32
}

// ---------- renderer side ----------

/// Renderer, OnContextCreated: install `find.js` in main frames only.
pub fn install(frame: &Frame, context: &mut V8Context) {
    if frame.is_main() == 0 {
        return;
    }
    let Some(f) = crate::renderer::call_with(context, "find", FIND_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    FINDERS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

/// Renderer, OnContextReleased: drop that context's finder.
pub fn released(context: &mut V8Context) {
    FINDERS.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

/// Renderer: called by `selection.rs` when `selection.js` sees no DOM selection. Returns the
/// active find match's text if it lies inside an unfocused `<input>` / `<textarea>`, else `""`.
pub fn active_field_text(id: &str) -> String {
    let found = FINDERS.with(|v| v.borrow().iter().find(|(i, _, _)| i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    let Some((context, f)) = found else {
        return String::new();
    };
    if context.enter() == 0 {
        return String::new();
    }
    let op = v8_value_create_string(Some(&CefString::from("field")));
    let res = f
        .execute_function(None, Some(&[op]))
        .filter(|r| r.is_string() != 0)
        .map(|r| CefString::from(&r.string_value()).to_string())
        .unwrap_or_default();
    context.exit();
    res
}

/// Renderer: handles `FIND_MSG` and `FIND_CLEAR_MSG`. Returns false for other messages.
pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    let name = CefString::from(&msg.name()).to_string();
    if name == FIND_CLEAR_MSG {
        let Some(frame) = frame else { return true };
        let id = frame_id(frame);
        let found = FINDERS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
        if let Some((context, f)) = found {
            if context.enter() != 0 {
                let op = v8_value_create_string(Some(&CefString::from("clear")));
                let _ = f.execute_function(None, Some(&[op]));
                context.exit();
            }
        }
        return true;
    }
    if name != FIND_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let Some(args) = msg.argument_list() else { return true };
    let req = args.int(0);
    let query = CefString::from(&args.string(1)).to_string();
    let dir = CefString::from(&args.string(2)).to_string();
    let match_case = args.bool(3) != 0;
    let screen_top = args.bool(4) != 0;
    let regex = args.bool(5) != 0;
    let flags = CefString::from(&args.string(6)).to_string();
    let again = args.bool(7) != 0;

    let id = frame_id(frame);
    let found = FINDERS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    let reply_json = match found {
        Some((context, f)) if context.enter() != 0 => {
            let v_args = [
                v8_value_create_string(Some(&CefString::from("find"))),
                v8_value_create_string(Some(&CefString::from(query.as_str()))),
                v8_value_create_string(Some(&CefString::from(dir.as_str()))),
                v8_value_create_bool(match_case as i32),
                v8_value_create_bool(screen_top as i32),
                v8_value_create_bool(regex as i32),
                v8_value_create_string(Some(&CefString::from(flags.as_str()))),
                v8_value_create_bool(again as i32),
            ];
            let s = f
                .execute_function(None, Some(&v_args))
                .filter(|r| r.is_string() != 0)
                .map(|r| CefString::from(&r.string_value()).to_string())
                .unwrap_or_else(|| r#"{"index":0,"count":0}"#.to_string());
            context.exit();
            s
        }
        _ => r#"{"index":0,"count":0}"#.to_string(),
    };

    if let Some(mut reply) = process_message_create(Some(&CefString::from(FIND_RESULT_MSG))) {
        if let Some(a) = reply.argument_list() {
            a.set_int(0, req);
            a.set_string(1, Some(&CefString::from(reply_json.as_str())));
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut reply));
    }
    true
}

// ---------- browser side ----------

/// Browser: starts or steps a find on `tab`.
#[allow(clippy::too_many_arguments)]
pub fn start(
    tab: TabId,
    browser: &Browser,
    id: u64,
    query: String,
    dir: FindDir,
    match_case: bool,
    screen_top: bool,
    regex: bool,
    flags: String,
) {
    let plan = STATE.with(|s| {
        s.borrow_mut()
            .start(tab, id, query.clone(), dir, match_case, screen_top, regex, flags.clone())
    });
    match plan {
        StartPlan::NativePdfStep => {
            crate::page::start_native_find(tab, browser, id, &query, dir, match_case, true);
        }
        StartPlan::Renderer { again } => {
            let msg = process_message_create(Some(&CefString::from(FIND_MSG)));
            let (Some(frame), Some(mut msg)) = (browser.main_frame(), msg) else {
                crate::control::emit(Event::FindResult {
                    tab,
                    id,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: None,
                });
                return;
            };
            let dir_s = match dir {
                FindDir::Next => "next",
                FindDir::Prev => "prev",
            };
            if let Some(a) = msg.argument_list() {
                a.set_int(0, id_to_int(id));
                a.set_string(1, Some(&CefString::from(query.as_str())));
                a.set_string(2, Some(&CefString::from(dir_s)));
                a.set_bool(3, match_case as i32);
                a.set_bool(4, screen_top as i32);
                a.set_bool(5, regex as i32);
                a.set_string(6, Some(&CefString::from(flags.as_str())));
                a.set_bool(7, again as i32);
            }
            frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
        }
    }
}

/// Browser: clears the active find highlights on `tab` and focuses the active match's link/control.
pub fn clear(tab: TabId, browser: &Browser) {
    let was_native = STATE.with(|s| s.borrow_mut().clear(tab));
    if let (Some(frame), Some(mut msg)) = (browser.main_frame(), process_message_create(Some(&CefString::from(FIND_CLEAR_MSG)))) {
        frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
    }
    if was_native {
        if let Some(h) = browser.host() {
            h.stop_finding(0);
        }
    }
}

/// Browser: drops find state for `tab` on navigation or close.
pub fn forget(tab: TabId) {
    STATE.with(|s| s.borrow_mut().forget(tab));
}

/// Browser: handles `FIND_RESULT_MSG` from page `tab`. Returns false for other messages.
pub fn result_message(tab: Option<TabId>, browser: Option<&Browser>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != FIND_RESULT_MSG {
        return false;
    }
    let (Some(tab), Some(a)) = (tab, msg.argument_list()) else {
        return true;
    };
    let req_id_low = id_from_int(a.int(0));
    let json = CefString::from(&a.string(1)).to_string();
    let reply = parse_renderer_reply(&json);
    let action = STATE.with(|s| s.borrow_mut().result(tab, req_id_low, reply));
    match action {
        ResultAction::Ignore => {}
        ResultAction::Emit(ev) => crate::control::emit(ev),
        ResultAction::NativePdfFallback(p) => {
            if let Some(b) = browser {
                crate::page::start_native_find(tab, b, p.id, &p.query, p.dir, p.match_case, p.again);
            } else {
                crate::control::emit(Event::FindResult {
                    tab,
                    id: p.id,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: None,
                });
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_renderer_reply_handles_ok_pdf_and_error() {
        assert_eq!(
            parse_renderer_reply(r#"{"index":2,"count":5,"wrapped":false}"#),
            RendererReply {
                index: 2,
                count: 5,
                wrapped: false,
                pdf: false,
                error: None,
            }
        );
        assert_eq!(
            parse_renderer_reply(r#"{"pdf":true}"#),
            RendererReply {
                pdf: true,
                ..Default::default()
            }
        );
        assert_eq!(
            parse_renderer_reply(r#"{"error":"regex: Invalid regular expression"}"#),
            RendererReply {
                error: Some("regex: Invalid regular expression".into()),
                ..Default::default()
            }
        );
        assert!(parse_renderer_reply("not json").error.is_some());
    }

    #[test]
    fn find_state_tracks_again_stale_and_pdf_fallback() {
        let mut s = FindState::default();
        assert_eq!(
            s.start(1, 10, "foo".into(), FindDir::Next, false, true, false, String::new()),
            StartPlan::Renderer { again: false }
        );
        // Same query without screen_top is a step (`again: true`).
        assert_eq!(
            s.start(1, 11, "foo".into(), FindDir::Next, false, false, false, String::new()),
            StartPlan::Renderer { again: true }
        );
        // Stale reply for id 10 is ignored.
        assert_eq!(
            s.result(
                1,
                10,
                RendererReply {
                    index: 1,
                    count: 3,
                    ..Default::default()
                }
            ),
            ResultAction::Ignore
        );
        // Latest reply for id 11 emits.
        assert_eq!(
            s.result(
                1,
                11,
                RendererReply {
                    index: 2,
                    count: 3,
                    ..Default::default()
                }
            ),
            ResultAction::Emit(Event::FindResult {
                tab: 1,
                id: 11,
                index: 2,
                count: 3,
                wrapped: false,
                error: None,
            })
        );
        // Clearing resets session so next find is fresh.
        assert!(!s.clear(1));
        assert_eq!(
            s.start(1, 12, "foo".into(), FindDir::Next, false, false, false, String::new()),
            StartPlan::Renderer { again: false }
        );
        // PDF reply for literal falls back to native find and marks native_pdf.
        assert!(matches!(
            s.result(
                1,
                12,
                RendererReply {
                    pdf: true,
                    ..Default::default()
                }
            ),
            ResultAction::NativePdfFallback(PendingFind { id: 12, .. })
        ));
        assert_eq!(
            s.start(1, 13, "foo".into(), FindDir::Next, false, false, false, String::new()),
            StartPlan::NativePdfStep
        );
        assert!(s.clear(1), "clearing a native PDF session reports native=true");
        // PDF reply for regex returns a clear error instead of falling back.
        assert_eq!(
            s.start(1, 14, r"\d+".into(), FindDir::Next, false, true, true, "i".into()),
            StartPlan::Renderer { again: false }
        );
        assert_eq!(
            s.result(
                1,
                14,
                RendererReply {
                    pdf: true,
                    ..Default::default()
                }
            ),
            ResultAction::Emit(Event::FindResult {
                tab: 1,
                id: 14,
                index: 0,
                count: 0,
                wrapped: false,
                error: Some("regex search is not supported on PDFs".into()),
            })
        );
    }
}
