//! C-CTXMENU (`:contextMenu`, PROTOCOL.md "Context menu"): trigger the engine's context menu on
//! the current selection (or caret / focused element) and expose every actionable item CEF
//! provides to the shell's picker without ever showing Chrome's native popup.
//!
//! Regular mouse right-clicks remain suppressed exactly as in C-NOMENU (`on_before_context_menu`
//! clears the model, `run_context_menu` cancels and returns handled), so pages with their own
//! `contextmenu` handlers keep working. Only when `:contextMenu` arms capture for a tab does
//! `HostContextMenuHandler` keep the model, walk its items (including submenus via `type_at`),
//! hold `RunContextMenuCallback` asynchronously, and emit `context-menu` to the shell.

use std::cell::RefCell;
use std::collections::BTreeMap;

use cef::*;

use crate::control::{connected, emit};
use crate::protocol::{ContextMenuItem, ContextMenuItemKind, Event, TabId};

/// Browser -> renderer: argument 0 is the request number (an int).
pub const TARGET_MSG: &str = "web-host.ctxmenu-target";
/// Renderer -> browser: argument 0 is the request number, argument 1 is `"key"` or `"point:x:y"`.
pub const TARGET_RESULT_MSG: &str = "web-host.ctxmenu-target-result";

const CTXMENU_JS: &str = include_str!("ctxmenu.js");

/// How long an armed `:contextMenu` waits for CEF's `run_context_menu` before giving up and
/// answering with an empty item list (e.g. when a page's `contextmenu` handler called
/// `preventDefault()`).
const ARM_TIMEOUT_MS: i64 = 500;
/// Maximum submenu recursion depth when flattening CEF's `MenuModel`.
const MAX_SUBMENU_DEPTH: usize = 8;

/// Target returned by `ctxmenu.js` for where to trigger the context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerTarget {
    Key,
    Point(i32, i32),
}

pub fn parse_target(s: &str) -> TriggerTarget {
    if let Some(rest) = s.strip_prefix("point:") {
        if let Some((xs, ys)) = rest.split_once(':') {
            if let (Ok(x), Ok(y)) = (xs.parse::<i32>(), ys.parse::<i32>()) {
                return TriggerTarget::Point(x, y);
            }
        }
    }
    TriggerTarget::Key
}

/// Strips Chromium/GTK mnemonic `&` markers (`&Copy` -> `Copy`, `A && B` -> `A & B`), replaces
/// control characters with spaces, and trims surrounding whitespace.
pub fn clean_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// Joins a submenu prefix with a child item's label.
pub fn flatten_label(prefix: &str, label: &str) -> String {
    if prefix.is_empty() {
        label.to_string()
    } else if label.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} > {label}")
    }
}

/// Pure state for armed `:contextMenu` requests and open menu callbacks, generic over the callback
/// type so all lifecycle transitions are unit-tested without CEF.
pub struct MenuState<C> {
    next_id: u64,
    next_seq: u64,
    /// Tab -> (shell request id, arm sequence number).
    armed: BTreeMap<TabId, (u64, u64)>,
    /// Open menu id -> (tab, callback).
    open: BTreeMap<u64, (TabId, C)>,
}

impl<C> Default for MenuState<C> {
    fn default() -> Self {
        Self {
            next_id: 1,
            next_seq: 1,
            armed: BTreeMap::new(),
            open: BTreeMap::new(),
        }
    }
}

