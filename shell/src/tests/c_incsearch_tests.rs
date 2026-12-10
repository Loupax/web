//! C-INCSEARCH: live incremental search preview for `/` and `:regex` behind
//! `web.settings.incsearch` (default `false`).

use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::keys::*;
use crate::protocol::{Command, FindDir};
use crate::statusbar::Painter;

use super::c_script_map_tests::shell;
use super::c_script_modules_tests::{run, Config};
use super::c_script_tests::type_line;

fn tap(k: &mut Keys, key: KeyInput) {
    let code = key.sym.raw();
    let t = Instant::now();
    k.key(code, true, &key, t);
    k.key(code, false, &key, t);
}

fn type_str(k: &mut Keys, s: &str) {
    for c in s.chars() {
        tap(k, KeyInput::ch(c));
    }
}

fn effects(k: &mut Keys) -> Vec<Effect> {
    let mut v = std::mem::take(&mut k.effects);
    for e in &mut v {
        if let Effect::Send(Command::Find { id, .. }) = e {
            *id = 0;
        }
    }
    v
}

fn preview_literal(query: &str, match_case: bool) -> Effect {
    Effect::Send(Command::Find {
        id: 0,
        query: query.into(),
        dir: FindDir::Next,
        match_case,
        screen_top: true,
        regex: false,
        flags: String::new(),
        preview: true,
    })
}

fn committed_literal(query: &str, match_case: bool) -> Effect {
    Effect::Send(Command::Find {
        id: 0,
        query: query.into(),
        dir: FindDir::Next,
        match_case,
        screen_top: true,
        regex: false,
        flags: String::new(),
        preview: false,
    })
}

fn preview_regex(pattern: &str, flags: &str) -> Effect {
    Effect::Send(Command::Find {
        id: 0,
        query: pattern.into(),
        dir: FindDir::Next,
        match_case: false,
        screen_top: true,
        regex: true,
        flags: flags.into(),
        preview: true,
    })
}

fn committed_regex(pattern: &str, flags: &str) -> Effect {
    Effect::Send(Command::Find {
        id: 0,
        query: pattern.into(),
        dir: FindDir::Next,
        match_case: false,
        screen_top: true,
        regex: true,
        flags: flags.into(),
        preview: false,
    })
}

