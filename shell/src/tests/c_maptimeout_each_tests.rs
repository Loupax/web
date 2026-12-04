//! C-MAPTIMEOUT-EACH (SCRIPTING.md "web.map", KEYS.md T118-T124, T197; DECISIONS.md 2026-12-03, issue
//! #795): `web.map(mode, keys, rhs, { timeout })`, a wait of its own per mapping, `Infinity` included.

use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use crate::config::evdev;
use crate::keys::*;
use crate::protocol::Command;

use super::c_script_map_tests::{effects, ms, shell};

fn tap(k: &mut Keys, c: char, t: Instant) {
    tap_key(k, KeyInput::ch(c), t);
}

fn tap_key(k: &mut Keys, key: KeyInput, t: Instant) {
    k.key(key.sym.raw(), true, &key, t);
    k.key(key.sym.raw(), false, &key, t);
}

fn esc() -> KeyInput {
    KeyInput::sym(Keysym::Escape)
}

fn open(url: &str) -> Effect {
    Effect::Send(Command::Open { url: url.into() })
}

fn ms_d(n: u64) -> Option<Duration> {
    Some(Duration::from_millis(n))
}

const SCROLL_UP: [Effect; 2] = [Effect::KeyDown(evdev::KEY_UP), Effect::KeyUp(evdev::KEY_UP)];
const A: &str = "http://127.0.0.1:1/a";
const MARK: &str = r#"web.map("n", "'a", ":go http://127.0.0.1:1/a<CR>", { timeout: Infinity });"#;

#[test]
fn an_own_timeout_is_the_wait() {
    let t = Instant::now();
    let src = r#"web.map("n", "jk", ":go http://127.0.0.1:1/a<CR>", { timeout: 600 });"#;
    let mut k = shell(src);
    tap(&mut k, 'j', t);
    assert_eq!(k.map_wait(t), ms_d(600));
    tap(&mut k, 'k', ms(t, 500));
    assert_eq!(effects(&mut k), vec![open(A)]);
    // At 601 ms the wait is over: j scrolls down, k scrolls up.
    let mut k = shell(src);
    tap(&mut k, 'j', t);
    tap(&mut k, 'k', ms(t, 601));
    let e = effects(&mut k);
    assert!(!e.contains(&open(A)));
    assert!(
        e.contains(&Effect::KeyDown(evdev::KEY_DOWN)) && e.contains(&Effect::KeyDown(evdev::KEY_UP)),
        "{e:?}"
    );
}

#[test]
fn infinity_has_no_deadline_and_waits_for_the_next_key() {
    let t = Instant::now();
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    assert_eq!(k.map_wait(t), None);
    for later in [10_000, 3_600_000] {
        assert_eq!(k.map_tick(ms(t, later)), None);
        assert!(effects(&mut k).is_empty(), "nothing flushed at +{later} ms");
    }
    tap(&mut k, 'a', ms(t, 3_700_000));
    assert_eq!(effects(&mut k), vec![open(A)]);
    assert_eq!(k.map_wait(ms(t, 3_700_000)), None);
}

