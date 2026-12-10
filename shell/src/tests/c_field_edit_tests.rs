//! C-FIELDEDIT (issue #799; KEYS.md ":fieldEdit", SCRIPTING.md "web.settings" and "web.map"):
//! `:fieldEdit` and INPUT's built-in `<C-e>`, `web.settings.editor`, `web.map(mode, keys, null)`,
//! the session's temp files, the editor's end and the write-back.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use super::c_script_modules_tests::{run, Config};
use super::c_script_tests::{logs, type_line};
use crate::buffers::TabCreated;
use crate::config::{EDIT_FIELD_MAX, SCRIPT_BUDGET_MS};
use crate::field_edit::{self as fe, Exited, ReadBack, NO_EDITOR, UPDATED};
use crate::keys::*;
use crate::protocol::{Command, Event};
use crate::script::EDITOR_TYPE_ERROR;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);
const ED: &str = r#"web.settings.editor = ["ed", "-x", "%s"];"#;

/// A scratch directory of its own, removed by name at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("web-c-fieldedit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A shell with `src` as init.js, page 1 showing, its edit files in `dir`/edit.
fn shell(src: &str, dir: &Dir) -> Keys {
    let mut k = Keys::new(None, String::new(), None);
    k.load_script_source("init.js", src, BUDGET);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.url = "https://a.test/".into();
    k.field_edits.dir = Some(dir.0.join("edit"));
    k.effects.clear();
    k
}

fn effects(k: &mut Keys) -> Vec<Effect> {
    std::mem::take(&mut k.effects)
        .into_iter()
        .filter(|e| !matches!(e, Effect::Log(_)))
        .collect()
}

fn ctrl_e() -> KeyInput {
    KeyInput::ch('e').ctrl()
}

fn press(k: &mut Keys, key: KeyInput) -> bool {
    let t = Instant::now();
    let to_page = k.key(key.sym.raw(), true, &key, t);
    k.key(key.sym.raw(), false, &key, t);
    to_page
}

fn read(id: u64) -> Effect {
    Effect::SendTo(
        1,
        Command::FieldRead {
            id,
            max_bytes: EDIT_FIELD_MAX,
        },
    )
}

fn cancel(id: u64) -> Effect {
    Effect::SendTo(1, Command::FieldCancel { id })
}

fn write(id: u64, text: &str) -> Effect {
    Effect::SendTo(1, Command::FieldWrite { id, text: text.into() })
}

fn exited(id: u64, code: i32) -> Exited {
    Exited {
        id,
        status: Ok(Some(code)),
    }
}

