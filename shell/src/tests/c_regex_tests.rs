//! C-REGEX: `:regex <delim><pattern><delim>[flags]` command parsing, `Command::Find` wiring,
//! `n`/`N` stepping, `Esc`/`Enter`/`y` session integration, error reporting, and `/` literal
//! smartcase compatibility.

use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::keys::*;
use crate::protocol::{Command, FindDir};

const HELP: &str = "file:///run/user/1000/web-1/help.html";

fn keys() -> Keys {
    Keys::new(None, HELP.into(), None)
}

fn tap(k: &mut Keys, key: KeyInput) {
    let code = key.sym.raw();
    let t = Instant::now();
    k.key(code, true, &key, t);
    k.key(code, false, &key, t);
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

fn regex_find(query: &str, dir: FindDir, screen_top: bool, flags: &str) -> Effect {
    Effect::Send(Command::Find {
        id: 0,
        query: query.into(),
        dir,
        match_case: false,
        screen_top,
        regex: true,
        flags: flags.into(),
        preview: false,
    })
}

#[test]
fn command_names_includes_regex_and_stays_sorted() {
    assert!(COMMAND_NAMES.contains(&"regex"));
    let mut sorted = COMMAND_NAMES.to_vec();
    sorted.sort();
    assert_eq!(sorted, COMMAND_NAMES, "COMMAND_NAMES stays sorted");
}

#[test]
fn parse_regex_command_delimiters_escapes_and_flags() {
    assert_eq!(parse_regex_command("/foo\\d+/"), Ok((r"foo\d+".into(), String::new())));
    assert_eq!(parse_regex_command("/foo/i"), Ok(("foo".into(), "i".into())));
    assert_eq!(
        parse_regex_command("#something/something/dark/side#i"),
        Ok(("something/something/dark/side".into(), "i".into()))
    );
    assert_eq!(parse_regex_command("|a|"), Ok(("a".into(), String::new())));
    // Escaped delimiter inside pattern unescapes to literal delimiter; other escapes pass through.
    assert_eq!(parse_regex_command(r"/a\/b\d+/im"), Ok((r"a/b\d+".into(), "im".into())));
    assert_eq!(parse_regex_command(r"#\#[0-9a-f]{6}#i"), Ok((r"#[0-9a-f]{6}".into(), "i".into())));
    // Escaped backslash right before the closing delimiter does NOT escape the delimiter.
    assert_eq!(parse_regex_command(r"/foo\\/"), Ok((r"foo\\".into(), String::new())));
    // Leading/trailing spaces inside the delimiters are preserved verbatim.
    assert_eq!(parse_regex_command("  /  foo  bar  /s  "), Ok(("  foo  bar  ".into(), "s".into())));
    // Single `g` flag is accepted as a no-op (global matching is always on).
    assert_eq!(parse_regex_command("/foo/gi"), Ok(("foo".into(), "i".into())));
    assert_eq!(parse_regex_command("/foo/u"), Ok(("foo".into(), "u".into())));
    assert_eq!(parse_regex_command("/foo/v"), Ok(("foo".into(), "v".into())));
}

#[test]
fn parse_regex_command_rejects_bad_syntax_and_flags() {
    assert_eq!(parse_regex_command(""), Err(REGEX_USAGE.into()));
    assert_eq!(parse_regex_command("   "), Err(REGEX_USAGE.into()));
    assert_eq!(parse_regex_command("foo"), Err(REGEX_USAGE.into()));
    assert_eq!(parse_regex_command(r"\d+"), Err(REGEX_USAGE.into()));
    assert!(parse_regex_command("/unclosed")
        .unwrap_err()
        .contains("missing closing delimiter /"));
    assert!(parse_regex_command("#unclosed")
        .unwrap_err()
        .contains("missing closing delimiter #"));
    assert!(parse_regex_command("//").unwrap_err().contains("empty pattern"));
    assert!(parse_regex_command("/foo/c").unwrap_err().contains("invalid flag 'c'"));
    assert!(parse_regex_command("/foo/ii").unwrap_err().contains("duplicate flag 'i'"));
    assert!(parse_regex_command("/foo/gg").unwrap_err().contains("duplicate flag 'g'"));
    assert!(parse_regex_command("/foo/uv").unwrap_err().contains("cannot be combined"));
}

#[test]
fn regex_command_sends_find_with_no_smartcase_assumptions_and_steps_with_n_and_cap_n() {
    let mut k = keys();
    // Uppercase or lowercase: :regex never sets match_case or adds `i` on its own.
    k.run_command_line("regex #something/something/dark/side#i");
    assert_eq!(
        effects(&mut k),
        vec![regex_find("something/something/dark/side", FindDir::Next, true, "i")]
    );
    assert!(k.search.regex);
    assert_eq!(k.search.flags, "i");
    assert_eq!(k.search.query.as_deref(), Some("something/something/dark/side"));
    let id = k.search.pending_id().unwrap();
    k.find_result_full(id, 1, 3, false, None);
    assert_eq!(k.message, "[1/3]");

    // `n` and `N` keep regex=true and flags="i".
    tap(&mut k, KeyInput::ch('n'));
    assert_eq!(
        effects(&mut k),
        vec![regex_find("something/something/dark/side", FindDir::Next, false, "i")]
    );
    let id = k.search.pending_id().unwrap();
    k.find_result_full(id, 2, 3, false, None);
    assert_eq!(k.message, "[2/3]");

    tap(&mut k, KeyInput::ch('N'));
    assert_eq!(
        effects(&mut k),
        vec![regex_find("something/something/dark/side", FindDir::Prev, false, "i")]
    );
    let id = k.search.pending_id().unwrap();
    k.find_result_full(id, 1, 3, false, None);
    assert_eq!(k.message, "[1/3]");

    // Esc clears highlights and keeps the regex query/flags for later `n`.
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FindClear)]);
    assert!(!k.search.session);
    assert!(k.search.regex);
    assert_eq!(k.search.flags, "i");

    tap(&mut k, KeyInput::ch('n'));
    assert_eq!(
        effects(&mut k),
        vec![regex_find("something/something/dark/side", FindDir::Next, false, "i")]
    );
}