#[test]
fn setting_defaults_false_validates_boolean_and_resets_on_source() {
    let mut k = shell(r#"web.command("V", () => web.cmd("echo " + web.settings.incsearch));"#);
    assert_eq!(run(&mut k, "V"), "false");

    // Non-boolean values throw TypeError and leave the setting unchanged.
    for bad in ["1", "0", "\"true\"", "null", "undefined", "{}"] {
        let mut k = shell(&format!(
            "web.settings.incsearch = true;\nlet err = null;\n\
             try {{ web.settings.incsearch = {bad}; }} catch (e) {{ err = e; }}\n\
             web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err && err.message, web.settings.incsearch].join(\"|\")));"
        ));
        assert_eq!(
            run(&mut k, "V"),
            "true|web.settings.incsearch must be true or false|true",
            "bad={bad}"
        );
    }

    // `:source` resets `web.settings.incsearch` back to `false` when `init.js` no longer sets it.
    let c = Config::new("incsearch");
    c.write(
        "profiles/p/init.js",
        "web.settings.incsearch = true;\nweb.command(\"V\", () => web.cmd(\"echo \" + web.settings.incsearch));\n",
    );
    let mut k = c.shell("p");
    assert_eq!(run(&mut k, "V"), "true");
    c.write(
        "profiles/p/init.js",
        "web.command(\"V\", () => web.cmd(\"echo \" + web.settings.incsearch));\n",
    );
    type_line(&mut k, "source");
    assert_eq!(run(&mut k, "V"), "false");
}

#[test]
fn disabled_by_default_sends_no_preview_while_typing() {
    let mut k = shell("");
    tap(&mut k, KeyInput::ch('/'));
    type_str(&mut k, "hello");
    assert!(effects(&mut k).is_empty(), "no preview when incsearch is off");
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(effects(&mut k).is_empty(), "Esc sends no FindCancel when incsearch is off");

    tap(&mut k, KeyInput::ch(':'));
    type_str(&mut k, "regex /foo");
    assert!(effects(&mut k).is_empty(), "no :regex preview when incsearch is off");
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(effects(&mut k).is_empty());
}

#[test]
fn parse_regex_preview_starts_immediately_after_opening_delimiter() {
    assert_eq!(parse_regex_preview(""), RegexPreview::Empty);
    assert_eq!(parse_regex_preview("   "), RegexPreview::Empty);
    assert_eq!(parse_regex_preview("foo"), RegexPreview::Empty);
    assert_eq!(parse_regex_preview(r"\d+"), RegexPreview::Empty);
    assert_eq!(parse_regex_preview("/"), RegexPreview::Empty);
    assert_eq!(parse_regex_preview("//"), RegexPreview::Empty);

    // Unclosed delimiter previews immediately (including trailing spaces inside pattern).
    assert_eq!(
        parse_regex_preview("/f"),
        RegexPreview::Pattern {
            pattern: "f".into(),
            flags: String::new(),
        }
    );
    assert_eq!(
        parse_regex_preview("/foo "),
        RegexPreview::Pattern {
            pattern: "foo ".into(),
            flags: String::new(),
        }
    );
    assert_eq!(
        parse_regex_preview("#a/b/c"),
        RegexPreview::Pattern {
            pattern: "a/b/c".into(),
            flags: String::new(),
        }
    );
    assert_eq!(
        parse_regex_preview(r"/a\/b\d+"),
        RegexPreview::Pattern {
            pattern: r"a/b\d+".into(),
            flags: String::new(),
        }
    );

    // Closed delimiter parses flags live (g is a no-op, trailing space after flags ignored).
    assert_eq!(
        parse_regex_preview("/foo/"),
        RegexPreview::Pattern {
            pattern: "foo".into(),
            flags: String::new(),
        }
    );
    assert_eq!(
        parse_regex_preview("/foo/i "),
        RegexPreview::Pattern {
            pattern: "foo".into(),
            flags: "i".into(),
        }
    );
    assert_eq!(
        parse_regex_preview("/foo/gi"),
        RegexPreview::Pattern {
            pattern: "foo".into(),
            flags: "i".into(),
        }
    );

    // Bad/duplicate/conflicting flags after closing delimiter report BadFlags.
    assert!(matches!(parse_regex_preview("/foo/c"), RegexPreview::BadFlags(m) if m.contains("invalid flag 'c'")));
    assert!(matches!(parse_regex_preview("/foo/ii"), RegexPreview::BadFlags(m) if m.contains("duplicate flag 'i'")));
    assert!(matches!(parse_regex_preview("/foo/uv"), RegexPreview::BadFlags(m) if m.contains("cannot be combined")));
}

#[test]
fn slash_preview_tracks_smartcase_bar_message_backspace_cancel_and_commit() {
    let mut k = shell("web.settings.incsearch = true;");

    // Establish an earlier committed search so we verify Esc preserves it.
    tap(&mut k, KeyInput::ch('/'));
    type_str(&mut k, "old");
    effects(&mut k);
    tap(&mut k, KeyInput::sym(Keysym::Return));
    let old_id = k.search.pending_id().unwrap();
    effects(&mut k);
    k.find_result_full(old_id, 2, 4, false, None);
    assert_eq!(k.message, "[2/4]");
    assert!(k.search.session);

    // Typing `/h`, `e`, `Z` previews with smartcase.
    tap(&mut k, KeyInput::ch('/'));
    assert!(effects(&mut k).is_empty(), "empty / sends nothing");

    tap(&mut k, KeyInput::ch('h'));
    assert_eq!(effects(&mut k), vec![preview_literal("h", false)]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 3, 12, false, None);
    assert_eq!(k.bar_view().message, "[3/12]");
    assert_eq!(k.message, "[2/4]", "committed status message untouched");

    // Moving cursor with Left/Right sends no redundant preview.
    tap(&mut k, KeyInput::sym(Keysym::Left));
    tap(&mut k, KeyInput::sym(Keysym::Right));
    assert!(effects(&mut k).is_empty());

    // Uppercase switches smartcase on; wrapped result displays cleanly.
    tap(&mut k, KeyInput::ch('Z'));
    assert_eq!(effects(&mut k), vec![preview_literal("hZ", true)]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 1, 2, true, None);
    assert_eq!(k.bar_view().message, "[1/2] (wrapped)");

    // Zero matches during preview shows Pattern not found on bar.
    tap(&mut k, KeyInput::ch('q'));
    assert_eq!(effects(&mut k), vec![preview_literal("hZq", true)]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 0, 0, false, None);
    assert_eq!(k.bar_view().message, "Pattern not found");

    // Esc sends FindCancel and leaves prior committed search intact.
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);
    assert!(!k.preview.active);
    assert_eq!(k.search.query.as_deref(), Some("old"));
    assert!(k.search.session);
    assert_eq!(k.message, "[2/4]");

    // Backspacing back to empty cancels preview immediately.
    tap(&mut k, KeyInput::ch('/'));
    tap(&mut k, KeyInput::ch('a'));
    assert_eq!(effects(&mut k), vec![preview_literal("a", false)]);
    tap(&mut k, KeyInput::sym(Keysym::BackSpace));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);
    assert!(!k.preview.active);
    assert_eq!(k.bar_view().message, "");

    // Typing `new` + Enter commits directly without sending FindClear first (so host promotes preview).
    type_str(&mut k, "new");
    effects(&mut k);
    tap(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(effects(&mut k), vec![committed_literal("new", false)]);
    assert!(!k.preview.active);
    assert_eq!(k.search.query.as_deref(), Some("new"));
    let cid = k.search.pending_id().unwrap();
    k.find_result_full(cid, 1, 3, false, None);
    assert_eq!(k.message, "[1/3]");
}

