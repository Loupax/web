//! C-FOCUSEXISTING-POPUP (KEYS.md T170, T240; PROTOCOL.md `set-focus-existing`, "Popups"): the shell
//! tells the host `web.buffers.focusExisting`, so the host can turn a click's `window.open` new tab to
//! a URL a buffer already shows into `blank-link` (which `Keys::link_click` handles as before:
//! `c_focusexisting_tests.rs`). Sent when the init file sets it, when a later script call changes it,
//! when `:source` puts it back to false, and again at the host's `hello`; never twice the same.

use std::path::PathBuf;
use std::time::Duration;

use crate::config::SCRIPT_BUDGET_MS;
use crate::keys::*;
use crate::protocol::Command;
use crate::script::init_files;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);
const ON: &str = "web.buffers.focusExisting = true;";

/// The `set-focus-existing` values in the effects so far, in order; the effects are cleared.
fn sent(k: &mut Keys) -> Vec<bool> {
    std::mem::take(&mut k.effects)
        .into_iter()
        .filter_map(|e| match e {
            Effect::Send(Command::SetFocusExisting { on }) => Some(on),
            _ => None,
        })
        .collect()
}

fn shell(init: &str) -> Keys {
    let mut k = Keys::new(None, String::new(), None);
    if !init.is_empty() {
        assert!(k.load_script_source("init.js", init, BUDGET), "{}", k.message);
    }
    k
}

#[test]
fn t240_init_js_setting_it_tells_the_host() {
    let mut k = shell(ON);
    assert_eq!(sent(&mut k), vec![true]);
    assert!(k.host_focus_existing);
    // Set twice, or set and set back, in the file: only the value at its end.
    let mut k = shell("web.buffers.focusExisting = true;\nweb.buffers.focusExisting = true;");
    assert_eq!(sent(&mut k), vec![true]);
    let mut k = shell("web.buffers.focusExisting = true;\nweb.buffers.focusExisting = false;");
    assert_eq!(sent(&mut k), Vec::<bool>::new());
}

#[test]
fn t240_off_sends_nothing() {
    // No init file, a file that leaves it alone, a file that sets false: the host's default is off.
    let mut k = shell("");
    k.sync_focus_existing();
    assert_eq!(sent(&mut k), Vec::<bool>::new());
    let mut k = shell("web.buffers.deleteConfirmation = false;");
    assert_eq!(sent(&mut k), Vec::<bool>::new());
    let mut k = shell("web.buffers.focusExisting = false;");
    assert_eq!(sent(&mut k), Vec::<bool>::new());
    assert!(!k.host_focus_existing);
}

#[test]
fn t240_a_script_call_that_changes_it_tells_the_host() {
    let mut k = shell(
        r#"web.command("Fe", (a) => { web.buffers.focusExisting = a[0] === "on"; });
web.command("Same", () => { web.buffers.focusExisting = web.buffers.focusExisting; });"#,
    );
    assert_eq!(sent(&mut k), Vec::<bool>::new());
    k.run_command_line("Fe on");
    assert_eq!(sent(&mut k), vec![true]);
    k.run_command_line("Same");
    assert_eq!(sent(&mut k), Vec::<bool>::new(), "unchanged: nothing sent");
    k.run_command_line("Fe off");
    assert_eq!(sent(&mut k), vec![false]);
}

#[test]
fn t240_a_new_host_is_told_again() {
    // `hello` (state.rs): the host starts with it off; the shell forgets what it sent and syncs.
    let mut k = shell(ON);
    assert_eq!(sent(&mut k), vec![true]);
    k.host_focus_existing = false;
    k.sync_focus_existing();
    assert_eq!(sent(&mut k), vec![true]);
    k.sync_focus_existing();
    assert_eq!(sent(&mut k), Vec::<bool>::new());
}

/// A config directory of its own (`XDG_CONFIG_HOME` for `init_files`), removed by name at the end.
struct Config(PathBuf);

impl Config {
    fn new(name: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("web-c-focusexisting-popup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("web/profiles/default")).unwrap();
        Config(dir)
    }

    fn init(&self, src: &str) {
        std::fs::write(self.0.join("web/profiles/default/init.js"), src).unwrap();
    }

    fn remove_init(&self) {
        std::fs::remove_file(self.0.join("web/profiles/default/init.js")).unwrap();
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn t240_source_tells_the_host_what_changed() {
    let c = Config::new("source");
    c.init(ON);
    let home = c.0.display().to_string();
    let files = init_files(&move |k| (k == "XDG_CONFIG_HOME").then(|| home.clone()), "default");
    let mut k = Keys::new(None, String::new(), None);
    k.load_scripts_with(&files, BUDGET);
    assert_eq!(sent(&mut k), vec![true]);
    // The same file again: nothing to tell.
    k.source();
    assert_eq!(sent(&mut k), Vec::<bool>::new());
    // The file no longer sets it: :source puts it back to false, in the host too.
    c.init("// nothing\n");
    k.source();
    assert_eq!(sent(&mut k), vec![false]);
    c.init(ON);
    k.source();
    assert_eq!(sent(&mut k), vec![true]);
    // No file at all any more (no runtime after :source): off.
    c.remove_init();
    k.source();
    assert_eq!(sent(&mut k), vec![false]);
}

#[test]
fn t240_a_failing_init_file_keeps_what_it_set_before_the_error() {
    // The setter ran before the error: the value stands (as `focus_existing()` reports it), and the host
    // is told.
    let mut k = Keys::new(None, String::new(), None);
    assert!(!k.load_script_source("init.js", "web.buffers.focusExisting = true;\nthrow new Error('x');", BUDGET));
    assert!(k.scripts.as_ref().unwrap().focus_existing());
    assert_eq!(sent(&mut k), vec![true]);
}