impl<C> MenuState<C> {
    /// Arms capture for `(tab, req)`. Returns `(seq, superseded_req, cancelled_open_callbacks)`.
    pub fn arm(&mut self, tab: TabId, req: u64) -> (u64, Option<u64>, Vec<(u64, C)>) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let old_req = self.armed.insert(tab, (req, seq)).map(|(r, _)| r);
        let old_open = self.take_open_tab(tab);
        (seq, old_req, old_open)
    }

    pub fn is_armed(&self, tab: TabId) -> bool {
        self.armed.contains_key(&tab)
    }

    /// Returns true if `(tab, req)` is still the active armed request for `tab`.
    pub fn is_armed_req(&self, tab: TabId, req: u64) -> bool {
        self.armed.get(&tab).is_some_and(|(r, _)| *r == req)
    }

    /// Claims the armed request for `tab` when `run_context_menu` fires.
    pub fn take_armed(&mut self, tab: TabId) -> Option<u64> {
        self.armed.remove(&tab).map(|(req, _)| req)
    }

    /// Fires when the timeout for `(tab, seq)` expires: disarms and returns `Some(req)` only if
    /// that exact arm is still waiting.
    pub fn timeout(&mut self, tab: TabId, seq: u64) -> Option<u64> {
        if self.armed.get(&tab).is_some_and(|(_, s)| *s == seq) {
            self.armed.remove(&tab).map(|(req, _)| req)
        } else {
            None
        }
    }

    /// Registers an open callback for `tab` and returns its menu handle id.
    pub fn add_open(&mut self, tab: TabId, cb: C) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.open.insert(id, (tab, cb));
        id
    }

    /// Takes the open callback `id` once (for `pick` or `cancel`).
    pub fn take_open(&mut self, id: u64) -> Option<C> {
        self.open.remove(&id).map(|(_, cb)| cb)
    }

    fn take_open_tab(&mut self, tab: TabId) -> Vec<(u64, C)> {
        let ids: Vec<u64> = self.open.iter().filter(|(_, (t, _))| *t == tab).map(|(i, _)| *i).collect();
        ids.into_iter().filter_map(|i| self.open.remove(&i).map(|(_, c)| (i, c))).collect()
    }

    /// Clears any armed request and open callbacks for `tab` (navigation, crash, close).
    pub fn clear_tab(&mut self, tab: TabId) -> (Option<u64>, Vec<(u64, C)>) {
        let req = self.armed.remove(&tab).map(|(r, _)| r);
        let open = self.take_open_tab(tab);
        (req, open)
    }

    /// Clears every armed request and open callback (quit, shell gone).
    pub fn clear_all(&mut self) -> Vec<(u64, C)> {
        self.armed.clear();
        std::mem::take(&mut self.open).into_iter().map(|(i, (_, c))| (i, c)).collect()
    }
}

