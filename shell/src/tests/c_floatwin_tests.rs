//! C-FLOATWIN (SCRIPTING.md "Floating windows", KEYS.md "Floating windows", T200-T207): scratch text buffers
//! and floating windows. Each test names its row.

use smithay::input::keyboard::Keysym;
use smithay::utils::Rectangle;

use crate::float::{key_notation, win_rect, Geom, WinOpts};
use crate::keys::*;
use crate::layout::Layout;
use crate::protocol::Command;

use super::c6_tests::fake;
use super::c_script_tests::{press, sent, shell, type_line};
use super::c_source_tests::Config;

/// A script with a list buffer `list` (non-editable, logging its keys to `seen`) and helpers the tests call
/// through user commands: `:Open` opens it in a window, `:Seen` echoes what it saw.
const LIST: &str = r#"
const seen = [];
const closed = [];
const list = web.buffers.create({ onKey: (k) => { seen.push(k); return false; } });
list.setLines(["one", "two", "three"]);
let win = null;
web.command("Open", () => { win = web.win.open(list, { x: 0.1, y: 0.1, width: 0.5, height: 0.5, title: "T", onClose: () => closed.push("list") }); });
web.command("Seen", () => web.cmd("echo " + seen.join(",") + "|" + closed.join(",")));
"#;

fn floats(k: &Keys) -> (usize, usize, Option<u64>) {
    let f = k.floats.borrow();
    (f.window_count(), f.buffer_count(), f.focused())
}

fn echo(k: &mut Keys, cmd: &str) -> String {
    let n = k.floats.borrow().focused();
    // `:` in a focused non-editable window opens the line too (T201), so type_line works either way.
    type_line(k, cmd);
    assert_eq!(k.floats.borrow().focused(), n, "{cmd} moved the focus");
    k.message.clone()
}

// ---------- geometry (pure) ----------

#[test]
fn floatwin_geometry_ratios_of_the_page_area() {
    // A 1000x824 window: the page is 1000x800 (the bar takes 24).
    let l = Layout::new(1000, 824);
    let g = Geom {
        x: 0.1,
        y: 0.1,
        w: 0.5,
        h: 0.25,
    };
    assert_eq!(win_rect(&l, g), Some(Rectangle::new((100, 80).into(), (500, 200).into())));
    // HiDPI: the same logical rectangle; its pixels at the scale (as the picker's).
    let hi = Layout::from_physical((2000, 1648).into(), 2.0);
    let r = win_rect(&hi, g).unwrap();
    assert_eq!(r, Rectangle::new((100, 80).into(), (500, 200).into()));
    let (loc, px) = crate::picker::to_physical(r, 2.0);
    assert_eq!((loc.x, loc.y, px.w, px.h), (200, 160, 1000, 400));
    // A resize: the ratios are read again.
    let small = Layout::new(500, 424);
    assert_eq!(win_rect(&small, g), Some(Rectangle::new((50, 40).into(), (250, 100).into())));
    // Past the right edge: cut there.
    let wide = Geom {
        x: 0.8,
        y: 0.0,
        w: 0.5,
        h: 1.0,
    };
    assert_eq!(win_rect(&l, wide), Some(Rectangle::new((800, 0).into(), (200, 800).into())));
    // Nothing left of it: none.
    assert_eq!(
        win_rect(
            &l,
            Geom {
                x: 1.0,
                y: 0.0,
                w: 0.5,
                h: 0.5
            }
        ),
        None
    );
}

