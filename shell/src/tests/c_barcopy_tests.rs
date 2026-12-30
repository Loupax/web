//! C-BARCOPY (issue #800; KEYS.md "Copying from the status bar", T230-T239): the bar's mouse
//! selection, `:messages`, `<C-y>` in a picker. Each test names its row.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use super::c6_tests::{clip, fake, keys_with, primary, tap, type_str, unreachable_clipboard, URL};
use crate::barcopy::{token_at, Clicks, Seg, NO_MESSAGES};
use crate::buffers::TabCreated;
use crate::config::{MESSAGE_LIST_MAX, MULTI_CLICK_MS, SCRIPT_BUDGET_MS};
use crate::input::bar_takes_press;
use crate::keys::*;
use crate::layout::Region;
use crate::popups::BlockedPopup;
use crate::protocol::Command;
use crate::registers::{CLIPBOARD_UNREACHABLE, COPIED};
use crate::statusbar::{bar_x, caret_at, caret_in, char_at, edges_from, hit, Painter, SegHit};

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);

/// A monospace stand-in for the shaper: every character `w` px.
fn mono_edges(text: &str, w: f32) -> Vec<(usize, f32)> {
    let glyphs: Vec<(usize, f32)> = text.char_indices().enumerate().map(|(i, (b, _))| (b, i as f32 * w)).collect();
    edges_from(glyphs.into_iter(), text.len(), text.chars().count() as f32 * w)
}

fn seg(seg: Seg, x: f32, text: &str, cw: f32) -> SegHit {
    let edges = mono_edges(text, cw);
    SegHit {
        seg,
        x,
        w: edges.last().unwrap().1,
        shown: text.to_string(),
        edges,
    }
}

/// Selects bytes `a..b` of the bar's `seg` as a drag would (press at `a`, move to `b`, release).
fn drag(k: &mut Keys, s: Seg, shown: &str, a: usize, b: usize) {
    k.bar_press(Some((s, shown.to_string(), a, a)), 1);
    k.bar_drag(b);
    k.bar_release();
}

fn sends(k: &mut Keys) -> Vec<Command> {
    std::mem::take(&mut k.effects)
        .into_iter()
        .filter_map(|e| match e {
            Effect::Send(c) | Effect::SendTo(_, c) => Some(c),
            _ => None,
        })
        .collect()
}

fn ctrl(k: &mut Keys, c: char) -> bool {
    tap(k, KeyInput::ch(c).ctrl())
}

fn esc(k: &mut Keys) -> bool {
    tap(k, KeyInput::sym(Keysym::Escape))
}

fn enter(k: &mut Keys) {
    tap(k, KeyInput::sym(Keysym::Return));
}

/// Runs `:line` typed (Delete hides the ghost, T52).
fn run(k: &mut Keys, line: &str) {
    type_str(k, &format!(":{line}"));
    tap(k, KeyInput::sym(Keysym::Delete));
    enter(k);
}

/// The bar's message shown beside the PICK filter line (T169).
fn pick_msg(k: &Keys) -> String {
    k.bar_view().message
}

/// Records `text` as a message the bar showed.
fn show(k: &mut Keys, text: &str) {
    k.message = text.to_string();
    k.bar_after_event();
}

// ---------- hit-testing (pure) ----------

#[test]
fn t230_hit_testing_maps_x_to_segment_and_byte_offsets() {
    let segs = vec![seg(Seg::Url, 50.0, "[1] a.test/x", 10.0), seg(Seg::Message, 300.0, "héllo", 10.0)];
    // The mode (x < 50) and the gap between the segments hit nothing.
    assert_eq!(hit(&segs, 10.0), None);
    assert_eq!(hit(&segs, 200.0), None);
    // In the URL: x 50 + 4 chars * 10 + 3 = 93 -> nearest caret byte 4, the character at byte 4.
    assert_eq!(hit(&segs, 93.0), Some((Seg::Url, "[1] a.test/x".into(), 4, 4)));
    // Past the middle of a character the caret is after it, the character is still that one.
    assert_eq!(hit(&segs, 97.0), Some((Seg::Url, "[1] a.test/x".into(), 5, 4)));
    // Multi-byte: `é` is bytes 1..3 of the message.
    assert_eq!(hit(&segs, 312.0), Some((Seg::Message, "héllo".into(), 1, 1)));
    assert_eq!(hit(&segs, 318.0), Some((Seg::Message, "héllo".into(), 3, 1)));
    // The right edge: the end.
    assert_eq!(hit(&segs, 350.0), Some((Seg::Message, "héllo".into(), 6, 6)));
    assert_eq!(char_at(&segs[1].edges, 49.0), 5, "the last character starts at byte 5");
    assert_eq!(caret_at(&segs[1].edges, -5.0), 0);
    // A drag clamps to its own segment.
    assert_eq!(caret_in(&segs, Seg::Url, 0.0), Some(0));
    assert_eq!(caret_in(&segs, Seg::Url, 900.0), Some(12));
    assert_eq!(caret_in(&segs, Seg::Message, 0.0), Some(0));
}

