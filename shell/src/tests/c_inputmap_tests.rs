//! C-INPUTMAP (SCRIPTING.md "web.map", KEYS.md T187-T196, issue #782): `web.map("i", keys, rhs)`,
//! mappings in INPUT. Effects use evdev codes (the test's key code - 8).

use std::time::{Duration, Instant};

use smithay::input::keyboard::{xkb, Keysym};

use crate::config::{MAP_TIMEOUT_MS, SCRIPT_BUDGET_MS};
use crate::keys::*;
use crate::protocol::Command;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);
const TIMEOUT: Duration = Duration::from_millis(MAP_TIMEOUT_MS);

/// A shell with `src` loaded as init.js, in INPUT; the load's log lines are dropped.
fn shell(src: &str) -> Keys {
    let mut k = Keys::new(None, String::new(), None);
    k.load_script_source("init.js", src, BUDGET);
    k.url = "https://a.test/".into();
    k.effects.clear();
    k.set_key_mode(KeyMode::Input);
    k
}

fn ms(t: Instant, n: u64) -> Instant {
    t + Duration::from_millis(n)
}

fn press(k: &mut Keys, key: KeyInput, t: Instant) -> bool {
    k.key(key.sym.raw(), true, &key, t)
}

fn release(k: &mut Keys, key: KeyInput, t: Instant) -> bool {
    k.key(key.sym.raw(), false, &key, t)
}

fn tap(k: &mut Keys, key: KeyInput, t: Instant) -> (bool, bool) {
    (press(k, key, t), release(k, key, t))
}

/// The effects so far, the log lines left out.
fn effects(k: &mut Keys) -> Vec<Effect> {
    std::mem::take(&mut k.effects)
        .into_iter()
        .filter(|e| !matches!(e, Effect::Log(_)))
        .collect()
}

/// The evdev code of the key that types `c`.
fn ev(c: char) -> u32 {
    KeyInput::ch(c).sym.raw() - 8
}

fn ch(c: char) -> KeyInput {
    KeyInput::ch(c)
}

fn plain() -> KeyMods {
    KeyMods::default()
}

fn down_mods(c: char, mods: KeyMods) -> Effect {
    Effect::KeyDownMods(ev(c), mods)
}

const RELOAD: Effect = Effect::Send(Command::Reload { hard: false });
const JK: &str = r#"web.map("i", "jk", ":refresh<CR>")"#;

fn esc() -> KeyInput {
    KeyInput::sym(Keysym::Escape)
}

// ---------- web.map("i", ...) ----------