#[test]
fn regex_preview_starts_after_opening_delimiter_updates_flags_and_handles_errors() {
    let mut k = shell("web.settings.incsearch = true;");

    tap(&mut k, KeyInput::ch(':'));
    type_str(&mut k, "regex /");
    assert!(effects(&mut k).is_empty(), "delimiter alone has empty pattern");

    // First char after `/` triggers preview immediately!
    tap(&mut k, KeyInput::ch('f'));
    assert_eq!(effects(&mut k), vec![preview_regex("f", "")]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 1, 5, false, None);
    assert_eq!(k.bar_view().message, "[1/5]");

    // Typing `o`, `o` updates preview; typing closing `/` does NOT send a redundant find.
    tap(&mut k, KeyInput::ch('o'));
    assert_eq!(effects(&mut k), vec![preview_regex("fo", "")]);
    tap(&mut k, KeyInput::ch('o'));
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "")]);
    tap(&mut k, KeyInput::ch('/'));
    assert!(effects(&mut k).is_empty(), "closing delimiter with no flags yet is same target");

    // Adding flag `i` re-previews immediately with flags="i".
    tap(&mut k, KeyInput::ch('i'));
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "i")]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 2, 7, false, None);
    assert_eq!(k.bar_view().message, "[2/7]");

    // Typing an invalid flag cancels preview and shows the flag error beside the prompt.
    tap(&mut k, KeyInput::ch('c'));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);
    assert!(!k.preview.active);
    assert!(k.bar_view().message.contains("invalid flag 'c'"), "{}", k.bar_view().message);

    // Backspacing the invalid flag restores live preview.
    tap(&mut k, KeyInput::sym(Keysym::BackSpace));
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "i")]);
    assert!(k.preview.active);
    assert_eq!(k.bar_view().message, "", "stale error cleared once valid again");

    // Committing `:regex /foo/i` via Enter promotes cleanly without FindCancel or FindClear.
    tap(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(effects(&mut k), vec![committed_regex("foo", "i")]);
    assert!(!k.preview.active);
    assert!(k.search.regex);
    assert_eq!(k.search.flags, "i");
    assert_eq!(k.search.query.as_deref(), Some("foo"));
}

