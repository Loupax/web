//! End-to-end tests for `plugins/sonar.js` through the shell's QuickJS runtime and floating windows.

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use smithay::input::keyboard::Keysym;

use crate::buffers::TabCreated;
use crate::config::SCRIPT_BUDGET_MS;
use crate::keys::*;
use crate::protocol::Command;
use crate::script::init_files;
use crate::script_search::Batch;

use super::c_script_tests::{press, sent, type_line};

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);
const SONAR_JS: &str = include_str!("../../../plugins/sonar.js");

struct Env(PathBuf);

impl Env {
    fn new(tag: &str, history: &str, bookmarks: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("web-sonar-tests-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::create_dir_all(dir.join("config/web/lib")).unwrap();
        std::fs::create_dir_all(dir.join("config/web/profiles/default")).unwrap();
        std::fs::write(dir.join("state/history"), history).unwrap();
        std::fs::write(dir.join("state/bookmarks"), bookmarks).unwrap();
        std::fs::write(dir.join("config/web/lib/sonar.js"), SONAR_JS).unwrap();
        std::fs::write(
            dir.join("config/web/profiles/default/init.js"),
            "import { setupSonar } from \"../../lib/sonar.js\";\nsetupSonar();\n",
        )
        .unwrap();
        Env(dir.canonicalize().unwrap())
    }

    fn shell(&self) -> (Keys, mpsc::Receiver<Batch>) {
        let cfg = self.0.join("config").display().to_string();
        let files = init_files(&move |k| (k == "XDG_CONFIG_HOME").then(|| cfg.clone()), "default");
        let mut k = Keys::new(Some(self.0.join("state")), String::new(), None);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        k.set_search_sink(Arc::new(move |b| {
            let _ = tx.lock().unwrap().send(b);
        }));
        k.load_scripts_with(&files, BUDGET);
        assert_eq!(k.message, "", "sonar init failed: {}", k.message);
        assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
        k.url = "https://one.test/".into();
        k.title = "One".into();
        k.script_ready();
        k.effects.clear();
        (k, rx)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pump(k: &mut Keys, rx: &mpsc::Receiver<Batch>) {
    while k.search_streams().1 > 0 {
        let b = rx.recv_timeout(Duration::from_secs(30)).expect("a search batch");
        k.search_batch(b);
    }
}

fn new_tab_urls(cmds: &[Command]) -> Vec<Option<&str>> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::NewTab { url, .. } => Some(url.as_deref()),
            _ => None,
        })
        .collect()
}

fn open_urls(cmds: &[Command]) -> Vec<&str> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::Open { url } => Some(url.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn sonar_shift_enter_opens_bookmark_in_new_buffer() {
    let env = Env::new("bmk", "", "https://bookmark.test/\tBookmark\n");
    let (mut k, rx) = env.shell();

    // Plain Enter opens in the current buffer.
    type_line(&mut k, "SonarBookmarks");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return));
    let cmds = sent(&mut k);
    assert_eq!(open_urls(&cmds), vec!["https://bookmark.test/"]);
    assert!(new_tab_urls(&cmds).is_empty());
    assert_eq!(k.floats.borrow().window_count(), 0);

    // Shift+Enter opens in a new buffer.
    type_line(&mut k, "SonarBookmarks");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return).shift());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://bookmark.test/")]);
    assert!(open_urls(&cmds).is_empty());
    assert_eq!(k.floats.borrow().window_count(), 0);

    // Ctrl-t continues to open in a new buffer.
    type_line(&mut k, "SonarBookmarks");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::ch('t').ctrl());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://bookmark.test/")]);
    assert!(open_urls(&cmds).is_empty());
}

#[test]
fn sonar_shift_enter_opens_history_in_new_buffer() {
    let env = Env::new("hist", "1000\thttps://history.test/\tHistory\n", "");
    let (mut k, rx) = env.shell();

    // Plain Enter opens in the current buffer.
    type_line(&mut k, "SonarHistory");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return));
    let cmds = sent(&mut k);
    assert_eq!(open_urls(&cmds), vec!["https://history.test/"]);
    assert!(new_tab_urls(&cmds).is_empty());

    // Shift+Enter opens in a new buffer.
    type_line(&mut k, "SonarHistory");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return).shift());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://history.test/")]);
    assert!(open_urls(&cmds).is_empty());

    // Shift+KP_Enter also opens in a new buffer.
    type_line(&mut k, "SonarHistory");
    pump(&mut k, &rx);
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::KP_Enter).shift());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://history.test/")]);
    assert!(open_urls(&cmds).is_empty());
}

#[test]
fn sonar_shift_enter_on_buffer_switches_without_new_buffer() {
    let env = Env::new("buf", "", "");
    let (mut k, rx) = env.shell();
    type_line(&mut k, "new https://two.test/");
    k.buffers.tab_created(2, Some(1));
    type_line(&mut k, "b 1");
    k.effects.clear();

    type_line(&mut k, "SonarBuffers");
    pump(&mut k, &rx);
    // Buffer 1 is first, move down to buffer 2, then press Shift+Enter.
    press(&mut k, KeyInput::sym(Keysym::Down));
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return).shift());
    let cmds = sent(&mut k);
    assert!(cmds.contains(&Command::ShowTab { tab: 2 }), "{cmds:?}");
    assert!(new_tab_urls(&cmds).is_empty(), "{cmds:?}");
}

#[test]
fn sonar_all_source_shift_enter_opens_bookmark_and_history_in_new_buffer() {
    let env = Env::new(
        "all",
        "1000\thttps://history.test/\tHistory\n",
        "https://bookmark.test/\tBookmark\n",
    );
    let (mut k, rx) = env.shell();

    // Order in "all": buffer 1 (idx 0), bookmark (idx 1), history (idx 2).
    type_line(&mut k, "Sonar");
    pump(&mut k, &rx);
    press(&mut k, KeyInput::sym(Keysym::Down));
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return).shift());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://bookmark.test/")]);
    assert!(open_urls(&cmds).is_empty());

    // `:new` already added buffer 2, so in "all": buf 1 (0), buf 2 (1), bookmark (2), history (3).
    type_line(&mut k, "Sonar");
    pump(&mut k, &rx);
    press(&mut k, KeyInput::sym(Keysym::Down));
    press(&mut k, KeyInput::sym(Keysym::Down));
    press(&mut k, KeyInput::sym(Keysym::Down));
    k.effects.clear();
    press(&mut k, KeyInput::sym(Keysym::Return).shift());
    let cmds = sent(&mut k);
    assert_eq!(new_tab_urls(&cmds), vec![Some("https://history.test/")]);
    assert!(open_urls(&cmds).is_empty());
}
