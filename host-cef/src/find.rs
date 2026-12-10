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
/// 4 screen_top (bool), 5 regex (bool), 6 flags, 7 again (bool), 8 preview (bool).
pub const FIND_MSG: &str = "web-host.find";
/// Browser -> renderer: clear highlights and focus the active match's link/control.
pub const FIND_CLEAR_MSG: &str = "web-host.find-clear";
/// Browser -> renderer: cancel an active live preview, restoring scroll and prior highlights
/// without focusing any element (C-INCSEARCH).
pub const FIND_CANCEL_MSG: &str = "web-host.find-cancel";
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
    pub screen_top: bool,
    pub regex: bool,
    pub flags: String,
    pub again: bool,
    pub preview: bool,
}

#[derive(Debug, Default)]
struct TabFind {
    /// Last committed (non-preview) find key, so stepping (`n`/`N`) knows `again`.
    last_key: Option<FindKey>,
    /// The request currently in flight at the renderer.
    in_flight: Option<PendingFind>,
    /// Latest coalesced preview waiting while `in_flight` is busy (only the newest is kept).
    queued_preview: Option<PendingFind>,
    native_pdf: bool,
}

/// What the browser side should do for a `Command::Find`.
#[derive(Debug, PartialEq, Eq)]
pub enum StartPlan {
    /// Send `FIND_MSG` to the renderer with `again`.
    Renderer { again: bool },
    /// Preview queued while an earlier find is still running in the renderer (C-INCSEARCH).
    Queued,
    /// Already in a native PDF find session for the same literal query: step natively.
    NativePdfStep,
}

/// What the browser side should do when `FIND_RESULT_MSG` arrives.
#[derive(Debug, PartialEq)]
pub enum ResultAction {
    /// Stale answer (superseded by a newer find, cancelled, or navigated away), or PDF preview.
    Ignore,
    /// Emit this `FindResult` event to the shell.
    Emit(Event),
    /// Page is a PDF and the query was literal: fall back to native `CefBrowserHost::Find`.
    NativePdfFallback(PendingFind),
}

/// Outcome of handling a `FIND_RESULT_MSG`: an action for the completed request plus an optional
/// coalesced preview request to dispatch now that the renderer is free.
#[derive(Debug, PartialEq)]
pub struct ResultOutcome {
    pub action: ResultAction,
    pub next_preview: Option<PendingFind>,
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
        preview: bool,
    ) -> StartPlan {
        let entry = self.tabs.entry(tab).or_default();
        if preview {
            let pending = PendingFind {
                id,
                query,
                dir,
                match_case,
                screen_top,
                regex,
                flags,
                again: false,
                preview: true,
            };
            if entry.in_flight.is_some() {
                entry.queued_preview = Some(pending);
                return StartPlan::Queued;
            }
            entry.in_flight = Some(pending);
            return StartPlan::Renderer { again: false };
        }
        entry.queued_preview = None;
        let key = FindKey {
            query: query.clone(),
            match_case,
            regex,
            flags: flags.clone(),
        };
        let again = !screen_top && entry.last_key.as_ref() == Some(&key);
        entry.last_key = Some(key);
        if entry.native_pdf && again && !regex {
            entry.in_flight = None;
            return StartPlan::NativePdfStep;
        }
        entry.in_flight = Some(PendingFind {
            id,
            query,
            dir,
            match_case,
            screen_top,
            regex,
            flags,
            again,
            preview: false,
        });
        StartPlan::Renderer { again }
    }

    pub fn result(&mut self, tab: TabId, req_id_low: u32, reply: RendererReply) -> ResultOutcome {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            };
        };
        let matches_in_flight = entry.in_flight.as_ref().is_some_and(|p| (p.id as u32) == req_id_low);
        if !matches_in_flight {
            return ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            };
        }
        let pending = entry.in_flight.take().unwrap();
        let next_preview = entry.queued_preview.take();
        if let Some(ref next) = next_preview {
            entry.in_flight = Some(next.clone());
        }
        // A completed preview already superseded by a newer queued preview is dropped quietly so
        // the bar does not flash an outdated count right before the latest preview finishes.
        if pending.preview && next_preview.is_some() {
            return ResultOutcome {
                action: ResultAction::Ignore,
                next_preview,
            };
        }
        if reply.pdf {
            if pending.preview {
                return ResultOutcome {
                    action: ResultAction::Ignore,
                    next_preview,
                };
            }
            if pending.regex {
                entry.last_key = None;
                return ResultOutcome {
                    action: ResultAction::Emit(Event::FindResult {
                        tab,
                        id: pending.id,
                        index: 0,
                        count: 0,
                        wrapped: false,
                        error: Some("regex search is not supported on PDFs".into()),
                    }),
                    next_preview,
                };
            }
            entry.native_pdf = true;
            return ResultOutcome {
                action: ResultAction::NativePdfFallback(pending),
                next_preview,
            };
        }
        if !pending.preview {
            entry.native_pdf = false;
        }
        if let Some(err) = reply.error.filter(|e| !e.is_empty()) {
            if !pending.preview {
                entry.last_key = None;
            }
            return ResultOutcome {
                action: ResultAction::Emit(Event::FindResult {
                    tab,
                    id: pending.id,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: Some(err),
                }),
                next_preview,
            };
        }
        ResultOutcome {
            action: ResultAction::Emit(Event::FindResult {
                tab,
                id: pending.id,
                index: if reply.count == 0 { 0 } else { reply.index },
                count: reply.count,
                wrapped: reply.wrapped,
                error: None,
            }),
            next_preview,
        }
    }

    /// Cancels an active preview without disturbing any prior committed find session (`last_key`
    /// and `native_pdf` stay intact for `n`/`N`).
    pub fn cancel_preview(&mut self, tab: TabId) {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return;
        };
        entry.queued_preview = None;
        if entry.in_flight.as_ref().is_some_and(|p| p.preview) {
            entry.in_flight = None;
        }
    }

    /// Clears in-flight/queued find state when a frame was unavailable to dispatch to.
    pub fn clear_in_flight(&mut self, tab: TabId) {
        if let Some(entry) = self.tabs.get_mut(&tab) {
            entry.in_flight = None;
            entry.queued_preview = None;
        }
    }

    /// Ends the tab's find session. Returns true when a native PDF find session must also be
    /// stopped (`stop_finding(0)`).
    pub fn clear(&mut self, tab: TabId) -> bool {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return false;
        };
        entry.last_key = None;
        entry.in_flight = None;
        entry.queued_preview = None;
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

