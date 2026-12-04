//! C-FIELDEDIT (KEYS.md `:fieldEdit`; PROTOCOL.md "Field edit"): the shell reads the focused text
//! field (`field-read`), the user edits it in an external editor, and the shell writes the result
//! back into that same field (`field-write`) or lets it go (`field-cancel`).
//!
//! Renderer: every script context of every frame gets field_edit.js before any page script
//! (`install`, renderer.rs step 7). It returns a function, which the renderer keeps per frame (never
//! on `window`: pages cannot call it or forge its answers); that function keeps the fields being
//! edited by id. The browser process sends `FIELD_EDIT_MSG` (operation, id, argument) to a frame; the
//! renderer runs the frame's function and answers with `FIELD_EDIT_RESULT_MSG`.
//!
//! Browser: which frame. `read` goes to the page's focused frame (else its main frame), as
//! `selection` does; the frame is remembered per (page, id), so `write` and `cancel` reach exactly
//! that frame even after the focus moved. A frame that is gone answers `write` with `frame-gone`.
//!
//! Field contents are never logged (`protocol::event_text`, `protocol::command_log_text`).

use std::cell::RefCell;
use std::collections::HashMap;

use cef::*;

use crate::protocol::{Event, TabId};

/// Browser -> renderer: argument 0 the operation (`read`, `write`, `cancel`), 1 the id (an int),
/// 2 `read`'s cap in UTF-16 units (an int) or `write`'s text (a string).
pub const FIELD_EDIT_MSG: &str = "web-host.field-edit";
/// Renderer -> browser: argument 0 the operation, 1 the id, 2 ok (a bool), 3 `read`'s kind or the
/// reason it failed, 4 `read`'s text.
pub const FIELD_EDIT_RESULT_MSG: &str = "web-host.field-edit-result";

/// The largest field text the host reads or writes, in UTF-8 bytes (the shell's `EDIT_FIELD_MAX`
/// asks for no more than this).
pub const FIELD_EDIT_MAX: u64 = 4 * 1024 * 1024;

const FIELD_EDIT_JS: &str = include_str!("field_edit.js");