#[test]
fn inputmap_mode_i_is_accepted_and_bad_ones_are_refused_as_for_n() {
    let k = shell(JK);
    assert_eq!(k.message, "", "accepted");
    assert!(k.scripts.as_ref().is_some_and(|s| s.has_input_maps()));
    assert!(!k.scripts.as_ref().is_some_and(|s| s.has_maps()), "a table of its own");
    let k = shell(r#"web.map("x", "jk", ":refresh<CR>")"#);
    assert!(k.message.contains(r#"(known: "n", "i", "p")"#), "{}", k.message);
    for (src, msg) in [
        (r#"web.map("i", "j", ":a<CR>:b<CR>")"#, "<CR> only at the end"),
        (r#"web.map("i", "j", ":a<Esc>")"#, "<Esc>"),
        (r#"web.map("i", "j", "refresh<CR>")"#, "does not start with ':'"),
        (r#"web.map("i", "j", 5)"#, "rhs must be"),
        (r#"web.map("i", "<Nope>", ":refresh<CR>")"#, "unknown key <Nope>"),
        (r#"web.map("i", "<Esc>", ":refresh<CR>")"#, "cannot be mapped"),
        (r#"web.map("i", "<C-Esc>", ":refresh<CR>")"#, "cannot be mapped"),
        (r#"web.map("i", "<C-C-v>", ":refresh<CR>")"#, "duplicate modifier"),
        (r#"web.map("i", "", ":refresh<CR>")"#, "no keys"),
    ] {
        let mut k = shell(&format!("\n{src}\n"));
        assert!(k.message.starts_with("init.js:2: web.map: "), "{src}: {}", k.message);
        assert!(k.message.contains(msg), "{src}: {}", k.message);
        assert!(!k.scripts.as_ref().is_some_and(|s| s.has_input_maps()), "{src}");
        assert_eq!(
            tap(&mut k, ch('j'), Instant::now()),
            (true, true),
            "{src}: no mapping, j is the page's"
        );
    }
}

#[test]
fn inputmap_same_keys_again_replaces() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("i", "jk", ":echo one<CR>");
        web.map("i", "jk", ":echo two<CR>");
        "#,
    );
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert_eq!(k.message, "two");
}

// ---------- T187: no "i" mapping, INPUT as before ----------

#[test]
fn inputmap_t187_no_i_mapping_input_is_unchanged() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "jk", ":refresh<CR>"); web.map("n", "Q", ":refresh<CR>");"#);
    for c in "jkQa".chars() {
        assert_eq!(tap(&mut k, ch(c), t), (true, true), "{c}");
    }
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.key_mode, KeyMode::Input);
}

#[test]
fn inputmap_i_mappings_never_fire_in_normal_and_n_never_in_input() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "Q", ":refresh<CR>"); web.map("n", "Z", ":refresh<CR>");"#);
    k.set_key_mode(KeyMode::Normal);
    tap(&mut k, ch('Q'), t);
    assert!(!effects(&mut k).contains(&RELOAD), "\"i\" in NORMAL: nothing");
    k.set_key_mode(KeyMode::Input);
    assert_eq!(tap(&mut k, ch('Z'), t), (true, true), "\"n\" in INPUT: the page's");
    assert!(effects(&mut k).is_empty());
    tap(&mut k, ch('Q'), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

// ---------- T188-T191 ----------

#[test]
fn inputmap_t188_a_key_that_starts_no_mapping_goes_at_once() {
    let t = Instant::now();
    let mut k = shell(JK);
    assert_eq!(tap(&mut k, ch('a'), t), (true, true));
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.map_wait(t), None);
}

#[test]
fn inputmap_t189_t190_the_mapping_runs_and_the_page_gets_none_of_its_keys() {
    let t = Instant::now();
    let mut k = shell(JK);
    assert!(!press(&mut k, ch('j'), t), "T189: j waits");
    assert_eq!(k.map_wait(t), Some(TIMEOUT));
    assert!(!release(&mut k, ch('j'), ms(t, 10)));
    assert!(!press(&mut k, ch('k'), ms(t, 20)));
    assert!(!release(&mut k, ch('k'), ms(t, 30)));
    assert_eq!(effects(&mut k), vec![RELOAD], "no KeyDown/KeyUp for j or k");
    assert_eq!(k.key_mode, KeyMode::Input, "T194: still INPUT");
    assert_eq!(k.map_wait(t), None);
    // Held through the mapping: j down, k down, k up, j up.
    assert!(!press(&mut k, ch('j'), t));
    assert!(!press(&mut k, ch('k'), t));
    assert!(!release(&mut k, ch('k'), t));
    assert!(!release(&mut k, ch('j'), t));
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

#[test]
fn inputmap_t191_timeout_sends_the_key() {
    let t = Instant::now();
    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    assert_eq!(k.map_tick(ms(t, MAP_TIMEOUT_MS - 1)), Some(Duration::from_millis(1)));
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.map_tick(t + TIMEOUT), None);
    assert_eq!(effects(&mut k), vec![down_mods('j', plain()), Effect::KeyUp(ev('j'))]);
    assert_eq!(tap(&mut k, ch('o'), t + TIMEOUT), (true, true), "nothing waits any more");
}

#[test]
fn inputmap_t191_another_key_sends_both_in_order() {
    let t = Instant::now();
    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    assert!(!press(&mut k, ch('o'), ms(t, 10)), "o goes as an effect, after j");
    assert_eq!(
        effects(&mut k),
        vec![down_mods('j', plain()), Effect::KeyUp(ev('j')), Effect::KeyDown(ev('o'))]
    );
    assert!(!release(&mut k, ch('o'), ms(t, 20)));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('o'))]);
    assert!(press(&mut k, ch('p'), ms(t, 30)), "the next key goes as usual");
    assert!(release(&mut k, ch('p'), ms(t, 40)));
    assert!(effects(&mut k).is_empty());
    assert!(k.held().is_empty());
}

#[test]
fn inputmap_t191_a_key_still_down_is_released_by_its_own_release() {
    let t = Instant::now();
    let mut k = shell(JK);
    assert!(!press(&mut k, ch('j'), t));
    assert!(!press(&mut k, ch('o'), ms(t, 10)));
    assert_eq!(
        effects(&mut k),
        vec![down_mods('j', plain()), Effect::KeyDown(ev('o'))],
        "no KeyUp(j) yet"
    );
    assert!(!release(&mut k, ch('j'), ms(t, 20)));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('j'))]);
    assert!(!release(&mut k, ch('o'), ms(t, 30)));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('o'))]);
}