/// `:fieldEdit`, then the host's answer `text`: the editor's argv (its last element is the file).
fn start(k: &mut Keys, id: u64, text: &str) -> Vec<String> {
    type_line(k, "fieldEdit");
    assert_eq!(effects(k), vec![read(id)]);
    k.field_read_result(1, id, true, text, "");
    match effects(k).as_slice() {
        [Effect::SpawnEditor { id: i, argv }] if *i == id => argv.clone(),
        other => panic!("no editor started: {other:?} ({})", k.message),
    }
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

/// Runs `:V` (a command echoing what the script computed) and gives the bar's text.
fn echo(k: &mut Keys) -> String {
    run(k, "V")
}

// ---------- web.settings.editor ----------

#[test]
fn editor_default_is_null_and_arrays_are_kept_as_copies() {
    let d = Dir::new("editor-get");
    let mut k = shell(
        r#"const was = web.settings.editor;
        web.settings.editor = ["foot", "-e", "nvim", "%s"];
        const a = web.settings.editor; a.push("x"); a[0] = "evil";
        web.command("V", () => web.cmd("echo " + JSON.stringify([was, web.settings.editor, web.settings.editor !== web.settings.editor])));"#,
        &d,
    );
    assert_eq!(echo(&mut k), r#"[null,["foot","-e","nvim","%s"],true]"#);
    assert_eq!(
        k.scripts.as_ref().unwrap().editor(),
        Some(vec!["foot".into(), "-e".into(), "nvim".into(), "%s".into()])
    );
    let mut k = shell(
        r#"web.settings.editor = ["code", "--wait"]; web.settings.editor = null;
        web.command("V", () => web.cmd("echo " + web.settings.editor));"#,
        &d,
    );
    assert_eq!(echo(&mut k), "null");
    assert_eq!(k.scripts.as_ref().unwrap().editor(), None);
}

#[test]
fn editor_refuses_everything_else_with_a_type_error_and_keeps_the_value() {
    let d = Dir::new("editor-bad");
    for bad in [
        r#""nvim""#,
        "[]",
        r#"[""]"#,
        r#"["nvim", ""]"#,
        "[1]",
        r#"["nvim", 2]"#,
        r#"["nvim", null]"#,
        "undefined",
        "false",
        "0",
        "{}",
        r#"{0: "nvim", length: 1}"#,
    ] {
        let src = format!(
            "web.settings.editor = [\"vi\"];\nlet err = null;\ntry {{ web.settings.editor = {bad}; }} catch (e) {{ err = e; }}\n\
             web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err && err.message, JSON.stringify(web.settings.editor)].join(\"|\")));"
        );
        let mut k = shell(&src, &d);
        assert_eq!(echo(&mut k), format!("true|{EDITOR_TYPE_ERROR}|[\"vi\"]"), "{bad}");
    }
}

#[test]
fn editor_is_reset_by_source() {
    let c = Config::new("fieldedit-source");
    c.write("profiles/p/init.js", ED);
    let mut k = c.shell("p");
    assert!(k.scripts.as_ref().unwrap().editor().is_some());
    c.write("profiles/p/init.js", "");
    assert!(run(&mut k, "source").starts_with("sourced"), "{}", k.message);
    assert_eq!(k.scripts.as_ref().unwrap().editor(), None);
    k.effects.clear();
    type_line(&mut k, "fieldEdit");
    assert_eq!(k.message, NO_EDITOR);
}

// ---------- :fieldEdit ----------

#[test]
fn no_editor_is_a_sticky_error_and_nothing_is_asked() {
    let d = Dir::new("no-editor");
    let mut k = shell("", &d);
    type_line(&mut k, "fieldEdit");
    assert_eq!(effects(&mut k), vec![]);
    assert_eq!(k.message, NO_EDITOR);
    assert!(k.message.contains("web.settings.editor"));
    k.page_loaded();
    assert_eq!(k.message, NO_EDITOR, "sticky: a page load leaves it");
    assert_eq!(k.field_edits.running(), 0);
    // No init.js at all: the same.
    let mut k = Keys::new(None, String::new(), None);
    let _ = k.buffers.tab_created(1, None);
    type_line(&mut k, "fieldEdit");
    assert_eq!(k.message, NO_EDITOR);
}

#[test]
fn arguments_are_a_usage_error() {
    let d = Dir::new("usage");
    let mut k = shell(ED, &d);
    type_line(&mut k, "fieldEdit go");
    assert_eq!(k.message, "web: usage: :fieldEdit");
    assert_eq!(effects(&mut k), vec![]);
    assert!(COMMAND_NAMES.contains(&"fieldEdit"));
}

#[test]
fn a_round_trip_writes_the_edit_back_and_removes_the_file() {
    let d = Dir::new("round-trip");
    let mut k = shell(ED, &d);
    let argv = start(&mut k, 1, "hello");
    assert_eq!(&argv[..2], ["ed", "-x"]);
    let path = PathBuf::from(&argv[2]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
    // Private: 0600 in a 0700 directory, a fixed-format name.
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with(&format!("web-edit-{}-1-", std::process::id())) && name.ends_with(".txt"),
        "{name}"
    );
    // The editor saved with vim's trailing newline and quit.
    std::fs::write(&path, "hello world\n").unwrap();
    k.field_editor_exited(exited(1, 0));
    assert_eq!(effects(&mut k), vec![write(1, "hello world")]);
    assert!(path.exists(), "kept until the write is confirmed");
    k.field_write_result(1, 1, true, "");
    assert_eq!(k.message, UPDATED);
    assert!(!path.exists());
    assert_eq!(k.field_edits.running(), 0);
}

#[test]
fn argv_puts_the_path_in_place_of_percent_s_or_last() {
    let d = Dir::new("argv");
    for (template, want_last) in [
        (r#"["foot", "-e", "nvim", "%s"]"#, true),
        (r#"["code", "--wait"]"#, true),
        (r#"["emacsclient", "--file=%s", "-c"]"#, false),
    ] {
        let mut k = shell(&format!("web.settings.editor = {template};"), &d);
        let argv = start(&mut k, 1, "x");
        let path = d.0.join("edit");
        let file = argv.iter().find(|a| a.contains(path.to_str().unwrap())).unwrap().clone();
        assert_eq!(argv.last() == Some(&file), want_last, "{argv:?}");
        assert!(!argv.iter().any(|a| a.contains("%s")), "{argv:?}");
        if !want_last {
            assert!(file.starts_with("--file=/"), "{file}");
        }
        k.field_editor_exited(exited(1, 1));
    }
}

#[test]
fn unchanged_and_non_zero_exits_cancel_and_remove_the_file() {
    let d = Dir::new("cancel");
    let mut k = shell(ED, &d);
    // `:q` without edits (nvim added nothing; or added only its newline).
    for (id, saved) in [(1, None), (2, Some("same\n"))] {
        let argv = start(&mut k, id, "same");
        let path = PathBuf::from(argv.last().unwrap());
        if let Some(s) = saved {
            std::fs::write(&path, s).unwrap();
        }
        k.field_editor_exited(exited(id, 0));
        assert_eq!(effects(&mut k), vec![cancel(id)], "no write: no input/change events");
        assert_eq!(k.message, "field unchanged");
        assert!(!path.exists());
    }
    // vim's `:cq`.
    let argv = start(&mut k, 3, "text");
    let path = PathBuf::from(argv.last().unwrap());
    std::fs::write(&path, "changed").unwrap();
    k.field_editor_exited(exited(3, 1));
    assert_eq!(effects(&mut k), vec![cancel(3)]);
    assert_eq!(k.message, "field edit cancelled (exit 1)");
    assert!(!path.exists());
    // Killed by a signal.
    let argv = start(&mut k, 4, "text");
    k.field_editor_exited(Exited { id: 4, status: Ok(None) });
    assert_eq!(effects(&mut k), vec![cancel(4)]);
    assert!(k.message.contains("cancelled"));
    assert!(!Path::new(argv.last().unwrap()).exists());
    // It could not run at all.
    let argv = start(&mut k, 5, "text");
    k.field_editor_exited(Exited {
        id: 5,
        status: Err("ed: No such file or directory".into()),
    });
    assert_eq!(effects(&mut k), vec![cancel(5)]);
    assert_eq!(k.message, "web: :fieldEdit: cannot run the editor: ed: No such file or directory");
    k.page_loaded();
    assert!(k.message.contains("cannot run"), "sticky");
    assert!(!Path::new(argv.last().unwrap()).exists());
    assert_eq!(k.field_edits.running(), 0);
}

#[test]
fn one_trailing_newline_is_taken_off_only_when_the_field_had_none() {
    assert_eq!(fe::normalize("a", "a\nb\n".into()), "a\nb");
    assert_eq!(fe::normalize("a", "a\n\n".into()), "a\n", "an added blank line stays");
    assert_eq!(fe::normalize("a\n", "a\nb\n".into()), "a\nb\n");
    assert_eq!(fe::normalize("a", "ab".into()), "ab");
    assert_eq!(fe::normalize("", "\n".into()), "");
}

#[test]
fn a_failed_write_back_keeps_the_file_and_shows_its_path() {
    let d = Dir::new("gone");
    let mut k = shell(ED, &d);
    let argv = start(&mut k, 1, "draft");
    let path = PathBuf::from(argv.last().unwrap());
    std::fs::write(&path, "a long reply").unwrap();
    k.field_editor_exited(exited(1, 0));
    assert_eq!(effects(&mut k), vec![write(1, "a long reply")]);
    k.field_write_result(1, 1, false, "disconnected");
    let want = format!("web: :fieldEdit: field gone; saved at {}", path.display());
    assert_eq!(k.message, want);
    assert!(logs(&k).iter().any(|l| l == &want), "{:?}", logs(&k));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a long reply");
    k.page_loaded();
    assert_eq!(k.message, want, "sticky");
    assert_eq!(k.field_edits.running(), 0);
}

#[test]
fn a_killed_buffer_keeps_the_file_without_asking_the_host() {
    let d = Dir::new("killed");
    let mut k = shell(ED, &d);
    let argv = start(&mut k, 1, "draft");
    let path = PathBuf::from(argv.last().unwrap());
    std::fs::write(&path, "edited").unwrap();
    k.buffers.remove(1);
    k.field_editor_exited(exited(1, 0));
    assert_eq!(effects(&mut k), vec![]);
    assert!(k.message.contains(&format!("saved at {}", path.display())), "{}", k.message);
    assert!(path.exists());
}

#[test]
fn the_size_cap_holds_on_read_and_on_read_back() {
    let d = Dir::new("cap");
    let mut k = shell(ED, &d);
    type_line(&mut k, "fieldEdit");
    effects(&mut k);
    let big = "x".repeat(EDIT_FIELD_MAX as usize + 1);
    k.field_read_result(1, 1, true, &big, "");
    assert_eq!(effects(&mut k), vec![cancel(1)]);
    assert!(k.message.contains("larger than 4 MiB"), "{}", k.message);
    assert_eq!(
        std::fs::read_dir(d.0.join("edit")).map(|r| r.count()).unwrap_or(0),
        0,
        "no file made"
    );
    // The file grew past the cap in the editor: kept, its path shown.
    let argv = start(&mut k, 2, "small");
    let path = PathBuf::from(argv.last().unwrap());
    std::fs::write(&path, &big).unwrap();
    k.field_editor_exited(exited(2, 0));
    assert_eq!(effects(&mut k), vec![cancel(2)]);
    assert!(
        k.message.contains("larger than 4 MiB") && k.message.contains(&path.display().to_string()),
        "{}",
        k.message
    );
    assert!(path.exists());
}

#[test]
fn refused_fields_show_why_and_leave_no_session() {
    let d = Dir::new("refused");
    let mut k = shell(ED, &d);
    for (i, (reason, part)) in [
        ("no-field", "no text field focused"),
        ("password", "password"),
        ("disabled", "disabled"),
        ("read-only", "read-only"),
        ("too-large", "larger than"),
        ("type", "not a plain text field"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = i as u64 + 1;
        type_line(&mut k, "fieldEdit");
        assert_eq!(effects(&mut k), vec![read(id)]);
        k.field_read_result(1, id, false, "", reason);
        assert!(
            k.message.starts_with("web: :fieldEdit: ") && k.message.contains(part),
            "{reason}: {}",
            k.message
        );
        assert_eq!(effects(&mut k), vec![], "{reason}: the host kept nothing");
        assert_eq!(k.field_edits.running(), 0);
    }
}

#[test]
fn concurrent_sessions_route_to_their_own_fields_and_files() {
    let d = Dir::new("concurrent");
    let mut k = shell(ED, &d);
    // Two fields of one form, and a second session on the first field.
    let a = PathBuf::from(start(&mut k, 1, "first").last().unwrap());
    let b = PathBuf::from(start(&mut k, 2, "second").last().unwrap());
    let c = PathBuf::from(start(&mut k, 3, "first").last().unwrap());
    assert!(a != b && b != c && a != c);
    std::fs::write(&a, "first A").unwrap();
    std::fs::write(&b, "second B").unwrap();
    std::fs::write(&c, "first C").unwrap();
    // They end out of order.
    k.field_editor_exited(exited(2, 0));
    assert_eq!(effects(&mut k), vec![write(2, "second B")]);
    k.field_editor_exited(exited(3, 0));
    assert_eq!(effects(&mut k), vec![write(3, "first C")]);
    k.field_editor_exited(exited(1, 0));
    assert_eq!(effects(&mut k), vec![write(1, "first A")]);
    k.field_write_result(1, 3, true, "");
    assert!(!c.exists() && a.exists() && b.exists(), "only its own file goes");
    k.field_write_result(1, 2, true, "");
    k.field_write_result(1, 1, true, "");
    assert!(!a.exists() && !b.exists());
    // Answers for unknown ids, other pages or the wrong phase change nothing.
    k.field_read_result(1, 9, true, "x", "");
    k.field_read_result(2, 1, true, "x", "");
    k.field_editor_exited(exited(1, 0));
    k.field_write_result(1, 1, true, "");
    assert_eq!(effects(&mut k), vec![]);
    assert_eq!(k.field_edits.running(), 0);
}

#[test]
fn a_changed_editor_setting_affects_later_sessions_only() {
    let d = Dir::new("in-flight");
    let mut k = shell(
        r#"web.settings.editor = ["one"];
        web.command("Two", () => { web.settings.editor = ["two"]; });"#,
        &d,
    );
    type_line(&mut k, "fieldEdit");
    effects(&mut k);
    type_line(&mut k, "Two");
    k.field_read_result(1, 1, true, "x", "");
    match effects(&mut k).as_slice() {
        [Effect::SpawnEditor { argv, .. }] => assert_eq!(argv[0], "one"),
        other => panic!("{other:?}"),
    }
    let argv = start(&mut k, 2, "y");
    assert_eq!(argv[0], "two");
}

// ---------- <C-e> and web.map(mode, keys, null) ----------

#[test]
fn ctrl_e_in_input_runs_field_edit_and_stays_in_input() {
    let d = Dir::new("ctrl-e");
    let mut k = shell(ED, &d);
    k.set_key_mode(KeyMode::Input);
    assert!(!press(&mut k, ctrl_e()), "the page does not get it");
    assert_eq!(effects(&mut k), vec![read(1)]);
    assert_eq!(k.key_mode, KeyMode::Input, "T192: a ':' line with <CR> keeps INPUT");
    // Plain typing goes to the page at once (no mapping wait).
    assert!(press(&mut k, KeyInput::ch('e')));
    assert_eq!(k.map_wait(Instant::now()), None);
    // Without any init.js too.
    let mut k = Keys::new(None, String::new(), None);
    let _ = k.buffers.tab_created(1, None);
    k.set_key_mode(KeyMode::Input);
    assert!(!press(&mut k, ctrl_e()));
    assert_eq!(k.message, NO_EDITOR);
    assert!(press(&mut k, KeyInput::ch('x')));
    // From NORMAL (after Esc Esc the field keeps the focus): :fieldEdit works the same.
    let mut k = shell(ED, &d);
    type_line(&mut k, "fieldEdit");
    assert_eq!(effects(&mut k), vec![read(1)]);
}

#[test]
fn null_unmaps_ctrl_e_so_the_page_gets_it_and_a_new_mapping_replaces_it() {
    let d = Dir::new("unmap-i");
    let mut k = shell(&format!("{ED}\nweb.map(\"i\", \"<C-e>\", null);"), &d);
    assert_eq!(k.message, "");
    k.set_key_mode(KeyMode::Input);
    assert!(press(&mut k, ctrl_e()), "<C-e> reaches the page again");
    assert_eq!(effects(&mut k), vec![]);
    let mut k = shell(
        &format!("{ED}\nweb.map(\"i\", \"<C-e>\", null);\nweb.map(\"i\", \"<C-e>\", \":refresh<CR>\");"),
        &d,
    );
    k.set_key_mode(KeyMode::Input);
    assert!(!press(&mut k, ctrl_e()));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::Reload { hard: false })]);
    // A user mapping on <C-e> replaces the built-in one without null.
    let mut k = shell(r#"web.map("i", "<C-e>", ":refresh<CR>");"#, &d);
    k.set_key_mode(KeyMode::Input);
    press(&mut k, ctrl_e());
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::Reload { hard: false })]);
    // Remapped to another key.
    let mut k = shell(
        &format!("{ED}\nweb.map(\"i\", \"<C-e>\", null);\nweb.map(\"i\", \"<C-y>\", \":fieldEdit<CR>\");"),
        &d,
    );
    k.set_key_mode(KeyMode::Input);
    assert!(press(&mut k, ctrl_e()));
    assert!(!press(&mut k, KeyInput::ch('y').ctrl()));
    assert_eq!(effects(&mut k), vec![read(1)]);
}

#[test]
fn null_is_idempotent_and_source_restores_the_defaults() {
    let d = Dir::new("idem");
    let k = shell(
        r#"web.map("i", "<C-e>", null); web.map("i", "<C-e>", null);
        web.map("n", "zq", null); web.map("p", "<C-q>", null); web.map("i", "jk", null);"#,
        &d,
    );
    assert_eq!(k.message, "", "no error");
    let c = Config::new("fieldedit-unmap-source");
    c.write(
        "profiles/p/init.js",
        &format!("{ED}\nweb.map(\"i\", \"<C-e>\", null);\nweb.map(\"n\", \"y\", null);"),
    );
    let mut k = c.shell("p");
    k.field_edits.dir = Some(c.web("edit"));
    k.set_key_mode(KeyMode::Input);
    assert!(press(&mut k, ctrl_e()));
    k.set_key_mode(KeyMode::Normal);
    c.write("profiles/p/init.js", ED);
    assert!(run(&mut k, "source").starts_with("sourced"), "{}", k.message);
    k.effects.clear();
    k.set_key_mode(KeyMode::Input);
    assert!(!press(&mut k, ctrl_e()), "the built-in <C-e> is back");
    assert_eq!(effects(&mut k), vec![read(1)]);
    k.set_key_mode(KeyMode::Normal);
    press(&mut k, KeyInput::ch('y'));
    assert!(
        effects(&mut k)
            .iter()
            .any(|e| matches!(e, Effect::SendTo(1, Command::Selection { .. }))),
        "the built-in y is back"
    );
}

#[test]
fn null_switches_off_built_in_normal_keys_and_sequences() {
    let d = Dir::new("unmap-n");
    let mut k = shell(r#"web.map("n", "y", null); web.map("n", "h", null); web.map("n", "gg", null);"#, &d);
    assert_eq!(k.message, "");
    assert!(!press(&mut k, KeyInput::ch('y')));
    assert!(!press(&mut k, KeyInput::ch('h')));
    press(&mut k, KeyInput::ch('g'));
    press(&mut k, KeyInput::ch('g'));
    assert_eq!(effects(&mut k), vec![], "y, h and gg do nothing (T21)");
    // Others still work: l (forward) and gi.
    press(&mut k, KeyInput::ch('l'));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::Forward)]);
    // Mapped again: the mapping runs.
    let mut k = shell(r#"web.map("n", "h", null); web.map("n", "h", ":refresh<CR>");"#, &d);
    press(&mut k, KeyInput::ch('h'));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::Reload { hard: false })]);
    // A user mapping goes with null too.
    let mut k = shell(r#"web.map("n", "x", ":refresh<CR>"); web.map("n", "x", null);"#, &d);
    press(&mut k, KeyInput::ch('x'));
    assert_eq!(effects(&mut k), vec![]);
    assert!(!k.scripts.as_ref().unwrap().has_maps());
}

