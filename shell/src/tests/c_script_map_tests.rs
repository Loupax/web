//! C-SCRIPT-MAP (SCRIPTING.md "web.map", KEYS.md T118-T124): user mappings in NORMAL, and proof
//! that keys behave exactly as before when no mapping (or no related mapping) exists.

use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use crate::config::{evdev, MAP_TIMEOUT_MS, SCRIPT_BUDGET_MS};
use crate::keys::*;
use crate::protocol::Command;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);
const TIMEOUT: Duration = Duration::from_millis(MAP_TIMEOUT_MS);

fn keys() -> Keys {
    Keys::new(None, String::new(), None)
}

/// A shell with `src` loaded as init.js; the load's log lines are dropped.
pub(super) fn shell(src: &str) -> Keys {
    let mut k = keys();
    k.load_script_source("init.js", src, BUDGET);
    k.url = "https://a.test/".into();
    k.effects.clear();
    k
}

pub(super) fn ms(t: Instant, n: u64) -> Instant {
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

fn tap_str(k: &mut Keys, s: &str, t: Instant) {
    for c in s.chars() {
        tap(k, KeyInput::ch(c), t);
    }
}

/// The effects so far, the log lines left out.
pub(super) fn effects(k: &mut Keys) -> Vec<Effect> {
    std::mem::take(&mut k.effects)
        .into_iter()
        .filter(|e| !matches!(e, Effect::Log(_)))
        .collect()
}

fn open(url: &str) -> Effect {
    Effect::Send(Command::Open { url: url.into() })
}

const RELOAD: Effect = Effect::Send(Command::Reload { hard: false });

// ---------- notation (pure) ----------

#[test]
fn map_keys_notation() {
    let ch = MapKey::plain_char;
    let modch = MapKey::char_with;
    let named = MapKey::named;

    assert_eq!(parse_map_keys("gh"), Ok(vec![ch('g'), ch('h')]));
    assert_eq!(parse_map_keys("G"), Ok(vec![ch('G')]));
    assert_eq!(parse_map_keys("<S-g>"), Ok(vec![ch('G')]));
    assert_eq!(parse_map_keys("<S-G>"), Ok(vec![ch('G')]));
    assert_eq!(parse_map_keys("<C-x>"), Ok(vec![modch('x', true, false, false)]));
    assert_eq!(
        parse_map_keys("<c-X>"),
        Ok(vec![modch('x', true, false, false)]),
        "without S-, a letter under Ctrl is unshifted in any case (Vim/Neovim rule)"
    );
    assert_eq!(parse_map_keys("<C-S-v>"), Ok(vec![modch('v', true, false, true)]));
    assert_eq!(parse_map_keys("<S-C-v>"), Ok(vec![modch('v', true, false, true)]));
    assert_eq!(parse_map_keys("<c-s-v>"), Ok(vec![modch('v', true, false, true)]));
    assert_eq!(parse_map_keys("<C-S-V>"), Ok(vec![modch('v', true, false, true)]));
    assert_eq!(parse_map_keys("<A-v>"), Ok(vec![modch('v', false, true, false)]));
    assert_eq!(parse_map_keys("<M-v>"), Ok(vec![modch('v', false, true, false)]));
    assert_eq!(parse_map_keys("<A-S-v>"), Ok(vec![modch('v', false, true, true)]));
    assert_eq!(parse_map_keys("<S-M-V>"), Ok(vec![modch('v', false, true, true)]));
    assert_eq!(parse_map_keys("<C-A-S-v>"), Ok(vec![modch('v', true, true, true)]));
    assert_eq!(parse_map_keys("<S-M-C-v>"), Ok(vec![modch('v', true, true, true)]));
    assert_eq!(parse_map_keys("<C-^>a"), Ok(vec![modch('^', true, false, false), ch('a')]));
    assert_eq!(parse_map_keys("<C-->"), Ok(vec![modch('-', true, false, false)]));
    assert_eq!(parse_map_keys("<lt>a<LT>"), Ok(vec![ch('<'), ch('a'), ch('<')]));
    assert_eq!(parse_map_keys("<C-lt>"), Ok(vec![modch('<', true, false, false)]));
    assert_eq!(parse_map_keys("<A-lt>"), Ok(vec![modch('<', false, true, false)]));
    assert_eq!(parse_map_keys(">"), Ok(vec![ch('>')]));

    // Named keys and modifiers.
    assert_eq!(parse_map_keys("<Space>"), Ok(vec![named(NamedKey::Space, false, false, false)]));
    assert_eq!(parse_map_keys(" "), Ok(vec![named(NamedKey::Space, false, false, false)]));
    assert_eq!(parse_map_keys("<C-Space>"), Ok(vec![named(NamedKey::Space, true, false, false)]));
    assert_eq!(parse_map_keys("<S-Space>"), Ok(vec![named(NamedKey::Space, false, false, true)]));
    assert_eq!(parse_map_keys("<A-Space>"), Ok(vec![named(NamedKey::Space, false, true, false)]));
    assert_eq!(parse_map_keys("<Insert>"), Ok(vec![named(NamedKey::Insert, false, false, false)]));
    assert_eq!(parse_map_keys("<S-Insert>"), Ok(vec![named(NamedKey::Insert, false, false, true)]));
    assert_eq!(parse_map_keys("<Tab>"), Ok(vec![named(NamedKey::Tab, false, false, false)]));
    assert_eq!(parse_map_keys("<S-Tab>"), Ok(vec![named(NamedKey::Tab, false, false, true)]));
    assert_eq!(parse_map_keys("<BS>"), Ok(vec![named(NamedKey::BS, false, false, false)]));
    assert_eq!(parse_map_keys("<BackSpace>"), Ok(vec![named(NamedKey::BS, false, false, false)]));
    assert_eq!(parse_map_keys("<Del>"), Ok(vec![named(NamedKey::Del, false, false, false)]));
    assert_eq!(parse_map_keys("<Delete>"), Ok(vec![named(NamedKey::Del, false, false, false)]));
    assert_eq!(parse_map_keys("<CR>"), Ok(vec![named(NamedKey::CR, false, false, false)]));
    assert_eq!(parse_map_keys("<Enter>"), Ok(vec![named(NamedKey::CR, false, false, false)]));
    assert_eq!(parse_map_keys("<Return>"), Ok(vec![named(NamedKey::CR, false, false, false)]));
    assert_eq!(parse_map_keys("<Up>"), Ok(vec![named(NamedKey::Up, false, false, false)]));
    assert_eq!(parse_map_keys("<C-Down>"), Ok(vec![named(NamedKey::Down, true, false, false)]));
    assert_eq!(parse_map_keys("<A-Left>"), Ok(vec![named(NamedKey::Left, false, true, false)]));
    assert_eq!(parse_map_keys("<S-Right>"), Ok(vec![named(NamedKey::Right, false, false, true)]));
    assert_eq!(parse_map_keys("<Home>"), Ok(vec![named(NamedKey::Home, false, false, false)]));
    assert_eq!(parse_map_keys("<End>"), Ok(vec![named(NamedKey::End, false, false, false)]));
    assert_eq!(parse_map_keys("<PageUp>"), Ok(vec![named(NamedKey::PageUp, false, false, false)]));
    assert_eq!(
        parse_map_keys("<PageDown>"),
        Ok(vec![named(NamedKey::PageDown, false, false, false)])
    );
    assert_eq!(parse_map_keys("<F1>"), Ok(vec![named(NamedKey::F(1), false, false, false)]));
    assert_eq!(parse_map_keys("<C-S-F12>"), Ok(vec![named(NamedKey::F(12), true, false, true)]));

    // Canonical notation (modifier order C-, A-, S-; M- -> A-).
    assert_eq!(parse_map_keys("<S-C-v>").unwrap()[0].notation(), "<C-S-v>");
    assert_eq!(parse_map_keys("<M-v>").unwrap()[0].notation(), "<A-v>");
    assert_eq!(parse_map_keys("<S-M-C-V>").unwrap()[0].notation(), "<C-A-S-v>");
    assert_eq!(parse_map_keys("<S-Insert>").unwrap()[0].notation(), "<S-Insert>");
    assert_eq!(parse_map_keys("<C-Space>").unwrap()[0].notation(), "<C-Space>");
    assert_eq!(parse_map_keys("<S-Space>").unwrap()[0].notation(), "<S-Space>");
    assert_eq!(parse_map_keys("<C-lt>").unwrap()[0].notation(), "<C-lt>");
    assert_eq!(parse_map_keys("<lt>").unwrap()[0].notation(), "<lt>");
    assert_eq!(parse_map_keys(" ").unwrap()[0].notation(), "<Space>");
    assert_eq!(parse_map_keys("<Enter>").unwrap()[0].notation(), "<CR>");

    for bad in [
        "",
        "<",
        "a<b",
        "<a<b>",
        "<>",
        "<a>",
        "<Esc>",
        "<Escape>",
        "<esc>",
        "<C-Esc>",
        "<S-Esc>",
        "<A-Esc>",
        "<C-S-Escape>",
        "<C-Leader>",
        "<C-C-v>",
        "<c-C-v>",
        "<A-M-v>",
        "<M-A-v>",
        "<M-M-v>",
        "<S-S-Insert>",
        "<C-S-^>",
        "<S-1>",
        "<S-lt>",
        "<C-xy>",
        "<C->",
        "<C-S->",
        "<D-v>",
        "<Super-v>",
        "<F0>",
        "<F01>",
        "<F13>",
        "\n",
    ] {
        assert!(parse_map_keys(bad).is_err(), "{bad:?} is refused");
    }

    // A press as a mapping key: Shift on Ctrl/Alt letters is distinguished; non-letters ignore Shift;
    // Escape, modifier-only keys, and Super/Logo return None.
    assert_eq!(MapKey::from_input(&KeyInput::ch('x').ctrl()), Some(modch('x', true, false, false)));
    assert_eq!(MapKey::from_input(&KeyInput::ch('X').ctrl()), Some(modch('x', true, false, true)));
    assert_eq!(
        MapKey::from_input(&KeyInput::ch('x').ctrl().shift()),
        Some(modch('x', true, false, true))
    );
    assert_eq!(MapKey::from_input(&KeyInput::ch('G')), Some(ch('G')));
    assert_eq!(MapKey::from_input(&KeyInput::ch('x').alt()), Some(modch('x', false, true, false)));
    assert_eq!(MapKey::from_input(&KeyInput::ch('X').alt()), Some(modch('x', false, true, true)));
    // Ctrl-^ matches regardless of whether the layout needed Shift to type '^'.
    let caret_shifted = KeyInput::ch('^').ctrl();
    assert!(caret_shifted.shift);
    let caret_unshifted = KeyInput {
        shift: false,
        ..caret_shifted
    };
    assert_eq!(MapKey::from_input(&caret_shifted), Some(modch('^', true, false, false)));
    assert_eq!(MapKey::from_input(&caret_unshifted), Some(modch('^', true, false, false)));
    // Named keys and keypad normalization.
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::Return)),
        Some(named(NamedKey::CR, false, false, false))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::KP_Enter)),
        Some(named(NamedKey::CR, false, false, false))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::Insert).shift()),
        Some(named(NamedKey::Insert, false, false, true))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::KP_Insert).shift()),
        Some(named(NamedKey::Insert, false, false, true))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::ISO_Left_Tab)),
        Some(named(NamedKey::Tab, false, false, true))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::space).ctrl()),
        Some(named(NamedKey::Space, true, false, false))
    );
    assert_eq!(
        MapKey::from_input(&KeyInput::sym(Keysym::space).shift()),
        Some(named(NamedKey::Space, false, false, true))
    );
    // Unmappable: Escape (any modifiers), modifiers alone, Super/Logo.
    assert_eq!(MapKey::from_input(&KeyInput::sym(Keysym::Escape)), None);
    assert_eq!(MapKey::from_input(&KeyInput::sym(Keysym::Escape).ctrl()), None);
    assert_eq!(MapKey::from_input(&KeyInput::sym(Keysym::Escape).shift()), None);
    assert_eq!(MapKey::from_input(&KeyInput::sym(Keysym::Shift_L)), None);
    assert_eq!(MapKey::from_input(&KeyInput::sym(Keysym::Control_L)), None);
    let mut logo_x = KeyInput::ch('x');
    logo_x.logo = true;
    assert_eq!(MapKey::from_input(&logo_x), None);
}