#[test]
fn inputmap_t191_a_wait_that_ran_out_without_a_tick_goes_first() {
    let t = Instant::now();
    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    // No tick: the deadline passed, then `o`. The page must get `jo`, so `o` follows `j` as an
    // effect (returned true, smithay would forward it before the effects run).
    assert!(!press(&mut k, ch('o'), t + TIMEOUT));
    assert_eq!(
        effects(&mut k),
        vec![down_mods('j', plain()), Effect::KeyUp(ev('j')), Effect::KeyDown(ev('o'))]
    );
    assert!(!release(&mut k, ch('o'), t + TIMEOUT));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('o'))]);
}

#[test]
fn inputmap_t191_longest_match() {
    let t = Instant::now();
    let src = r#"
        web.map("i", "j", ":echo j<CR>");
        web.map("i", "jk", ":echo jk<CR>");
        web.map("i", "jkl", ":echo jkl<CR>");
    "#;
    // j k x: jk runs, then x goes to the page.
    let mut k = shell(src);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert!(press(&mut k, ch('x'), t), "x: nothing of the page's went before it");
    assert!(release(&mut k, ch('x'), t));
    assert_eq!(k.message, "jk");
    assert!(effects(&mut k).is_empty());
    // j k l: jkl.
    let mut k = shell(src);
    for c in "jkl".chars() {
        assert_eq!(tap(&mut k, ch(c), t), (false, false));
    }
    assert_eq!(k.message, "jkl");
    assert!(effects(&mut k).is_empty());
    // j and the timeout: j.
    let mut k = shell(src);
    tap(&mut k, ch('j'), t);
    assert_eq!(k.message, "");
    k.map_tick(t + TIMEOUT);
    assert_eq!(k.message, "j");
    assert!(effects(&mut k).is_empty());
    // j k and the timeout: jk.
    let mut k = shell(src);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    k.map_tick(t + TIMEOUT);
    assert_eq!(k.message, "jk");
}

#[test]
fn inputmap_t191_the_keys_after_a_replayed_one_are_matched_again() {
    let t = Instant::now();
    let mut k = shell(JK);
    // j j k: the first j goes to the page, then jk runs.
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('j'), t);
    assert_eq!(effects(&mut k), vec![down_mods('j', plain()), Effect::KeyUp(ev('j'))]);
    tap(&mut k, ch('k'), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

#[test]
fn inputmap_os_repeat_ends_the_wait_and_is_not_delivered() {
    let t = Instant::now();
    let mut k = shell(JK);
    let j = ch('j');
    assert!(!press(&mut k, j, t));
    assert!(!press(&mut k, j, ms(t, 10)), "the repeat");
    assert_eq!(effects(&mut k), vec![down_mods('j', plain())]);
    assert_eq!(k.map_wait(t), None);
    assert!(!press(&mut k, j, ms(t, 20)), "the engine repeats a key it has down");
    assert!(!release(&mut k, j, ms(t, 30)));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('j'))]);
}

// ---------- T192, modifiers ----------

#[test]
fn inputmap_t192_shift_between_the_keys_goes_at_once_and_keeps_the_sequence() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "jK", ":refresh<CR>")"#);
    let shift = KeyInput::sym(Keysym::Shift_L);
    assert!(!press(&mut k, ch('j'), t));
    assert!(press(&mut k, shift, t), "the page gets Shift at once");
    assert!(!press(&mut k, ch('K'), t));
    assert!(!release(&mut k, ch('K'), t));
    assert!(release(&mut k, shift, t), "its release too");
    assert!(!release(&mut k, ch('j'), t));
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