#[test]
fn the_longest_wait_among_the_candidates_wins() {
    let t = Instant::now();
    let wait = |src: &str, first: char| {
        let mut k = shell(src);
        tap(&mut k, first, t);
        k.map_wait(t)
    };
    let b = r#"web.map("n", "'b", ":echo b<CR>");"#;
    assert_eq!(wait(&format!("{MARK}{b}"), '\''), None, "'a Infinity + 'b default");
    assert_eq!(wait(&format!("{b}{MARK}"), '\''), None, "order does not matter");
    let jk = r#"web.map("n", "jk", ":echo jk<CR>", { timeout: 100 }); web.map("n", "jj", ":echo jj<CR>");"#;
    assert_eq!(wait(jk, 'j'), ms_d(250));
    let jk = r#"web.map("n", "jk", ":echo jk<CR>", { timeout: 600 }); web.map("n", "jj", ":echo jj<CR>", { timeout: 100 });"#;
    assert_eq!(wait(jk, 'j'), ms_d(600));
    // Each new key computes the wait again: after `'a` of `'ab` (default) the wait is 250, not unbounded.
    let mut k = shell(r#"web.map("n", "'ab", ":echo b<CR>"); web.map("n", "'x", ":echo x<CR>", { timeout: Infinity });"#);
    tap(&mut k, '\'', t);
    assert_eq!(k.map_wait(t), None);
    tap(&mut k, 'a', t);
    assert_eq!(k.map_wait(t), ms_d(250));
}

#[test]
fn a_mapping_without_timeout_follows_the_setting_at_the_time_of_the_wait() {
    let t = Instant::now();
    let mut k = shell("web.map(\"n\", \"jk\", \":echo jk<CR>\");\nweb.settings.mapTimeout = 700;");
    tap(&mut k, 'j', t);
    assert_eq!(k.map_wait(t), ms_d(700));
    // A mapping with its own timeout ignores the setting.
    let mut k = shell("web.map(\"n\", \"jk\", \":echo jk<CR>\", { timeout: 90 });\nweb.settings.mapTimeout = 700;");
    tap(&mut k, 'j', t);
    assert_eq!(k.map_wait(t), ms_d(90));
}

#[test]
fn a_key_that_continues_nothing_replays_as_before_t120() {
    let t = Instant::now();
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    tap(&mut k, 'k', ms(t, 5000));
    assert_eq!(effects(&mut k), SCROLL_UP.to_vec(), "no mapping ran and k scrolls up");
    assert_eq!(k.map_wait(ms(t, 5000)), None);
    // With ' mapped alone too: ' runs, then k scrolls.
    let mut k = shell(&format!("{MARK}web.map(\"n\", \"'\", \":echo quote<CR>\");"));
    tap(&mut k, '\'', t);
    assert_eq!(k.map_wait(t), None, "' alone waits for 'a without a deadline");
    assert_eq!(k.message, "");
    tap(&mut k, 'k', ms(t, 5000));
    assert_eq!(k.message, "quote");
    assert_eq!(effects(&mut k), SCROLL_UP.to_vec());
}

#[test]
fn esc_cancels_an_unbounded_wait() {
    let t = Instant::now();
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    tap_key(&mut k, esc(), ms(t, 1000));
    assert!(
        effects(&mut k).is_empty(),
        "nothing ran: ' does nothing, Esc has no find session to clear"
    );
    assert_eq!(k.map_wait(ms(t, 1000)), None);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.bar_view().pending, "");
    // The mapping is not run by a later `a` alone.
    tap(&mut k, 'a', ms(t, 2000));
    assert!(!effects(&mut k).contains(&open(A)));
    // The replayed keys still run (T120): with `y` and `yy` mapped and `y` pending, Esc runs the lone y mapping.
    let mut k = shell(r#"web.map("n", "y", ":echo y<CR>"); web.map("n", "yy", ":echo yy<CR>", { timeout: Infinity });"#);
    tap(&mut k, 'y', t);
    assert_eq!(k.map_wait(t), None);
    tap_key(&mut k, esc(), ms(t, 1000));
    assert_eq!(k.message, "y");
    assert_eq!(k.map_wait(ms(t, 1000)), None);
}

#[test]
fn other_ends_of_the_wait_drop_it_with_no_deadline_left() {
    let t = Instant::now();
    // A click into a field (INPUT).
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    assert_eq!(k.bar_view().pending, "'");
    k.set_key_mode(KeyMode::Input);
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.bar_view().pending, "");
    k.set_key_mode(KeyMode::Normal);
    tap(&mut k, 'a', t);
    assert!(!effects(&mut k).contains(&open(A)), "the ' is gone");
    // Focus loss.
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    k.release_all();
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.bar_view().pending, "");
    tap(&mut k, 'a', t);
    assert!(!effects(&mut k).contains(&open(A)));
    // `:` ends it (the ' is replayed).
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    tap(&mut k, ':', t);
    assert_eq!(k.bar_view().pending, "");
    assert_eq!(k.map_wait(t), None);
    // A `:source` while it waits: no timer for it (the key waits for the new mappings, as before).
    let mut k = shell(MARK);
    tap(&mut k, '\'', t);
    k.source();
    assert_eq!(k.map_wait(t), None);
}

