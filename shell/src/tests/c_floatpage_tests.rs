//! C-FLOATPAGE (SCRIPTING.md "Page buffers in a floating window", KEYS.md T218; issue #804): page buffers
//! shown in floating windows as scaled, read-only pictures. The drawing itself (smithay's elements over the
//! page's surface) is the live check's (`test/c_floatpage_live.py`); here: the geometry, the model, the
//! script API and the keys.

use smithay::input::keyboard::Keysym;
use smithay::utils::{Physical, Point, Rectangle, Size};

use crate::buffers::BufferInfo;
use crate::float::{placeholder, Content, Line};
use crate::keys::*;
use crate::layout::Layout;
use crate::preview::{interior, place, Fit, Preview};
use crate::protocol::Command;

use super::c_script_tests::{press, sent, shell, type_line};

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
    Rectangle::new((x, y).into(), (w, h).into())
}

fn size(w: i32, h: i32) -> Size<i32, Physical> {
    (w, h).into()
}

fn pt(x: i32, y: i32) -> Point<i32, Physical> {
    (x, y).into()
}

const CROP: Preview = Preview {
    fit: Fit::Crop,
    scale: 0.5,
};
const CONTAIN: Preview = Preview {
    fit: Fit::Contain,
    scale: 0.5,
};

// ---------- geometry (pure) ----------

#[test]
fn floatpage_interior_at_1x_and_hidpi() {
    // A window at (100,80) 500x200 logical with a border and a title: 1 px border, a 22 px title row.
    assert_eq!(
        interior(pt(100, 80), size(500, 200), 1.0, true, true),
        Some(rect(101, 103, 498, 176))
    );
    // HiDPI 2x: the same window is (200,160) 1000x400 px; a 2 px border and a 44 px title row.
    assert_eq!(
        interior(pt(200, 160), size(1000, 400), 2.0, true, true),
        Some(rect(202, 206, 996, 352))
    );
    // 1.5x: border and title rounded as the window paints them (2 px, 33 px).
    assert_eq!(interior(pt(0, 0), size(300, 300), 1.5, true, true), Some(rect(2, 35, 296, 263)));
    // No border, no title: the whole window.
    assert_eq!(interior(pt(5, 6), size(50, 40), 1.0, false, false), Some(rect(5, 6, 50, 40)));
    // Nothing left under the title row.
    assert_eq!(interior(pt(0, 0), size(100, 23), 1.0, true, true), None);
}

#[test]
fn floatpage_crop_scales_from_the_top_left_corner() {
    // Crop: the page's corner at the interior's, scaled by `scale`, whatever the page's size.
    let inner = rect(101, 103, 498, 176);
    assert_eq!(place(inner, size(1000, 800), CROP), Some((pt(101, 103), 0.5)));
    let big = Preview {
        fit: Fit::Crop,
        scale: 1.5,
    };
    assert_eq!(place(inner, size(1000, 800), big), Some((pt(101, 103), 1.5)));
    // HiDPI: physical sizes in, the same factor out (the page is drawn at the output's scale already).
    assert_eq!(place(rect(202, 206, 996, 352), size(2000, 1600), CROP), Some((pt(202, 206), 0.5)));
    // An empty page (nothing committed) or interior: nothing to draw.
    assert_eq!(place(inner, size(0, 800), CROP), None);
    assert_eq!(place(rect(0, 0, 0, 10), size(100, 100), CROP), None);
}

#[test]
fn floatpage_contain_fits_the_whole_page_centred() {
    // A wide page in a 400x300 interior: fitted to the width (0.4), centred vertically.
    assert_eq!(place(rect(10, 20, 400, 300), size(1000, 500), CONTAIN), Some((pt(10, 70), 0.4)));
    // A tall page: fitted to the height (0.3), centred horizontally; `scale` plays no part.
    assert_eq!(place(rect(10, 20, 400, 300), size(500, 1000), CONTAIN), Some((pt(135, 20), 0.3)));
    // HiDPI 2x: everything doubled, the same factor.
    assert_eq!(place(rect(20, 40, 800, 600), size(2000, 1000), CONTAIN), Some((pt(20, 140), 0.4)));
    // Exactly the interior's shape: no bands.
    assert_eq!(place(rect(0, 0, 400, 300), size(800, 600), CONTAIN), Some((pt(0, 0), 0.5)));
}