#[test]
fn t230_hit_testing_at_hidpi_scales() {
    // The strip is painted at the output's scale (C6b): text advances and the pointer's x both scale.
    for scale in [1.0f64, 1.5, 2.0] {
        let cw = 8.0 * scale as f32;
        let url_x = 60.0 * scale as f32;
        let segs = vec![seg(Seg::Url, url_x, "[1] https://example.com/", cw)];
        // Logical x 60 + 3.5 characters of 8 logical px, on a bar whose strip starts at logical 0.
        let x = bar_x(60.0 + 8.0 * 3.4, 0, scale);
        assert_eq!(hit(&segs, x).map(|h| (h.2, h.3)), Some((3, 3)), "scale {scale}");
        let x = bar_x(60.0 + 8.0 * 3.6, 0, scale);
        assert_eq!(hit(&segs, x).map(|h| (h.2, h.3)), Some((4, 3)), "scale {scale}");
        // A strip that starts at logical 10 shifts everything by 10.
        assert_eq!(bar_x(10.0, 10, scale), 0.0);
    }
}

#[test]
fn t230_the_painter_records_segments_and_hits_them_at_every_scale() {
    let mut p = Painter::new();
    if !p.has_fonts() {
        return;
    }
    let mut v = BarView {
        mode: "NORMAL".into(),
        url: "[1] https://example.com/".into(),
        message: "saved at /tmp/x.txt".into(),
        line: None,
        ghost: String::new(),
        flash: false,
        pending: String::new(),
        bar_sel: None,
    };
    let mut url_x1 = 0.0;
    for scale in [1.0f32, 1.5, 2.0] {
        let w = (800.0 * scale) as u32;
        let plain = p.paint_scaled(&v, w, (24.0 * scale) as u32, scale).unwrap();
        let segs = p.segs.clone();
        assert_eq!(segs.iter().map(|s| s.seg).collect::<Vec<_>>(), vec![Seg::Url, Seg::Message]);
        let url = &segs[0];
        assert_eq!(url.shown, v.url);
        if scale == 1.0 {
            url_x1 = url.x;
        } else {
            assert!(
                (url.x - url_x1 * scale).abs() <= 2.0,
                "the URL's x scales: {} vs {}",
                url.x,
                url_x1 * scale
            );
        }
        // Every caret position is found again at its own x.
        for &(b, ex) in &url.edges {
            assert_eq!(hit(&segs, url.x + ex).map(|h| h.2), Some(b), "scale {scale}, byte {b}");
        }
        let msg = &segs[1];
        assert!(msg.x > url.x + url.w, "the message is right of the URL");
        assert!((msg.x + msg.w - (w as f32 - crate::config::STATUS_BAR_PAD_X * scale)).abs() <= 1.0);
        // The selection is drawn highlighted, over the message only.
        v.bar_sel = Some((Seg::Message, v.message.clone(), 0, 5));
        let lit = p.paint_scaled(&v, w, (24.0 * scale) as u32, scale).unwrap();
        assert_ne!(plain.data(), lit.data(), "scale {scale}");
        // Just inside the highlight's top edge (2 px down), above the glyphs.
        let row = (2.5 * scale).ceil() as u32;
        let px = |pm: &tiny_skia::Pixmap, x: f32| pm.pixel(x as u32, row).unwrap();
        assert_eq!(px(&plain, url.x + 1.0), px(&lit, url.x + 1.0), "the URL is untouched");
        let sel = crate::config::SELECTION_BG;
        let x_mid = msg.x + msg.edges.iter().find(|e| e.0 == 2).unwrap().1;
        let c = px(&lit, x_mid);
        assert_eq!((c.red(), c.green(), c.blue()), sel, "scale {scale}: the selection's background");
        let past = msg.x + msg.edges.iter().find(|e| e.0 == 7).unwrap().1;
        assert_eq!(px(&lit, past), px(&plain, past), "after the selection: as before");
        // A selection made on other text (the bar changed since) is not drawn.
        v.bar_sel = Some((Seg::Message, "another".into(), 0, 5));
        assert_eq!(p.paint_scaled(&v, w, (24.0 * scale) as u32, scale).unwrap().data(), plain.data());
        v.bar_sel = None;
    }
    // A line open: no segments.
    v.line = Some((':', "go".into(), 2, None));
    p.paint(&v, 800, 24).unwrap();
    assert!(p.segs.is_empty());
}