#[test]
fn floatwin_open_update_close_and_z_order() {
    let k = shell("");
    let l = Layout::new(1000, 824);
    let mut f = k.floats.borrow_mut();
    let b = f.create_buf(Default::default(), false).unwrap();
    let opts = |x: f64, z: i32| WinOpts {
        geom: Geom { x, y: 0.0, w: 0.5, h: 0.5 },
        z,
        ..Default::default()
    };
    let a = f.open_win(b, opts(0.0, 0), false).unwrap();
    let c = f.open_win(b, opts(0.25, 0), false).unwrap();
    let d = f.open_win(b, opts(0.5, -1), false).unwrap();
    // Bottom to top: by zIndex, ties in the order opened.
    assert_eq!(f.stacking(), vec![d, a, c]);
    // The overlap of a and c (x 250..500) is c's; of c and d (500..750) c's too (d is below).
    assert_eq!(f.hit(&l, (300.0, 10.0).into()), Some(c));
    assert_eq!(f.hit(&l, (600.0, 10.0).into()), Some(c));
    assert_eq!(f.hit(&l, (100.0, 10.0).into()), Some(a));
    assert_eq!(f.hit(&l, (100.0, 500.0).into()), None);
    f.update_win(
        a,
        crate::float::WinUpdate {
            z: Some(5),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(f.stacking(), vec![d, c, a]);
    assert_eq!(f.hit(&l, (300.0, 10.0).into()), Some(a));
    // The last opened (entered) has the keyboard; closing it gives it back to the one before.
    assert_eq!(f.focused(), Some(d));
    assert!(f.close_win(d));
    assert_eq!(f.focused(), Some(c));
    assert!(!f.close_win(d), "closing twice is nothing");
    assert_eq!(f.closed, vec![d]);
    // Closing the buffer closes every window showing it.
    assert!(f.close_buf(b));
    assert_eq!(f.window_count(), 0);
    assert_eq!(f.focused(), None);
}

#[test]
fn floatwin_t207_key_notation() {
    let n = |k: KeyInput| key_notation(&k);
    assert_eq!(n(KeyInput::ch('j')), Some("j".into()));
    assert_eq!(n(KeyInput::ch('J')), Some("J".into()));
    assert_eq!(n(KeyInput::ch('<')), Some("<lt>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::space)), Some("<Space>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Return)), Some("<CR>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Return).shift()), Some("<S-CR>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::KP_Enter).shift()), Some("<S-CR>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Escape)), Some("<Esc>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Tab)), Some("<Tab>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::ISO_Left_Tab).shift()), Some("<S-Tab>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::BackSpace)), Some("<BS>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Down)), Some("<Down>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Page_Up)), Some("<PageUp>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::F5)), Some("<F5>".into()));
    assert_eq!(n(KeyInput::ch('n').ctrl()), Some("<C-n>".into()));
    assert_eq!(n(KeyInput::ch('N').ctrl()), Some("<C-n>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Down).ctrl()), Some("<C-Down>".into()));
    assert_eq!(n(KeyInput::ch('x').alt()), Some("<A-x>".into()));
    assert_eq!(n(KeyInput::sym(Keysym::Shift_L)), None);
}

// ---------- text buffers ----------

#[test]
fn floatwin_text_buffer_lines_spans_and_selected_scroll() {
    let mut k = shell(
        r##"
        const b = web.buffers.create();
        web.command("Lines", () => {
            b.setLines(["a", [{ text: "b", fg: "#ff0000" }, { text: "c", bg: [0, 0, 255] }]]);
            b.appendLines(["d"]);
        });
        web.command("Clear", () => b.clear());
        web.command("Many", () => { b.setLines(Array.from({ length: 50 }, (_, i) => "line " + i)); b.setSelected(30); });
        web.command("Pin", (a) => b.setScroll(a[0] === "null" ? null : Number(a[0])));
        web.command("Open", () => web.win.open(b, { x: 0, y: 0, width: 1, height: 1, border: false }));
        "##,
    );
    type_line(&mut k, "Open");
    type_line(&mut k, "Lines");
    let l = Layout::new(1000, 824);
    let id = k.floats.borrow().focused().unwrap();
    let (_, v) = k.floats.borrow_mut().view(&l, id).unwrap();
    let texts: Vec<String> = v.rows.iter().map(|(l, _)| l.iter().map(|s| s.text.as_str()).collect()).collect();
    assert_eq!(texts, ["a", "bc", "d"]);
    assert_eq!(v.rows[1].0[0].fg, Some((255, 0, 0)));
    assert_eq!(v.rows[1].0[1].bg, Some((0, 0, 255)));
    type_line(&mut k, "Clear");
    assert!(k.floats.borrow_mut().view(&l, id).unwrap().1.rows.is_empty());
    // 50 lines, line 30 selected, room for 10: the list scrolls so 30 is the last row shown.
    type_line(&mut k, "Many");
    let small = Layout::new(1000, 244); // a 220 px page: 10 rows
    let (_, v) = k.floats.borrow_mut().view(&small, id).unwrap();
    assert_eq!(v.rows.len(), 10);
    assert_eq!(v.top, 21, "line 30 is the last row shown");
    assert!(v.rows[9].1);
    // A pinned scroll wins over the selection; null gives the window back its own.
    type_line(&mut k, "Pin 5");
    assert_eq!(k.floats.borrow_mut().view(&small, id).unwrap().1.top, 5);
    type_line(&mut k, "Pin null");
    assert_eq!(k.floats.borrow_mut().view(&small, id).unwrap().1.top, 21);
}

#[test]
fn floatwin_text_buffers_are_not_page_buffers_and_bad_arguments_throw() {
    let mut k = shell(
        r#"
        const b = web.buffers.create({ prompt: "> " });
        const tries = [
            () => b.setLines("x"),
            () => b.setLines([[{ text: 1 }]]),
            () => b.setLines([[{ text: "x", fg: "red" }]]),
            () => b.setSelected(-1),
            () => web.win.open(1, {}),
            () => web.win.open(b, { x: 2 }),
            () => web.win.open(b, { focusable: false, enter: true }),
            () => web.buffers.create({ onKey: 3 }),
        ];
        const errs = tries.map((f) => { try { f(); return "ok"; } catch (e) { return e.name; } });
        web.command("Check", () => web.cmd("echo " + web.buffers.list().length + " " + errs.join(",")));
        web.command("Closed", () => { b.close(); b.close(); try { b.setLines([]); } catch (e) { web.cmd("echo " + e.message); } });
        "#,
    );
    k.script_ready();
    let tries = "TypeError,TypeError,TypeError,TypeError,TypeError,TypeError,TypeError,TypeError";
    assert_eq!(echo(&mut k, "Check"), format!("1 {tries}"), "the text buffer is not in the list");
    assert_eq!(echo(&mut k, "Closed"), "setLines: text buffer 1 is closed");
    assert_eq!(floats(&k).1, 0);
}

// ---------- focus and keys ----------

#[test]
fn floatwin_t200_a_focused_window_takes_every_key() {
    let mut k = shell(LIST);
    type_line(&mut k, "Open");
    assert_eq!(floats(&k).2, Some(1));
    k.effects.clear();
    for key in [
        KeyInput::ch('j'),
        KeyInput::ch('k'),
        KeyInput::ch('i'),
        KeyInput::ch('/'),
        KeyInput::sym(Keysym::Return),
    ] {
        let t = std::time::Instant::now();
        assert!(!k.key(key.sym.raw(), true, &key, t), "{key:?} reached the page");
        assert!(!k.key(key.sym.raw(), false, &key, t));
    }
    assert_eq!(k.key_mode, KeyMode::Normal, "i did not enter INPUT");
    assert_eq!(k.vim_mode, VimMode::Normal, "/ opened no search");
    assert!(
        k.effects.iter().all(|e| matches!(e, Effect::Log(_))),
        "nothing scrolled or went to the page: {:?}",
        k.effects
    );
    assert_eq!(k.bar_view().mode, "FLOAT");
    assert_eq!(k.float_log(), " floats [1*]");
    // The `:` that opened the line for `:Seen` reached onKey too.
    assert_eq!(echo(&mut k, "Seen"), "j,k,i,/,<CR>,:|");
}

#[test]
fn floatwin_t200_opening_a_focused_window_from_input_leaves_input() {
    let mut k = shell(LIST);
    k.set_key_mode(KeyMode::Input);
    k.run_command_line("Open");
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(k.float_focused());
}

#[test]
fn floatwin_t201_colon_opens_the_line_for_the_window_and_esc_returns_to_it() {
    let mut k = shell(LIST);
    type_line(&mut k, "Open");
    press(&mut k, KeyInput::ch(':'));
    assert_eq!(k.vim_mode, VimMode::Command);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert_eq!(floats(&k).2, Some(1), "Esc closed the line, not the window");
    // `:` reached onKey first (it did not take it).
    assert_eq!(echo(&mut k, "Seen"), ":,:|");
}

#[test]
fn floatwin_t202_editable_prompt_on_change_and_on_key_override() {
    let cb = fake("pasted text");
    let mut k = shell(
        r#"
        const changes = [];
        const p = web.buffers.create({
            editable: true,
            prompt: "> ",
            onChange: (t) => changes.push(t),
            onKey: (k) => k === "x",
        });
        web.command("Open", () => web.win.open(p, {}));
        web.command("Changes", () => web.cmd("echo " + changes.join("|") + "=" + p.getText()));
        "#,
    );
    k.clipboard = Some(Box::new(cb.clone()));
    type_line(&mut k, "Open");
    for key in [
        KeyInput::ch('a'),
        KeyInput::ch('x'), // taken by onKey: not typed
        KeyInput::sym(Keysym::space),
        KeyInput::ch('b'),
        KeyInput::ch('c'),
        KeyInput::sym(Keysym::BackSpace),
        KeyInput::ch('w').ctrl(),
        KeyInput::ch(':'), // typed: the prompt is editable
        KeyInput::ch('v').ctrl(),
        KeyInput::ch('u').ctrl(),
        KeyInput::ch('z'),
    ] {
        press(&mut k, key);
    }
    let id = k.floats.borrow().focused().unwrap();
    let buf = k.floats.borrow().win(id).unwrap().text_buf().unwrap();
    assert_eq!(k.floats.borrow().buf(buf).unwrap().edit.text, "z");
    // The `:` line never opened; read the log through a fresh shell command run directly.
    k.run_command_line("Changes");
    assert_eq!(
        k.message, "a|a |a b|a bc|a b|a |a :|a :pasted text||z=z",
        "every change, in order (Ctrl-w took `b`, Ctrl-u everything)"
    );
}

#[test]
fn floatwin_t203_esc_closes_even_when_on_key_throws() {
    let mut k = shell(
        r#"
        let closes = 0;
        const b = web.buffers.create({ onKey: () => { throw new Error("broken"); } });
        web.command("Open", () => web.win.open(b, { onClose: () => { closes++; } }));
        web.command("Closes", () => web.cmd("echo " + closes));
        "#,
    );
    type_line(&mut k, "Open");
    press(&mut k, KeyInput::ch('j'));
    assert!(k.message.contains("broken"), "{}", k.message);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(floats(&k), (0, 1, None));
    assert_eq!(echo(&mut k, "Closes"), "1");
}

#[test]
fn floatwin_t203_on_key_may_take_esc() {
    let mut k = shell(
        r#"
        const b = web.buffers.create({ onKey: (k) => k === "<Esc>" });
        web.command("Open", () => web.win.open(b, {}));
        "#,
    );
    type_line(&mut k, "Open");
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(floats(&k).0, 1, "onKey took Esc: the window stays");
    // `:q` still closes it.
    type_line(&mut k, "q");
    assert_eq!(floats(&k).0, 0);
}

// ---------- :q ----------

#[test]
fn floatwin_t204_q_closes_the_focused_window_then_quits() {
    let mut k = shell(LIST);
    type_line(&mut k, "Open");
    k.effects.clear();
    type_line(&mut k, "q");
    assert_eq!(floats(&k), (0, 1, None));
    assert!(!k.effects.contains(&Effect::Quit), "the window closed, web did not quit");
    assert_eq!(echo(&mut k, "Seen"), ":|list", "onClose ran");
    type_line(&mut k, "quit");
    assert!(k.effects.contains(&Effect::Quit));
}

#[test]
fn floatwin_t204_q_gives_the_keyboard_back_to_the_window_before() {
    let mut k = shell(
        r#"
        const log = [];
        const a = web.buffers.create();
        const b = web.buffers.create();
        web.command("Open", () => {
            const wa = web.win.open(a, { onClose: () => log.push("a") });
            web.win.open(b, { zIndex: 1, onClose: () => { log.push("b"); } });
            web.win.open(b, { focusable: false, onClose: () => log.push("c") });
        });
        web.command("Q", () => web.cmd("q"));
        web.command("Log", () => web.cmd("echo " + log.join(",")));
        "#,
    );
    type_line(&mut k, "Open");
    assert_eq!(floats(&k).2, Some(2), "the unfocusable third did not take the keyboard");
    type_line(&mut k, "Q"); // web.cmd("q") with window 2 focused
    assert_eq!(floats(&k).2, Some(1));
    type_line(&mut k, "q");
    assert_eq!(floats(&k).2, None);
    assert_eq!(floats(&k).0, 1, "the unfocusable window stays open");
    assert_eq!(echo(&mut k, "Log"), "b,a");
}

#[test]
fn floatwin_on_close_tears_down_sibling_windows() {
    let mut k = shell(
        r#"
        const log = [];
        const prompt = web.buffers.create({ editable: true });
        const results = web.buffers.create();
        web.command("Open", () => {
            const r = web.win.open(results, { enter: false, onClose: () => log.push("results") });
            web.win.open(prompt, { onClose: () => { log.push("prompt"); r.close(); results.close(); } });
        });
        web.command("Log", () => web.cmd("echo " + log.join(",")));
        "#,
    );
    type_line(&mut k, "Open");
    assert_eq!(floats(&k), (2, 2, Some(2)));
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(floats(&k), (0, 1, None));
    assert_eq!(echo(&mut k, "Log"), "prompt,results");
}

// ---------- mouse ----------

#[test]
fn floatwin_t205_t206_clicks_inside_are_kept_outside_close_or_call_on_outside_click() {
    let mut k = shell(
        r#"
        let outside = 0;
        const b = web.buffers.create();
        web.command("Plain", () => web.win.open(b, { x: 0, y: 0, width: 0.5, height: 0.5 }));
        web.command("Custom", () => web.win.open(b, { x: 0, y: 0, width: 0.5, height: 0.5, onOutsideClick: () => { outside++; } }));
        web.command("Outside", () => web.cmd("echo " + outside));
        "#,
    );
    let l = Layout::new(1000, 824);
    type_line(&mut k, "Plain");
    assert!(k.float_click(&l, (100.0, 100.0).into()), "inside: kept from the page");
    assert_eq!(floats(&k).0, 1);
    assert!(!k.float_click(&l, (900.0, 700.0).into()), "outside: the page gets it");
    assert_eq!(floats(&k).0, 0, "and the window closed");
    type_line(&mut k, "Custom");
    assert!(!k.float_click(&l, (900.0, 700.0).into()));
    assert_eq!(floats(&k).0, 1, "onOutsideClick decides");
    assert_eq!(echo(&mut k, "Outside"), "1");
    // No window focused: a click is the page's, nothing happens.
    k.floats.borrow_mut().blur(2);
    assert!(!k.float_click(&l, (900.0, 700.0).into()));
    assert_eq!(echo(&mut k, "Outside"), "1");
}

// ---------- :source ----------

#[test]
fn floatwin_source_closes_the_scripts_windows_and_buffers() {
    let c = Config::new("floatwin");
    c.default_init(LIST);
    let mut k = c.shell(None);
    k.script_ready();
    type_line(&mut k, "Open");
    assert_eq!(floats(&k), (1, 1, Some(1)));
    type_line(&mut k, "source");
    assert_eq!(k.message, "sourced 1 file(s)");
    // The new runtime made its own `list` buffer again; the old window and buffer are gone.
    assert_eq!(floats(&k), (0, 1, None));
    assert_eq!(k.bar_view().mode, "NORMAL");
    // The keys are NORMAL's again.
    k.effects.clear();
    press(&mut k, KeyInput::ch('h'));
    assert_eq!(sent(&mut k), vec![Command::Back]);
}

// ---------- drawing ----------

#[test]
fn floatwin_paint_border_rows_and_selection_at_scale() {
    use crate::config::{FLOAT_BORDER_FOCUSED, GHOST_FG, PICKER_BG, PICKER_ROW_H, PICKER_SEL_BG};
    let view = crate::float::WinView {
        title: String::new(),
        border: true,
        focused: true,
        prompt: None,
        rows: vec![(crate::float::plain("a"), false), (crate::float::plain("b"), true)],
        top: 0,
        page: None,
        look: Default::default(),
        interactive: false,
    };
    let mut p = crate::statusbar::Painter::new();
    let (w, h) = (400u32, 200u32);
    let pm = crate::float::paint(&mut p, &view, w, h, 2.0).unwrap();
    let px = |pm: &tiny_skia::Pixmap, x: u32, y: u32| {
        let c = pm.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    };
    // A 2 px border at scale 2, in the focused colour.
    assert_eq!(px(&pm, 0, 0), FLOAT_BORDER_FOCUSED);
    assert_eq!(px(&pm, 1, 100), FLOAT_BORDER_FOCUSED);
    assert_eq!(px(&pm, 399, 199), FLOAT_BORDER_FOCUSED);
    // Rows of 44 px from y 2: the second (selected) row's right end is PICKER_SEL_BG, below it PICKER_BG.
    let row = (PICKER_ROW_H * 2) as u32;
    assert_eq!(px(&pm, 390, 2 + row + 5), PICKER_SEL_BG);
    assert_eq!(px(&pm, 390, 2 + 2 * row + 5), PICKER_BG);
    let unfocused = crate::float::WinView { focused: false, ..view };
    let pm = crate::float::paint(&mut p, &unfocused, w, h, 2.0).unwrap();
    assert_eq!(px(&pm, 0, 0), GHOST_FG);
}
