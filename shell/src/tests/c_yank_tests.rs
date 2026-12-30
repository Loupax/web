//! Tests for `web.page.selectAll()`, `web.page.copy()`, and `web.page.clearSelection()`
//! (replacing built-in `:yank` / `y`), plus `prelude.js`-style `y` / `ya` / `yy` mappings.

use std::time::{Duration, Instant};

use crate::config::{COPY_TIMEOUT_MS, MAP_TIMEOUT_MS};
use crate::keys::{Effect, KeyInput, KeyMode, Keys, COMMAND_NAMES};
use crate::protocol::Command;

use super::c6_tests::{clip, fake, keys_with, tap, URL};
use super::c_script_tests::{press, type_line};

fn shell_with_tab(src: &str, tab: u64) -> Keys {
    let mut k = Keys::new(None, "https://example.com/".into(), None);
    let _ = k.buffers.tab_created(tab, None);
    k.load_script_source("init.js", src, Duration::from_secs(2));
    k.script_ready();
    k.effects.clear();
    k
}

fn non_log_effects(k: &mut Keys) -> Vec<Effect> {
    k.effects.drain(..).filter(|e| !matches!(e, Effect::Log(_))).collect()
}

fn copy_timeout_req(k: &mut Keys) -> Option<u64> {
    let mut req = None;
    for e in k.effects.drain(..) {
        if let Effect::CopyTimeout { req: r, ms } = e {
            assert_eq!(ms, COPY_TIMEOUT_MS);
            req = Some(r);
        }
    }
    req
}

// ---------- built-in :yank and y are removed ----------

#[test]
fn yank_builtin_command_and_key_are_removed() {
    assert!(!COMMAND_NAMES.contains(&"yank"));
    let mut k = Keys::new(None, "https://example.com/".into(), None);
    let _ = k.buffers.tab_created(1, None);
    k.effects.clear();
    assert!(!tap(&mut k, KeyInput::ch('y')));
    assert!(k.effects.is_empty(), "unmapped y in NORMAL does nothing");
    type_line(&mut k, "yank");
    assert!(k.message.contains("unknown command"), "{}", k.message);
}

// ---------- web.page.copy() ----------

#[test]
fn page_copy_resolves_ok_when_page_writes_clipboard() {
    let mut k = shell_with_tab(
        r#"
        web.command("Copy", async () => {
            const r = await web.page.copy();
            web.cmd("echo " + r.ok + ":" + (r.error || "none") + ":" + Object.isFrozen(r));
        });
        "#,
        1,
    );
    type_line(&mut k, "Copy");
    let mut saw_copy = false;
    let mut req = None;
    for e in k.effects.drain(..) {
        match e {
            Effect::SendTo(1, Command::Copy) => saw_copy = true,
            Effect::CopyTimeout { req: r, ms } => {
                assert_eq!(ms, COPY_TIMEOUT_MS);
                req = Some(r);
            }
            _ => {}
        }
    }
    assert!(saw_copy, "Command::Copy sent to current tab");
    let req = req.expect("CopyTimeout armed");
    assert!(k.message.is_empty());

    assert!(k.page_copied_clipboard());
    assert_eq!(k.message, "true:none:true");
    // Late timeout is ignored.
    assert!(!k.copy_timeout(req));
}

#[test]
fn page_copy_times_out_with_nothing_selected() {
    let mut k = shell_with_tab(
        r#"
        web.command("Copy", async () => {
            const r = await web.page.copy();
            web.cmd("echo " + r.ok + ":" + r.error + ":" + Object.isFrozen(r));
        });
        "#,
        1,
    );
    type_line(&mut k, "Copy");
    let req = copy_timeout_req(&mut k).expect("CopyTimeout armed");

    assert!(k.copy_timeout(req));
    assert_eq!(k.message, "false:nothing selected:true");
    // A late clipboard write does not re-settle.
    assert!(!k.page_copied_clipboard());
}

#[test]
fn page_copy_with_no_page_settles_immediately() {
    let mut k = Keys::new(None, String::new(), None);
    k.load_script_source(
        "init.js",
        r#"
        web.command("Copy", async () => {
            const r = await web.page.copy();
            web.cmd("echo " + r.ok + ":" + r.error);
        });
        "#,
        Duration::from_secs(2),
    );
    k.script_ready();
    k.effects.clear();
    type_line(&mut k, "Copy");
    assert_eq!(k.message, "false:no page");
    assert!(non_log_effects(&mut k).is_empty());
}