#[test]
fn t231_the_elided_message_is_what_is_drawn_and_hit() {
    let mut p = Painter::new();
    if !p.has_fonts() {
        return;
    }
    let long = format!("web: :fieldEdit: field gone; saved at /run/user/1000/web/{}.txt", "x".repeat(80));
    let v = BarView {
        mode: "NORMAL".into(),
        url: "[1] https://example.com/".into(),
        message: long.clone(),
        line: None,
        ghost: String::new(),
        flash: false,
        pending: String::new(),
        bar_sel: None,
    };
    p.paint(&v, 500, 24).unwrap();
    let msg = p.segs.iter().find(|s| s.seg == Seg::Message).unwrap();
    assert!(msg.shown.ends_with('\u{2026}'), "{}", msg.shown);
    assert!(long.starts_with(msg.shown.trim_end_matches('\u{2026}')));
}

// ---------- tokens (double click) ----------

#[test]
fn t231_double_click_selects_alphanumeric_words() {
    let word = |t: &str, at: usize| {
        let (a, b) = token_at(t, at);
        t[a..b].to_string()
    };
    let t = "saved at /run/user/1000/web/edit-3.txt now";
    assert_eq!(word(t, t.find("user").unwrap()), "user", "one path component, not the whole path");
    assert_eq!(word(t, t.find("edit").unwrap()), "edit");
    assert_eq!(word(t, t.find("3.txt").unwrap()), "3");
    let u = "[1] https://example.com/a_b?c=d#e";
    assert_eq!(word(u, u.find("example").unwrap() + 2), "example");
    assert_eq!(word(u, u.find("a_b").unwrap() + 1), "a_b", "underscore is a word character");
    assert_eq!(word(u, u.find("https").unwrap()), "https");
    let colon = u.find("://").unwrap() + 1;
    assert_eq!(token_at(u, colon), (colon, colon), "punctuation: nothing");
    let w = "hello, world";
    assert_eq!(word(w, 1), "hello");
    assert_eq!(word(w, 9), "world");
    assert_eq!(token_at(w, 5), (5, 5), "on a comma: nothing");
    assert_eq!(token_at(w, 6), (6, 6), "on a space: nothing");
    assert_eq!(token_at(w, w.len()), (w.len(), w.len()), "past the end: nothing");
    assert_eq!(token_at("é ü", 3), (3, 5), "by characters, not bytes");
}

#[test]
fn t231_clicks_count_single_double_triple_then_single() {
    let mut c = Clicks::default();
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    assert_eq!(c.press(t, 10.0, 5.0), 1);
    assert_eq!(c.press(ms(100), 11.0, 5.0), 2);
    assert_eq!(c.press(ms(200), 11.0, 6.0), 3);
    assert_eq!(c.press(ms(300), 11.0, 6.0), 1, "a fourth starts again");
    assert_eq!(c.press(ms(300 + MULTI_CLICK_MS + 1), 11.0, 6.0), 1, "too late");
    assert_eq!(c.press(ms(800), 40.0, 6.0), 1, "too far");
}

// ---------- the selection, PRIMARY and the copy (Keys) ----------

#[test]
fn t230_a_drag_selects_forward_or_backward_and_the_release_writes_primary_only() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    assert_eq!(primary(&cb).as_deref(), Some("https"));
    assert_eq!(clip(&cb).as_deref(), Some("old"), "+ untouched");
    assert_eq!(k.bar_view().bar_sel, Some((Seg::Url, shown.clone(), 4, 9)));
    // Backward.
    drag(&mut k, Seg::Url, &shown, 9, 4);
    assert_eq!(k.bar_view().bar_sel, Some((Seg::Url, shown.clone(), 4, 9)));
    // The log names the range, never the text.
    let logs: Vec<String> = std::mem::take(&mut k.effects)
        .into_iter()
        .filter_map(|e| if let Effect::Log(l) = e { Some(l) } else { None })
        .collect();
    assert_eq!(logs.last().map(String::as_str), Some("bar-select url 4..9 (5 chars)"));
    assert!(!logs.iter().any(|l| l.contains("https")));
}