#[test]
fn map_rhs_cr_rule() {
    let line = |t: &str, run| Ok(MapLine { text: t.into(), run });
    assert_eq!(parse_map_rhs(":go https://example.com<CR>"), line("go https://example.com", true));
    assert_eq!(parse_map_rhs(":refresh<cr>"), line("refresh", true));
    assert_eq!(parse_map_rhs(":refresh<Enter>"), line("refresh", true));
    assert_eq!(parse_map_rhs(":refresh<RETURN>"), line("refresh", true));
    assert_eq!(parse_map_rhs(":go "), line("go ", false));
    assert_eq!(parse_map_rhs(":"), line("", false));
    assert_eq!(parse_map_rhs(":let @+ = <lt>x><CR>"), line("let @+ = <x>", true));
    for bad in [
        "go x<CR>",     // no ':'
        ":a<CR>:b<CR>", // <CR> before the end
        ":a<CR> ",      // <CR> not at the very end
        ":a<Esc>",      // no other keys
        ":a<C-u>",
        ":a<b", // lone '<'
        ":<Tab>",
    ] {
        assert!(parse_map_rhs(bad).is_err(), "{bad:?} is refused");
    }
}

#[test]
fn map_matcher_steps() {
    let ks = |s: &str| parse_map_keys(s).unwrap();
    let maps = [ks("a"), ks("abc"), ks("xy")];
    let it = || maps.iter().map(|m| (m.as_slice(), Timeout::Ms(250)));
    let typed = |s: &str| ks(s).into_iter().map(Some).collect::<Vec<_>>();
    assert_eq!(resolve_mapping(&typed("x"), it(), true), MapStep::Wait(Timeout::Ms(250)));
    assert_eq!(resolve_mapping(&typed("xy"), it(), true), MapStep::Fire { index: 2, len: 2 });
    assert_eq!(resolve_mapping(&typed("xz"), it(), true), MapStep::Replay);
    assert_eq!(resolve_mapping(&typed("x"), it(), false), MapStep::Replay, "timeout: no full match");
    assert_eq!(
        resolve_mapping(&typed("a"), it(), true),
        MapStep::Wait(Timeout::Ms(250)),
        "a is also the start of abc"
    );
    assert_eq!(resolve_mapping(&typed("a"), it(), false), MapStep::Fire { index: 0, len: 1 });
    assert_eq!(resolve_mapping(&typed("abx"), it(), true), MapStep::Fire { index: 0, len: 1 });
    assert_eq!(resolve_mapping(&typed("abc"), it(), true), MapStep::Fire { index: 1, len: 3 });
    assert_eq!(resolve_mapping(&[Some(ks("x")[0]), None], it(), true), MapStep::Replay);
    assert_eq!(resolve_mapping(&typed("q"), it(), true), MapStep::Replay);
}