#[test]
fn input_mappings_take_infinity_too() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "jk", ":echo jk<CR>", { timeout: Infinity });"#);
    k.set_key_mode(KeyMode::Input);
    let j = KeyInput::ch('j');
    assert!(!k.key(j.sym.raw(), true, &j, t), "j is held back");
    k.key(j.sym.raw(), false, &j, t);
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.map_tick(ms(t, 60_000)), None);
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.bar_view().pending, "", "the bar shows pending keys in NORMAL only");
    // x: j then x reach the page, in order (T191).
    let x = KeyInput::ch('x');
    let fwd = k.key(x.sym.raw(), true, &x, ms(t, 61_000));
    let e = effects(&mut k);
    let ev = |c: char| KeyInput::ch(c).sym.raw() - 8;
    assert!(!fwd);
    assert_eq!(e[0], Effect::KeyDownMods(ev('j'), KeyMods::default()), "{e:?}");
    assert!(e.contains(&Effect::KeyDown(ev('x'))), "{e:?}");
    k.key(x.sym.raw(), false, &x, ms(t, 61_001));
    effects(&mut k);
    // Esc resolves a pending j as T193, then is held (T1); Esc Esc leaves INPUT.
    tap(&mut k, 'j', ms(t, 62_000));
    k.key(esc().sym.raw(), true, &esc(), ms(t, 62_010));
    let e = effects(&mut k);
    assert_eq!(e[0], Effect::KeyDownMods(ev('j'), KeyMods::default()), "{e:?}");
    assert_eq!(k.map_wait(ms(t, 62_010)), ms_d(250), "the Esc is held for the mapping timeout");
    k.key(esc().sym.raw(), false, &esc(), ms(t, 62_011));
    k.key(esc().sym.raw(), true, &esc(), ms(t, 62_020));
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn bad_options_throw_and_map_nothing() {
    let t = Instant::now();
    let cases = [
        ("1", "options must be an object"),
        ("\"x\"", "options must be an object"),
        ("null", "options must be an object"),
        ("[]", "options must be an object"),
        ("() => 1", "options must be an object"),
        ("{ timout: Infinity }", "unknown option \"timout\" (known: \"timeout\")"),
        ("{ timeout: 5, other: 1 }", "unknown option \"other\""),
    ];
    let timeout_msg = "timeout must be an integer from 1 to 10000 (milliseconds) or Infinity";
    let mut all: Vec<(String, &str)> = cases.iter().map(|(o, m)| (o.to_string(), *m)).collect();
    for bad in ["\"300\"", "1.5", "0", "-1", "10001", "NaN", "-Infinity", "null", "true"] {
        all.push((format!("{{ timeout: {bad} }}"), timeout_msg));
    }
    for (opts, msg) in all {
        let mut k = shell(&format!("web.map(\"n\", \"jk\", \":echo jk<CR>\", {opts});"));
        assert!(k.message.contains(&format!("web.map: {msg}")), "{opts}: {}", k.message);
        tap(&mut k, 'j', t);
        assert_eq!(k.map_wait(t), None, "{opts}: jk stays unmapped");
    }
    // A refused re-map keeps the old mapping.
    let mut k =
        shell("web.map(\"n\", \"jk\", \":echo old<CR>\", { timeout: 300 });\nweb.map(\"n\", \"jk\", \":echo new<CR>\", { timeout: 0 });");
    tap(&mut k, 'j', t);
    assert_eq!(k.map_wait(t), ms_d(300));
    tap(&mut k, 'k', t);
    assert_eq!(k.message, "old");
    // "p" mappings are one key.
    let k = shell("web.map(\"p\", \"<C-x>\", () => 1, { timeout: 5 });");
    assert!(
        k.message.contains("web.map: a \"p\" mapping has no timeout (it is one key)"),
        "{}",
        k.message
    );
}

