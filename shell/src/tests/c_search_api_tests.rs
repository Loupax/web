//! C-SEARCH-API (issue #802; SCRIPTING.md "Searching: `.search(opts?)`"): `web.buffers.search`,
//! `web.bookmarks.search`, `web.history.search`. The tests stand in for the event loop: the workers
//! deliver to a channel of the test's own, and `pump` hands each batch to `Keys::search_batch` as the
//! loop would, one per turn.

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::buffers::TabCreated;
use crate::config::{SCRIPT_BUDGET_MS, SEARCH_BATCH};
use crate::keys::*;
use crate::picker::row_score;
use crate::script::init_files;
use crate::script_search::Batch;

use super::c_script_tests::type_line;

const BUDGET: Duration = Duration::from_millis(SCRIPT_BUDGET_MS);

/// A state directory (and a config directory for `:source`) of its own, removed by name at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str, history: &str, bookmarks: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("web-c-search-api-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();
        std::fs::create_dir_all(d.join("config/web/profiles/default")).unwrap();
        std::fs::write(d.join("state/history"), history).unwrap();
        std::fs::write(d.join("state/bookmarks"), bookmarks).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// github.com/rust-lang/rust 2 visits, example.org/ 1, example.org/docs/intro 1 (newest), news.test 1
/// with no title.
const HISTORY: &str = "\
1000\thttps://www.example.org/\tExample Domain
1001\thttps://github.com/rust-lang/rust\tThe Rust repo
1002\thttps://news.test/a\t
1003\thttps://github.com/rust-lang/rust\tThe Rust repo
1004\thttps://www.example.org/docs/intro\tIntro to docs
";

/// In the order added: oldest first (the search gives newest first).
const BOOKMARKS: &str = "\
https://docs.rs/\tDocs.rs
https://www.github.com/\tGitHub
https://example.org/x
";

/// A shell with `dir`'s state directory, a sink of the test's own, init.js `src`, its first tab and
/// `ready` fired.
fn shell(dir: &Dir, src: &str) -> (Keys, mpsc::Receiver<Batch>) {
    let mut k = Keys::new(Some(dir.0.join("state")), String::new(), None);
    let rx = sink(&mut k);
    assert!(k.load_script_source("init.js", src, BUDGET), "{}", k.message);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.url = "https://a.test/".into();
    k.script_ready();
    (k, rx)
}

fn sink(k: &mut Keys) -> mpsc::Receiver<Batch> {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    k.set_search_sink(Arc::new(move |b| {
        let _ = tx.lock().unwrap().send(b);
    }));
    rx
}

/// The event loop's part: while a stream waits, its worker's next batch goes to `search_batch`.
/// Returns how many batches were delivered and the longest delivery.
fn pump(k: &mut Keys, rx: &mpsc::Receiver<Batch>) -> (usize, Duration) {
    let (mut n, mut longest) = (0, Duration::ZERO);
    while k.search_streams().1 > 0 {
        let b = rx.recv_timeout(Duration::from_secs(30)).expect("a batch from the worker");
        let t = Instant::now();
        k.search_batch(b);
        longest = longest.max(t.elapsed());
        n += 1;
    }
    (n, longest)
}

/// `:S` collects every item of `expr` and echoes them as JSON (with whether each one was frozen).
fn collect_src(expr: &str) -> String {
    format!(
        r#"web.command("S", async () => {{
             const out = [];
             for await (const it of {expr}) out.push(it);
             if (!out.every(Object.isFrozen)) throw new Error("not frozen");
             web.cmd("echo " + JSON.stringify(out));
           }});"#
    )
}

/// Runs `:S` for `expr` and returns the items.
fn collect(dir: &Dir, expr: &str) -> Vec<serde_json::Value> {
    let (mut k, rx) = shell(dir, &collect_src(expr));
    type_line(&mut k, "S");
    pump(&mut k, &rx);
    assert_eq!(k.search_streams(), (0, 0), "the stream closed after its last batch");
    let v: serde_json::Value = serde_json::from_str(&k.message).unwrap_or_else(|e| panic!("{e}: {}", k.message));
    v.as_array().unwrap().clone()
}

