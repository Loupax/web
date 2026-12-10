//! C-AUDIBLE: per-tab audible playback tracking.
//!
//! CEF 156 has no `CefDisplayHandler::OnAudioStateChange` yet (upstream PR #4335 is open) and
//! `CefAudioHandler` is Alloy-only and intercepts/mutes output. So:
//! - Renderer (`install`, at every script context's creation): `audio.js` watches `HTMLMediaElement`
//!   playback (`<audio>`, `<video>`, detached `new Audio()`, shadow DOM) and Web Audio
//!   (`AudioContext` nodes connected to `ctx.destination`, checked via a passive `AnalyserNode` ->
//!   zero-gain sink). Changes go to the browser process as `AUDIO_MSG` `(frame_id, audible)` through
//!   a native V8 function held only in the script's closure. `on_context_released` clears any frame
//!   that went away while still marked audible.
//! - Browser process (`handle_message`, `clear_tab`, `forget_tab`): keeps the set of audible frames
//!   per tab and emits `Event::Audible { tab, audible }` only when the tab's aggregate state flips.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use cef::*;

use crate::control::emit;
use crate::protocol::{Event, TabId};

/// Renderer -> browser: argument 0 is CEF's frame identifier, argument 1 whether that frame is
/// currently playing audible sound.
pub const AUDIO_MSG: &str = "web-host.audio";

const AUDIO_JS: &str = include_str!("audio.js");

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

fn send_audio(frame: &Frame, id: &str, audible: bool) {
    let Some(mut msg) = process_message_create(Some(&CefString::from(AUDIO_MSG))) else {
        return;
    };
    if let Some(a) = msg.argument_list() {
        a.set_string(0, Some(&CefString::from(id)));
        a.set_bool(1, audible as i32);
    }
    frame.send_process_message(ProcessId::BROWSER, Some(&mut msg));
}

thread_local! {
    /// Renderer: live script contexts we installed into, and the last audible state each reported.
    static CONTEXTS: RefCell<Vec<(String, V8Context, bool)>> = const { RefCell::new(Vec::new()) };
}

wrap_v8_handler! {
    struct AudioReportHandler {
        frame_id: String,
    }

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            let audible = arguments
                .and_then(|a| a.first())
                .and_then(|v| v.as_ref())
                .is_some_and(|v| v.is_bool() != 0 && v.bool_value() != 0);
            let Some(ctx) = v8_context_get_current_context() else { return 1 };
            CONTEXTS.with(|v| {
                let mut v = v.borrow_mut();
                for (_, c, state) in v.iter_mut() {
                    if c.is_same(Some(&mut ctx.clone())) != 0 {
                        *state = audible;
                        break;
                    }
                }
            });
            if let Some(frame) = ctx.frame() {
                send_audio(&frame, &self.frame_id, audible);
            }
            1
        }
    }
}

/// Renderer, OnContextCreated: install audio.js in this context with its private report callback.
pub fn install(frame: &Frame, context: &mut V8Context) {
    let id = frame_id(frame);
    let mut handler = AudioReportHandler::new(id.clone());
    let name = CefString::from("reportAudio");
    let func = v8_value_create_function(Some(&name), Some(&mut handler));
    CONTEXTS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0);
        v.push((id, context.clone(), false));
    });
    crate::renderer::call_with(context, "audio", AUDIO_JS, &[func]);
}

/// Renderer, OnContextReleased: drop this context and tell the browser `false` if it was still
/// marked audible (e.g. a removed iframe or a page that skipped `pagehide`).
pub fn released(browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: &mut V8Context) {
    let mut cleared_id: Option<String> = None;
    CONTEXTS.with(|v| {
        let mut v = v.borrow_mut();
        if let Some(pos) = v.iter().position(|(_, c, _)| c.is_same(Some(&mut context.clone())) != 0) {
            let (id, _, was_audible) = v.remove(pos);
            if was_audible && !v.iter().any(|(other, _, a)| *other == id && *a) {
                cleared_id = Some(id);
            }
        }
    });
    let Some(id) = cleared_id else { return };
    if let Some(f) = frame.filter(|f| f.is_valid() != 0) {
        send_audio(f, &id, false);
    } else if let Some(main) = browser.and_then(|b| b.main_frame()).filter(|f| f.is_valid() != 0) {
        send_audio(&main, &id, false);
    }
}