#[test]
fn t232_every_press_on_the_bar_owns_its_release() {
    // The compositor sends the release to `bar_release` while `bar_pressed`: a double or triple click
    // (no drag) and a press on the mode too, so PRIMARY is written for them (found live: only drags were).
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    for clicks in [1u8, 2, 3] {
        k.bar_press(Some((Seg::Url, shown.clone(), 6, 6)), clicks);
        assert!(k.bar_pressed(), "{clicks}");
        k.bar_release();
        assert!(!k.bar_pressed(), "{clicks}");
    }
    assert_eq!(primary(&cb).as_deref(), Some(URL), "the triple click's release wrote PRIMARY");
    k.bar_press(None, 1);
    assert!(k.bar_pressed());
    k.bar_release();
    assert!(!k.bar_pressed());
}

#[test]
fn t230_a_plain_click_without_a_drag_clears() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.bar_press(Some((Seg::Url, shown.clone(), 6, 6)), 1);
    k.bar_release();
    assert_eq!(k.bar_view().bar_sel, None);
    assert!(!k.bar_selected());
    assert_eq!(primary(&cb).as_deref(), Some("https"), "PRIMARY keeps the last selection");
    // A press on the mode (no segment) clears too.
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.bar_press(None, 1);
    assert!(!k.bar_selected());
}

#[test]
fn t231_double_and_triple_click_select_a_token_and_the_full_unelided_text() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let full = "web: :fieldEdit: field gone; saved at /run/user/1000/web/field-1.txt";
    show(&mut k, full);
    let shown = "web: :fieldEdit: field gone; saved at /run/user/10\u{2026}";
    let at = shown.find("/run").unwrap() + 2;
    k.bar_press(Some((Seg::Message, shown.into(), at, at)), 2);
    k.bar_release();
    assert_eq!(
        primary(&cb).as_deref(),
        Some("run"),
        "a double click copies the word under the pointer"
    );
    k.bar_press(Some((Seg::Message, shown.into(), at, at)), 3);
    assert_eq!(
        k.bar_view().bar_sel,
        Some((Seg::Message, shown.into(), 0, shown.len())),
        "the whole segment lit"
    );
    k.bar_release();
    assert_eq!(primary(&cb).as_deref(), Some(full), "a triple click copies the full message");
    // On the URL: the URL itself, without the buffer number.
    let url = k.bar_url();
    k.bar_press(Some((Seg::Url, url.clone(), 0, 0)), 3);
    k.bar_release();
    assert_eq!(primary(&cb).as_deref(), Some(URL));
    // A double click on a space selects nothing.
    k.bar_press(Some((Seg::Url, url.clone(), 3, 3)), 2);
    assert!(!k.bar_selected());
}

#[test]
fn t233_y_copies_the_bar_selection_instead_of_the_pages() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let _ = k.buffers.tab_created(1, None);
    k.load_script_source(
        "init.js",
        r#"web.map("n", "y", () => { web.page.copy(); });"#,
        std::time::Duration::from_secs(2),
    );
    k.script_ready();
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.effects.clear();
    assert!(!tap(&mut k, KeyInput::ch('y')));
    assert_eq!(clip(&cb).as_deref(), Some("https"));
    assert_eq!(k.message, COPIED);
    assert!(!k.bar_selected(), "the selection goes");
    assert_eq!(sends(&mut k), vec![], "the page is not asked to copy");
    // Without a bar selection, `y` runs the user mapping.
    tap(&mut k, KeyInput::ch('y'));
    assert!(matches!(sends(&mut k)[..], [Command::Copy]));
}

