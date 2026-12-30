//! End-to-end tests for bundled `plugins/prelude.js`, `plugins/marks.js`, and `plugins/cleanup.js`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use smithay::input::keyboard::Keysym;

use crate::keys::{KeyInput, KeyMode, Keys};
use crate::notify::Note;
use crate::protocol::Event;
use crate::script::ScriptFile;

use super::c_script_tests::{press, type_line};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct TempConfig {
    dir: PathBuf,
}

impl TempConfig {
    fn new(tag: &str, init_js: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("web-prelude-test-{}-{}-{}", tag, std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        let lib = dir.join("lib");
        let prof = dir.join("profiles").join("default");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(lib.join("hints.js"), include_str!("../../../plugins/hints.js")).unwrap();
        std::fs::write(lib.join("sonar.js"), include_str!("../../../plugins/sonar.js")).unwrap();
        std::fs::write(lib.join("marks.js"), include_str!("../../../plugins/marks.js")).unwrap();
        std::fs::write(lib.join("cleanup.js"), include_str!("../../../plugins/cleanup.js")).unwrap();
        std::fs::write(lib.join("prelude.js"), include_str!("../../../plugins/prelude.js")).unwrap();
        std::fs::write(prof.join("init.js"), init_js).unwrap();
        Self { dir }
    }

    fn load(&self) -> Keys {
        let mut k = Keys::new(None, "https://start.test/".into(), None);
        let _ = k.buffers.tab_created(1, None);
        let file = ScriptFile {
            path: self.dir.join("profiles").join("default").join("init.js"),
            label: "init.js".into(),
            root: self.dir.clone(),
        };
        let (ran, failed) = k.load_scripts_with(&[file], Duration::from_secs(2));
        assert_eq!((ran, failed), (1, 0), "init.js failed: {}", k.message);
        k.script_ready();
        k.effects.clear();
        k
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn prelude_applies_settings_mappings_and_plugins() {
    let cfg = TempConfig::new(
        "defaults",
        r#"
        import { startPages } from "../../lib/prelude.js";
        web.command("Check", () => {
          const info = {
            hasStartPages: typeof startPages === "function",
            leader: web.settings.leader,
            focusExisting: web.buffers.focusExisting,
            incsearch: web.settings.incsearch,
            editor: web.settings.editor,
          };
          web.cmd("echo " + JSON.stringify(info));
        });
        "#,
    );
    let mut k = cfg.load();

    type_line(&mut k, "Check");
    let info: serde_json::Value = serde_json::from_str(&k.message).unwrap();
    assert_eq!(info["hasStartPages"], true);
    assert_eq!(info["leader"], "<Space>");
    assert_eq!(info["focusExisting"], true);
    assert_eq!(info["incsearch"], true);
    assert_eq!(info["editor"], serde_json::json!(["foot", "-e", "nvim", "%s"]));

    // Open a second buffer to test <, >, <C-^> (n & i), and ga.
    type_line(&mut k, "new https://two.test/");
    let _ = k.buffers.tab_created(2, Some(1));
    assert_eq!(k.buffers.current, 2);

    // '<' -> :bp, '>' -> :bn
    press(&mut k, KeyInput::ch('<'));
    assert_eq!(k.buffers.current, 1);
    press(&mut k, KeyInput::ch('>'));
    assert_eq!(k.buffers.current, 2);

    // <C-^> in NORMAL switches to alternate buffer (1)
    press(&mut k, KeyInput::ch('^').ctrl());
    assert_eq!(k.buffers.current, 1);

    // <C-^> in INPUT switches back to alternate buffer (2)
    k.key_mode = KeyMode::Input;
    press(&mut k, KeyInput::ch('^').ctrl());
    assert_eq!(k.buffers.current, 2);
    assert_eq!(k.key_mode, KeyMode::Normal);

    // '.' repeats the last ':' command (:echo hello)
    type_line(&mut k, "echo hello");
    assert_eq!(k.message, "hello");
    k.message.clear();
    press(&mut k, KeyInput::ch('.'));
    assert_eq!(k.message, "hello");

    // 'ga' with no audible buffer reports "no audible buffer"
    press(&mut k, KeyInput::ch('g'));
    press(&mut k, KeyInput::ch('a'));
    assert_eq!(k.message, "no audible buffer");

    // Mark buffer 1 audible and cycle to it with 'ga'
    assert!(k.page_event(1, &Event::Audible { tab: 1, audible: true }));
    press(&mut k, KeyInput::ch('g'));
    press(&mut k, KeyInput::ch('a'));
    assert_eq!(k.buffers.current, 1);

    // Sonar & Hints commands are registered with <Space> leader mappings
    type_line(&mut k, "SonarBuffers");
    assert!(k.floats.borrow().focused().is_some(), "Sonar opened a float");
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(k.floats.borrow().focused().is_none());

    // `ya` selects all, copies, and clears selection after clipboard arrives
    k.effects.clear();
    k.message.clear();
    press(&mut k, KeyInput::ch('y'));
    press(&mut k, KeyInput::ch('a'));
    let effs = std::mem::take(&mut k.effects);
    assert!(matches!(
        effs[0],
        crate::keys::Effect::SendTo(1, crate::protocol::Command::SelectAll)
    ));
    assert!(matches!(effs[1], crate::keys::Effect::SendTo(1, crate::protocol::Command::Copy)));
    assert!(k.page_copied_clipboard());
    assert_eq!(k.message, "Copied to clipboard");
    let after: Vec<_> = k.effects.drain(..).filter(|e| !matches!(e, crate::keys::Effect::Log(_))).collect();
    assert_eq!(
        after,
        vec![crate::keys::Effect::SendTo(1, crate::protocol::Command::ClearSelection)]
    );

    // `y%` copies the current URL to the clipboard register `+`
    let cb = super::c6_tests::fake("old");
    k.clipboard = Some(Box::new(cb.clone()));
    k.url = "https://prelude.test/page".into();
    press(&mut k, KeyInput::ch('y'));
    press(&mut k, KeyInput::ch('%'));
    assert_eq!(super::c6_tests::clip(&cb).as_deref(), Some("https://prelude.test/page"));
    assert_eq!(k.message, "Copied to clipboard");
}

#[test]
fn prelude_cleanup_command_respects_protected_buffers() {
    let cfg = TempConfig::new("cleanup", r#"import { startPages } from "../../lib/prelude.js";"#);
    let mut k = cfg.load();

    // Create buffers 2..=5.
    for (tab, url) in [
        (2u64, "https://audible.test/"),
        (3u64, "https://unread.test/"),
        (4u64, "https://marked.test/"),
        (5u64, "https://stale.test/"),
    ] {
        type_line(&mut k, &format!("new {url}"));
        let _ = k.buffers.tab_created(tab, Some(tab - 1));
    }
    // Tag buffer 4 with a mark description and switch back to buffer 1 as current.
    type_line(&mut k, "b 4");
    type_line(&mut k, "bufferDescribe 'm");
    type_line(&mut k, "b 1");
    assert_eq!(k.buffers.current, 1);

    // Backdate every buffer far into the past (> 8h).
    let old = 1_000_000_000_000u64;
    for num in 1..=5 {
        let b = k.buffers.get_mut(num).unwrap();
        b.created_at = old;
        b.last_active_at = old;
    }
    // Buffer 2: audible, Buffer 3: unread, Buffer 4: marked 'm, Buffer 1: current, Buffer 5: stale.
    assert!(k.page_event(2, &Event::Audible { tab: 2, audible: true }));
    k.buffers.get_mut(3).unwrap().unread.push(Note {
        title: "ping".into(),
        body: String::new(),
        tag: String::new(),
        origin: "https://unread.test".into(),
    });

    // Invalid duration reports usage and kills nothing.
    type_line(&mut k, "Cleanup nope");
    assert_eq!(k.message, "usage: :Cleanup 30m|8h|24d");
    assert_eq!(k.buffers.list.len(), 5);

    // Default :Cleanup (8h) removes only buffer 5.
    type_line(&mut k, "Cleanup");
    assert_eq!(k.message, "cleaned up 1 buffer(s) older than 8h");
    let remaining: Vec<u32> = k.buffers.list.iter().map(|b| b.num).collect();
    assert_eq!(remaining, vec![1, 2, 3, 4]);
}

#[test]
fn prelude_start_pages_opens_marks_and_jumps() {
    let cfg = TempConfig::new(
        "marks",
        r#"
        import { startPages } from "../../lib/prelude.js";
        startPages([
          { mark: "e", url: "https://example.com/", command: "Example" },
          { mark: "o", url: "https://example.org/" },
        ]);
        "#,
    );
    let mut k = cfg.load();
    // Tab 2 was requested by `:new https://example.org/` on ready; simulate host tab creation.
    let _ = k.buffers.tab_created(2, Some(1));

    // Buffer 1 was reused via :go and marked 'e; buffer 2 was opened via :new and marked 'o.
    assert_eq!(k.buffers.get(1).unwrap().description, "'e");
    assert_eq!(k.buffers.get(2).unwrap().description, "'o");
    assert_eq!(k.buffers.current, 2);

    // Jump to 'e with key sequence 'e.
    press(&mut k, KeyInput::ch('\''));
    press(&mut k, KeyInput::ch('e'));
    assert_eq!(k.buffers.current, 1);

    // Jump to 'o with key sequence 'o.
    press(&mut k, KeyInput::ch('\''));
    press(&mut k, KeyInput::ch('o'));
    assert_eq!(k.buffers.current, 2);

    // Jump to 'e via its custom command :Example.
    type_line(&mut k, "Example");
    assert_eq!(k.buffers.current, 1);
}
