//! C-BUFSEARCH (issue #805; SCRIPTING.md "Searching page text: `web.buffers.searchContents`";
//! PROTOCOL.md "Searching page text"). The tests play the engine host: they read the `search-text`
//! the shell sends (an `Effect::Send`) and answer with `Keys::search_text_result`, as state.rs does
//! for a `search-result` event; the event loop's timer is `Keys::search_text_timeout`.

use std::path::PathBuf;
use std::time::Duration;

use crate::buffers::TabCreated;
use crate::config::{CONTENTS_SNIPPET_LEN, CONTENTS_TIMEOUT_MS, SCRIPT_BUDGET_MS};
use crate::keys::*;
use crate::protocol::{Command, Event, SearchMatch};
use crate::script::init_files;

use super::c_script_tests::type_line;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);

const A: &str = "https://a.test/one";
const B: &str = "https://blue.example/two";
const C: &str = "https://c.test/three";

/// `:S <json opts>` iterates `web.buffers.searchContents(opts)`, echoing every item as it comes
/// (`item <json>`), then `done <n>`; it also keeps them in `globalThis.got` for `:G`.
const SRC: &str = r#"
  globalThis.got = [];
  web.command("S", async (...args) => {
    const opts = JSON.parse(args.flat().join(" "));
    let n = 0;
    for await (const it of web.buffers.searchContents(opts)) {
      if (!Object.isFrozen(it)) throw new Error("not frozen");
      got.push(it);
      n++;
      web.cmd("echo item " + JSON.stringify(it));
    }
    web.cmd("echo done " + n);
  });
  // `:B <json opts>`: takes the first item and breaks.
  web.command("B", async (...args) => {
    for await (const it of web.buffers.searchContents(JSON.parse(args.flat().join(" ")))) {
      web.cmd("echo first " + it.number);
      break;
    }
    web.cmd("echo broke");
  });
"#;

/// Buffer 1 on tab 1 (A, "Page one"), 2 on tab 2 (B, "Blue page"), 3 on tab 3 (C, "Third"; current),
/// `src` loaded and `ready` fired.
fn shell(src: &str) -> Keys {
    let mut k = Keys::new(None, String::new(), None);
    assert!(k.load_script_source("init.js", src, BUDGET), "{}", k.message);
    three_buffers(&mut k);
    k.script_ready();
    k.effects.clear();
    k
}

fn three_buffers(k: &mut Keys) {
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.url = A.into();
    k.title = "Page one".into();
    k.open_buffer(B);
    assert_eq!(k.buffers.tab_created(2, Some(1)), TabCreated::Buffer(2));
    k.title = "Blue page".into();
    k.open_buffer(C);
    assert_eq!(k.buffers.tab_created(3, Some(2)), TabCreated::Buffer(3));
    k.title = "Third".into();
}

/// The `search-text` the shell sent (and checks its timeout went with it): (req, command).
fn asked(k: &mut Keys) -> (u64, Command) {
    let effects = std::mem::take(&mut k.effects);
    let mut sends = effects.iter().filter_map(|e| match e {
        Effect::Send(c @ Command::SearchText { req, .. }) => Some((*req, c.clone())),
        _ => None,
    });
    let (req, cmd) = sends.next().unwrap_or_else(|| panic!("no search-text in {effects:?}"));
    assert!(sends.next().is_none(), "one search-text per search");
    assert!(
        effects.contains(&Effect::SearchTimeout {
            req,
            ms: CONTENTS_TIMEOUT_MS
        }),
        "{effects:?}"
    );
    (req, cmd)
}

fn m(snippet: &str, score: i32) -> SearchMatch {
    SearchMatch {
        snippet: snippet.into(),
        score,
    }
}

fn item(k: &Keys) -> serde_json::Value {
    let json = k
        .message
        .strip_prefix("item ")
        .unwrap_or_else(|| panic!("not an item: {}", k.message));
    serde_json::from_str(json).unwrap()
}

