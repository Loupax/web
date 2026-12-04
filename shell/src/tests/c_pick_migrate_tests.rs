//! C-PICK-MIGRATE (KEYS.md "Help and interactive page windows", T250-T259; issue #806 and the review of
//! #818): `:help` as the real help page in an interactive floating window over the whole page area, in an
//! unlisted buffer; interactive page windows; and the built-in pickers drawn by the floating windows. Each
//! test names its row.

use smithay::input::keyboard::Keysym;

use crate::buffers::TabCreated;
use crate::config::{PICKER_MAX_ROWS, PICKER_ROW_H};
use crate::float::{Geom, Look};
use crate::keys::*;
use crate::layout::Layout;
use crate::picker::overlay_rect;
use crate::protocol::Command;

use super::c_script_tests::{press, sent, shell, type_line};

const PAGE: &str = "https://a.test/";
const HELP: &str = "file:///run/user/1000/web-1/help.html";

/// (windows, buffers, focused).
fn floats(k: &Keys) -> (usize, usize, Option<u64>) {
    let f = k.floats.borrow();
    (f.window_count(), f.buffer_count(), f.focused())
}

fn ctrl(c: char) -> KeyInput {
    KeyInput::ch(c).ctrl()
}

/// A shell whose buffer 1 (tab 1) shows `PAGE`, with `src` as init.js and `HELP` as the help page.
fn help_shell(src: &str) -> Keys {
    let mut k = shell(src);
    k.help_url = HELP.into();
    k.script_ready();
    k.effects.clear();
    k
}

/// `:help`, and its page created as tab `tab` (the host's answer to its `new-tab`). Returns its buffer.
fn open_help(k: &mut Keys, tab: u64) -> u32 {
    k.effects.clear();
    type_line(k, "help");
    let req = sent(k)
        .into_iter()
        .find_map(|c| match c {
            Command::NewTab { req, url } => {
                assert_eq!(url.as_deref(), Some(HELP), "the real help page is loaded");
                Some(req)
            }
            _ => None,
        })
        .expect("a new-tab for the help page");
    let TabCreated::Buffer(n) = k.buffers.tab_created(tab, Some(req)) else {
        panic!("the help's page is its buffer's")
    };
    n
}

// ---------- :help ----------

#[test]
fn t250_help_opens_the_real_page_in_a_window_over_the_whole_page_area() {
    let mut k = help_shell("");
    let n = open_help(&mut k, 7);
    let (win, num) = k.help.expect("the help window");
    assert_eq!(num, n);
    assert_eq!(
        floats(&k),
        (1, 0, Some(win)),
        "one window, focused, on a page buffer (no text buffer)"
    );
    {
        let f = k.floats.borrow();
        let w = f.win(win).unwrap();
        assert_eq!(
            w.geom,
            Geom {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0
            },
            "the whole page area"
        );
        assert!(!w.border && w.title.is_empty() && w.interactive && w.focusable);
        let l = Layout::new(1000, 824);
        assert_eq!(f.inner_rect(&l, win), Some(l.page()), "its page fills the page area; the bar stays");
    }
    assert_eq!(
        k.buffers.current, n,
        "the help's buffer is current while its window has the keyboard"
    );
    assert_eq!(k.main_buffer(), 1, "buffer 1 stays on screen under it");
    assert_eq!(k.buffers.get(1).unwrap().url, PAGE, "buffer 1 was not navigated");
    assert_eq!(k.bar_view().mode, "NORMAL", "keys are a page's, not FLOAT");
    assert!(!k.float_focused());
    // `:help` again: the same window has the keyboard, no second page.
    type_line(&mut k, "help");
    assert!(!sent(&mut k).iter().any(|c| matches!(c, Command::NewTab { .. })));
    assert_eq!(floats(&k).0, 1);
}