#[test]
fn page_copy_superseded_by_newer_copy() {
    let mut k = shell_with_tab(
        r#"
        const log = [];
        web.command("Copy", async (args) => {
            const r = await web.page.copy();
            log.push(args[0] + "=" + r.ok + ":" + (r.error || "ok"));
            web.cmd("echo " + log.join(","));
        });
        "#,
        1,
    );
    type_line(&mut k, "Copy first");
    let req1 = copy_timeout_req(&mut k).expect("first CopyTimeout");
    type_line(&mut k, "Copy second");
    let req2 = copy_timeout_req(&mut k).expect("second CopyTimeout");
    assert_ne!(req1, req2);
    assert_eq!(k.message, "first=false:superseded");

    // Stale timeout for first is ignored; clipboard write settles second.
    assert!(!k.copy_timeout(req1));
    assert!(k.page_copied_clipboard());
    assert_eq!(k.message, "first=false:superseded,second=true:ok");
}

#[test]
fn page_copy_cancelled_on_navigation_or_buffer_switch() {
    let mut k = shell_with_tab(
        r#"
        web.command("Copy", async () => {
            const r = await web.page.copy();
            web.page.clearSelection();
            web.cmd("echo " + r.ok + ":" + r.error);
        });
        "#,
        1,
    );
    // Navigation drops the pending copy without running its continuation on the new document.
    type_line(&mut k, "Copy");
    let req1 = copy_timeout_req(&mut k).expect("CopyTimeout");
    k.navigated();
    assert!(!k.page_copied_clipboard());
    assert!(!k.copy_timeout(req1));
    assert!(k.message.is_empty());
    assert!(non_log_effects(&mut k).is_empty());

    // Switching buffers ignores clipboard writes for the old tab and resolves cancelled on timeout.
    type_line(&mut k, "Copy");
    let req2 = copy_timeout_req(&mut k).expect("CopyTimeout");
    type_line(&mut k, "new https://two.test/");
    let _ = k.buffers.tab_created(2, Some(1));
    assert_eq!(k.buffers.current, 2);
    assert!(!k.page_copied_clipboard());
    assert!(k.copy_timeout(req2));
    assert_eq!(k.message, "false:cancelled");
}

// ---------- selectAll + copy + clearSelection FIFO ordering ----------

#[test]
fn select_all_copy_clear_selection_order() {
    let mut k = shell_with_tab(
        r#"
        web.map("n", "ya", async () => {
            web.page.selectAll();
            const r = await web.page.copy();
            web.page.clearSelection();
            web.cmd("echo " + (r.ok ? "Copied to clipboard" : r.error));
        });
        "#,
        3,
    );
    press(&mut k, KeyInput::ch('y'));
    press(&mut k, KeyInput::ch('a'));

    let effs = non_log_effects(&mut k);
    assert_eq!(effs.len(), 3, "{effs:?}");
    assert_eq!(effs[0], Effect::SendTo(3, Command::SelectAll));
    assert_eq!(effs[1], Effect::SendTo(3, Command::Copy));
    assert!(matches!(effs[2], Effect::CopyTimeout { ms: COPY_TIMEOUT_MS, .. }));

    // ClearSelection is only sent AFTER copy settles (clipboard write landed).
    assert!(k.page_copied_clipboard());
    assert_eq!(k.message, "Copied to clipboard");
    assert_eq!(non_log_effects(&mut k), vec![Effect::SendTo(3, Command::ClearSelection)]);
}

#[test]
fn y_and_yy_mappings_coexist_with_timeout() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let _ = k.buffers.tab_created(1, None);
    k.load_script_source(
        "init.js",
        r#"
        web.map("n", "y", () => { web.page.copy(); });
        web.map("n", "yy", ":let @+ = @%<CR>");
        "#,
        Duration::from_secs(2),
    );
    k.script_ready();
    k.effects.clear();

    // `yy` copies the URL without sending Command::Copy.
    let t = Instant::now();
    let y = KeyInput::ch('y');
    k.key(0, true, &y, t);
    k.key(0, false, &y, t);
    assert!(k.effects.is_empty());
    k.key(0, true, &y, t + Duration::from_millis(50));
    k.key(0, false, &y, t + Duration::from_millis(50));
    assert_eq!(clip(&cb).as_deref(), Some(URL));
    assert!(k.effects.iter().all(|e| !matches!(e, Effect::SendTo(_, Command::Copy))));

    // Lone `y` waits for mapTimeout then runs `web.page.copy()`.
    k.effects.clear();
    let t2 = t + Duration::from_secs(1);
    k.key(0, true, &y, t2);
    k.key(0, false, &y, t2);
    assert!(k.effects.is_empty());
    assert_eq!(k.map_tick(t2 + Duration::from_millis(MAP_TIMEOUT_MS)), None);
    assert!(k.effects.iter().any(|e| matches!(e, Effect::SendTo(1, Command::Copy))));

    // In INPUT mode, `y` still goes to the page.
    k.set_key_mode(KeyMode::Input);
    assert!(k.key(0, true, &y, t2 + Duration::from_secs(1)));
}