// ---------- the placeholder ----------

fn info(num: u32) -> BufferInfo {
    BufferInfo {
        number: num,
        url: "https://a.test/x".into(),
        title: "A page".into(),
        description: String::new(),
        current: false,
        alternate: false,
        loading: false,
        crashed: false,
        audible: false,
        unread: 0,
        created_at: 0,
        last_active_at: 0,
        tab: None,
    }
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(|l| l.iter().map(|s| s.text.as_str()).collect()).collect()
}

#[test]
fn floatpage_placeholder_when_there_is_no_picture() {
    let b = info(4);
    // A committed picture: drawn, no placeholder.
    assert_eq!(placeholder(4, Some(&b), true), None);
    // None yet (never painted, or an engine host that dropped it): title, URL, why.
    let p = placeholder(4, Some(&b), false).unwrap();
    assert_eq!(texts(&p), vec!["4 A page", "https://a.test/x", "[no picture yet]"]);
    let loading = BufferInfo { loading: true, ..info(4) };
    assert_eq!(texts(&placeholder(4, Some(&loading), false).unwrap())[2], "[loading]");
    // Crashed: the placeholder even with an old picture.
    let crashed = BufferInfo { crashed: true, ..info(4) };
    assert_eq!(
        texts(&placeholder(4, Some(&crashed), true).unwrap())[2],
        "[crashed (:refresh reloads it)]"
    );
    // No title: the URL names it; neither: [No Name].
    let untitled = BufferInfo {
        title: String::new(),
        ..info(4)
    };
    assert_eq!(texts(&placeholder(4, Some(&untitled), false).unwrap())[0], "4 https://a.test/x");
    // Closed: one line.
    assert_eq!(texts(&placeholder(9, None, true).unwrap()), vec!["[buffer 9 is closed]"]);
}

// ---------- the script API ----------

/// A shell with two page buffers (2 current) and commands catching what `web.win` throws:
/// `:Op N [optionsJSON]` opens a window on page buffer N (not entered), `:Sb N|t` sets its buffer (t: a text
/// buffer), `:Up optionsJSON` updates it.
const SCRIPT: &str = r#"
const t = web.buffers.create();
t.setLines(["text"]);
let w = null;
const run = (f) => { try { f(); web.cmd("echo ok"); } catch (e) { web.cmd("echo " + e.name + ": " + e.message); } };
const arg = (a) => (a === "t" ? t : Number(a));
web.command("Op", (a) => run(() => {
  w = web.win.open(arg(a[0]), Object.assign({ enter: false, interactive: false }, a[1] ? JSON.parse(a[1]) : {}));
}));
web.command("Sb", (a) => run(() => w.setBuffer(arg(a[0]))));
web.command("Up", (a) => run(() => w.update(JSON.parse(a[0]))));
"#;

fn two_buffers() -> Keys {
    let mut k = shell(SCRIPT);
    k.script_ready();
    type_line(&mut k, "new https://two.test/");
    k.buffers.tab_created(2, Some(1));
    sent(&mut k);
    k
}

fn content(k: &Keys) -> Option<Content> {
    let f = k.floats.borrow();
    let id = *f.stacking().last()?;
    f.win(id).map(|w| w.content)
}

fn preview(k: &Keys) -> Preview {
    let f = k.floats.borrow();
    let id = *f.stacking().last().unwrap();
    f.win(id).unwrap().preview
}