#[test]
fn t251_the_help_has_a_pages_keys_and_esc_does_not_close_it() {
    let mut k = help_shell("");
    open_help(&mut k, 7);
    k.effects.clear();
    // j scrolls the help's page (the host shows the help's tab: page commands and keys go there).
    press(&mut k, KeyInput::ch('j'));
    assert!(
        k.effects.iter().any(|e| matches!(e, Effect::KeyDown(_) | Effect::Wheel(_))),
        "j scrolled the page: {:?}",
        k.effects
    );
    // Esc keeps its job: NORMAL's Esc does nothing to the window.
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(
        k.help.is_some_and(|(w, _)| k.floats.borrow().win(w).is_some()),
        "Esc did not close it"
    );
    // `/` searches the help's page.
    press(&mut k, KeyInput::ch('/'));
    assert_eq!(k.vim_mode, VimMode::Search);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.vim_mode, VimMode::Normal);
    // `i` enters INPUT; Esc Esc leaves it; the window stays open through all of it.
    press(&mut k, KeyInput::ch('i'));
    assert_eq!(k.key_mode, KeyMode::Input);
    let now = std::time::Instant::now();
    let esc = KeyInput::sym(Keysym::Escape);
    for _ in 0..2 {
        k.key(esc.sym.raw(), true, &esc, now);
        k.key(esc.sym.raw(), false, &esc, now);
    }
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(k.help.is_some_and(|(w, _)| k.floats.borrow().win(w).is_some()));
}

#[test]
fn t252_q_closes_the_help_and_its_page() {
    let mut k = help_shell("");
    let n = open_help(&mut k, 7);
    k.effects.clear();
    type_line(&mut k, "q");
    assert_eq!(floats(&k), (0, 0, None), "the window is gone");
    assert!(k.help.is_none());
    let cmds = sent(&mut k);
    assert!(cmds.contains(&Command::CloseTab { tab: 7 }), "the help's page is closed: {cmds:?}");
    assert!(cmds.contains(&Command::ShowTab { tab: 1 }), "buffer 1 is shown again: {cmds:?}");
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Back | Command::Open { .. })),
        "no back, no open: {cmds:?}"
    );
    assert!(!k.effects.contains(&Effect::Quit), "web did not quit");
    assert!(k.buffers.get(n).is_none(), "its buffer went");
    assert_eq!((k.buffers.current, k.url.as_str()), (1, PAGE));
    // With no window, `:q` quits (the old help_url case is gone: on the help page's URL too).
    k.url = HELP.into();
    type_line(&mut k, "q");
    assert!(k.effects.contains(&Effect::Quit));
}

#[test]
fn t253_the_helps_buffer_is_unlisted() {
    let mut k = help_shell("");
    type_line(&mut k, "new https://b.test/");
    let _ = k.buffers.tab_created(2, Some(1));
    type_line(&mut k, "b 1");
    assert_eq!(k.buffers.alternate, Some(2));
    let n = open_help(&mut k, 7);
    // Not in :ls, nor in web.buffers.list(), nor matched by :b <partial>.
    let nums: Vec<u32> = crate::buffers::infos(&k.buffers).iter().map(|b| b.number).collect();
    assert_eq!(nums, vec![1, 2]);
    assert_eq!(crate::buffers::rows(&k.buffers).len(), 2);
    k.buffers.get_mut(n).unwrap().title = "web help".into();
    assert!(k.buffers.matching("help").is_empty());
    // :bn / :bp skip it (from it: the first / last listed buffer).
    assert_eq!(k.buffers.step(1, 1), 2);
    assert_eq!(k.buffers.step(2, 1), 1);
    assert_eq!(k.buffers.step(n, 1), 1);
    assert_eq!(k.buffers.step(n, -1), 2);
    // Opening it changed no alternate, so Ctrl-^ (`:bufferAlternate`) never reaches it.
    assert_eq!(k.buffers.alternate, Some(2));
    type_line(&mut k, "q");
    assert_eq!((k.buffers.current, k.buffers.alternate), (1, Some(2)), "as before :help");
}

#[test]
fn t254_the_page_underneath_is_untouched() {
    let mut k = help_shell("");
    k.search.query = Some("needle".into());
    open_help(&mut k, 7);
    k.effects.clear();
    press(&mut k, KeyInput::ch('j'));
    press(&mut k, ctrl('d'));
    // Only the help's tab is shown; nothing names buffer 1's page.
    let cmds = sent(&mut k);
    assert!(!cmds
        .iter()
        .any(|c| matches!(c, Command::ShowTab { tab: 1 } | Command::Open { .. } | Command::Back)));
    type_line(&mut k, "q");
    let b = k.buffers.get(1).unwrap();
    assert_eq!((b.url.as_str(), k.url.as_str()), (PAGE, PAGE), "buffer 1 is where it was");
    assert_eq!(k.search.query.as_deref(), Some("needle"), "buffer 1's search came back with it");
}