// ---------- the TODO's list ----------

#[test]
fn map_a_prefix_waits_then_the_mapping_runs() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "gh", ":go http://127.0.0.1:1/h<CR>")"#);
    assert_eq!(tap(&mut k, KeyInput::ch('g'), t), (false, false));
    assert!(effects(&mut k).is_empty(), "g waits");
    assert_eq!(k.map_wait(t), Some(TIMEOUT));
    assert_eq!(tap(&mut k, KeyInput::ch('h'), ms(t, 200)), (false, false));
    assert_eq!(effects(&mut k), vec![open("http://127.0.0.1:1/h")]);
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.vim_mode, VimMode::Normal);
}

#[test]
fn map_timeout_replays_the_pending_keys_as_without_the_mapping() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "jk", ":refresh<CR>")"#);
    // j tapped and released while it waits: on the timeout it scrolls (down and up at once).
    tap(&mut k, KeyInput::ch('j'), t);
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.map_tick(ms(t, MAP_TIMEOUT_MS - 1)), Some(Duration::from_millis(1)), "not yet");
    assert!(effects(&mut k).is_empty());
    assert_eq!(k.map_tick(t + TIMEOUT), None);
    assert_eq!(
        effects(&mut k),
        vec![Effect::KeyDown(evdev::KEY_DOWN), Effect::KeyUp(evdev::KEY_DOWN)]
    );
    // j still held at the timeout: the scroll key is held until j is released.
    let j = KeyInput::ch('j');
    press(&mut k, j, t);
    k.map_tick(t + TIMEOUT);
    assert_eq!(effects(&mut k), vec![Effect::KeyDown(evdev::KEY_DOWN)]);
    release(&mut k, j, ms(t, 1500));
    assert_eq!(effects(&mut k), vec![Effect::KeyUp(evdev::KEY_DOWN)]);
    // A key that matches nothing replays j at once, then is handled itself.
    tap(&mut k, KeyInput::ch('j'), t);
    tap(&mut k, KeyInput::ch('h'), ms(t, 10));
    assert_eq!(
        effects(&mut k),
        vec![
            Effect::KeyDown(evdev::KEY_DOWN),
            Effect::KeyUp(evdev::KEY_DOWN),
            Effect::Send(Command::Back)
        ]
    );
    // A key pressed after the deadline but before the timer fired: the timeout comes first.
    tap(&mut k, KeyInput::ch('j'), t);
    tap(&mut k, KeyInput::ch('k'), t + TIMEOUT);
    assert_eq!(
        effects(&mut k),
        vec![
            Effect::KeyDown(evdev::KEY_DOWN),
            Effect::KeyUp(evdev::KEY_DOWN),
            Effect::KeyDown(evdev::KEY_UP),
            Effect::KeyUp(evdev::KEY_UP)
        ]
    );
    // jk in time runs the mapping, no scrolling.
    tap(&mut k, KeyInput::ch('j'), t);
    tap(&mut k, KeyInput::ch('k'), ms(t, MAP_TIMEOUT_MS - 1));
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