/// Renderer: handles `FIND_MSG`, `FIND_CLEAR_MSG` and `FIND_CANCEL_MSG`. Returns false for other messages.
pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    let name = CefString::from(&msg.name()).to_string();
    if name == FIND_CLEAR_MSG || name == FIND_CANCEL_MSG {
        let Some(frame) = frame else { return true };
        let op_name = if name == FIND_CLEAR_MSG { "clear" } else { "cancel" };
        let id = frame_id(frame);
        let found = FINDERS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
        if let Some((context, f)) = found {
            if context.enter() != 0 {
                let op = v8_value_create_string(Some(&CefString::from(op_name)));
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
    let preview = args.bool(8) != 0;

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
                v8_value_create_bool(preview as i32),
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

#[allow(clippy::too_many_arguments)]
fn send_renderer_find(
    tab: TabId,
    browser: &Browser,
    id: u64,
    query: &str,
    dir: FindDir,
    match_case: bool,
    screen_top: bool,
    regex: bool,
    flags: &str,
    again: bool,
    preview: bool,
) {
    let msg = process_message_create(Some(&CefString::from(FIND_MSG)));
    let (Some(frame), Some(mut msg)) = (browser.main_frame(), msg) else {
        STATE.with(|s| s.borrow_mut().clear_in_flight(tab));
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
        a.set_string(1, Some(&CefString::from(query)));
        a.set_string(2, Some(&CefString::from(dir_s)));
        a.set_bool(3, match_case as i32);
        a.set_bool(4, screen_top as i32);
        a.set_bool(5, regex as i32);
        a.set_string(6, Some(&CefString::from(flags)));
        a.set_bool(7, again as i32);
        a.set_bool(8, preview as i32);
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
}

/// Browser: starts or steps a find (or live preview) on `tab`.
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
    preview: bool,
) {
    let plan = STATE.with(|s| {
        s.borrow_mut()
            .start(tab, id, query.clone(), dir, match_case, screen_top, regex, flags.clone(), preview)
    });
    match plan {
        StartPlan::Queued => {}
        StartPlan::NativePdfStep => {
            crate::page::start_native_find(tab, browser, id, &query, dir, match_case, true);
        }
        StartPlan::Renderer { again } => {
            send_renderer_find(tab, browser, id, &query, dir, match_case, screen_top, regex, &flags, again, preview);
        }
    }
}

/// Browser: cancels an active live preview on `tab`, restoring scroll and any prior highlights
/// without focusing any element (C-INCSEARCH).
pub fn cancel_preview(tab: TabId, browser: &Browser) {
    STATE.with(|s| s.borrow_mut().cancel_preview(tab));
    if let (Some(frame), Some(mut msg)) = (
        browser.main_frame(),
        process_message_create(Some(&CefString::from(FIND_CANCEL_MSG))),
    ) {
        frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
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
    let outcome = STATE.with(|s| s.borrow_mut().result(tab, req_id_low, reply));
    match outcome.action {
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
    if let Some(next) = outcome.next_preview {
        if let Some(b) = browser {
            send_renderer_find(
                tab,
                b,
                next.id,
                &next.query,
                next.dir,
                next.match_case,
                next.screen_top,
                next.regex,
                &next.flags,
                next.again,
                next.preview,
            );
        } else {
            STATE.with(|s| s.borrow_mut().clear_in_flight(tab));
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
            s.start(1, 10, "foo".into(), FindDir::Next, false, true, false, String::new(), false),
            StartPlan::Renderer { again: false }
        );
        // Same query without screen_top is a step (`again: true`).
        assert_eq!(
            s.start(1, 11, "foo".into(), FindDir::Next, false, false, false, String::new(), false),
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
            ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            }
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
            ResultOutcome {
                action: ResultAction::Emit(Event::FindResult {
                    tab: 1,
                    id: 11,
                    index: 2,
                    count: 3,
                    wrapped: false,
                    error: None,
                }),
                next_preview: None,
            }
        );
        // Clearing resets session so next find is fresh.
        assert!(!s.clear(1));
        assert_eq!(
            s.start(1, 12, "foo".into(), FindDir::Next, false, false, false, String::new(), false),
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
            ResultOutcome {
                action: ResultAction::NativePdfFallback(PendingFind { id: 12, .. }),
                next_preview: None,
            }
        ));
        assert_eq!(
            s.start(1, 13, "foo".into(), FindDir::Next, false, false, false, String::new(), false),
            StartPlan::NativePdfStep
        );
        assert!(s.clear(1), "clearing a native PDF session reports native=true");
        // PDF reply for regex returns a clear error instead of falling back.
        assert_eq!(
            s.start(1, 14, r"\d+".into(), FindDir::Next, false, true, true, "i".into(), false),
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
            ResultOutcome {
                action: ResultAction::Emit(Event::FindResult {
                    tab: 1,
                    id: 14,
                    index: 0,
                    count: 0,
                    wrapped: false,
                    error: Some("regex search is not supported on PDFs".into()),
                }),
                next_preview: None,
            }
        );
    }

    #[test]
    fn find_state_preview_coalesces_preserves_last_key_and_skips_pdf_fallback() {
        let mut s = FindState::default();
        // Committed find establishes last_key = "old".
        assert_eq!(
            s.start(1, 1, "old".into(), FindDir::Next, false, true, false, String::new(), false),
            StartPlan::Renderer { again: false }
        );
        assert!(matches!(
            s.result(
                1,
                1,
                RendererReply {
                    index: 1,
                    count: 2,
                    ..Default::default()
                }
            )
            .action,
            ResultAction::Emit(Event::FindResult {
                id: 1,
                index: 1,
                count: 2,
                ..
            })
        ));

        // First preview sends immediately; while it is in flight, later previews coalesce.
        assert_eq!(
            s.start(1, 2, "n".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Renderer { again: false }
        );
        assert_eq!(
            s.start(1, 3, "ne".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Queued
        );
        assert_eq!(
            s.start(1, 4, "new".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Queued
        );
        // When id 2 returns, it is superseded by coalesced id 4 (id 3 was dropped).
        let out = s.result(
            1,
            2,
            RendererReply {
                index: 1,
                count: 9,
                ..Default::default()
            },
        );
        assert_eq!(out.action, ResultAction::Ignore);
        assert_eq!(out.next_preview.as_ref().map(|p| (p.id, p.query.as_str())), Some((4, "new")));

        // Cancelling preview drops in-flight preview and preserves committed `last_key = "old"`.
        s.cancel_preview(1);
        assert_eq!(
            s.result(
                1,
                4,
                RendererReply {
                    index: 1,
                    count: 1,
                    ..Default::default()
                }
            ),
            ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            }
        );
        // Stepping `n` on "old" still sees `again: true`.
        assert_eq!(
            s.start(1, 5, "old".into(), FindDir::Next, false, false, false, String::new(), false),
            StartPlan::Renderer { again: true }
        );
        s.result(
            1,
            5,
            RendererReply {
                index: 2,
                count: 2,
                ..Default::default()
            },
        );

        // PDF reply during preview is ignored (never triggers native PDF fallback).
        assert_eq!(
            s.start(1, 6, "pdf".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Renderer { again: false }
        );
        assert_eq!(
            s.result(
                1,
                6,
                RendererReply {
                    pdf: true,
                    ..Default::default()
                }
            ),
            ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            }
        );

        // Committed find drops any queued preview and supersedes an in-flight preview.
        assert_eq!(
            s.start(1, 7, "a".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Renderer { again: false }
        );
        assert_eq!(
            s.start(1, 8, "ab".into(), FindDir::Next, false, true, false, String::new(), true),
            StartPlan::Queued
        );
        assert_eq!(
            s.start(1, 9, "abc".into(), FindDir::Next, false, true, false, String::new(), false),
            StartPlan::Renderer { again: false }
        );
        assert_eq!(
            s.result(
                1,
                7,
                RendererReply {
                    index: 1,
                    count: 5,
                    ..Default::default()
                }
            ),
            ResultOutcome {
                action: ResultAction::Ignore,
                next_preview: None,
            }
        );
        assert_eq!(
            s.result(
                1,
                9,
                RendererReply {
                    index: 1,
                    count: 1,
                    ..Default::default()
                }
            ),
            ResultOutcome {
                action: ResultAction::Emit(Event::FindResult {
                    tab: 1,
                    id: 9,
                    index: 1,
                    count: 1,
                    wrapped: false,
                    error: None,
                }),
                next_preview: None,
            }
        );
    }
}
