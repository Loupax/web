//! C-LEADER (SCRIPTING.md "web.map", "web.settings.leader"; KEYS.md T13, T118, T124; DECISIONS.md 2026-12-04, issue
//! #801): `<Space>` and `<Leader>` in `web.map`, `web.settings.leader`, no built-in Space scroll.

use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::keys::*;
use crate::protocol::Command;

use super::c_script_map_tests::{effects, shell};
use super::c_script_modules_tests::{run, Config};

fn tap_key(k: &mut Keys, key: KeyInput, t: Instant) {
    k.key(key.sym.raw(), true, &key, t);
    k.key(key.sym.raw(), false, &key, t);
}

fn space() -> KeyInput {
    KeyInput::sym(Keysym::space)
}

fn open(url: &str) -> Effect {
    Effect::Send(Command::Open { url: url.into() })
}

const A: &str = "http://127.0.0.1:1/a";
const GO: &str = ":go http://127.0.0.1:1/a<CR>";

#[test]
fn unmapped_space_and_shift_space_do_nothing_in_normal() {
    let t = Instant::now();
    let mut k = shell("");
    tap_key(&mut k, space(), t);
    tap_key(&mut k, space().shift(), t);
    assert_eq!(effects(&mut k), vec![]);
    assert_eq!(k.held(), &[]);
}

#[test]
fn space_notation_parses_case_insensitively() {
    let sp = MapKey::named(NamedKey::Space, false, false, false);
    for s in ["<Space>", "<space>", "<SPACE>", " "] {
        assert_eq!(parse_map_keys(s), Ok(vec![sp]), "{s:?}");
    }
    assert_eq!(sp.notation(), "<Space>");
    assert_eq!(MapKey::from_input(&space()), Some(sp));
}