#[test]
fn map_overrides_j() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "j", ":refresh<CR>")"#);
    assert_eq!(tap(&mut k, KeyInput::ch('j'), t), (false, false));
    assert_eq!(effects(&mut k), vec![RELOAD], "no scroll, no wait");
    assert_eq!(k.map_wait(t), None);
    // k is still k.
    tap(&mut k, KeyInput::ch('k'), t);
    assert_eq!(effects(&mut k), vec![Effect::KeyDown(evdev::KEY_UP), Effect::KeyUp(evdev::KEY_UP)]);
}

#[test]
fn map_overrides_gg_and_leaves_gi_and_a_lone_g_alone() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "gg", ":refresh<CR>")"#);
    tap_str(&mut k, "gg", t);
    assert_eq!(effects(&mut k), vec![RELOAD], "no scroll to the top");
    // `gi` still focuses a field (the built-in sequence gets its second key).
    tap_str(&mut k, "gi", t);
    assert_eq!(
        effects(&mut k),
        vec![Effect::Send(Command::FocusField {
            which: crate::protocol::FieldWhich::Last
        })]
    );
    // g, then the timeout, then g: the first g arms the built-in sequence, the second completes it
    // unmapped (as vim reads a command's second key with mappings off).
    tap(&mut k, KeyInput::ch('g'), t);
    k.map_tick(t + TIMEOUT);
    tap(&mut k, KeyInput::ch('g'), t + TIMEOUT);
    assert_eq!(
        effects(&mut k),
        vec![Effect::KeyDown(evdev::KEY_HOME), Effect::KeyUp(evdev::KEY_HOME)]
    );
}

#[test]
fn map_ctrl_caret_to_buffer_alternate() {
    // No built-in Ctrl-^ (#770): the mapping is the only way.
    for lhs in ["<C-^>", "<C-6>"] {
        let t = Instant::now();
        let mut k = shell(&format!(r#"web.map("n", "{lhs}", ":bufferAlternate<CR>");"#));
        k.buffers.tab_created(1, None);
        k.open_buffer("https://b.test/");
        k.buffers.tab_created(2, Some(1));
        k.effects.clear();
        let key = if lhs == "<C-^>" {
            KeyInput::ch('^').ctrl()
        } else {
            KeyInput::ch('6').ctrl()
        };
        tap(&mut k, key, t);
        assert_eq!(k.buffers.current, 1, "{lhs}");
        assert_eq!(effects(&mut k), vec![Effect::Send(Command::ShowTab { tab: 1 })], "{lhs}");
        tap(&mut k, key, t);
        assert_eq!(k.buffers.current, 2, "{lhs}");
    }
}

#[test]
fn map_cr_runs_the_line() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.command("Hi", (a) => web.cmd("go http://127.0.0.1:1/" + a.join("-")));
        web.map("n", "Q", ":Hi a b<CR>");
        web.map("n", "<C-x>", ":refresh<Enter>");
        web.map("n", "<lt>", ":refresh<return>");
        "#,
    );
    assert_eq!(k.message, "");
    tap(&mut k, KeyInput::ch('Q'), t);
    assert_eq!(effects(&mut k), vec![open("http://127.0.0.1:1/a-b")]);
    assert_eq!(k.vim_mode, VimMode::Normal);
    tap(&mut k, KeyInput::ch('x').ctrl(), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
    tap(&mut k, KeyInput::ch('<'), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
    // x without Ctrl is not <C-x>.
    tap(&mut k, KeyInput::ch('x'), t);
    assert!(effects(&mut k).is_empty());
}

#[test]
fn map_without_cr_opens_the_line_with_the_text() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "ge", ":go ")"#);
    tap_str(&mut k, "ge", t);
    assert!(effects(&mut k).is_empty(), "nothing runs");
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(k.line.text, "go https://a.test/");
    assert_eq!(k.line.sel, Some((3, 18)), "C-EDITURL: the page URL, selected");
    assert_eq!(k.line.cursor, 18, "cursor at the end");
    // The user finishes the line.
    for c in "http://127.0.0.1:1/x".chars() {
        tap(&mut k, KeyInput::ch(c), t);
    }
    tap(&mut k, KeyInput::sym(Keysym::Delete), t);
    tap(&mut k, KeyInput::sym(Keysym::Return), t);
    assert_eq!(effects(&mut k), vec![open("http://127.0.0.1:1/x")]);
}