// ---------- interactive page windows ----------

const TWO: &str = r#"
let w = null;
web.command("Open", (a) => {
  try { w = web.win.open(Number(a[0]), a[1] ? JSON.parse(a[1]) : {}); web.cmd("echo opened " + w.id); }
  catch (e) { web.cmd("echo " + e.name + ": " + e.message); }
});
web.command("Blur", () => w.blur());
web.command("Set", (a) => { try { w.setBuffer(Number(a[0])); web.cmd("echo set"); } catch (e) { web.cmd("echo " + e.name + ": " + e.message); } });
"#;

/// Buffer 1 on screen (tab 1), buffer 2 in the background (tab 2).
fn two_buffers() -> Keys {
    let mut k = help_shell(TWO);
    type_line(&mut k, "new https://b.test/");
    let _ = k.buffers.tab_created(2, Some(1));
    k.url = "https://b.test/".into();
    type_line(&mut k, "b 1");
    k.effects.clear();
    k
}

#[test]
fn t255_an_interactive_page_window_makes_its_buffer_current_while_it_has_the_keyboard() {
    let mut k = two_buffers();
    type_line(&mut k, "Open 2");
    assert!(k.message.starts_with("opened"), "{}", k.message);
    let win = k.floats.borrow().focused().unwrap();
    assert_eq!(k.floats.borrow().interactive_page(win), Some(2), "interactive by default");
    assert_eq!((k.buffers.current, k.main_buffer()), (2, 1));
    assert_eq!(k.url, "https://b.test/");
    assert!(
        sent(&mut k).contains(&Command::ShowTab { tab: 2 }),
        "the host shows (and focuses) its page"
    );
    assert_eq!(k.bar_view().mode, "NORMAL");
    // Esc is NORMAL's: the window stays.
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(k.floats.borrow().win(win).is_some());
    // The keyboard leaves it (blur): buffer 1 is current again; the window stays open.
    type_line(&mut k, "Blur");
    assert_eq!((k.buffers.current, k.url.as_str()), (1, PAGE));
    assert!(k.floats.borrow().win(win).is_some());
    assert_eq!(k.buffers.alternate, Some(2), "the alternate is as it was");
    // A click inside it gives it the keyboard back and goes on to its page; a click on the page area
    // outside it takes the keyboard back to buffer 1.
    let l = Layout::new(1000, 824);
    assert!(!k.float_click(&l, (500.0, 400.0).into()), "the press is its page's");
    assert_eq!(k.buffers.current, 2);
    assert!(!k.float_click(&l, (5.0, 5.0).into()));
    assert_eq!(k.buffers.current, 1);
    assert!(k.floats.borrow().win(win).is_some(), "outside: not closed");
    // Its 1 px border is the window's own: kept from every page.
    let r = k.floats.borrow().rect(&l, win).unwrap();
    assert!(k.float_click(&l, (r.loc.x as f64 + 0.5, r.loc.y as f64 + 0.5).into()));
    // :q with it focused closes it; buffer 1 again.
    type_line(&mut k, "q");
    assert!(k.floats.borrow().win(win).is_none());
    assert_eq!(k.buffers.current, 1);
    assert!(!k.effects.contains(&Effect::Quit));
    // `interactive: false` is C-FLOATPAGE's picture: the window takes the keys (FLOAT) and Esc closes it.
    type_line(&mut k, r#"Open 2 {"interactive":false}"#);
    assert_eq!(k.bar_view().mode, "FLOAT");
    assert_eq!(k.buffers.current, 1);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(floats(&k).0, 0);
    // The buffer on screen cannot be shown live in a window (one page, one place).
    type_line(&mut k, "Open 1");
    assert!(k.message.contains("TypeError") && k.message.contains("on screen"), "{}", k.message);
    type_line(&mut k, "Open 2");
    type_line(&mut k, "Set 1");
    assert!(k.message.contains("TypeError") && k.message.contains("on screen"), "{}", k.message);
}

#[test]
fn t256_switching_buffers_in_an_interactive_window_shows_them_there() {
    let mut k = two_buffers();
    type_line(&mut k, "new https://c.test/");
    let _ = k.buffers.tab_created(3, Some(2));
    type_line(&mut k, "b 1");
    type_line(&mut k, "Open 2");
    let win = k.floats.borrow().focused().unwrap();
    type_line(&mut k, "b 3");
    assert_eq!(k.floats.borrow().interactive_page(win), Some(3), "the window shows buffer 3 now");
    assert_eq!((k.buffers.current, k.main_buffer()), (3, 1));
    // The buffer under it: the window closes (one page cannot be in two places).
    type_line(&mut k, "b 1");
    assert!(k.floats.borrow().win(win).is_none());
    assert_eq!((k.buffers.current, k.main_buffer()), (1, 1));
    // A window whose buffer is killed closes.
    type_line(&mut k, "Open 2");
    let win = k.floats.borrow().focused().unwrap();
    type_line(&mut k, "Blur");
    type_line(&mut k, "bd 2");
    let _ = k.floats.borrow_mut().focus(win);
    k.float_sync();
    assert!(k.floats.borrow().win(win).is_none());
    assert_eq!(k.buffers.current, 1);
}

// ---------- the pickers on the floating windows ----------

#[test]
fn t257_the_picker_is_a_docked_floating_window_above_the_bar() {
    let mut k = shell("");
    let l = Layout::new(1000, 824);
    assert_eq!(k.pick_float_sync(&l), None, "no picker: no window");
    type_line(&mut k, "ls");
    assert_eq!(k.vim_mode, VimMode::Pick);
    let win = k.pick_float_sync(&l).expect("the picker's window");
    let (_, buf) = k.pick_win.unwrap();
    {
        let f = k.floats.borrow();
        let w = f.win(win).unwrap();
        assert_eq!(w.dock, Some(2), "the header plus its one row");
        assert!(!w.focusable && !w.border && w.z == i32::MAX && !w.script);
        assert_eq!(f.focused(), None, "it never takes the keyboard: the keys are PICK's");
        assert_eq!(f.rect(&l, win), overlay_rect(&l, 1), "where C-PICK drew its list");
        let b = f.buf(buf).unwrap();
        let Look::Picker { head } = &b.look else { panic!("{:?}", b.look) };
        let head: Vec<&str> = head.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(head, vec!["PICK", "buffers", "1/1"]);
        assert_eq!(b.lines.len(), 1);
        assert_eq!(b.selected, Some(0));
    }
    assert_eq!(k.float_log(), "", "the bar's log names it as `pick`, not among the floats");
    assert!(k.pick_log().starts_with(" pick buffers [1/1 of 1]"), "{}", k.pick_log());
    // Its rectangle is what a click is tested against (T66).
    let r = k.pick_rect(&l).unwrap();
    assert_eq!(r.loc.y + r.size.h, l.bar().unwrap().loc.y, "right above the bar");
    // Esc: the picker closes, and with it its window and buffer.
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.pick_float_sync(&l), None);
    assert_eq!(floats(&k), (0, 0, None));
    assert!(k.pick_win.is_none());
}