#[test]
fn null_switches_off_a_built_in_picker_key() {
    let d = Dir::new("unmap-p");
    let mut k = shell(r#"web.map("p", "<C-d>", null);"#, &d);
    type_line(&mut k, "ls");
    assert_eq!(k.vim_mode, VimMode::Pick);
    press(&mut k, KeyInput::ch('d').ctrl());
    assert_eq!(k.url, "https://a.test/", "buffer untouched: Ctrl-d is off");
    assert_eq!(k.message, "");
    // Without null the built-in kills the buffer immediately.
    let mut k = shell("", &d);
    type_line(&mut k, "ls");
    press(&mut k, KeyInput::ch('d').ctrl());
    assert_eq!(k.message, "buffer 1 killed");
    assert_eq!(k.url, "about:blank");
    // A "p" mapping goes with null.
    let mut k = shell(r#"web.map("p", "<C-x>", () => {}); web.map("p", "<C-x>", null);"#, &d);
    assert!(k.scripts.as_ref().unwrap().pick_map(&parse_map_keys("<C-x>").unwrap()[0]).is_none());
    k.effects.clear();
}

#[test]
fn only_null_unmaps_everything_else_is_a_type_error() {
    let d = Dir::new("strict-null");
    for mode in ["n", "i"] {
        for (bad, ty) in [
            ("undefined", "undefined"),
            ("false", "bool"),
            ("\"\"", ""),
            ("0", "int"),
            ("{}", "object"),
        ] {
            let src = format!(
                "let err = null;\ntry {{ web.map(\"{mode}\", \"<C-e>\", {bad}); }} catch (e) {{ err = e; }}\n\
                 web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err && err.message].join(\"|\")));"
            );
            let mut k = shell(&src, &d);
            let m = echo(&mut k);
            assert!(m.starts_with("true|web.map: "), "{mode} {bad}: {m}");
            if bad != "\"\"" {
                assert!(
                    m.contains("rhs must be a ':' line, a function, or null, not ") && m.contains(ty),
                    "{mode} {bad}: {m}"
                );
            }
        }
        // Without the argument at all.
        let mut k = shell(
            &format!(
                "let err = null;\ntry {{ web.map(\"{mode}\", \"<C-e>\"); }} catch (e) {{ err = e; }}\n\
                 web.command(\"V\", () => web.cmd(\"echo \" + (err instanceof TypeError)));"
            ),
            &d,
        );
        assert_eq!(echo(&mut k), "true");
    }
    for bad in ["undefined", "false", "\"\"", "0", "{}", "\":bd<CR>\""] {
        let src = format!(
            "let err = null;\ntry {{ web.map(\"p\", \"<C-d>\", {bad}); }} catch (e) {{ err = e; }}\n\
             web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err && err.message].join(\"|\")));"
        );
        let mut k = shell(&src, &d);
        let m = echo(&mut k);
        assert!(
            m.starts_with("true|web.map: a \"p\" mapping's rhs must be a function or null, not "),
            "{bad}: {m}"
        );
    }
    // C-MAPTIMEOUT-EACH: options beside `null` throw (even an empty object); `undefined` is none.
    for (mode, keys) in [("n", "j"), ("i", "<C-e>"), ("p", "<C-d>")] {
        for (opts, want) in [
            ("{ timeout: 100 }", "true|web.map: unmapping (rhs null) takes no options"),
            ("{}", "true|web.map: unmapping (rhs null) takes no options"),
            ("undefined", "false|"),
        ] {
            let src = format!(
                "let err = null;\ntry {{ web.map(\"{mode}\", \"{keys}\", null, {opts}); }} catch (e) {{ err = e; }}\n\
                 web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err ? err.message : \"\"].join(\"|\")));"
            );
            let mut k = shell(&src, &d);
            assert_eq!(echo(&mut k), want, "{mode} {opts}");
        }
    }
}

// ---------- files, editor process, logs ----------

#[test]
fn the_directory_is_private_and_checked() {
    let d = Dir::new("dir");
    assert_eq!(
        fe::edit_dir(Some(Path::new("/run/user/1000")), Some(Path::new("/s"))),
        Some(PathBuf::from("/run/user/1000/web/edit"))
    );
    assert_eq!(fe::edit_dir(None, Some(Path::new("/s"))), Some(PathBuf::from("/s/edit")));
    assert_eq!(
        fe::edit_dir(Some(Path::new("relative")), Some(Path::new("/s"))),
        Some(PathBuf::from("/s/edit"))
    );
    assert_eq!(fe::edit_dir(None, None), None);
    let e = d.0.join("web/edit");
    fe::ensure_dir(&e).unwrap();
    assert_eq!(mode(&e), 0o700);
    std::fs::set_permissions(&e, std::fs::Permissions::from_mode(0o755)).unwrap();
    fe::ensure_dir(&e).unwrap();
    assert_eq!(mode(&e), 0o700, "group/other bits taken away");
    // A symlink in its place is refused (O_NOFOLLOW for the directory).
    let link = d.0.join("link");
    std::os::unix::fs::symlink(&e, &link).unwrap();
    assert!(fe::ensure_dir(&link).unwrap_err().contains("not a directory"));
    // A file of another instance in the same directory is left alone.
    let other = e.join(fe::file_name(1, 1, 7));
    std::fs::write(&other, "theirs").unwrap();
    let mine = fe::create_file(&e, 1, "mine").unwrap();
    assert_ne!(mine, other);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "theirs");
    assert_eq!(fe::file_name(42, 3, 0xab), "web-edit-42-3-00000000000000ab.txt");
    // Names do not repeat.
    let names: std::collections::HashSet<_> = (0..50).map(|_| fe::create_file(&e, 9, "").unwrap()).collect();
    assert_eq!(names.len(), 50);
}

#[test]
fn read_back_refuses_symlinks_fifos_and_non_utf8() {
    let d = Dir::new("read-back");
    let f = d.0.join("f.txt");
    std::fs::write(&f, "ok").unwrap();
    assert_eq!(fe::read_back(&f, 10), Ok("ok".to_string()));
    assert_eq!(fe::read_back(&f, 1), Err(ReadBack::TooLarge));
    let link = d.0.join("l.txt");
    std::os::unix::fs::symlink(&f, &link).unwrap();
    assert!(matches!(fe::read_back(&link, 10), Err(ReadBack::Bad(_))));
    let fifo = d.0.join("p.txt");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: mkfifo on a path we own.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert_eq!(
        fe::read_back(&fifo, 10),
        Err(ReadBack::Bad("not a regular file".into())),
        "and it did not hang"
    );
    std::fs::write(&f, [0xff, 0xfe]).unwrap();
    assert!(matches!(fe::read_back(&f, 10), Err(ReadBack::Bad(_))));
}

#[test]
fn the_editor_runs_without_a_shell_and_its_end_comes_back() {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let sink: fe::ExitSink = Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    let wait = |rx: &mpsc::Receiver<Exited>| rx.recv_timeout(Duration::from_secs(10)).unwrap();
    fe::spawn(1, vec!["true".into()], sink.clone());
    assert_eq!(wait(&rx), exited(1, 0));
    fe::spawn(2, vec!["false".into()], sink.clone());
    assert_eq!(wait(&rx), exited(2, 1));
    // `;` and `$(...)` are plain argument text, never a shell's.
    let d = Dir::new("spawn");
    let marker = d.0.join("marker");
    fe::spawn(
        3,
        vec!["test".into(), "-e".into(), format!("x; touch {}", marker.display())],
        sink.clone(),
    );
    assert_eq!(wait(&rx), exited(3, 1));
    assert!(!marker.exists());
    fe::spawn(4, vec!["/nonexistent/web-editor".into()], sink);
    let e = wait(&rx);
    assert_eq!(e.id, 4);
    assert!(e.status.unwrap_err().starts_with("/nonexistent/web-editor: "));
}

#[test]
fn logs_never_hold_the_field_text() {
    let w = Command::FieldWrite {
        id: 3,
        text: "hunter2 w\u{f6}rld".into(),
    };
    assert_eq!(w.log_line_for(1), "field-write 1 3 13 chars");
    assert!(w.line_for(1).contains("hunter2"), "the line itself carries it");
    let r = Command::FieldRead { id: 3, max_bytes: 10 };
    assert_eq!(r.log_line_for(1), r.line_for(1).trim_end());
    let ev = Event::parse(r#"{"event":"field-read-result","tab":1,"id":3,"ok":true,"kind":"input","text":"hunter2"}"#).unwrap();
    assert_eq!(ev.log_text().unwrap(), "field-read-result 1 3 ok input 7 chars");
    let ev = Event::parse(r#"{"event":"field-read-result","tab":1,"id":3,"ok":false,"reason":"password"}"#).unwrap();
    assert_eq!(ev.log_text().unwrap(), "field-read-result 1 3 failed password");
    let ev = Event::parse(r#"{"event":"field-write-result","tab":1,"id":3,"ok":false,"reason":"gone"}"#).unwrap();
    assert_eq!(
        ev,
        Event::FieldWriteResult {
            tab: 1,
            id: 3,
            ok: false,
            reason: "gone".into()
        }
    );
    // The shell's own log lines of a session: the path and lengths, never the text.
    let d = Dir::new("logs");
    let mut k = shell(ED, &d);
    type_line(&mut k, "fieldEdit");
    k.field_read_result(1, 1, true, "hunter2", "");
    assert!(logs(&k).iter().all(|l| !l.contains("hunter2")), "{:?}", logs(&k));
    let _ = Keysym::Return;
}