#[test]
fn map_keys_after_an_opening_mapping_go_into_the_line() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("n", "a", ":go ");
        web.map("n", "abc", ":refresh<CR>");
        "#,
    );
    tap(&mut k, KeyInput::ch('a'), t);
    assert_eq!(k.vim_mode, VimMode::Normal, "a waits: it starts abc");
    tap(&mut k, KeyInput::ch('b'), t);
    tap(&mut k, KeyInput::ch('q'), t);
    // `abq`: `a` runs (the longest mapping it matches), then b and q are typed into its line.
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(k.line.text, "go bq");
}

#[test]
fn map_bad_rhs_or_keys_is_refused_at_map_time() {
    let t = Instant::now();
    for (src, msg) in [
        (r#"web.map("n", "j", ":a<CR>:b<CR>")"#, "<CR> only at the end"),
        (r#"web.map("n", "j", ":a<Esc>")"#, "<Esc>"),
        (r#"web.map("n", "j", "refresh<CR>")"#, "does not start with ':'"),
        (r#"web.map("n", "j", 5)"#, "rhs must be"),
        (r#"web.map("n", "<Nope>", ":refresh<CR>")"#, "unknown key <Nope>"),
        (r#"web.map("n", "<Esc>", ":refresh<CR>")"#, "cannot be mapped"),
        (r#"web.map("n", "<C-Esc>", ":refresh<CR>")"#, "cannot be mapped"),
        (r#"web.map("n", "<C-C-j>", ":refresh<CR>")"#, "duplicate modifier"),
        (r#"web.map("n", "<A-M-j>", ":refresh<CR>")"#, "duplicate modifier"),
        (r#"web.map("n", "", ":refresh<CR>")"#, "no keys"),
        (r#"web.map("x", "j", ":refresh<CR>")"#, "unknown mode"),
    ] {
        let mut k = shell(&format!("\n{src}\n"));
        assert!(k.message.starts_with("init.js:2: web.map: "), "{src}: {}", k.message);
        assert!(k.message.contains(msg), "{src}: {}", k.message);
        // No mapping was made: j scrolls.
        tap(&mut k, KeyInput::ch('j'), t);
        assert_eq!(
            effects(&mut k),
            vec![Effect::KeyDown(evdev::KEY_DOWN), Effect::KeyUp(evdev::KEY_DOWN)],
            "{src}"
        );
    }
}

// ---------- more behaviour ----------

#[test]
fn map_same_keys_again_replaces() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("n", "Q", ":go http://127.0.0.1:1/one<CR>");
        web.map("n", "Q", ":go http://127.0.0.1:1/two<CR>");
        "#,
    );
    tap(&mut k, KeyInput::ch('Q'), t);
    assert_eq!(effects(&mut k), vec![open("http://127.0.0.1:1/two")]);
}

#[test]
fn map_function_rhs_is_a_call_under_the_budget() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        let n = 0;
        web.map("n", "Q", () => { n++; web.cmd("go http://127.0.0.1:1/" + n); web.cmd("refresh"); });
        web.map("n", "W", () => { throw new Error("boom"); });
        web.map("n", "L", () => { for (;;) {} });
        "#,
    );
    tap(&mut k, KeyInput::ch('Q'), t);
    tap(&mut k, KeyInput::ch('Q'), t);
    assert_eq!(
        effects(&mut k),
        vec![open("http://127.0.0.1:1/1"), RELOAD, open("http://127.0.0.1:1/2"), RELOAD]
    );
    tap(&mut k, KeyInput::ch('W'), t);
    assert_eq!(k.message, "init.js:4: boom");
    let start = Instant::now();
    tap(&mut k, KeyInput::ch('L'), t);
    assert!(k.message.contains("interrupted: ran longer than SCRIPT_BUDGET_MS"), "{}", k.message);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(k.vim_mode, VimMode::Normal);
}

#[test]
fn map_shift_between_the_keys_does_not_break_a_sequence() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "gT", ":refresh<CR>")"#);
    tap(&mut k, KeyInput::ch('g'), t);
    let shift = KeyInput::sym(Keysym::Shift_L);
    press(&mut k, shift, t);
    tap(&mut k, KeyInput::ch('T'), t);
    release(&mut k, shift, t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
}

#[test]
fn map_colon_can_hide_the_command_line_as_in_vim() {
    // No guard (vim allows it; KEYS.md T118's note). Esc cannot be mapped.
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", ":", ":refresh<CR>")"#);
    tap(&mut k, KeyInput::ch(':'), t);
    assert_eq!(effects(&mut k), vec![RELOAD]);
    assert_eq!(k.vim_mode, VimMode::Normal);
    // A mapping to ':' with no text gives the line back.
    let mut k = shell(r#"web.map("n", ";", ":")"#);
    tap(&mut k, KeyInput::ch(';'), t);
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(k.line.text, "");
}

#[test]
fn map_pending_keys_are_dropped_by_a_mode_change_and_focus_loss() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "jk", ":refresh<CR>")"#);
    tap(&mut k, KeyInput::ch('j'), t);
    k.set_key_mode(KeyMode::Input);
    assert_eq!(k.map_wait(t), None);
    assert_eq!(k.map_tick(t + TIMEOUT), None);
    assert!(effects(&mut k).is_empty());
    k.set_key_mode(KeyMode::Normal);
    tap(&mut k, KeyInput::ch('j'), t);
    k.release_all();
    assert_eq!(k.map_wait(t), None);
    assert!(effects(&mut k).is_empty());
}

#[test]
fn map_only_in_normal_not_in_lines_or_input() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "Q", ":refresh<CR>")"#);
    tap(&mut k, KeyInput::ch(':'), t);
    tap(&mut k, KeyInput::ch('Q'), t);
    assert_eq!(k.line.text, "Q");
    assert!(effects(&mut k).is_empty());
    let mut k = shell(r#"web.map("n", "Q", ":refresh<CR>")"#);
    k.set_key_mode(KeyMode::Input);
    assert_eq!(tap(&mut k, KeyInput::ch('Q'), t), (true, true), "INPUT: the page's");
    assert!(effects(&mut k).is_empty());
}

// ---------- no regression: the built-in keys with and without mappings ----------

/// Mappings that the test streams below never complete. `gZ` and `@Q` share their first key with a
/// built-in sequence, so a `g` or `@` waits for the mapping and is replayed (a key that does
/// something on its own, `j` say, would be delayed by such a mapping by design: covered above).
/// C-YANK: `y` does something on its own now (it yanks), so `yQ` became `@Q`; a `y` mapping
/// delaying `y` is covered in c_yank_tests.rs.
const UNRELATED: &str = r#"
    web.map("n", "gZ", ":refresh<CR>");
    web.map("n", "@Q", ":refresh<CR>");
    web.map("n", "Q", ":refresh<CR>");
    web.map("n", "<C-x>", ":refresh<CR>");
    web.map("n", "zz", ":go ");
"#;

/// What one key event did: the page got it, the effects, and the state after.
#[derive(Debug, PartialEq)]
struct Outcome {
    forward: bool,
    effects: Vec<Effect>,
    key_mode: KeyMode,
    vim_mode: VimMode,
    message: String,
    line: String,
}

/// Feeds `events` (key, pressed, ms) to `k`, firing the mapping timer when the compositor would
/// (its effects are added to the next event's, as they come before it).
fn run(k: &mut Keys, events: &[(KeyInput, bool, u64)], t0: Instant) -> (Vec<Outcome>, usize) {
    let mut out = Vec::new();
    let mut waits = 0;
    let mut carried = Vec::new();
    for (key, pressed, at) in events {
        let now = ms(t0, *at);
        if let Some(w) = k.map_wait(now) {
            if w.is_zero() {
                k.map_tick(now);
                carried.extend(effects(k));
            }
        }
        let forward = k.key(key.sym.raw(), *pressed, key, now);
        let mut e = std::mem::take(&mut carried);
        e.extend(effects(k));
        out.push(Outcome {
            forward,
            effects: e,
            key_mode: k.key_mode,
            vim_mode: k.vim_mode,
            message: k.message.clone(),
            line: k.line.text.clone(),
        });
        waits += usize::from(k.map_wait(now).is_some());
    }
    (out, waits)
}

/// Returns how often the mapped shell was waiting for a mapping after an event.
fn same_with_and_without_mappings(events: &[(KeyInput, bool, u64)]) -> usize {
    let t0 = Instant::now();
    let mut k = keys();
    k.url = "https://a.test/".into();
    let (plain, _) = run(&mut k, events, t0);
    let (no_maps, _) = run(&mut shell(r#"web.command("Hi", () => {});"#), events, t0);
    let (mapped, waits) = run(&mut shell(UNRELATED), events, t0);
    for (i, ((p, n), m)) in plain.iter().zip(&no_maps).zip(&mapped).enumerate() {
        assert_eq!(p, n, "event {i} {:?}: a script without mappings changed it", events[i]);
        assert_eq!(p, m, "event {i} {:?}: unrelated mappings changed it", events[i]);
    }
    waits
}

fn taps(s: &str, start: u64, gap: u64) -> Vec<(KeyInput, bool, u64)> {
    let mut v = Vec::new();
    for (i, c) in s.chars().enumerate() {
        let k = KeyInput::ch(c);
        let at = start + i as u64 * gap;
        v.push((k, true, at));
        v.push((k, false, at + 1));
    }
    v
}

#[test]
fn map_no_regression_gg_gi_yy_g_other() {
    for gap in [5, 100, 400, MAP_TIMEOUT_MS + 1, 3000] {
        for s in ["gg", "gi", "yy", "gj", "gxg", "gyy", "ygg", "g:", "g/", "jjk", "hl", "G", "nN"] {
            same_with_and_without_mappings(&taps(s, 0, gap));
        }
    }
}

#[test]
fn map_no_regression_held_scroll_key_and_ctrl_caret() {
    let j = KeyInput::ch('j');
    // j held (OS repeats), then released; then Ctrl-^ and Ctrl-6, Ctrl-d / Ctrl-u.
    let mut ev = vec![(j, true, 0), (j, true, 600), (j, true, 650), (j, false, 2000)];
    for (i, k) in [
        KeyInput::ch('^').ctrl(),
        KeyInput::ch('6').ctrl(),
        KeyInput::ch('d').ctrl(),
        KeyInput::ch('u').ctrl(),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 3000 + 10 * i as u64;
        ev.push((k, true, at));
        ev.push((k, false, at + 1));
    }
    same_with_and_without_mappings(&ev);
    // j pressed, held past the timeout with no repeat, then released.
    same_with_and_without_mappings(&[(j, true, 0), (j, false, 2500)]);
}

#[test]
fn map_no_regression_esc_esc_and_input_mode() {
    let esc = KeyInput::sym(Keysym::Escape);
    let mut ev = taps("i", 0, 10);
    // In INPUT: Esc Esc within the mapping timeout, a slow pair, mapped keys go to the page.
    ev.extend([(esc, true, 100), (esc, false, 101)]);
    ev.extend(taps("Qg", 200, 10));
    ev.extend([(esc, true, 300), (esc, false, 301), (esc, true, 500), (esc, false, 501)]);
    ev.extend(taps("i", 600, 10));
    ev.extend([(esc, true, 700), (esc, false, 701), (esc, true, 1100), (esc, false, 1101)]);
    ev.extend([(esc, true, 1150), (esc, false, 1151)]);
    // Back in NORMAL: g then Esc (clears the search, not gg), Enter goes to the page, `:` and `/`.
    ev.extend(taps("g", 1300, 10));
    ev.extend([(esc, true, 1400), (esc, false, 1401)]);
    let ret = KeyInput::sym(Keysym::Return);
    ev.extend(taps("g", 1500, 10));
    ev.extend([(ret, true, 1600), (ret, false, 1601)]);
    ev.extend(taps(":hl", 1700, 10));
    ev.extend([(esc, true, 1800), (esc, false, 1801)]);
    ev.extend(taps("/gg", 1900, 10));
    ev.extend([(esc, true, 2000), (esc, false, 2001)]);
    same_with_and_without_mappings(&ev);
}

#[test]
fn map_no_regression_a_pseudo_random_stream() {
    // Keys the mappings above share a start with or that the built-ins use; never `Z`, `Q`, `z`,
    // Ctrl-x, so no mapping completes. `:` and `/` open a line, Esc and Enter leave it; now and
    // then `i`, a key for the page and Esc Esc (so the stream stays mostly in NORMAL).
    let alphabet: Vec<KeyInput> = vec![
        KeyInput::ch('g'),
        KeyInput::ch('g'),
        KeyInput::ch('y'),
        KeyInput::ch('j'),
        KeyInput::ch('j'),
        KeyInput::ch('k'),
        KeyInput::ch('h'),
        KeyInput::ch('G'),
        KeyInput::ch(':'),
        KeyInput::ch('/'),
        KeyInput::ch('x'),
        KeyInput::ch('^').ctrl(),
        KeyInput::sym(Keysym::Escape),
        KeyInput::sym(Keysym::Escape),
        KeyInput::sym(Keysym::Return),
        KeyInput::sym(Keysym::Shift_L),
        KeyInput::sym(Keysym::Down),
    ];
    let mut waited = 0;
    for seed in 1..=40u64 {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut rnd = |n: u64| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) % n
        };
        let mut ev = Vec::new();
        let mut at = 0;
        let mut down: Vec<KeyInput> = Vec::new();
        for _ in 0..200 {
            at += [0, 5, 50, 290, 310, 700, 1001, 2000][rnd(8) as usize];
            if !down.is_empty() && rnd(3) == 0 {
                let k = down.remove(rnd(down.len() as u64) as usize);
                ev.push((k, false, at));
                continue;
            }
            if rnd(25) == 0 {
                let esc = KeyInput::sym(Keysym::Escape);
                for (i, k) in [KeyInput::ch('i'), KeyInput::ch('j'), esc, esc].into_iter().enumerate() {
                    ev.push((k, true, at + 10 * i as u64));
                    ev.push((k, false, at + 10 * i as u64 + 1));
                }
                at += 50;
                continue;
            }
            let k = alphabet[rnd(alphabet.len() as u64) as usize];
            ev.push((k, true, at)); // a press of a held key is an OS repeat
            if down.contains(&k) {
                continue;
            }
            // Mostly typed (released at once), now and then held across the next events.
            if rnd(4) == 0 {
                down.push(k);
            } else {
                at += 1;
                ev.push((k, false, at));
            }
        }
        for k in down {
            ev.push((k, false, at + 1));
        }
        waited += same_with_and_without_mappings(&ev);
    }
    assert!(waited > 200, "the streams made the mapped shell wait {waited} times");
}

/// C-MAPTIMEOUT-EACH: `Wait` carries the longest timeout of the mappings the keys are a proper prefix of.
#[test]
fn map_matcher_wait_is_the_longest_timeout() {
    let ks = |s: &str| parse_map_keys(s).unwrap();
    let typed = |s: &str| ks(s).into_iter().map(Some).collect::<Vec<_>>();
    let maps = [
        (ks("jk"), Timeout::Ms(100)),
        (ks("jj"), Timeout::Ms(600)),
        (ks("'a"), Timeout::Infinite),
        (ks("'b"), Timeout::Ms(250)),
        (ks("jkl"), Timeout::Ms(50)),
    ];
    let it = || maps.iter().map(|(m, t)| (m.as_slice(), *t));
    assert_eq!(resolve_mapping(&typed("j"), it(), true), MapStep::Wait(Timeout::Ms(600)));
    assert_eq!(resolve_mapping(&typed("'"), it(), true), MapStep::Wait(Timeout::Infinite));
    // `jk` is complete but also a prefix of `jkl`: only the longer mapping's timeout counts.
    assert_eq!(resolve_mapping(&typed("jk"), it(), true), MapStep::Wait(Timeout::Ms(50)));
    // The timeout of a mapping the keys complete does not matter.
    assert_eq!(resolve_mapping(&typed("'a"), it(), true), MapStep::Fire { index: 2, len: 2 });
    assert_eq!(resolve_mapping(&typed("'"), it(), false), MapStep::Replay);
    assert!(Timeout::Ms(10_000) < Timeout::Infinite);
}

#[test]
fn map_distinguishes_ctrl_shift_from_ctrl_in_normal() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("n", "<C-v>", ":echo ctrl-v<CR>");
        web.map("n", "<S-C-v>", ":echo ctrl-shift-v<CR>");
        "#,
    );
    assert_eq!(k.message, "");

    // Unshifted Ctrl-v hits <C-v> only.
    tap(&mut k, KeyInput::ch('v').ctrl(), t);
    assert_eq!(k.message, "ctrl-v");

    // Ctrl-Shift-v (uppercase sym with shift, as XKB delivers) hits <C-S-v> only.
    k.message.clear();
    tap(&mut k, KeyInput::ch('V').ctrl(), t);
    assert_eq!(k.message, "ctrl-shift-v");

    // Ctrl-Shift-v (lowercase sym with shift=true) also hits <C-S-v>.
    k.message.clear();
    tap(&mut k, KeyInput::ch('v').ctrl().shift(), t);
    assert_eq!(k.message, "ctrl-shift-v");

    // With only <C-v> mapped, Ctrl-Shift-v must NOT trigger <C-v>.
    let mut k = shell(r#"web.map("n", "<C-v>", ":echo ctrl-v<CR>");"#);
    tap(&mut k, KeyInput::ch('V').ctrl(), t);
    assert_eq!(k.message, "");
    tap(&mut k, KeyInput::ch('v').ctrl().shift(), t);
    assert_eq!(k.message, "");
}

#[test]
fn map_alt_meta_named_keys_and_pending_notation() {
    let t = Instant::now();
    let mut k = shell(
        r#"
        web.map("n", "<A-v>", ":echo alt-v<CR>");
        web.map("n", "<M-S-v>", ":echo alt-shift-v<CR>");
        web.map("n", "<S-Insert>", ":echo s-ins<CR>");
        web.map("n", "<C-Space>", ":echo c-sp<CR>");
        web.map("n", "<S-Space>", ":echo s-sp<CR>");
        web.map("n", "<Space>", ":echo sp<CR>");
        web.map("n", "<S-Tab>", ":echo s-tab<CR>");
        web.map("n", "<F5>", ":echo f5<CR>");
        web.map("n", "<C-S-x>a", ":echo seq<CR>");
        "#,
    );
    assert_eq!(k.message, "");

    tap(&mut k, KeyInput::ch('v').alt(), t);
    assert_eq!(k.message, "alt-v");
    tap(&mut k, KeyInput::ch('V').alt(), t);
    assert_eq!(k.message, "alt-shift-v");
    tap(&mut k, KeyInput::sym(Keysym::Insert).shift(), t);
    assert_eq!(k.message, "s-ins");
    k.message.clear();
    tap(&mut k, KeyInput::sym(Keysym::KP_Insert).shift(), t);
    assert_eq!(k.message, "s-ins");
    // Unshifted Insert does not fire <S-Insert>.
    k.message.clear();
    tap(&mut k, KeyInput::sym(Keysym::Insert), t);
    assert_eq!(k.message, "");

    tap(&mut k, KeyInput::sym(Keysym::space), t);
    assert_eq!(k.message, "sp");
    tap(&mut k, KeyInput::sym(Keysym::space).ctrl(), t);
    assert_eq!(k.message, "c-sp");
    tap(&mut k, KeyInput::sym(Keysym::space).shift(), t);
    assert_eq!(k.message, "s-sp");
    tap(&mut k, KeyInput::sym(Keysym::ISO_Left_Tab), t);
    assert_eq!(k.message, "s-tab");
    tap(&mut k, KeyInput::sym(Keysym::F5), t);
    assert_eq!(k.message, "f5");

    // Pending bar notation shows canonical <C-S-x>.
    tap(&mut k, KeyInput::ch('X').ctrl(), t);
    assert_eq!(k.bar_view().pending, "<C-S-x>");
    tap(&mut k, KeyInput::ch('a'), t);
    assert_eq!(k.message, "seq");
    assert_eq!(k.bar_view().pending, "");
}

#[test]
fn map_ctrl_caret_matches_with_or_without_shift() {
    let t = Instant::now();
    let mut k = shell(r#"web.map("n", "<C-^>", ":echo caret<CR>");"#);
    let shifted = KeyInput::ch('^').ctrl();
    assert!(shifted.shift);
    tap(&mut k, shifted, t);
    assert_eq!(k.message, "caret");

    k.message.clear();
    let unshifted = KeyInput { shift: false, ..shifted };
    tap(&mut k, unshifted, t);
    assert_eq!(k.message, "caret");
}