#[test]
fn regex_preview_handles_alternate_delimiters_invalid_syntax_unclosed_enter_and_history() {
    let mut k = shell("web.settings.incsearch = true;");

    // Run a valid regex first so it lands in command history.
    tap(&mut k, KeyInput::ch(':'));
    type_str(&mut k, "regex #a/b#i");
    effects(&mut k);
    tap(&mut k, KeyInput::sym(Keysym::Return));
    let id = k.search.pending_id().unwrap();
    effects(&mut k);
    k.find_result_full(id, 1, 2, false, None);

    // Unclosed `:regex #foo` previews immediately, then Enter fails and cancels preview.
    tap(&mut k, KeyInput::ch(':'));
    type_str(&mut k, "regex #foo");
    assert_eq!(
        effects(&mut k),
        vec![preview_regex("f", ""), preview_regex("fo", ""), preview_regex("foo", "")]
    );
    tap(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);
    assert!(k.message.contains("missing closing delimiter #"), "{}", k.message);
    assert_eq!(k.search.query.as_deref(), Some("a/b"), "prior search preserved");

    // Incomplete JS regex (`[`) reports renderer syntax error quietly in preview bar.
    tap(&mut k, KeyInput::ch(':'));
    type_str(&mut k, "regex /[");
    assert_eq!(effects(&mut k), vec![preview_regex("[", "")]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 0, 0, false, Some("regex: Invalid regular expression".into()));
    assert_eq!(k.bar_view().message, "regex: Invalid regular expression");
    assert_eq!(k.vim_mode, VimMode::Command, "stays in COMMAND while typing");
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);

    // Recalling `:regex #a/b#i` from history with Up previews it; switching to non-regex cancels.
    tap(&mut k, KeyInput::ch(':'));
    tap(&mut k, KeyInput::sym(Keysym::Up)); // recalls `regex #foo`
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "")]);
    tap(&mut k, KeyInput::sym(Keysym::Up)); // recalls `regex #a/b#i`
    assert_eq!(effects(&mut k), vec![preview_regex("a/b", "i")]);
    tap(&mut k, KeyInput::sym(Keysym::Down)); // back to `regex #foo`
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "")]);
    tap(&mut k, KeyInput::sym(Keysym::Down)); // back to empty typed line -> cancels preview
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindCancel)]);
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(effects(&mut k).is_empty());
}

#[test]
fn mapping_opening_regex_prompt_previews_and_bar_renders_right_message() {
    let mut k = shell("web.settings.incsearch = true;\nweb.map(\"n\", \"gr\", \":regex /foo\");");
    tap(&mut k, KeyInput::ch('g'));
    tap(&mut k, KeyInput::ch('r'));
    assert_eq!(k.vim_mode, VimMode::Command);
    assert_eq!(effects(&mut k), vec![preview_regex("foo", "")]);
    let pid = k.preview.waiting_id().unwrap();
    k.find_result_full(pid, 2, 9, false, None);
    let view = k.bar_view();
    assert_eq!(view.message, "[2/9]");
    assert_eq!(view.line, Some((':', "regex /foo".into(), 10, None)));

    // Status bar paints the right-aligned preview message beside `:` and `/` without panic.
    let mut painter = Painter::new();
    let with_msg = painter.paint(&view, 600, 24).unwrap();
    let mut without_view = view.clone();
    without_view.message.clear();
    let without_msg = painter.paint(&without_view, 600, 24).unwrap();
    if painter.has_fonts() {
        assert_ne!(with_msg.data(), without_msg.data(), "preview count renders on the bar");
    }
}