#[test]
fn inputmap_replayed_key_carries_its_own_modifiers() {
    let t = Instant::now();
    let mut k = shell(JK);
    let shift = KeyInput::sym(Keysym::Shift_L);
    tap(&mut k, ch('j'), t);
    assert!(press(&mut k, shift, t));
    let o = ch('O');
    assert!(o.shift);
    assert!(!press(&mut k, o, t));
    assert_eq!(
        effects(&mut k),
        vec![down_mods('j', plain()), Effect::KeyUp(ev('j')), Effect::KeyDown(ev('O'))],
        "j with shift: false (the page must get jO, not JO); O as typed"
    );
    // A key typed with Shift, replayed after Shift was let go, keeps it.
    let mut k = shell(r#"web.map("i", "Jk", ":refresh<CR>")"#);
    tap(&mut k, ch('J'), t);
    k.map_tick(t + TIMEOUT);
    let mods = KeyMods {
        shift: true,
        ..KeyMods::default()
    };
    assert_eq!(effects(&mut k), vec![down_mods('J', mods), Effect::KeyUp(ev('J'))]);
}

/// The page's modifier state for a replayed key: the typed Shift/Ctrl/Alt/Super in the serialized
/// masks, Caps Lock and the rest as now.
#[test]
fn inputmap_press_mods_sets_the_typed_modifiers_and_keeps_the_locks() {
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let km = xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap();
    let shift = 1 << km.mod_get_index(xkb::MOD_NAME_SHIFT);
    let ctrl = 1 << km.mod_get_index(xkb::MOD_NAME_CTRL);
    let caps = 1 << km.mod_get_index(xkb::MOD_NAME_CAPS);
    // Now: Shift held, Caps Lock on. The key was typed with Ctrl only.
    let now = crate::keymap::mods_for_masks(&km, shift, 0, caps);
    let typed = KeyMods {
        ctrl: true,
        ..KeyMods::default()
    };
    let m = crate::keymap::press_mods(&km, &now, typed);
    assert!(m.ctrl && !m.shift && m.caps_lock);
    assert_eq!(m.serialized.depressed, ctrl);
    assert_eq!(m.serialized.locked, caps);
    // Typed as now: the same state.
    let m = crate::keymap::press_mods(&km, &now, KeyMods::of(&KeyInput::ch('O')));
    assert_eq!(m, now);
}

// ---------- T193 ----------

#[test]
fn inputmap_t193_esc_resolves_the_pending_keys_then_waits_as_t1() {
    let t = Instant::now();
    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    assert!(!press(&mut k, esc(), ms(t, 10)));
    assert_eq!(effects(&mut k), vec![down_mods('j', plain()), Effect::KeyUp(ev('j'))]);
    assert!(!release(&mut k, esc(), ms(t, 11)));
    assert!(!press(&mut k, esc(), ms(t, 20)), "T2: the second Esc");
    assert!(!release(&mut k, esc(), ms(t, 21)));
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(effects(&mut k).is_empty(), "no Esc effect");
}

#[test]
fn inputmap_t193_esc_runs_a_complete_mapping_first() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "j", ":echo j<CR>"); web.map("i", "jk", ":echo jk<CR>");"#);
    tap(&mut k, ch('j'), t);
    assert!(!press(&mut k, esc(), ms(t, 10)));
    assert_eq!(k.message, "j");
    assert!(effects(&mut k).is_empty());
    // A single Esc: T3, it goes to the page after the wait.
    release(&mut k, esc(), ms(t, 11));
    k.map_tick(ms(t, 10) + TIMEOUT);
    let e = esc().sym.raw() - 8;
    assert_eq!(effects(&mut k), vec![Effect::KeyDown(e), Effect::KeyUp(e)]);
    assert_eq!(k.key_mode, KeyMode::Input);
}

// ---------- T194, T195 ----------

#[test]
fn inputmap_t194_a_function_runs_and_the_mode_stays() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "jk", () => web.cmd("echo hi"))"#);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert_eq!(k.message, "hi");
    assert_eq!(k.key_mode, KeyMode::Input);
    assert!(effects(&mut k).is_empty());
    assert_eq!(tap(&mut k, ch('a'), t), (true, true), "typing goes on in the field");
}

#[test]
fn inputmap_t195_a_line_without_cr_leaves_input_and_ends_in_normal() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "<C-l>", ":go ")"#);
    let cl = ch('l').ctrl();
    assert_eq!(tap(&mut k, cl, t), (false, false));
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(k.line.text, "go https://a.test/");
    assert_eq!(k.line.sel, Some((3, 18)), "T129: the page URL, selected");
    assert!(effects(&mut k).is_empty());
    // Esc on the line: NORMAL, not INPUT.
    assert_eq!(tap(&mut k, esc(), t), (false, false));
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.vim_mode, VimMode::Normal);
}