#[test]
fn floatpage_open_and_set_buffer_switch_between_text_and_page() {
    let mut k = two_buffers();
    type_line(&mut k, "Op 1");
    assert_eq!(k.message, "ok");
    assert_eq!(content(&k), Some(Content::Page(1)), "the background buffer");
    assert_eq!(preview(&k), Preview::default(), "crop at PREVIEW_SCALE by default");
    // To a text buffer (a bookmark hovered) and back to a page (the current one, 2).
    type_line(&mut k, "Sb t");
    assert_eq!(k.message, "ok");
    assert!(matches!(content(&k), Some(Content::Text(_))));
    type_line(&mut k, "Sb 2");
    assert_eq!(k.message, "ok");
    assert_eq!(content(&k), Some(Content::Page(2)));
    // A page buffer's view: no rows while its picture is drawn, its placeholder's when not.
    let l = Layout::new(1000, 824);
    let id = *k.floats.borrow().stacking().last().unwrap();
    let (_, v) = k.floats.borrow_mut().view_with(&l, id, &|_| None).unwrap();
    assert_eq!((v.page, v.rows.len(), v.prompt.clone()), (Some(2), 0, None));
    let (_, v) = k.floats.borrow_mut().view_with(&l, id, &|n| placeholder(n, None, false)).unwrap();
    assert_eq!(
        texts(&v.rows.into_iter().map(|(l, _)| l).collect::<Vec<_>>()),
        vec!["[buffer 2 is closed]"]
    );
    assert_eq!(k.floats.borrow().shown_pages(), vec![2]);
}

#[test]
fn floatpage_unknown_or_bad_buffer_numbers_throw_type_error() {
    let mut k = two_buffers();
    type_line(&mut k, "Op 9");
    assert_eq!(k.message, "TypeError: web.win.open: no page buffer 9");
    type_line(&mut k, "Op 1.5");
    assert_eq!(
        k.message,
        "TypeError: web.win.open: a page buffer number is an integer from 1 (web.buffers.list()), not 1.5"
    );
    type_line(&mut k, "Op 0");
    assert!(
        k.message.starts_with("TypeError: web.win.open: a page buffer number"),
        "{}",
        k.message
    );
    assert_eq!(k.floats.borrow().window_count(), 0);
    type_line(&mut k, "Op 1");
    type_line(&mut k, "Sb 7");
    assert_eq!(k.message, "TypeError: setBuffer: no page buffer 7");
    assert_eq!(content(&k), Some(Content::Page(1)), "unchanged");
}

#[test]
fn floatpage_a_killed_buffer_leaves_the_window_with_a_placeholder() {
    let mut k = two_buffers();
    type_line(&mut k, "Op 1");
    type_line(&mut k, "bd 1");
    assert!(k.buffers.get(1).is_none());
    // The window stays (the script decides what to show next); it shows buffer 1 is closed.
    assert_eq!(k.floats.borrow().window_count(), 1);
    assert_eq!(content(&k), Some(Content::Page(1)));
    let infos = crate::buffers::infos(&k.buffers);
    let p = placeholder(1, infos.iter().find(|b| b.number == 1), false).unwrap();
    assert_eq!(texts(&p), vec!["[buffer 1 is closed]"]);
    // It cannot be shown again.
    type_line(&mut k, "Sb 1");
    assert_eq!(k.message, "TypeError: setBuffer: no page buffer 1");
    // A crashed buffer can still be shown (its placeholder says so).
    k.buffers.get_mut(2).unwrap().crashed = true;
    type_line(&mut k, "Sb 2");
    assert_eq!(k.message, "ok");
}