#[test]
fn space_fires_in_n_and_i_mappings() {
    let t = Instant::now();
    for s in ["<Space>", "<space>", "<SPACE>"] {
        let mut k = shell(&format!(r#"web.map("n", "{s}", "{GO}");"#));
        tap_key(&mut k, space(), t);
        assert_eq!(effects(&mut k), vec![open(A)], "{s}");
        let mut k = shell(&format!(r#"web.map("i", "{s}", "{GO}");"#));
        k.set_key_mode(KeyMode::Input);
        tap_key(&mut k, space(), t);
        assert!(effects(&mut k).contains(&open(A)), "{s} in INPUT");
    }
}

#[test]
fn leader_defaults_to_a_backslash() {
    let t = Instant::now();
    let mut k = shell(&format!(
        r#"web.map("n", "<Leader>x", "{GO}"); web.map("n", "<LEADER>y", ":echo y<CR>");"#
    ));
    tap_key(&mut k, KeyInput::ch('\\'), t);
    tap_key(&mut k, KeyInput::ch('x'), t);
    assert_eq!(effects(&mut k), vec![open(A)]);
    tap_key(&mut k, KeyInput::ch('\\'), t);
    tap_key(&mut k, KeyInput::ch('y'), t);
    assert_eq!(k.message, "y");
    let mut k = shell(r#"web.command("V", () => web.cmd("echo " + web.settings.leader + "|" + Object.keys(web.settings)));"#);
    assert_eq!(run(&mut k, "V"), "\\|mapTimeout,leader,editor,incsearch,filePicker");
}

#[test]
fn a_new_leader_applies_to_later_mappings_only() {
    let t = Instant::now();
    for (set, key) in [
        ("<Space>", space()),
        (" ", space()),
        (",", KeyInput::ch(',')),
        ("<C-a>", KeyInput::ch('a').ctrl()),
    ] {
        let src = format!(
            r#"web.map("n", "<Leader>x", "{GO}");
web.settings.leader = "{set}";
web.map("n", "<Leader>y", ":echo y<CR>");
web.map("i", "<Leader><Leader>", ":echo ii<CR>");"#
        );
        let mut k = shell(&src);
        // The earlier mapping stays on the backslash.
        tap_key(&mut k, KeyInput::ch('\\'), t);
        tap_key(&mut k, KeyInput::ch('x'), t);
        assert_eq!(effects(&mut k), vec![open(A)], "{set}");
        tap_key(&mut k, key, t);
        tap_key(&mut k, KeyInput::ch('y'), t);
        assert_eq!(k.message, "y", "{set}");
        k.message.clear();
        k.set_key_mode(KeyMode::Input);
        tap_key(&mut k, key, t);
        tap_key(&mut k, key, t);
        assert_eq!(k.message, "ii", "{set}");
    }
}

#[test]
fn the_getter_reads_back_the_notation() {
    let mut k = shell(
        r#"web.settings.leader = " "; const a = web.settings.leader; web.settings.leader = ","; const b = web.settings.leader;
web.command("V", () => web.cmd("echo " + a + "|" + b));"#,
    );
    assert_eq!(run(&mut k, "V"), "<Space>|,");
}

#[test]
fn source_resets_the_leader() {
    let c = Config::new("leader-source");
    c.write(
        "profiles/p/init.js",
        "web.settings.leader = \",\";\nweb.command(\"V\", () => web.cmd(\"echo \" + web.settings.leader));",
    );
    let mut k = c.shell("p");
    assert_eq!(run(&mut k, "V"), ",");
    c.write(
        "profiles/p/init.js",
        "web.command(\"V\", () => web.cmd(\"echo \" + web.settings.leader));",
    );
    assert!(run(&mut k, "source").starts_with("sourced"), "{}", k.message);
    assert_eq!(run(&mut k, "V"), "\\");
}

#[test]
fn bad_leader_values_throw_a_type_error_and_keep_the_value() {
    for bad in [
        "\"\"",
        "\"ab\"",
        "\"<Leader>\"",
        "\"<Nope>\"",
        "123",
        "null",
        "undefined",
        "\"<Space><Space>\"",
    ] {
        let src = format!(
            "web.settings.leader = \",\";\nlet err = null;\ntry {{ web.settings.leader = {bad}; }} catch (e) {{ err = e; }}\n\
             web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, web.settings.leader].join(\"|\")));"
        );
        let mut k = shell(&src);
        assert_eq!(run(&mut k, "V"), "true|,", "{bad}");
        let k = shell(&format!("web.settings.leader = {bad};"));
        assert!(k.message.contains("web.settings.leader must be"), "{bad}: {:?}", k.message);
    }
}

#[test]
fn space_and_leader_are_refused_in_p_mappings() {
    for keys in ["<Space>", "<Leader>", "<space>", "<LEADER>"] {
        let k = shell(&format!(r#"web.map("p", "{keys}", () => 1);"#));
        assert!(
            k.message.contains("web.map: a \"p\" mapping is one Ctrl/Alt key"),
            "{keys}: {:?}",
            k.message
        );
    }
    // A leader that is a Ctrl key still cannot be written as <Leader> there.
    let k = shell(r#"web.settings.leader = "<C-a>"; web.map("p", "<Leader>", () => 1);"#);
    assert!(k.message.contains("web.map: a \"p\" mapping"), "{:?}", k.message);
    for ok in ["<C-x>", "<C-S-x>", "<A-x>", "<M-x>", "<C-Space>"] {
        let k = shell(&format!(r#"web.map("p", "{ok}", () => 1);"#));
        assert_eq!(k.message, "", "{ok}");
    }
}

#[test]
fn leader_supports_modifiers_and_named_keys_but_refuses_esc() {
    let mut k = shell(
        r#"
        web.settings.leader = "<M-a>"; const a = web.settings.leader;
        web.settings.leader = "<S-C-v>"; const b = web.settings.leader;
        web.settings.leader = "<F2>"; const c = web.settings.leader;
        let escErr = false;
        try { web.settings.leader = "<Esc>"; } catch (e) { escErr = e instanceof TypeError; }
        web.command("V", () => web.cmd("echo " + [a, b, c, escErr].join("|")));
        "#,
    );
    assert_eq!(run(&mut k, "V"), "<A-a>|<C-S-v>|<F2>|true");
}