#[test]
fn t233_ctrl_c_copies_in_normal_and_input_and_is_kept_from_the_page() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    assert!(!ctrl(&mut k, 'c'), "NORMAL: the page does not get it");
    assert_eq!(clip(&cb).as_deref(), Some("https"));
    assert_eq!(k.message, COPIED);
    assert!(!k.bar_selected());
    // INPUT.
    k.set_key_mode(KeyMode::Input);
    let cb2 = fake("old");
    k.clipboard = Some(Box::new(cb2.clone()));
    drag(&mut k, Seg::Url, &shown, 12, 19);
    assert!(!ctrl(&mut k, 'c'), "INPUT: the page does not get it");
    assert_eq!(clip(&cb2).as_deref(), Some("example"));
    assert_eq!(k.key_mode, KeyMode::Input);
    // No bar selection: Ctrl-C is the page's in INPUT as before.
    assert!(ctrl(&mut k, 'c'));
}

#[test]
fn t233_an_unreachable_clipboard_says_so() {
    let cb = unreachable_clipboard();
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    assert!(!ctrl(&mut k, 'c'));
    assert_eq!(k.message, CLIPBOARD_UNREACHABLE);
}

#[test]
fn t233_a_sticky_message_is_copied_before_the_key_could_clear_it() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    k.run_command_line("echo saved at /tmp/web-edit-1.txt");
    let m = k.message.clone();
    assert_eq!(m, "saved at /tmp/web-edit-1.txt");
    k.bar_press(Some((Seg::Message, m.clone(), 0, 0)), 3);
    k.bar_release();
    // Another key first (it ends the sticky protection; the message stays shown).
    tap(&mut k, KeyInput::ch('j'));
    assert!(k.bar_selected());
    assert!(!tap(&mut k, KeyInput::ch('y')));
    assert_eq!(clip(&cb).as_deref(), Some(m.as_str()));
}

#[test]
fn t234_esc_in_normal_clears_and_does_not_end_the_search() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    k.search.session = true;
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.effects.clear();
    assert!(!esc(&mut k));
    assert!(!k.bar_selected());
    assert_eq!(sends(&mut k), vec![], "no find-clear");
    assert!(k.search.session);
    // The next Esc is T7's.
    esc(&mut k);
    assert_eq!(sends(&mut k), vec![Command::FindClear]);
}

#[test]
fn t234_mode_changes_line_opening_and_text_changes_clear() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let shown = k.bar_url();
    // INPUT: Esc Esc (the mode change) clears.
    k.set_key_mode(KeyMode::Input);
    drag(&mut k, Seg::Url, &shown, 4, 9);
    esc(&mut k);
    esc(&mut k);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(!k.bar_selected());
    // `:` opens the line.
    drag(&mut k, Seg::Url, &shown, 4, 9);
    tap(&mut k, KeyInput::ch(':'));
    assert!(!k.bar_selected());
    esc(&mut k);
    // The URL changes (a navigation, another buffer).
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.url = "https://other.test/".into();
    k.bar_after_event();
    assert!(!k.bar_selected());
    // A new message replaces the selected one.
    show(&mut k, "first");
    k.bar_press(Some((Seg::Message, "first".into(), 0, 0)), 3);
    k.bar_release();
    show(&mut k, "first");
    assert!(k.bar_selected(), "the same message keeps it");
    show(&mut k, "second");
    assert!(!k.bar_selected());
    // A click on the page (input.rs calls bar_clear).
    let shown = k.bar_url();
    drag(&mut k, Seg::Url, &shown, 4, 9);
    k.bar_clear();
    assert!(!k.bar_selected());
}

#[test]
fn t238_only_a_left_press_on_the_bar_in_normal_is_the_bars() {
    const LEFT: u32 = 0x110;
    assert!(bar_takes_press(true, false, false, Region::Bar, LEFT));
    assert!(!bar_takes_press(true, false, false, Region::Page, LEFT), "the page");
    assert!(!bar_takes_press(true, false, true, Region::Bar, LEFT), "a popup over the bar");
    assert!(
        !bar_takes_press(false, false, false, Region::Bar, LEFT),
        "a line or the picker open"
    );
    assert!(!bar_takes_press(true, true, false, Region::Bar, LEFT), "a drag from the page");
    assert!(!bar_takes_press(true, false, false, Region::Bar, 0x111), "the right button");
}

// ---------- :messages ----------