/// A history file of `n` pages in a fresh directory.
struct Dir(std::path::PathBuf);

impl Dir {
    fn with_pages(tag: &str, n: usize) -> Dir {
        let d = std::env::temp_dir().join(format!("web-c-pick-migrate-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let text: String = (0..n).map(|i| format!("{}\thttps://p{i}.test/\tPage {i}\n", 1000 + i)).collect();
        std::fs::write(d.join("history"), text).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn t258_the_picker_window_follows_the_filter_selection_and_scroll() {
    let d = Dir::with_pages("follow", 30);
    let mut k = Keys::new(Some(d.0.clone()), String::new(), None);
    let l = Layout::new(1000, 824);
    type_line(&mut k, "historySearch");
    k.pick_float_sync(&l);
    let (win, buf) = k.pick_win.unwrap();
    let rows = |k: &Keys| -> (Vec<String>, Option<usize>, Option<usize>) {
        let f = k.floats.borrow();
        let b = f.buf(buf).unwrap();
        let labels = b.lines.iter().map(|l| l[0].text.clone()).collect();
        (labels, b.selected, f.win(win).unwrap().dock)
    };
    let (labels, sel, dock) = rows(&k);
    assert_eq!(labels.len(), PICKER_MAX_ROWS, "at most PICKER_MAX_ROWS rows are in the buffer");
    assert_eq!((sel, dock), (Some(0), Some(PICKER_MAX_ROWS + 1)));
    // Ctrl-n past the last row shown scrolls: the buffer holds the rows shown, the selection at the bottom.
    for _ in 0..PICKER_MAX_ROWS {
        press(&mut k, ctrl('n'));
    }
    k.pick_float_sync(&l);
    let (labels2, sel, _) = rows(&k);
    assert_eq!(sel, Some(PICKER_MAX_ROWS - 1));
    assert_eq!(labels2[0], labels[1], "scrolled by one");
    // The details are the URLs, dimmed by the picker's look (span 1).
    assert!(k.floats.borrow().buf(buf).unwrap().lines[0][1].text.starts_with("https://p"));
    // A filter: fewer rows, a shorter window, the best match selected.
    for c in "Page 7".chars() {
        press(&mut k, if c == ' ' { KeyInput::sym(Keysym::space) } else { KeyInput::ch(c) });
    }
    k.pick_float_sync(&l);
    let (labels3, sel, dock) = rows(&k);
    assert_eq!(labels3[0], "Page 7");
    assert_eq!(sel, Some(0));
    assert_eq!(dock, Some(labels3.len() + 1));
    let r = k.floats.borrow().rect(&l, win).unwrap();
    assert_eq!(r.size.h, (labels3.len() as i32 + 1) * PICKER_ROW_H);
    // A short page: fewer rows than PICKER_MAX_ROWS, as C-PICK's `room`.
    press(&mut k, ctrl('u'));
    let short = Layout::new(400, 24 + 5 * PICKER_ROW_H + 3);
    k.pick_float_sync(&short);
    assert_eq!(rows(&k).0.len(), 4);
    // Enter runs the row: the picker and its window go.
    press(&mut k, KeyInput::sym(Keysym::Return));
    assert!(sent(&mut k).iter().any(|c| matches!(c, Command::Open { .. })));
    assert_eq!(k.pick_float_sync(&l), None);
    assert_eq!(floats(&k), (0, 0, None));
}

#[test]
fn t259_the_pickers_window_is_the_shells_own() {
    // A script window is focused; `:ls` from its `:` line opens the picker over it, which takes the keys.
    let mut k = shell(
        r#"
        const b = web.buffers.create();
        web.command("Open", () => web.win.open(b, { zIndex: 1000000 }));
        web.command("Steal", (a) => { try { web.win.open({ id: Number(a[0]) }); web.cmd("echo opened"); } catch (e) { web.cmd("echo " + e.message); } });
        web.command("StealPage", (a) => { try { web.win.open(Number(a[0])); web.cmd("echo opened"); } catch (e) { web.cmd("echo " + e.message); } });
        "#,
    );
    let l = Layout::new(1000, 824);
    type_line(&mut k, "Open");
    let script_win = k.floats.borrow().focused().unwrap();
    type_line(&mut k, "ls");
    assert_eq!(k.vim_mode, VimMode::Pick);
    let win = k.pick_float_sync(&l).unwrap();
    let order = k.floats.borrow().stacking();
    assert_eq!(order.last(), Some(&win), "the picker is on top of every script window");
    assert_eq!(
        k.floats.borrow().focused(),
        Some(script_win),
        "the script window keeps its focus underneath"
    );
    press(&mut k, ctrl('n'));
    assert_eq!(k.vim_mode, VimMode::Pick, "keys go to the picker");
    press(&mut k, KeyInput::sym(Keysym::Escape));
    k.pick_float_sync(&l);
    assert_eq!(k.floats.borrow().focused(), Some(script_win), "back to the script window");
    assert_eq!(k.floats.borrow().stacking(), vec![script_win], "the picker's window went with it");
    // A script cannot show the shell's own buffers: a shell text buffer (as the picker's) and `:help`'s
    // unlisted page.
    let shell_buf = k.floats.borrow_mut().create_buf(Default::default(), false).unwrap();
    type_line(&mut k, &format!("Steal {shell_buf}"));
    assert!(k.message.contains("is closed"), "{}", k.message);
    k.help_url = "file:///help.html".into();
    type_line(&mut k, "help");
    let (help, help_num) = k.help.unwrap();
    type_line(&mut k, &format!("StealPage {help_num}"));
    assert!(k.message.contains("no page buffer"), "{}", k.message);
    assert_eq!(k.floats.borrow().window_count(), 2);
    // `:source` keeps the shell's windows (`:help`) and removes the script's.
    k.floats.borrow_mut().close_script_owned();
    assert_eq!(k.floats.borrow().stacking(), vec![help]);
}