#[test]
fn good_options_are_accepted() {
    let t = Instant::now();
    for (opts, wait) in [
        ("{ timeout: 1 }", ms_d(1)),
        ("{ timeout: 10000 }", ms_d(10000)),
        ("{ timeout: Infinity }", None),
        ("{ timeout: undefined }", ms_d(250)),
        ("undefined", ms_d(250)),
        ("{}", ms_d(250)),
    ] {
        let mut k = shell(&format!("web.map(\"n\", \"jk\", \":echo jk<CR>\", {opts});"));
        assert_eq!(k.message, "", "{opts}: {}", k.message);
        tap(&mut k, 'j', t);
        assert_eq!(k.map_wait(t), wait, "{opts}");
    }
    // A "p" mapping with undefined options is fine, and web.map still has length 3.
    let k = shell(
        "web.map(\"p\", \"<C-x>\", () => 1, undefined);\nweb.map(\"n\", \"a\", \":echo 1<CR>\", {});\n\
         if (web.map.length !== 3) throw new Error(\"length \" + web.map.length);",
    );
    assert_eq!(k.message, "", "{}", k.message);
}

#[test]
fn mapping_again_goes_back_to_the_default_wait() {
    let t = Instant::now();
    let mut k = shell(&format!("{MARK}\nweb.map(\"n\", \"'a\", \":echo again<CR>\");"));
    tap(&mut k, '\'', t);
    assert_eq!(k.map_wait(t), ms_d(250));
}

#[test]
fn the_bar_shows_the_pending_keys_in_normal() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "'ab", ":echo ab<CR>", { timeout: Infinity }); web.map("n", "<C-x><lt>", ":echo x<CR>");"#);
    assert_eq!(k.bar_view().pending, "");
    tap(&mut k, '\'', t);
    assert_eq!(k.bar_view().pending, "'");
    tap(&mut k, 'a', t);
    assert_eq!(k.bar_view().pending, "'a");
    // Ends by the mapping.
    tap(&mut k, 'b', t);
    assert_eq!(k.bar_view().pending, "");
    // Ends by a replay.
    tap(&mut k, '\'', t);
    tap(&mut k, 'q', t);
    assert_eq!(k.bar_view().pending, "");
    // Ends by Esc.
    tap(&mut k, '\'', t);
    tap_key(&mut k, esc(), t);
    assert_eq!(k.bar_view().pending, "");
    // Ends by a timeout; written as web.map writes it.
    let ctrl_x = KeyInput::ch('x').ctrl();
    tap_key(&mut k, ctrl_x, t);
    assert_eq!(k.bar_view().pending, "<C-x>");
    k.map_tick(ms(t, 250));
    assert_eq!(k.bar_view().pending, "");
    // Ends by a mode change.
    tap(&mut k, '\'', t);
    k.set_key_mode(KeyMode::Input);
    assert_eq!(k.bar_view().pending, "");
}

#[test]
fn the_pending_keys_are_painted_at_the_right_end() {
    let mut p = crate::statusbar::Painter::new();
    if !p.has_fonts() {
        return;
    }
    let t = Instant::now();
    let mut k = shell(MARK);
    let plain = p.paint(&k.bar_view(), 600, 24).unwrap();
    tap(&mut k, '\'', t);
    let with = p.paint(&k.bar_view(), 600, 24).unwrap();
    assert_ne!(plain.data(), with.data());
    // The right end changed; the mode on the left did not.
    assert_eq!(plain.data()[..30 * 4], with.data()[..30 * 4]);
    let last = |pm: &tiny_skia::Pixmap| (580..600).any(|x| (0..24).any(|y| pm.pixel(x, y) != pm.pixel(0, 0)));
    assert!(last(&with) && !last(&plain));
}