fn urls(items: &[serde_json::Value]) -> Vec<&str> {
    items.iter().map(|i| i["url"].as_str().unwrap()).collect()
}

fn fields(url: &str, title: &str) -> Vec<String> {
    vec![crate::completion::strip_scheme_www(url).to_string(), title.to_string()]
}

#[test]
fn c_search_api_history_empty_query_is_historysearch_order() {
    let dir = Dir::new("hist-empty", HISTORY, "");
    let items = collect(&dir, "web.history.search()");
    // `:historySearch`'s rows, in its order.
    let rows = crate::picker::history_rows(HISTORY);
    let want: Vec<String> = rows
        .iter()
        .map(|r| match &r.action {
            crate::picker::PickAction::Open(u) => u.clone(),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(urls(&items), want);
    assert_eq!(urls(&items)[0], "https://github.com/rust-lang/rust", "most visits first");
    let gh = &items[0];
    assert_eq!(gh["source"], "history");
    assert_eq!(gh["score"], 0);
    assert_eq!(gh["title"], "The Rust repo");
    assert_eq!(gh["visits"], 2);
    assert_eq!(gh["lastVisit"], 1003);
    let news = items.iter().find(|i| i["url"] == "https://news.test/a").unwrap();
    assert_eq!(news["title"], "", "no title recorded");
    let keys: Vec<&String> = gh.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 6, "{keys:?}");
}

#[test]
fn c_search_api_history_modes() {
    let dir = Dir::new("hist-modes", HISTORY, "");
    // Fuzzy: the pickers' score, best first.
    let items = collect(&dir, r#"web.history.search({ query: "docs" })"#);
    assert_eq!(urls(&items)[0], "https://www.example.org/docs/intro");
    let want = row_score("docs", &fields("https://www.example.org/docs/intro", "Intro to docs")).unwrap();
    assert_eq!(items[0]["score"], want);
    assert!(want > 0);
    for i in &items {
        let s = row_score("docs", &fields(i["url"].as_str().unwrap(), i["title"].as_str().unwrap()));
        assert_eq!(i["score"], s.unwrap());
    }
    // Literal: case ignored, every term somewhere, score 0, the source's order.
    let items = collect(&dir, r#"web.history.search({ query: "EXAMPLE intro", searchMode: "literal" })"#);
    assert_eq!(urls(&items), vec!["https://www.example.org/docs/intro"]);
    assert_eq!(items[0]["score"], 0);
    let items = collect(&dir, r#"web.history.search({ query: "example", searchMode: "literal" })"#);
    assert_eq!(urls(&items).len(), 2);
    // Case: case-sensitive.
    let items = collect(&dir, r#"web.history.search({ query: "EXAMPLE", searchMode: "case" })"#);
    assert!(items.is_empty());
    let items = collect(&dir, r#"web.history.search({ query: "Example", searchMode: "case" })"#);
    assert_eq!(urls(&items), vec!["https://www.example.org/"], "the title, not the lower-case host");
    // Fuzzy smartcase, as the picker: a capital makes case matter ("Rust" is in the title, "RUST" nowhere).
    let items = collect(&dir, r#"web.history.search({ query: "RUST", searchMode: "fuzzy" })"#);
    assert!(items.is_empty());
    let items = collect(&dir, r#"web.history.search({ query: "Rust", searchMode: "fuzzy" })"#);
    assert_eq!(urls(&items), vec!["https://github.com/rust-lang/rust"]);
}

#[test]
fn c_search_api_bookmarks() {
    let dir = Dir::new("bm", "", BOOKMARKS);
    let items = collect(&dir, "web.bookmarks.search()");
    assert_eq!(
        urls(&items),
        vec!["https://example.org/x", "https://www.github.com/", "https://docs.rs/"],
        "newest first"
    );
    assert_eq!(items[0]["title"], "");
    assert_eq!(items[1]["title"], "GitHub");
    assert_eq!(items[1]["source"], "bookmarks");
    assert_eq!(items[1]["score"], 0);
    assert_eq!(items[1].as_object().unwrap().len(), 4);
    // Fuzzy on the URL without scheme and www. ("gith" at the start of github.com) and the title.
    let items = collect(&dir, r#"web.bookmarks.search({ query: "gith" })"#);
    assert_eq!(urls(&items), vec!["https://www.github.com/"]);
    assert_eq!(
        items[0]["score"],
        row_score("gith", &fields("https://www.github.com/", "GitHub")).unwrap()
    );
    // "www" is not in what is matched.
    let items = collect(&dir, r#"web.bookmarks.search({ query: "www", searchMode: "literal" })"#);
    assert!(items.is_empty());
    let items = collect(&dir, r#"web.bookmarks.search({ query: "docs.RS", searchMode: "literal" })"#);
    assert_eq!(urls(&items), vec!["https://docs.rs/"]);
    let items = collect(&dir, r#"web.bookmarks.search({ query: "docs.RS", searchMode: "case" })"#);
    assert!(items.is_empty());
    let items = collect(&dir, r#"web.bookmarks.search({ query: "Docs.rs", searchMode: "case" })"#);
    assert_eq!(urls(&items), vec!["https://docs.rs/"]);
}

#[test]
fn c_search_api_buffers() {
    let dir = Dir::new("buf", "", "");
    // `:O JSON` sets the options `:S` uses (a command takes only strings).
    let (mut k2, rx2) = shell(
        &dir,
        &format!(
            r#"{}
               web.command("O", (a) => {{ globalThis.opts = a.length ? JSON.parse(a.join(" ")) : undefined; }});"#,
            collect_src("web.buffers.search(globalThis.opts)")
        ),
    );
    k2.title = "Alpha page".into();
    type_line(&mut k2, "new https://two.test/");
    k2.buffers.tab_created(2, Some(1));
    k2.buffers.get_mut(1).unwrap().description = "work Mail".into();
    let go = |k: &mut Keys, cmd: &str| -> Vec<serde_json::Value> {
        k.message.clear();
        k.effects.clear();
        type_line(k, cmd);
        type_line(k, "S");
        pump(k, &rx2);
        serde_json::from_str::<serde_json::Value>(&k.message)
            .unwrap_or_else(|e| panic!("{e}: {}", k.message))
            .as_array()
            .unwrap()
            .clone()
    };
    let all = go(&mut k2, "O");
    let nums: Vec<u64> = all.iter().map(|b| b["number"].as_u64().unwrap()).collect();
    assert_eq!(nums, vec![1, 2], "`:ls` order");
    assert_eq!(all[0]["source"], "buffers");
    assert_eq!(all[0]["title"], "Alpha page");
    assert_eq!(all[0]["url"], "https://a.test/");
    assert_eq!(all[0]["description"], "work Mail");
    assert_eq!(all[0]["alternate"], true);
    assert_eq!(all[1]["current"], true);
    assert_eq!(all[0]["score"], 0);
    for key in ["loading", "crashed", "audible", "unread", "createdAt", "lastActiveAt"] {
        assert!(all[0].get(key).is_some(), "{key}");
    }
    assert!(all[0]["createdAt"].as_f64().unwrap() > 0.0);
    assert!(all[0]["lastActiveAt"].as_f64().unwrap() > 0.0);
    assert_eq!(all[0].as_object().unwrap().len(), 14);
    // Matched on the hostname, the title and the description.
    let hits = go(&mut k2, "O {\"query\":\"two\"}");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["number"], 2);
    let hits = go(&mut k2, "O {\"query\":\"mail\",\"searchMode\":\"literal\"}");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["number"], 1);
    let hits = go(&mut k2, "O {\"query\":\"mail\",\"searchMode\":\"case\"}");
    assert!(hits.is_empty());
    let hits = go(&mut k2, "O {\"query\":\"alpha\"}");
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0]["score"],
        row_score("alpha", &["Alpha page".to_string(), "a.test".to_string(), "work Mail".to_string()]).unwrap()
    );
}

#[test]
fn c_search_api_limit() {
    let dir = Dir::new("limit", HISTORY, BOOKMARKS);
    let items = collect(&dir, "web.history.search({ limit: 2 })");
    assert_eq!(
        urls(&items),
        vec!["https://github.com/rust-lang/rust", "https://www.example.org/docs/intro"]
    );
    let items = collect(&dir, "web.bookmarks.search({ limit: 1, query: \"\" })");
    assert_eq!(urls(&items), vec!["https://example.org/x"]);
    let items = collect(&dir, "web.buffers.search({ limit: 1 })");
    assert_eq!(items.len(), 1);
}

/// `n` distinct pages, one visit each, the newest last.
fn big_history(n: usize) -> String {
    (0..n).map(|i| format!("{}\thttps://s{i}.test/p\tPage {i}\n", 1000 + i)).collect()
}

#[test]
fn c_search_api_break_cancels_the_worker() {
    let n = SEARCH_BATCH * 4;
    let dir = Dir::new("break", &big_history(n), "");
    let (mut k, rx) = shell(
        &dir,
        r#"web.command("S", async () => {
             let n = 0;
             for await (const it of web.history.search()) { if (++n === 3) break; }
             web.cmd("echo got " + n);
           });"#,
    );
    type_line(&mut k, "S");
    let (batches, _) = pump(&mut k, &rx);
    assert_eq!(batches, 1, "one batch was asked for");
    assert_eq!(k.message, "got 3");
    assert_eq!(k.search_streams(), (0, 0), "return() removed the stream");
    // The worker had no credit left and its sender is gone: nothing more is ever sent.
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "no stale batch");
    // A late batch for a stream that is gone is dropped without a word.
    k.search_batch(Batch {
        stream: 1,
        items: Vec::new(),
        last: false,
    });
    assert_eq!(k.message, "got 3");
    assert!(!logs(&k).iter().any(|l| l.contains("script error")), "{:?}", logs(&k));
}

#[test]
fn c_search_api_return_while_waiting_settles_done() {
    let dir = Dir::new("ret", HISTORY, "");
    let (mut k, rx) = shell(
        &dir,
        r#"web.command("S", async () => {
             const it = web.history.search()[Symbol.asyncIterator]();
             const p = it.next();
             const r = await it.return("x");
             const q = await p;
             const after = await it.next();
             web.cmd("echo " + JSON.stringify([r, q.done, after.done]));
           });"#,
    );
    type_line(&mut k, "S");
    assert_eq!(k.search_streams(), (0, 0));
    assert_eq!(k.message, r#"[{"value":"x","done":true},true,true]"#);
    // The worker may have sent its one credited batch before it saw the cancel: it is dropped.
    if let Ok(b) = rx.recv_timeout(Duration::from_millis(300)) {
        k.search_batch(b);
    }
    assert_eq!(k.message, r#"[{"value":"x","done":true},true,true]"#);
}

#[test]
fn c_search_api_large_history_streams_in_batches() {
    let n = 50_000;
    let dir = Dir::new("large", &big_history(n), "");
    let (mut k, rx) = shell(
        &dir,
        r#"web.command("S", async () => {
             let n = 0, last = null;
             for await (const it of web.history.search()) { n++; last = it.url; }
             web.cmd("echo " + n + " " + last);
           });"#,
    );
    type_line(&mut k, "S");
    let (batches, longest) = pump(&mut k, &rx);
    assert_eq!(batches, n.div_ceil(SEARCH_BATCH), "one batch per turn");
    assert!(batches > 1);
    // Same visits everywhere: newest first, so the oldest page comes last.
    assert_eq!(k.message, format!("{n} https://s0.test/p"));
    assert!(longest < BUDGET, "a turn took {longest:?}");
    assert!(!logs(&k).iter().any(|l| l.contains("script error")), "{:?}", logs(&k));
}

#[test]
fn c_search_api_source_drops_open_streams() {
    let dir = Dir::new("source", &big_history(SEARCH_BATCH * 2), "");
    std::fs::write(
        dir.0.join("config/web/profiles/default/init.js"),
        r#"web.command("S", async () => {
             for await (const it of web.history.search()) web.cmd("echo item " + it.url);
           });"#,
    )
    .unwrap();
    let home = dir.0.join("config").display().to_string();
    let files = init_files(&move |key| (key == "XDG_CONFIG_HOME").then(|| home.clone()), "default");
    let mut k = Keys::new(Some(dir.0.join("state")), String::new(), None);
    let rx = sink(&mut k);
    k.load_scripts_with(&files, BUDGET);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.script_ready();
    type_line(&mut k, "S");
    assert_eq!(k.search_streams(), (1, 1), "waiting for the first batch");
    let first = rx.recv_timeout(Duration::from_secs(30)).expect("the first batch");
    type_line(&mut k, "source");
    assert_eq!(k.message, "sourced 1 file(s)");
    assert_eq!(k.search_streams(), (0, 0), "the new runtime has no streams");
    // The old runtime's batch arrives late: dropped, nothing echoed, no error.
    k.search_batch(first);
    assert_eq!(k.message, "sourced 1 file(s)");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "the worker ended");
    assert!(!logs(&k).iter().any(|l| l.contains("script error")), "{:?}", logs(&k));
}

#[test]
fn c_search_api_bad_opts_throw_type_error() {
    let dir = Dir::new("bad", HISTORY, "");
    let cases = [
        "null",
        "42",
        "\"q\"",
        "[]",
        "new Map()",
        "{ q: 1 }",
        "{ query: 3 }",
        "{ searchMode: \"regex\" }",
        "{ searchMode: \"Fuzzy\" }",
        "{ limit: 0 }",
        "{ limit: -1 }",
        "{ limit: 1.5 }",
        "{ limit: \"3\" }",
        "{ limit: Infinity }",
    ];
    let checks: Vec<String> = cases
        .iter()
        .map(|c| {
            format!(
                r#"try {{ web.history.search({c}); bad.push({c:?}); }} catch (e) {{ if (!(e instanceof TypeError)) bad.push("not TypeError: " + {c:?}); }}"#
            )
        })
        .collect();
    let src = format!(
        r#"web.command("T", () => {{
             const bad = [];
             {}
             web.bookmarks.search(); web.buffers.search({{}}); web.history.search(undefined);
             web.history.search(Object.create(null));
             web.history.search({{ query: "a", limit: 3, searchMode: "case" }});
             web.cmd("echo " + JSON.stringify(bad));
           }});
           web.command("U", () => web.history.search({{ nope: 1 }}));"#,
        checks.join("\n")
    );
    let (mut k, _rx) = shell(&dir, &src);
    type_line(&mut k, "T");
    assert_eq!(k.message, "[]");
    // The error names the option and is shown at the user's line, not inside the built-in.
    type_line(&mut k, "U");
    assert!(
        k.message.starts_with("init.js:") && k.message.contains("unknown option \"nope\""),
        "{}",
        k.message
    );
    // Nothing was read for iterators that were never iterated, and none of them is waiting.
    assert_eq!(k.search_streams().1, 0);
}

#[test]
fn c_search_api_no_sink_ends_at_once() {
    // Without an event loop (no sink) an iterator is simply empty.
    let mut k = Keys::new(None, String::new(), None);
    assert!(k.load_script_source(
        "init.js",
        r#"web.command("S", async () => {
             let n = 0;
             for await (const it of web.history.search()) n++;
             web.cmd("echo n" + n);
           });"#,
        BUDGET
    ));
    type_line(&mut k, "S");
    assert_eq!(k.message, "n0");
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