#[test]
fn inputmap_t195_keys_typed_after_the_mapping_go_into_the_line() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "<C-l>", ":go "); web.map("i", "<C-l>ab", ":refresh<CR>");"#);
    assert!(!press(&mut k, ch('l').ctrl(), t), "waits: it starts <C-l>ab");
    release(&mut k, ch('l').ctrl(), t);
    assert!(!press(&mut k, ch('a'), t));
    release(&mut k, ch('a'), t);
    assert!(!press(&mut k, ch('x'), t), "x: into the line");
    release(&mut k, ch('x'), t);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.vim_mode, VimMode::Command);
    assert!(k.line.text.ends_with("ax"), "{:?}", k.line.text);
    assert!(effects(&mut k).is_empty(), "the page got nothing");
    tap(&mut k, KeyInput::sym(Keysym::Escape), t);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn inputmap_t194_a_command_that_changes_the_mode_does() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "jk", ":new<CR>")"#);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert_eq!(k.key_mode, KeyMode::Normal, ":new's line is NORMAL's");
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(k.line.text, "go https://a.test/");
    // Another buffer shown: its page has no field focused, NORMAL (as T105).
    let mut k = shell(r#"web.map("i", "jk", ":new http://127.0.0.1:1/x<CR>")"#);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.vim_mode, VimMode::Normal);
    // A command that leaves the page and the mode alone keeps INPUT.
    let mut k = shell(r#"web.map("i", "jk", ":go http://127.0.0.1:1/y<CR>")"#);
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert_eq!(k.key_mode, KeyMode::Input);
}

// ---------- T196 ----------

#[test]
fn inputmap_t196_focus_loss_and_mode_changes_drop_the_pending_keys() {
    let t = Instant::now();
    let mut k = shell(JK);
    assert!(!press(&mut k, ch('j'), t));
    k.release_all();
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.map_tick(t + TIMEOUT), None);
    assert!(effects(&mut k).is_empty());
    assert!(!release(&mut k, ch('j'), t), "no release without its press");
    assert!(effects(&mut k).is_empty());

    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    k.set_key_mode(KeyMode::Normal);
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.map_tick(t + TIMEOUT), None);
    assert!(effects(&mut k).is_empty());

    let mut k = shell(JK);
    tap(&mut k, ch('j'), t);
    k.set_key_mode(KeyMode::Input);
    assert_eq!(k.map_wait(t), None);
    assert!(effects(&mut k).is_empty());
}

#[test]
fn inputmap_t196_a_buffer_switch_drops_the_pending_keys() {
    let t = Instant::now();
    let mut k = shell(JK);
    let second = k.buffers.open("about:blank").0;
    tap(&mut k, ch('j'), t);
    k.switch_to(second);
    assert_eq!(k.map_wait(t), None);
    assert!(!effects(&mut k).iter().any(|e| matches!(e, Effect::KeyDownMods(..))));
}

// ---------- paste chord ----------