thread_local! {
    static STATE: RefCell<MenuState<RunContextMenuCallback>> = RefCell::new(MenuState::default());
    /// Renderer: per frame (CEF's frame identifier), its current context and ctxmenu.js's function.
    static TARGETS: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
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

// ---------- renderer side (target query) ----------

pub fn install(frame: &Frame, context: &mut V8Context) {
    let Some(f) = crate::renderer::call_with(context, "ctxmenu", CTXMENU_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    TARGETS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

pub fn released(context: &mut V8Context) {
    TARGETS.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != TARGET_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let req = msg.argument_list().map(|a| a.int(0)).unwrap_or(0);
    let id = frame_id(frame);
    let found = TARGETS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    let target = match found {
        Some((mut context, f)) => f
            .execute_function_with_context(Some(&mut context), None, Some(&[]))
            .filter(|r| r.is_string() != 0)
            .map(|r| CefString::from(&r.string_value()).to_string())
            .unwrap_or_else(|| "key".to_string()),
        None => "key".to_string(),
    };
    if let Some(mut reply) = process_message_create(Some(&CefString::from(TARGET_RESULT_MSG))) {
        if let Some(a) = reply.argument_list() {
            a.set_int(0, req);
            a.set_string(1, Some(&CefString::from(target.as_str())));
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut reply));
    }
    true
}

// ---------- browser side ----------

fn emit_empty(tab: TabId, req: u64) {
    emit(Event::ContextMenu {
        tab,
        req,
        id: 0,
        items: vec![],
    });
}

wrap_task! {
    struct ArmTimeoutTask {
        tab: TabId,
        seq: u64,
    }

    impl Task {
        fn execute(&self) {
            if let Some(req) = STATE.with(|s| s.borrow_mut().timeout(self.tab, self.seq)) {
                log!("context menu: tab {} req {req} timed out (no menu opened)", self.tab);
                emit_empty(self.tab, req);
            }
        }
    }
}

/// Sends Chromium's keyboard context-menu key (`VKEY_APPS` / Menu key) to `host`.
fn trigger_key(host: &BrowserHost) {
    // VKEY_APPS (0x5D) / XK_Menu (0xFF67): Blink's EventHandler::KeyEvent opens the context menu
    // at the current caret, selection, or focused element.
    const VKEY_APPS: i32 = 0x5D;
    const XK_MENU: i32 = 0xFF67;
    let down = KeyEvent {
        size: std::mem::size_of::<sys::_cef_key_event_t>(),
        type_: KeyEventType::RAWKEYDOWN,
        modifiers: 0,
        windows_key_code: VKEY_APPS,
        native_key_code: XK_MENU,
        is_system_key: 0,
        character: 0,
        unmodified_character: 0,
        focus_on_editable_field: 0,
    };
    let up = KeyEvent {
        type_: KeyEventType::KEYUP,
        ..down.clone()
    };
    host.send_key_event(Some(&down));
    host.send_key_event(Some(&up));
}

/// Sends a synthetic right-click at viewport `(x, y)` to `host` (preserves an existing selection
/// at that point and opens the context menu for the selected text and any enclosing link).
fn trigger_point(host: &BrowserHost, x: i32, y: i32) {
    let ev = MouseEvent { x, y, modifiers: 0 };
    host.send_mouse_move_event(Some(&ev), 0);
    host.send_mouse_click_event(Some(&ev), MouseButtonType::RIGHT, 0, 1);
    host.send_mouse_click_event(Some(&ev), MouseButtonType::RIGHT, 1, 1);
}

fn fire_trigger(tab: TabId, browser: &Browser, target: TriggerTarget) {
    let Some(host) = browser.host() else {
        if let Some(req) = STATE.with(|s| s.borrow_mut().take_armed(tab)) {
            emit_empty(tab, req);
        }
        return;
    };
    match target {
        TriggerTarget::Key => {
            log!("context menu: triggering via Menu key on tab {tab}");
            trigger_key(&host);
        }
        TriggerTarget::Point(x, y) => {
            log!("context menu: triggering via right-click at ({x}, {y}) on tab {tab}");
            trigger_point(&host, x, y);
        }
    }
}

/// Browser: handles `Command::ContextMenu { req, x, y }` for `browser` (`tab`).
/// When `point` is `Some((x, y))`, triggers the synthetic right-click directly at viewport `(x, y)`
/// without querying `ctxmenu.js`.
pub fn request(tab: TabId, browser: &Browser, req: u64, point: Option<(i32, i32)>) {
    let (seq, old_req, old_open) = STATE.with(|s| s.borrow_mut().arm(tab, req));
    for (id, cb) in old_open {
        log!("context menu {id}: superseded by new request, cancelled");
        cb.cancel();
    }
    if let Some(old_req) = old_req {
        emit_empty(tab, old_req);
    }
    post_delayed_task(ThreadId::UI, Some(&mut ArmTimeoutTask::new(tab, seq)), ARM_TIMEOUT_MS);

    if let Some((x, y)) = point {
        return fire_trigger(tab, browser, TriggerTarget::Point(x, y));
    }

    let frame = browser.focused_frame().or_else(|| browser.main_frame());
    let msg = process_message_create(Some(&CefString::from(TARGET_MSG)));
    let (Some(frame), Some(mut msg)) = (frame, msg) else {
        return fire_trigger(tab, browser, TriggerTarget::Key);
    };
    if let Some(a) = msg.argument_list() {
        a.set_int(0, req_to_int(req));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
}

/// Browser: handles `TARGET_RESULT_MSG` from the renderer for page `tab`.
pub fn result_message(tab: Option<TabId>, browser: Option<&Browser>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != TARGET_RESULT_MSG {
        return false;
    }
    let (Some(tab), Some(browser), Some(a)) = (tab, browser, msg.argument_list()) else {
        return true;
    };
    let req = req_from_int(a.int(0));
    if !STATE.with(|s| s.borrow().is_armed_req(tab, req)) {
        return true;
    }
    let raw = CefString::from(&a.string(1)).to_string();
    fire_trigger(tab, browser, parse_target(&raw));
    true
}

/// Browser: handles `Command::ContextMenuPick { id, item }`.
pub fn pick(id: u64, item: i32) {
    match STATE.with(|s| s.borrow_mut().take_open(id)) {
        Some(cb) => {
            log!("context menu {id}: picked item {item}");
            cb.cont(item, EventFlags::default());
        }
        None => log!("context menu {id}: pick {item} ignored (unknown or already ended)"),
    }
}

/// Browser: handles `Command::ContextMenuCancel { id }`.
pub fn cancel(id: u64) {
    match STATE.with(|s| s.borrow_mut().take_open(id)) {
        Some(cb) => {
            log!("context menu {id}: cancelled");
            cb.cancel();
        }
        None => log!("context menu {id}: cancel ignored (unknown or already ended)"),
    }
}

/// Navigation, crash, or tab close: cancels any armed request or open menu for `tab`.
pub fn clear_tab(tab: TabId, why: &str) {
    let (req, open) = STATE.with(|s| s.borrow_mut().clear_tab(tab));
    for (id, cb) in open {
        log!("context menu {id}: tab {tab} {why}, cancelled");
        cb.cancel();
    }
    if let Some(req) = req {
        log!("context menu: armed req {req} on tab {tab} cleared ({why})");
        emit_empty(tab, req);
    }
}

/// Quit or shell disconnect: cancels every open menu.
pub fn cancel_all() {
    for (id, cb) in STATE.with(|s| s.borrow_mut().clear_all()) {
        log!("context menu {id}: host stopping, cancelled");
        cb.cancel();
    }
}

/// Maps a CEF `MenuItemType` to the protocol's `ContextMenuItemKind`.
pub fn item_kind(kind: MenuItemType) -> ContextMenuItemKind {
    if kind == MenuItemType::CHECK {
        ContextMenuItemKind::Check
    } else if kind == MenuItemType::RADIO {
        ContextMenuItemKind::Radio
    } else {
        ContextMenuItemKind::Command
    }
}

fn collect_items(model: &MenuModel, prefix: &str, depth: usize, out: &mut Vec<ContextMenuItem>) {
    if depth > MAX_SUBMENU_DEPTH {
        return;
    }
    let count = model.count();
    for i in 0..count {
        if model.is_visible_at(i) == 0 {
            continue;
        }
        let kind = model.type_at(i);
        if kind == MenuItemType::SEPARATOR || kind == MenuItemType::NONE {
            continue;
        }
        if model.is_enabled_at(i) == 0 {
            continue;
        }
        let label = clean_label(&CefString::from(&model.label_at(i)).to_string());
        if kind == MenuItemType::SUBMENU {
            // C-NOMENU finding: `sub_menu_at` returns Some for ordinary items, so check `type_at`
            // before calling it.
            if let Some(sub) = model.sub_menu_at(i) {
                let next_prefix = flatten_label(prefix, &label);
                collect_items(&sub, &next_prefix, depth + 1, out);
            }
            continue;
        }
        if label.is_empty() {
            continue;
        }
        let kind = item_kind(kind);
        let checked = kind != ContextMenuItemKind::Command && model.is_checked_at(i) != 0;
        out.push(ContextMenuItem {
            id: model.command_id_at(i),
            label: flatten_label(prefix, &label),
            kind,
            checked,
        });
    }
}

wrap_context_menu_handler! {
    pub struct HostContextMenuHandler {}

    impl ContextMenuHandler {
        // C-NOMENU + C-CTXMENU: regular right-clicks clear the model and cancel `run_context_menu`
        // (no popup, page's own `contextmenu` handlers keep working). When `:contextMenu` arms
        // capture for a tab, `on_before_context_menu` leaves the model intact and `run_context_menu`
        // collects every enabled item and hands them to the shell's picker instead of Chrome's UI.
        fn on_before_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let Some(model) = model else { return };
            let tab = browser.map(|b| b.identifier());
            let armed = tab.is_some_and(|t| STATE.with(|s| s.borrow().is_armed(t)));
            let n = model.count();
            if armed {
                log!("context menu: armed for tab {} ({n} top-level items)", tab.unwrap_or(0));
                return;
            }
            model.clear();
            log!("context menu: suppressed ({n} items cleared)");
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> ::std::os::raw::c_int {
            let tab = browser.map(|b| b.identifier());
            let req = tab.and_then(|t| STATE.with(|s| s.borrow_mut().take_armed(t)));
            if let (Some(tab), Some(req), Some(model), Some(cb)) = (tab, req, model, callback.as_ref()) {
                let mut items = Vec::new();
                collect_items(model, "", 0, &mut items);
                if !connected() || items.is_empty() {
                    cb.cancel();
                    log!("context menu: tab {tab} req {req} empty (cancelled)");
                    emit_empty(tab, req);
                    return 1;
                }
                let id = STATE.with(|s| s.borrow_mut().add_open(tab, (*cb).clone()));
                log!("context menu {id}: tab {tab} req {req} captured {} items", items.len());
                emit(Event::ContextMenu { tab, req, id, items });
                return 1;
            }
            if let Some(cb) = callback {
                cb.cancel();
            }
            if let (Some(tab), Some(req)) = (tab, req) {
                emit_empty(tab, req);
            } else {
                log!("context menu: run suppressed");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_label_strips_mnemonics_and_keeps_escaped_ampersands() {
        assert_eq!(clean_label("&Copy"), "Copy");
        assert_eq!(clean_label("Save &as..."), "Save as...");
        assert_eq!(clean_label("Find && &Replace"), "Find & Replace");
        assert_eq!(clean_label("  &Paste\tand\nmatch  "), "Paste and match");
    }

    #[test]
    fn flatten_label_joins_submenu_prefixes() {
        assert_eq!(flatten_label("", "Copy"), "Copy");
        assert_eq!(flatten_label("Spelling", "Check"), "Spelling > Check");
        assert_eq!(flatten_label("A > B", "C"), "A > B > C");
        assert_eq!(flatten_label("Sub", ""), "Sub");
    }

    #[test]
    fn parse_target_handles_key_and_point() {
        assert_eq!(parse_target("key"), TriggerTarget::Key);
        assert_eq!(parse_target("point:120:45"), TriggerTarget::Point(120, 45));
        assert_eq!(parse_target("point:-5:10"), TriggerTarget::Point(-5, 10));
        assert_eq!(parse_target("point:bad"), TriggerTarget::Key);
        assert_eq!(parse_target(""), TriggerTarget::Key);
    }

    #[test]
    fn arm_claim_open_and_pick_once() {
        let mut st: MenuState<&str> = MenuState::default();
        let (seq, old_req, old_open) = st.arm(1, 10);
        assert_eq!((old_req, old_open.len()), (None, 0));
        assert!(st.is_armed(1));
        assert!(st.is_armed_req(1, 10));
        assert!(!st.is_armed(2));
        assert_eq!(st.take_armed(1), Some(10));
        assert!(!st.is_armed(1));
        // Stale timeout after claim does nothing.
        assert_eq!(st.timeout(1, seq), None);
        let id = st.add_open(1, "cb1");
        assert_eq!(id, 1);
        assert_eq!(st.take_open(id), Some("cb1"));
        assert_eq!(st.take_open(id), None, "a second pick/cancel is ignored");
    }

    #[test]
    fn new_arm_supersedes_previous_arm_and_cancels_open_for_same_tab() {
        let mut st: MenuState<&str> = MenuState::default();
        let (seq1, _, _) = st.arm(1, 1);
        let id1 = st.add_open(1, "open1");
        let id2 = st.add_open(2, "open2");
        let (seq2, old_req, old_open) = st.arm(1, 2);
        assert_eq!(old_req, Some(1));
        assert_eq!(old_open, vec![(id1, "open1")]);
        // Old timeout is ignored, new timeout fires.
        assert_eq!(st.timeout(1, seq1), None);
        assert_eq!(st.timeout(1, seq2), Some(2));
        assert!(!st.is_armed(1));
        // Tab 2's open menu is untouched.
        assert_eq!(st.take_open(id2), Some("open2"));
    }

    #[test]
    fn clear_tab_and_clear_all_clean_up_stale_callbacks() {
        let mut st: MenuState<&str> = MenuState::default();
        st.arm(1, 5);
        let a = st.add_open(1, "a");
        let b = st.add_open(2, "b");
        let (req, closed) = st.clear_tab(1);
        assert_eq!(req, Some(5));
        assert_eq!(closed, vec![(a, "a")]);
        assert!(!st.is_armed(1));
        let rest = st.clear_all();
        assert_eq!(rest, vec![(b, "b")]);
        assert!(st.clear_all().is_empty());
    }

    #[test]
    fn req_survives_the_int() {
        for req in [0u64, 1, 7, i32::MAX as u64, i32::MAX as u64 + 1, u32::MAX as u64] {
            assert_eq!(req_from_int(req_to_int(req)), req);
        }
    }

    #[test]
    fn item_kind_maps_cef_menu_item_types() {
        assert_eq!(item_kind(MenuItemType::COMMAND), ContextMenuItemKind::Command);
        assert_eq!(item_kind(MenuItemType::CHECK), ContextMenuItemKind::Check);
        assert_eq!(item_kind(MenuItemType::RADIO), ContextMenuItemKind::Radio);
        assert_eq!(item_kind(MenuItemType::NONE), ContextMenuItemKind::Command);
    }

    #[test]
    fn script_keeps_its_own_references() {
        assert!(CTXMENU_JS.contains("var getSelection = window.getSelection"));
        assert!(CTXMENU_JS.contains("getClientRects"));
        assert!(CTXMENU_JS.contains("isContentEditable"));
    }
}