#[test]
fn t235_messages_are_recorded_newest_first_full_and_capped() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    run(&mut k, "messages");
    assert_eq!(k.vim_mode, VimMode::Normal, "none yet: no picker");
    assert_eq!(k.message, NO_MESSAGES);
    let long = format!("web: something long {}", "z".repeat(400));
    show(&mut k, "one");
    show(&mut k, &long);
    show(&mut k, "");
    show(&mut k, "three");
    run(&mut k, "messages");
    assert_eq!(k.vim_mode, VimMode::Pick);
    let labels: Vec<String> = k.picker.as_ref().unwrap().matches().map(|r| r.label.clone()).collect();
    assert_eq!(labels, vec!["three".to_string(), long.clone(), "one".into(), NO_MESSAGES.into()]);
    assert!(k.pick_log().contains("pick messages [1/4 of 4]"), "{}", k.pick_log());
    // The filter matches the full text.
    type_str(&mut k, "something");
    assert!(k.pick_log().contains("[1/1 of 4]"), "{}", k.pick_log());
    esc(&mut k);
    for i in 0..MESSAGE_LIST_MAX + 5 {
        show(&mut k, &format!("m{i}"));
    }
    assert_eq!(k.barcopy.messages.list().count(), MESSAGE_LIST_MAX);
    assert_eq!(k.barcopy.messages.list().next().map(String::as_str), Some("m104"));
}

#[test]
fn t235_messages_with_a_filter_and_from_the_picker() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    show(&mut k, "alpha");
    show(&mut k, "beta");
    run(&mut k, "messages alp");
    assert!(k.pick_log().contains("[1/1 of 2]"), "{}", k.pick_log());
    // A message shown beside the filter line (T169) is recorded too.
    k.pick_msg = "web: nothing to delete in messages".into();
    k.bar_after_event();
    assert_eq!(
        k.barcopy.messages.list().next().map(String::as_str),
        Some("web: nothing to delete in messages")
    );
}

#[test]
fn t236_enter_copies_the_full_message_and_closes() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    let long = format!("saved at /tmp/{}", "q".repeat(300));
    show(&mut k, &long);
    run(&mut k, "messages");
    enter(&mut k);
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert_eq!(clip(&cb).as_deref(), Some(long.as_str()));
    assert_eq!(k.message, COPIED);
}

#[test]
fn t237_ctrl_y_copies_a_message_and_stays() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    show(&mut k, "first");
    show(&mut k, "second");
    run(&mut k, "messages");
    tap(&mut k, KeyInput::sym(Keysym::Down));
    ctrl(&mut k, 'y');
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert_eq!(clip(&cb).as_deref(), Some("first"));
    assert_eq!(pick_msg(&k), COPIED);
    // No row matches: nothing.
    type_str(&mut k, "zzzz");
    let cb2 = fake("kept");
    k.clipboard = Some(Box::new(cb2.clone()));
    ctrl(&mut k, 'y');
    assert_eq!(clip(&cb2).as_deref(), Some("kept"));
    assert_eq!(k.vim_mode, VimMode::Pick);
}

#[test]
fn t235_messages_is_a_completed_command() {
    assert!(COMMAND_NAMES.contains(&"messages"));
}

// ---------- <C-y> in every picker ----------

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("web-c-barcopy-{}-{tag}", std::process::id()));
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

/// `<C-y>` on the selected row: what `+` got; the picker stays open with `Copied to clipboard`.
fn yank_row(k: &mut Keys, cb: &super::c6_tests::FakeClipboard) -> String {
    assert_eq!(k.vim_mode, VimMode::Pick);
    ctrl(k, 'y');
    assert_eq!(k.vim_mode, VimMode::Pick, "the picker stays");
    assert_eq!(pick_msg(k), COPIED);
    clip(cb).unwrap_or_default()
}

fn on_disk(tag: &str, cb: &super::c6_tests::FakeClipboard) -> (Dir, Keys) {
    let d = Dir::new(tag);
    let mut k = Keys::new(Some(d.0.clone()), "file:///help.html".into(), None);
    k.clipboard = Some(Box::new(cb.clone()));
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    (d, k)
}

#[test]
fn t237_history_and_bookmarks_copy_the_full_url() {
    let cb = fake("old");
    let (d, mut k) = on_disk("hist", &cb);
    std::fs::write(d.0.join("history"), "1000\thttps://a.test/long/path?q=1\tSite A\n").unwrap();
    run(&mut k, "historySearch");
    assert_eq!(yank_row(&mut k, &cb), "https://a.test/long/path?q=1");
    esc(&mut k);
    k.url = "https://b.test/page".into();
    k.title = "B".into();
    run(&mut k, "bookmarkAdd");
    run(&mut k, "bookmarkSearch");
    assert_eq!(yank_row(&mut k, &cb), "https://b.test/page");
}