#[test]
fn regex_command_preserves_internal_spaces_and_shows_delimited_pattern_not_found() {
    let mut k = keys();
    k.run_command_line("regex /foo  bar/");
    assert_eq!(effects(&mut k), vec![regex_find("foo  bar", FindDir::Next, true, "")]);
    let id = k.search.pending_id().unwrap();
    k.find_result_full(id, 0, 0, false, None);
    assert_eq!(k.message, "Pattern not found: /foo  bar/");
}

#[test]
fn regex_command_reports_host_regex_and_pdf_errors_and_drops_session() {
    let mut k = keys();
    k.run_command_line("regex /[unclosed/");
    let id = k.search.pending_id().unwrap();
    effects(&mut k);
    k.find_result_full(id, 0, 0, false, Some("regex: Invalid regular expression".into()));
    assert_eq!(k.message, "web: regex: Invalid regular expression");
    assert!(!k.search.session, "failed find leaves no open host session");

    // Esc after a failed find sends no redundant FindClear.
    tap(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(effects(&mut k).is_empty());
}

#[test]
fn regex_command_bad_usage_marks_command_failed_and_leaves_previous_search() {
    let mut k = keys();
    k.run_command_line("regex /keep/i");
    let id = k.search.pending_id().unwrap();
    effects(&mut k);
    k.find_result_full(id, 1, 2, false, None);

    k.run_command_line("regex /missing");
    assert!(effects(&mut k).is_empty());
    assert!(k.message.contains("missing closing delimiter"));
    assert_eq!(k.search.query.as_deref(), Some("keep"));
    assert!(k.search.session);
}

#[test]
fn literal_slash_after_regex_resets_regex_flag_and_uses_smartcase() {
    let mut k = keys();
    k.run_command_line("regex /foo\\d+/i");
    let id = k.search.pending_id().unwrap();
    effects(&mut k);
    k.find_result_full(id, 1, 2, false, None);

    // Switching back to `/` sends FindClear + literal smartcase Find.
    tap(&mut k, KeyInput::ch('/'));
    for c in "Needle".chars() {
        tap(&mut k, KeyInput::ch(c));
    }
    tap(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(
        effects(&mut k),
        vec![
            Effect::Send(Command::FindClear),
            Effect::Send(Command::Find {
                id: 0,
                query: "Needle".into(),
                dir: FindDir::Next,
                match_case: true,
                screen_top: true,
                regex: false,
                flags: String::new(),
                preview: false,
            }),
        ]
    );
    assert!(!k.search.regex);
    assert!(k.search.flags.is_empty());
    assert!(k.search.display.is_none());
}