#[test]
fn floatpage_preview_options_and_refusals() {
    let mut k = two_buffers();
    type_line(&mut k, r#"Op 1 {"preview":{"fit":"contain"}}"#);
    assert_eq!(k.message, "ok");
    assert_eq!(
        preview(&k),
        Preview {
            fit: Fit::Contain,
            scale: 0.5
        }
    );
    type_line(&mut k, r#"Up {"preview":{"scale":0.25}}"#);
    assert_eq!(k.message, "ok");
    assert_eq!(
        preview(&k),
        Preview {
            fit: Fit::Contain,
            scale: 0.25
        },
        "update changes only what it names"
    );
    type_line(&mut k, r#"Up {"preview":{"fit":"crop","scale":2}}"#);
    assert_eq!(
        preview(&k),
        Preview {
            fit: Fit::Crop,
            scale: 2.0
        }
    );
    for (opts, msg) in [
        (
            r#"{"preview":{"fit":"stretch"}}"#,
            r#"update: preview.fit must be "crop" or "contain", not "stretch""#,
        ),
        (r#"{"preview":{"fit":1}}"#, "update: preview: fit must be a string"),
        (
            r#"{"preview":{"scale":0}}"#,
            "update: preview.scale must be a number above 0 and at most 4",
        ),
        (
            r#"{"preview":{"scale":-1}}"#,
            "update: preview.scale must be a number above 0 and at most 4",
        ),
        (
            r#"{"preview":{"scale":5}}"#,
            "update: preview.scale must be a number above 0 and at most 4",
        ),
        (
            r#"{"preview":{"scale":"x"}}"#,
            "update: preview.scale must be a number above 0 and at most 4",
        ),
        (
            r#"{"preview":"big"}"#,
            "update: preview must be an object { fit?, scale? }, not string",
        ),
        (r#"{"preview":[]}"#, "update: preview must be an object { fit?, scale? }, not array"),
    ] {
        type_line(&mut k, &format!("Up {opts}"));
        assert_eq!(k.message, format!("TypeError: {msg}"), "{opts}");
    }
    assert_eq!(preview(&k).scale, 2.0, "a refused update changes nothing");
    // web.win.open refuses the same way.
    type_line(&mut k, r#"Op 2 {"preview":{"scale":0}}"#);
    assert_eq!(
        k.message,
        "TypeError: web.win.open: preview.scale must be a number above 0 and at most 4"
    );
    // A text buffer's window keeps a preview style for when it shows a page.
    type_line(&mut k, r#"Op t {"preview":{"fit":"contain"}}"#);
    assert_eq!(k.message, "ok");
    assert!(matches!(content(&k), Some(Content::Text(_))));
}

// ---------- the keys: read-only ----------

#[test]
fn floatpage_t210_keys_in_a_page_window_never_reach_the_page() {
    let mut k = two_buffers();
    type_line(&mut k, r#"Op 1 {"enter":true}"#);
    assert_eq!(k.message, "ok");
    assert!(k.float_focused());
    for key in [
        KeyInput::ch('j'),
        KeyInput::ch('i'),
        KeyInput::ch('/'),
        KeyInput::sym(Keysym::Return),
        KeyInput::sym(Keysym::space),
        KeyInput::ch('d').ctrl(),
    ] {
        press(&mut k, key);
    }
    assert_eq!(sent(&mut k), vec![], "no command to any page");
    assert!(k.float_focused());
    assert_eq!(k.key_mode, KeyMode::Normal);
    // `:` opens the line (`:q` there closes the window, not web).
    type_line(&mut k, "q");
    assert!(!k.float_focused());
    assert_eq!(k.floats.borrow().window_count(), 0);
    assert!(!sent(&mut k).contains(&Command::Quit));
    // Esc closes it too.
    type_line(&mut k, r#"Op 2 {"enter":true}"#);
    assert!(k.float_focused());
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.floats.borrow().window_count(), 0);
}

// ---------- the protocol ----------

#[test]
fn floatpage_set_visible_is_one_json_line() {
    let l = Command::SetVisible { tab: 3, visible: true }.line();
    let v: serde_json::Value = serde_json::from_str(l.trim()).unwrap();
    assert_eq!(v, serde_json::json!({"cmd": "set-visible", "tab": 3, "visible": true}));
    let l = Command::SetVisible { tab: 3, visible: false }.line();
    assert!(l.ends_with('\n'));
    assert!(l.contains(r#""visible":false"#));
}