thread_local! {
    /// Renderer: per frame (CEF's frame identifier), its current context and field_edit.js's function.
    static EDITORS: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
    /// Browser: the frame each (page, id) was read from.
    static FRAMES: RefCell<HashMap<(TabId, u64), String>> = RefCell::new(HashMap::new());
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

/// The id travels as a CEF int (32 bits); the shell's ids count up from 1 (as selection.rs's).
fn id_to_int(id: u64) -> i32 {
    id as u32 as i32
}

fn id_from_int(i: i32) -> u64 {
    i as u32 as u64
}

/// Renderer, OnContextCreated: field_edit.js in this context; its function replaces the frame's old one.
pub fn install(frame: &Frame, context: &mut V8Context) {
    let Some(f) = crate::renderer::call_with(context, "field-edit", FIELD_EDIT_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    EDITORS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

/// Renderer, OnContextReleased: forget that context's function (and with it every field handle).
pub fn released(context: &mut V8Context) {
    EDITORS.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

fn string_at(v: &V8Value, i: i32) -> String {
    v.value_byindex(i)
        .filter(|s| s.is_string() != 0)
        .map(|s| CefString::from(&s.string_value()).to_string())
        .unwrap_or_default()
}

/// Renderer: a `FIELD_EDIT_MSG` for `frame`. Returns false for other messages.
pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != FIELD_EDIT_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let Some(args) = msg.argument_list() else { return true };
    let op = CefString::from(&args.string(0)).to_string();
    let id = args.int(1);
    let fid = frame_id(frame);
    let found = EDITORS.with(|v| {
        v.borrow()
            .iter()
            .find(|(i, _, _)| *i == fid)
            .map(|(_, c, f)| (c.clone(), f.clone()))
    });
    let (mut ok, mut kind, mut text) = (false, "gone".to_string(), String::new());
    if let Some((mut context, f)) = found {
        let arg = match op.as_str() {
            "read" => v8_value_create_int(args.int(2)),
            "write" => v8_value_create_string(Some(&CefString::from(&args.string(2)))),
            _ => v8_value_create_undefined(),
        };
        let call_args = [
            v8_value_create_string(Some(&CefString::from(op.as_str()))),
            v8_value_create_int(id),
            arg,
        ];
        let r = f.execute_function_with_context(Some(&mut context), None, Some(&call_args));
        // The answer is an array (an object): its elements can be read only inside its context.
        let entered = context.enter() != 0;
        match r.filter(|r| r.is_array() != 0) {
            Some(r) => {
                ok = r.value_byindex(0).is_some_and(|b| b.is_bool() != 0 && b.bool_value() != 0);
                kind = string_at(&r, 1);
                text = string_at(&r, 2);
            }
            None => kind = "error".to_string(),
        }
        if entered {
            context.exit();
        }
        // The exact cap is in UTF-8 bytes; the script checked UTF-16 units.
        if op == "read" && ok && text.len() as u64 > FIELD_EDIT_MAX {
            let cancel = [v8_value_create_string(Some(&CefString::from("cancel"))), v8_value_create_int(id)];
            f.execute_function_with_context(Some(&mut context), None, Some(&cancel));
            (ok, kind, text) = (false, "too-large".to_string(), String::new());
        }
    }
    if let Some(mut reply) = process_message_create(Some(&CefString::from(FIELD_EDIT_RESULT_MSG))) {
        if let Some(a) = reply.argument_list() {
            a.set_string(0, Some(&CefString::from(op.as_str())));
            a.set_int(1, id);
            a.set_bool(2, ok as i32);
            a.set_string(3, Some(&CefString::from(kind.as_str())));
            a.set_string(4, Some(&CefString::from(text.as_str())));
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut reply));
    }
    true
}

fn send(frame: &Frame, op: &str, id: u64, set_arg: impl FnOnce(&ListValue)) -> bool {
    let Some(mut msg) = process_message_create(Some(&CefString::from(FIELD_EDIT_MSG))) else {
        return false;
    };
    if let Some(a) = msg.argument_list() {
        a.set_string(0, Some(&CefString::from(op)));
        a.set_int(1, id_to_int(id));
        set_arg(&a);
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
    true
}

/// Browser, `field-read`: asks `browser`'s focused frame (else its main frame) for its focused text
/// field. No frame: a failed `field-read-result` at once.
pub fn read(tab: TabId, browser: &Browser, id: u64, max_bytes: u64) {
    let max = max_bytes.min(FIELD_EDIT_MAX).min(i32::MAX as u64) as i32;
    let frame = browser.focused_frame().or_else(|| browser.main_frame());
    let sent = frame.is_some_and(|f| {
        FRAMES.with(|m| m.borrow_mut().insert((tab, id), frame_id(&f)));
        send(&f, "read", id, |a| {
            a.set_int(2, max);
        })
    });
    if !sent {
        FRAMES.with(|m| m.borrow_mut().remove(&(tab, id)));
        read_failed(tab, id, "no-field");
    }
}

/// A failed `field-read-result`.
pub fn read_failed(tab: TabId, id: u64, reason: &str) {
    crate::control::emit(Event::FieldReadResult {
        tab,
        id,
        ok: false,
        kind: None,
        text: None,
        reason: Some(reason.to_string()),
    });
}

/// A failed `field-write-result`.
pub fn write_failed(tab: TabId, id: u64, reason: &str) {
    crate::control::emit(Event::FieldWriteResult {
        tab,
        id,
        ok: false,
        reason: Some(reason.to_string()),
    });
}

/// Browser, `field-write` / `field-cancel`: to the frame `id` was read from (and forgets it).
/// `text` None: cancel. A write to a frame that is gone fails at once; a cancel is dropped.
pub fn write(tab: TabId, browser: &Browser, id: u64, text: Option<&str>) {
    let frame = FRAMES
        .with(|m| m.borrow_mut().remove(&(tab, id)))
        .and_then(|f| browser.frame_by_identifier(Some(&CefString::from(f.as_str()))));
    let Some(frame) = frame else {
        if text.is_some() {
            write_failed(tab, id, "frame-gone");
        }
        return;
    };
    match text {
        Some(t) if t.len() as u64 > FIELD_EDIT_MAX => {
            send(&frame, "cancel", id, |_| {});
            write_failed(tab, id, "too-large");
        }
        Some(t) => {
            if !send(&frame, "write", id, |a| {
                a.set_string(2, Some(&CefString::from(t)));
            }) {
                write_failed(tab, id, "frame-gone");
            }
        }
        None => {
            send(&frame, "cancel", id, |_| {});
        }
    }
}

/// Browser: a page closed; its remembered frames go.
pub fn forget_tab(tab: TabId) {
    FRAMES.with(|m| m.borrow_mut().retain(|(t, _), _| *t != tab));
}

/// Browser: a `FIELD_EDIT_RESULT_MSG` from page `tab`. Returns false for other messages.
pub fn result_message(tab: Option<TabId>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != FIELD_EDIT_RESULT_MSG {
        return false;
    }
    let (Some(tab), Some(a)) = (tab, msg.argument_list()) else {
        return true;
    };
    let op = CefString::from(&a.string(0)).to_string();
    let id = id_from_int(a.int(1));
    let ok = a.bool(2) != 0;
    let kind = CefString::from(&a.string(3)).to_string();
    match op.as_str() {
        "read" if ok => crate::control::emit(Event::FieldReadResult {
            tab,
            id,
            ok,
            kind: Some(kind),
            text: Some(CefString::from(&a.string(4)).to_string()),
            reason: None,
        }),
        "read" => {
            FRAMES.with(|m| m.borrow_mut().remove(&(tab, id)));
            read_failed(tab, id, &kind)
        }
        "write" if ok => crate::control::emit(Event::FieldWriteResult { tab, id, ok, reason: None }),
        "write" => write_failed(tab, id, &kind),
        _ => log!("field-edit {op} {id}: done"),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_survives_the_int() {
        for id in [0u64, 1, 7, i32::MAX as u64, i32::MAX as u64 + 1, u32::MAX as u64] {
            assert_eq!(id_from_int(id_to_int(id)), id);
        }
    }

    #[test]
    fn the_script_refuses_passwords_and_keeps_its_own_references() {
        // The script is a function expression the renderer calls; check the points the issue's
        // security section names are in it (the behaviour itself is checked live).
        assert!(FIELD_EDIT_JS.trim_start().starts_with("//"));
        assert!(FIELD_EDIT_JS.contains("\"password\""));
        assert!(FIELD_EDIT_JS.contains("insertReplacementText"));
        assert!(FIELD_EDIT_JS.contains("inputValue.set"));
        assert!(!FIELD_EDIT_JS.contains("window."), "never on window");
    }
}