/// Browser-process state: per tab, the frames currently playing audible sound.
#[derive(Default)]
pub struct AudioState {
    tabs: HashMap<TabId, HashSet<String>>,
}

impl AudioState {
    /// Updates `frame`'s audible state on `tab`. Returns `Some(new_state)` only when `tab`'s
    /// aggregate audible state changed.
    pub fn update(&mut self, tab: TabId, frame: String, audible: bool) -> Option<bool> {
        let was = self.tabs.get(&tab).is_some_and(|s| !s.is_empty());
        if audible {
            self.tabs.entry(tab).or_default().insert(frame);
        } else if let Some(set) = self.tabs.get_mut(&tab) {
            set.remove(&frame);
            if set.is_empty() {
                self.tabs.remove(&tab);
            }
        }
        let now = self.tabs.get(&tab).is_some_and(|s| !s.is_empty());
        (now != was).then_some(now)
    }

    /// Clears all audible frames for `tab` (cross-document load or renderer crash). Returns
    /// `Some(false)` if the tab was audible.
    pub fn clear_tab(&mut self, tab: TabId) -> Option<bool> {
        let was = self.tabs.remove(&tab).is_some_and(|s| !s.is_empty());
        was.then_some(false)
    }

    /// Drops `tab` on close without emitting an event.
    pub fn forget_tab(&mut self, tab: TabId) {
        self.tabs.remove(&tab);
    }
}

static STATE: OnceLock<Mutex<AudioState>> = OnceLock::new();

fn state() -> std::sync::MutexGuard<'static, AudioState> {
    STATE.get_or_init(Default::default).lock().unwrap()
}

/// Browser: an `AUDIO_MSG` from page `tab`. Returns false for other messages.
pub fn handle_message(tab: Option<TabId>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != AUDIO_MSG {
        return false;
    }
    let (Some(tab), Some(a)) = (tab, msg.argument_list()) else {
        return true;
    };
    let frame = CefString::from(&a.string(0)).to_string();
    let audible = a.bool(1) != 0;
    let changed = state().update(tab, frame, audible);
    if let Some(audible) = changed {
        emit(Event::Audible { tab, audible });
    }
    true
}

/// Browser: cross-document load or renderer crash on `tab`.
pub fn clear_tab(tab: TabId) {
    let changed = state().clear_tab(tab);
    if let Some(audible) = changed {
        emit(Event::Audible { tab, audible });
    }
}

/// Browser: page `tab` closed.
pub fn forget_tab(tab: TabId) {
    state().forget_tab(tab);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_multiple_frames_and_only_emits_on_transitions() {
        let mut s = AudioState::default();
        assert_eq!(s.update(1, "main".into(), false), None);
        assert_eq!(s.update(1, "main".into(), true), Some(true));
        // Duplicate true from same frame: no event.
        assert_eq!(s.update(1, "main".into(), true), None);
        // Second frame (iframe) also becomes audible: tab was already audible, no event.
        assert_eq!(s.update(1, "sub".into(), true), None);
        // Main frame stops, iframe still playing: tab stays audible.
        assert_eq!(s.update(1, "main".into(), false), None);
        // Iframe stops: tab becomes silent.
        assert_eq!(s.update(1, "sub".into(), false), Some(false));
        // Duplicate false: no event.
        assert_eq!(s.update(1, "sub".into(), false), None);
    }

    #[test]
    fn clear_and_forget_are_scoped_per_tab() {
        let mut s = AudioState::default();
        assert_eq!(s.update(1, "f1".into(), true), Some(true));
        assert_eq!(s.update(2, "f2".into(), true), Some(true));

        assert_eq!(s.clear_tab(1), Some(false));
        assert_eq!(s.clear_tab(1), None);
        // Tab 2 untouched.
        assert_eq!(s.update(2, "f2".into(), true), None);
        assert_eq!(s.update(2, "f2".into(), false), Some(false));

        assert_eq!(s.update(3, "f3".into(), true), Some(true));
        s.forget_tab(3);
        assert_eq!(s.clear_tab(3), None);
    }
}