#[test]
fn t237_buffers_copy_the_url_or_the_label() {
    let cb = fake("old");
    let (_d, mut k) = on_disk("buf", &cb);
    k.url = "https://one.test/".into();
    k.open_buffer("https://two.test/x");
    assert_eq!(k.buffers.tab_created(2, Some(1)), TabCreated::Buffer(2));
    run(&mut k, "ls");
    // Buffer 1 (not current): its saved URL.
    assert_eq!(yank_row(&mut k, &cb), "https://one.test/");
    // Buffer 2 (current).
    tap(&mut k, KeyInput::sym(Keysym::Down));
    assert_eq!(yank_row(&mut k, &cb), "https://two.test/x");
    esc(&mut k);
    // A buffer with no URL: its label.
    k.url.clear();
    run(&mut k, "ls");
    tap(&mut k, KeyInput::sym(Keysym::Down));
    let label = k.picker.as_ref().unwrap().selected_row().unwrap().label.clone();
    assert_eq!(yank_row(&mut k, &cb), label);
}

#[test]
fn t237_popups_copy_the_url_or_the_label() {
    let cb = fake("old");
    let (_d, mut k) = on_disk("pop", &cb);
    let bp = |popup, url: &str| BlockedPopup {
        popup,
        url: url.into(),
        name: String::new(),
        in_frame: false,
    };
    k.popup_blocked(1, bp(1, "https://idp.test/x"));
    k.popup_blocked(1, bp(2, ""));
    run(&mut k, "popupSearch");
    assert_eq!(yank_row(&mut k, &cb), "(no URL)", "newest first; no URL: the label");
    tap(&mut k, KeyInput::sym(Keysym::Down));
    assert_eq!(yank_row(&mut k, &cb), "https://idp.test/x");
}

#[test]
fn t237_notifications_copy_title_and_body() {
    let cb = fake("old");
    let (_d, mut k) = on_disk("notif", &cb);
    let note = |title: &str, body: &str| crate::notify::Note {
        title: title.into(),
        body: body.into(),
        tag: String::new(),
        origin: "https://chat.test".into(),
    };
    k.notified(1, note("Ping", "lunch?"));
    k.notified(1, note("", "body only"));
    k.notified(1, note("title only", ""));
    run(&mut k, "notifications");
    assert_eq!(yank_row(&mut k, &cb), "title only");
    tap(&mut k, KeyInput::sym(Keysym::Down));
    assert_eq!(yank_row(&mut k, &cb), "body only");
    tap(&mut k, KeyInput::sym(Keysym::Down));
    assert_eq!(yank_row(&mut k, &cb), "Ping: lunch?");
}

#[test]
fn t237_the_file_chooser_copies_the_full_path() {
    let cb = fake("old");
    let (d, mut k) = on_disk("file", &cb);
    std::fs::write(d.0.join("a.txt"), "x").unwrap();
    k.effects.clear();
    k.file_dialog(1, 7, crate::protocol::DialogMode::Open, "", &d.0.to_string_lossy(), vec![]);
    type_str(&mut k, "a.txt");
    assert_eq!(yank_row(&mut k, &cb), d.0.join("a.txt").to_string_lossy());
    assert!(k.filedlg.is_some(), "the chooser stays");
}

#[test]
fn t237_a_p_mapping_on_ctrl_y_comes_first_and_null_switches_it_off() {
    let cb = fake("old");
    let mut k = keys_with(&cb);
    show(&mut k, "hello there");
    assert!(
        k.load_script_source(
            "init.js",
            r#"web.map("p", "<C-y>", row => web.cmd("echo " + row.source + " " + row.message + " " + row.label));"#,
            BUDGET
        ),
        "{}",
        k.message
    );
    run(&mut k, "messages");
    ctrl(&mut k, 'y');
    assert_eq!(clip(&cb).as_deref(), Some("old"), "the built-in did not run");
    assert_eq!(pick_msg(&k), "messages hello there hello there");
    esc(&mut k);
    assert!(
        k.load_script_source("init.js", r#"web.map("p", "<C-y>", null);"#, BUDGET),
        "{}",
        k.message
    );
    run(&mut k, "messages");
    ctrl(&mut k, 'y');
    assert_eq!(clip(&cb).as_deref(), Some("old"), "switched off: nothing");
}