#[test]
fn inputmap_a_replayed_paste_chord_syncs_the_clipboard_first() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "<C-v>x", ":refresh<CR>")"#);
    let ctrl = KeyInput::sym(Keysym::Control_L);
    assert!(press(&mut k, ctrl, t));
    let cv = ch('v').ctrl();
    assert!(!press(&mut k, cv, t));
    assert!(!release(&mut k, cv, t));
    assert!(release(&mut k, ctrl, t));
    assert!(!press(&mut k, ch('a'), t));
    let mods = KeyMods {
        ctrl: true,
        ..KeyMods::default()
    };
    assert_eq!(
        effects(&mut k),
        vec![
            Effect::SyncClipboard,
            down_mods('v', mods),
            Effect::KeyUp(ev('v')),
            Effect::KeyDown(ev('a'))
        ]
    );
    assert!(!release(&mut k, ch('a'), t));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(ev('a'))]);
    // The mapping itself pastes nothing.
    press(&mut k, ctrl, t);
    tap(&mut k, cv, t);
    release(&mut k, ctrl, t);
    tap(&mut k, ch('x'), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

// ---------- :source ----------

#[test]
fn inputmap_source_clears_the_i_mappings() {
    let c = super::c_source_tests::Config::new("inputmap");
    c.default_init(JK);
    let mut k = c.shell(None);
    k.set_key_mode(KeyMode::Input);
    let t = Instant::now();
    tap(&mut k, ch('j'), t);
    tap(&mut k, ch('k'), t);
    assert!(effects(&mut k).contains(&RELOAD));
    c.default_init("");
    k.set_key_mode(KeyMode::Normal);
    super::c_script_tests::type_line(&mut k, "source");
    assert!(!k.scripts.as_ref().is_some_and(|s| s.has_input_maps()));
    k.set_key_mode(KeyMode::Input);
    effects(&mut k);
    assert_eq!(tap(&mut k, ch('j'), t), (true, true));
    assert_eq!(tap(&mut k, ch('k'), t), (true, true));
    assert!(effects(&mut k).is_empty());
}

#[test]
fn inputmap_esc_esc_still_leaves_input() {
    let t = Instant::now();
    let mut k = shell(JK);
    assert!(!press(&mut k, esc(), t));
    assert!(!release(&mut k, esc(), t));
    assert!(!press(&mut k, esc(), t));
    assert!(!release(&mut k, esc(), t));
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(effects(&mut k).is_empty());
}

#[test]
fn inputmap_ctrl_v_does_not_intercept_ctrl_shift_v_and_paste_forwards() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("i", "<C-v>", ":echo mapped-cv<CR>")"#);

    // Unshifted Ctrl-v triggers the mapping; page gets nothing.
    assert_eq!(tap(&mut k, ch('v').ctrl(), t), (false, false));
    assert_eq!(k.message, "mapped-cv");
    assert!(effects(&mut k).is_empty());

    // Ctrl-Shift-v (both uppercase sym and lowercase sym + shift) must NOT trigger <C-v>
    // and must forward to the page (where input.rs syncs the clipboard via is_paste_chord).
    k.message.clear();
    let csv_upper = ch('V').ctrl();
    assert!(is_paste_chord(&csv_upper));
    assert_eq!(tap(&mut k, csv_upper, t), (true, true));
    assert_eq!(k.message, "");

    let csv_lower = ch('v').ctrl().shift();
    assert!(is_paste_chord(&csv_lower));
    assert_eq!(tap(&mut k, csv_lower, t), (true, true));
    assert_eq!(k.message, "");

    // When a pending key replays right before Ctrl-Shift-v, SyncClipboard precedes its KeyDown.
    let mut k = shell(
        r#"
        web.map("i", "jk", ":refresh<CR>");
        web.map("i", "<C-v>", ":echo mapped-cv<CR>");
        "#,
    );
    tap(&mut k, ch('j'), t);
    assert!(!press(&mut k, csv_upper, ms(t, 10)));
    assert_eq!(
        effects(&mut k),
        vec![
            down_mods('j', plain()),
            Effect::KeyUp(ev('j')),
            Effect::SyncClipboard,
            Effect::KeyDown(csv_upper.sym.raw() - 8),
        ]
    );
    assert_eq!(k.message, "");
    assert!(!release(&mut k, csv_upper, ms(t, 20)));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(csv_upper.sym.raw() - 8)]);
}

#[test]
fn inputmap_ctrl_shift_alt_and_named_keys() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("i", "<C-S-v>", ":echo csv<CR>");
        web.map("i", "<M-v>", ":echo altv<CR>");
        web.map("i", "<S-Insert>", ":echo sins<CR>");
        web.map("i", "<C-Space>", ":echo csp<CR>");
        "#,
    );
    assert_eq!(k.message, "");

    // Ctrl-v is NOT intercepted when only <C-S-v> is mapped.
    assert_eq!(tap(&mut k, ch('v').ctrl(), t), (true, true));
    assert_eq!(k.message, "");

    // Ctrl-Shift-v fires <C-S-v>.
    assert_eq!(tap(&mut k, ch('V').ctrl(), t), (false, false));
    assert_eq!(k.message, "csv");

    // Alt-v fires <M-v>.
    assert_eq!(tap(&mut k, ch('v').alt(), t), (false, false));
    assert_eq!(k.message, "altv");

    // Shift-Insert fires <S-Insert>, while plain Insert forwards.
    assert_eq!(tap(&mut k, KeyInput::sym(Keysym::Insert), t), (true, true));
    assert_eq!(tap(&mut k, KeyInput::sym(Keysym::Insert).shift(), t), (false, false));
    assert_eq!(k.message, "sins");

    // Ctrl-Space fires <C-Space>, while plain Space forwards.
    assert_eq!(tap(&mut k, KeyInput::sym(Keysym::space), t), (true, true));
    assert_eq!(tap(&mut k, KeyInput::sym(Keysym::space).ctrl(), t), (false, false));
    assert_eq!(k.message, "csp");

    // Built-in <C-e> does not intercept Ctrl-Shift-e.
    assert_eq!(tap(&mut k, ch('E').ctrl(), t), (true, true));
    assert!(effects(&mut k).is_empty());
}