fn logs(k: &Keys) -> Vec<String> {
    k.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Log(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn no_script_error(k: &Keys) {
    assert!(!logs(k).iter().any(|l| l.contains("script error")), "{:?}", logs(k));
}

#[test]
fn c_bufsearch_streams_each_pages_reply_as_it_comes() {
    let mut k = shell(SRC);
    type_line(&mut k, r#"S {"query":"deploy"}"#);
    let (req, cmd) = asked(&mut k);
    // Defaults: literal, one snippet per buffer; no `tab`: the host searches every page.
    assert_eq!(
        cmd,
        Command::SearchText {
            req,
            query: "deploy".into(),
            mode: "literal".into(),
            max_per_tab: 1,
            snippet_len: CONTENTS_SNIPPET_LEN,
        }
    );
    assert!(!cmd.line().contains("\"tab\""));
    assert_eq!(k.contents_open(), 1);
    // Tab 2 answers first: its item comes at once, while tabs 1 and 3 are still searching.
    k.search_text_result(2, req, vec![m("run the deploy script", 42)], 3);
    let it = item(&k);
    assert_eq!(it["source"], "buffer-contents");
    assert_eq!(it["number"], 2);
    assert_eq!(it["title"], "Blue page");
    assert_eq!(it["url"], B);
    assert_eq!(it["snippet"], "run the deploy script");
    assert_eq!(it["matchCount"], 3);
    assert_eq!(it["score"], 42);
    assert_eq!(it.as_object().unwrap().len(), 7, "{it}");
    // Tab 3 has no match; tab 1 has one: it comes, then the stream ends (every page answered).
    k.search_text_result(3, req, vec![], 0);
    assert!(k.message.contains("\"number\":2"), "nothing new: {}", k.message);
    k.search_text_result(1, req, vec![m("deploy notes", 0)], 1);
    assert_eq!(k.message, "done 2");
    assert_eq!(k.contents_open(), 0);
    no_script_error(&k);
}

#[test]
fn c_bufsearch_modes_max_per_buffer_and_limit() {
    let mut k = shell(SRC);
    for (mode, want) in [("literal", "literal"), ("case", "case"), ("fuzzy", "fuzzy")] {
        type_line(&mut k, &format!(r#"S {{"query":"dply","searchMode":"{mode}","maxPerBuffer":5}}"#));
        let (req, cmd) = asked(&mut k);
        let Command::SearchText { mode, max_per_tab, .. } = &cmd else {
            unreachable!()
        };
        assert_eq!((mode.as_str(), *max_per_tab), (want, 5));
        for tab in 1..=3 {
            k.search_text_result(tab, req, vec![], 0);
        }
        assert_eq!(k.message, "done 0");
    }
    // `limit` 3: tab 1 gives 2, tab 2 gives 2 of which one is kept; the stream ends without tab 3.
    type_line(&mut k, r#"S {"query":"deploy","maxPerBuffer":5,"limit":3}"#);
    let (req, _) = asked(&mut k);
    k.search_text_result(1, req, vec![m("a1", 0), m("a2", 0)], 2);
    k.search_text_result(2, req, vec![m("b1", 0), m("b2", 0)], 2);
    assert_eq!(k.message, "done 3");
    assert_eq!(k.contents_open(), 0);
    // Tab 3's late reply is dropped.
    k.search_text_result(3, req, vec![m("c1", 0)], 1);
    assert_eq!(k.message, "done 3");
    no_script_error(&k);
}

#[test]
fn c_bufsearch_break_cancels_and_drops_late_replies() {
    let mut k = shell(SRC);
    type_line(&mut k, r#"B {"query":"deploy"}"#);
    let (req, _) = asked(&mut k);
    k.search_text_result(3, req, vec![m("x", 0)], 1);
    assert_eq!(k.message, "broke");
    assert_eq!(k.contents_open(), 0, "break removed the request");
    // The other pages answer later: nothing reaches the script, nothing fails.
    k.effects.clear();
    k.search_text_result(1, req, vec![m("late", 0)], 1);
    k.search_text_result(2, req, vec![m("late", 0)], 1);
    k.search_text_timeout(req);
    assert_eq!(k.message, "broke");
    assert!(k.effects.is_empty(), "{:?}", k.effects);
}

#[test]
fn c_bufsearch_a_silent_page_times_out() {
    let mut k = shell(SRC);
    type_line(&mut k, r#"S {"query":"deploy"}"#);
    let (req, _) = asked(&mut k);
    // Tab 1 answers; tabs 2 and 3 never do (a hung or throttled renderer).
    k.search_text_result(1, req, vec![m("deploy notes", 0)], 1);
    assert_eq!(item(&k)["number"], 1);
    k.effects.clear();
    k.search_text_timeout(req);
    assert_eq!(k.message, "done 1");
    assert_eq!(k.contents_open(), 0);
    assert!(
        logs(&k)
            .iter()
            .any(|l| l == &format!("search-text {req}: 2 page(s) did not answer in time")),
        "{:?}",
        logs(&k)
    );
    // Their answers after the timeout are dropped.
    k.search_text_result(2, req, vec![m("late", 0)], 1);
    assert_eq!(k.message, "done 1");
    no_script_error(&k);
}

#[test]
fn c_bufsearch_items_queue_while_nothing_waits() {
    // `:S` takes one item and stops asking; `:N` asks for the next one. Replies that come in
    // between, while no `next()` waits, wait in the queue, in order.
    let src = r#"
      web.command("S", async () => {
        globalThis.it = web.buffers.searchContents({ query: "deploy", maxPerBuffer: 2 })[Symbol.asyncIterator]();
        const r = await it.next();
        web.cmd("echo " + r.value.number + ":" + r.value.snippet);
      });
      web.command("N", async () => {
        const r = await it.next();
        web.cmd("echo " + (r.done ? "done" : r.value.number + ":" + r.value.snippet));
      });"#;
    let mut k = shell(src);
    type_line(&mut k, "S");
    let (req, _) = asked(&mut k);
    k.search_text_result(2, req, vec![m("b1", 0), m("b2", 0)], 2);
    assert_eq!(k.message, "2:b1");
    // Nothing waits now: tab 1's and tab 3's replies are kept.
    k.search_text_result(1, req, vec![m("a1", 0)], 1);
    k.search_text_result(3, req, vec![m("c1", 0)], 1);
    assert_eq!(k.message, "2:b1");
    assert_eq!(k.contents_open(), 1, "the stream ends once its last items are taken");
    let mut seen = Vec::new();
    for _ in 0..4 {
        type_line(&mut k, "N");
        seen.push(k.message.clone());
    }
    assert_eq!(seen, ["2:b2", "1:a1", "3:c1", "done"]);
    assert_eq!(k.contents_open(), 0);
    no_script_error(&k);
}

#[test]
fn c_bufsearch_short_or_empty_query_yields_nothing_without_asking() {
    let mut k = shell(SRC);
    for q in ["", "a", " a  ", "é"] {
        type_line(&mut k, &format!(r#"S {{"query":{}}}"#, serde_json::to_string(q).unwrap()));
        assert_eq!(k.message, "done 0", "{q:?}");
        assert!(
            !k.effects.iter().any(|e| matches!(e, Effect::Send(Command::SearchText { .. }))),
            "{q:?}: {:?}",
            k.effects
        );
        k.effects.clear();
    }
    type_line(&mut k, r#"S {"query":"ab"}"#);
    asked(&mut k);
}

#[test]
fn c_bufsearch_only_the_snapshots_pages_count() {
    // A buffer whose page has not come yet is not waited for; a page no buffer had (opened since,
    // or no buffer at all) is ignored.
    let mut k = shell(SRC);
    k.open_buffer("https://d.test/");
    k.effects.clear();
    type_line(&mut k, r#"S {"query":"deploy"}"#);
    let (req, _) = asked(&mut k);
    k.search_text_result(99, req, vec![m("stranger", 0)], 1);
    assert!(!k.message.starts_with("item"), "{}", k.message);
    for tab in 1..=3 {
        k.search_text_result(tab, req, vec![], 0);
    }
    assert_eq!(k.message, "done 0");
}

#[test]
fn c_bufsearch_source_drops_open_requests() {
    let d: PathBuf = std::env::temp_dir().join(format!("web-c-bufsearch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("config/web/profiles/default")).unwrap();
    std::fs::write(d.join("config/web/profiles/default/init.js"), SRC).unwrap();
    let home = d.join("config").display().to_string();
    let files = init_files(&move |key| (key == "XDG_CONFIG_HOME").then(|| home.clone()), "default");
    let mut k = Keys::new(None, String::new(), None);
    k.load_scripts_with(&files, BUDGET);
    three_buffers(&mut k);
    k.script_ready();
    k.effects.clear();
    type_line(&mut k, r#"S {"query":"deploy"}"#);
    let (req, _) = asked(&mut k);
    assert_eq!(k.contents_open(), 1);
    type_line(&mut k, "source");
    assert_eq!(k.message, "sourced 1 file(s)");
    assert_eq!(k.contents_open(), 0, "the new runtime has no requests");
    // The old request's replies and its timeout come late: dropped, no error.
    k.search_text_result(1, req, vec![m("late", 0)], 1);
    k.search_text_timeout(req);
    assert_eq!(k.message, "sourced 1 file(s)");
    no_script_error(&k);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn c_bufsearch_bad_opts_throw_type_error() {
    let cases = [
        "undefined",
        "null",
        "42",
        "\"deploy\"",
        "[]",
        "new Map()",
        "{}",
        "{ query: 3 }",
        "{ query: \"ab\", q: 1 }",
        "{ query: \"ab\", searchMode: \"regex\" }",
        "{ query: \"ab\", searchMode: \"Literal\" }",
        "{ query: \"ab\", maxPerBuffer: 0 }",
        "{ query: \"ab\", maxPerBuffer: 1.5 }",
        "{ query: \"ab\", maxPerBuffer: \"5\" }",
        "{ query: \"ab\", limit: 0 }",
        "{ query: \"ab\", limit: -1 }",
        "{ query: \"ab\", limit: Infinity }",
    ];
    let checks: Vec<String> = cases
        .iter()
        .map(|c| {
            format!(
                r#"try {{ web.buffers.searchContents({c}); bad.push({c:?}); }} catch (e) {{ if (!(e instanceof TypeError)) bad.push("not TypeError: " + {c:?}); }}"#
            )
        })
        .collect();
    let src = format!(
        r#"web.command("T", () => {{
             const bad = [];
             {}
             web.buffers.searchContents({{ query: "ab" }});
             web.buffers.searchContents({{ query: "ab", searchMode: "fuzzy", maxPerBuffer: 20, limit: 3 }});
             web.buffers.searchContents(Object.assign(Object.create(null), {{ query: "" }}));
             web.cmd("echo " + JSON.stringify(bad));
           }});
           web.command("U", () => web.buffers.searchContents({{ query: "ab", nope: 1 }}));"#,
        checks.join("\n")
    );
    let mut k = shell(&src);
    type_line(&mut k, "T");
    assert_eq!(k.message, "[]");
    // Never iterated: nothing was asked.
    assert!(!k.effects.iter().any(|e| matches!(e, Effect::Send(Command::SearchText { .. }))));
    assert_eq!(k.contents_open(), 0);
    type_line(&mut k, "U");
    assert!(
        k.message.starts_with("init.js:")
            && k.message
                .contains("web.buffers.searchContents: unknown option \"nope\" (known: query, searchMode, maxPerBuffer, limit)"),
        "{}",
        k.message
    );
}

#[test]
fn c_bufsearch_logs_never_hold_the_query_or_a_snippet() {
    let cmd = Command::SearchText {
        req: 7,
        query: "my secret words".into(),
        mode: "fuzzy".into(),
        max_per_tab: 5,
        snippet_len: 120,
    };
    assert_eq!(cmd.log_line(), "search-text - 7 fuzzy max 5");
    assert_eq!(cmd.log_line_for(4), "search-text 4 7 fuzzy max 5");
    // The line itself has every field the host needs.
    let v: serde_json::Value = serde_json::from_str(&cmd.line()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"cmd":"search-text","req":7,"query":"my secret words","mode":"fuzzy","max_per_tab":5,"snippet_len":120})
    );
    let ev = Event::parse(
        r#"{"event":"search-result","tab":4,"req":7,"matches":[{"snippet":"hunter2 here","score":42},{"snippet":"more","score":1}],"total":3}"#,
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::SearchResult {
            tab: 4,
            req: 7,
            matches: vec![m("hunter2 here", 42), m("more", 1)],
            total: 3,
            skipped: None,
        }
    );
    assert_eq!(ev.log_text().unwrap(), "search-result 4 7 2 matches");
    let skipped = Event::parse(r#"{"event":"search-result","tab":5,"req":7,"matches":[],"total":0,"skipped":"crashed"}"#).unwrap();
    assert_eq!(skipped.log_text().unwrap(), "search-result 5 7 skipped crashed");
    // A skipped page is just a page with no match for the script.
    let mut k = shell(SRC);
    type_line(&mut k, r#"S {"query":"deploy"}"#);
    let (req, _) = asked(&mut k);
    for tab in 1..=3 {
        k.search_text_result(tab, req, vec![], 0);
    }
    assert_eq!(k.message, "done 0");
}
