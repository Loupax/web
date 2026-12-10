//! C-SEARCH-API: `web.buffers.search`, `web.bookmarks.search`, `web.history.search` (SCRIPTING.md
//! "Searching: `.search(opts?)`"; DECISIONS.md 2026-12-04).
//!
//! One contract for every source: `search(opts?)` checks its options at once (a `TypeError` for a bad
//! one) and returns an `AsyncIterable` of frozen items. Nothing is read until the first `next()`.
//!
//! The pieces:
//! - **JS** (`SEARCH_JS`, compiled under the built-in name `web:search`, so an error thrown there is
//!   shown at the user's line): the iterator. It keeps the current batch and hands out one item per
//!   `next()` (an already-resolved promise); with the batch used up it asks Rust for the next one
//!   (`pull`) and waits.
//! - **Main thread** (`Streams`, owned by `Scripts`): one `Stream` per iterator, keyed by a number that
//!   is never reused (so a batch for an iterator of a runtime `:source` dropped finds nothing). A `pull`
//!   keeps the promise's `resolve` and gives the worker one credit (the first `pull` starts the worker).
//! - **Worker** (`run`, a thread per stream): reads the file (`DIR/history`, `DIR/bookmarks`) or takes
//!   the buffers' snapshot, filters and ranks with the pickers' own code (`picker::row_score`,
//!   `picker::history_pages`, `bookmarks::load`), then sends `SEARCH_BATCH` items per credit through
//!   the event loop's channel (`Sink`). `Keys::search_batch` settles that stream's promise in a budgeted
//!   call of its own: one batch per event-loop turn, so a 50 000-line history never holds the
//!   compositor for long and never meets `SCRIPT_BUDGET_MS`.
//! - **Cancellation**: `return()` (a `break` out of `for await`) removes the stream; that drops the
//!   credit sender, so the worker's next wait fails and it ends without sending anything more. A
//!   `next()` still waiting then settles as done. `:source` drops every stream the same way, silently.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};

use rquickjs::context::EvalOptions;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Function, Object, Persistent, Promise, Value};

use crate::buffers::BufferInfo;
use crate::config::SEARCH_BATCH;
use crate::keys::Keys;
use crate::picker::row_score;

/// Which of `web.buffers`, `web.bookmarks`, `web.history` a stream searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Buffers,
    Bookmarks,
    History,
}

impl Source {
    /// The `web.<name>` object and the items' `source`.
    pub fn name(self) -> &'static str {
        match self {
            Source::Buffers => "buffers",
            Source::Bookmarks => "bookmarks",
            Source::History => "history",
        }
    }
}

/// `searchMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The pickers' fuzzy match (`picker::row_score`: every term in its best field, smartcase), best
    /// score first, ties in the source's order.
    Fuzzy,
    /// Every whitespace-separated term is a substring of some field, case ignored. Score 0, the
    /// source's order.
    Literal,
    /// The same, case-sensitive.
    Case,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "fuzzy" => Some(Mode::Fuzzy),
            "literal" => Some(Mode::Literal),
            "case" => Some(Mode::Case),
            _ => None,
        }
    }
}

/// A search's checked options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub query: String,
    pub mode: Mode,
    /// At most this many items (None: all).
    pub limit: Option<usize>,
}

/// The score of a row whose filter texts are `fields`, or None when it does not match. An empty
/// query matches everything with 0.
pub fn score(q: &Query, fields: &[String]) -> Option<i32> {
    match q.mode {
        Mode::Fuzzy => row_score(&q.query, fields),
        Mode::Literal => {
            let fields: Vec<String> = fields.iter().map(|f| f.to_lowercase()).collect();
            q.query
                .split_whitespace()
                .all(|t| {
                    let t = t.to_lowercase();
                    fields.iter().any(|f| f.contains(&t))
                })
                .then_some(0)
        }
        Mode::Case => q
            .query
            .split_whitespace()
            .all(|t| fields.iter().any(|f| f.contains(t)))
            .then_some(0),
    }
}

/// `rows` (in the source's order, each with its filter texts) filtered and ranked for `q`: best score
/// first, ties (and every literal/case match) in the source's order; at most `q.limit`.
pub fn rank<T>(rows: Vec<(T, Vec<String>)>, q: &Query) -> Vec<(i32, T)> {
    let mut out: Vec<(i32, T)> = rows
        .into_iter()
        .filter_map(|(item, fields)| score(q, &fields).map(|s| (s, item)))
        .collect();
    // Stable: ties keep the source's order.
    out.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    if let Some(n) = q.limit {
        out.truncate(n);
    }
    out
}

/// One item as the worker found it (made into a frozen JS object on the main thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Buffer {
        score: i32,
        info: BufferInfo,
    },
    Bookmark {
        score: i32,
        url: String,
        title: String,
    },
    History {
        score: i32,
        url: String,
        title: String,
        visits: u32,
        /// unix ms.
        last: u64,
    },
    /// C-BUFSEARCH: one snippet of a buffer's page text (`web.buffers.searchContents`).
    Content {
        number: u32,
        title: String,
        url: String,
        snippet: String,
        match_count: u32,
        score: i32,
    },
}

/// What the worker sends for one credit: the next items, and whether they are the last.
#[derive(Debug)]
pub struct Batch {
    pub stream: u64,
    pub items: Vec<Item>,
    pub last: bool,
}

/// Where workers deliver their batches (the event loop's channel; tests use their own).
pub type Sink = Arc<dyn Fn(Batch) + Send + Sync>;

/// The ranked items of `source` for `q`. Buffers come from `buffers` (the snapshot taken when
/// `search` was called); bookmarks and history from their files in `dir` (none without one).
pub fn items(source: Source, q: &Query, dir: Option<&std::path::Path>, buffers: Vec<BufferInfo>) -> Vec<Item> {
    match source {
        Source::Buffers => {
            let rows = buffers
                .into_iter()
                .map(|b| {
                    // `:ls`'s fields (buffers::rows): title, hostname, description.
                    let host = url::Url::parse(&b.url)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_string))
                        .unwrap_or_default();
                    let fields = vec![b.title.clone(), host, b.description.clone()];
                    (b, fields)
                })
                .collect();
            rank(rows, q)
                .into_iter()
                .map(|(score, info)| Item::Buffer { score, info })
                .collect()
        }
        Source::Bookmarks => {
            // `:bookmarkSearch`'s order and fields (bookmarks::rows): newest first; URL without
            // scheme and `www.`, title.
            let rows = crate::bookmarks::load(dir)
                .into_iter()
                .rev()
                .map(|(url, title)| {
                    let fields = vec![crate::completion::strip_scheme_www(&url).to_string(), title.clone()];
                    ((url, title), fields)
                })
                .collect();
            rank(rows, q)
                .into_iter()
                .map(|(score, (url, title))| Item::Bookmark { score, url, title })
                .collect()
        }
        Source::History => {
            let data = dir.and_then(|d| std::fs::read(d.join("history")).ok()).unwrap_or_default();
            let rows = crate::picker::history_pages(&String::from_utf8_lossy(&data))
                .into_iter()
                .map(|p| {
                    let fields = vec![p.url[p.skip..].to_string(), p.title.clone()];
                    (p, fields)
                })
                .collect();
            rank(rows, q)
                .into_iter()
                .map(|(score, p)| Item::History {
                    score,
                    url: p.url,
                    title: p.title,
                    visits: p.visits,
                    last: p.last,
                })
                .collect()
        }
    }
}

/// The worker: ranks, then sends one batch per credit (at least one batch, the last marked). Ends
/// as soon as the credit sender is gone (the stream was returned or its runtime dropped).
fn run(stream: u64, source: Source, q: Query, dir: Option<PathBuf>, buffers: Vec<BufferInfo>, credit: mpsc::Receiver<()>, sink: Sink) {
    let mut found = items(source, &q, dir.as_deref(), buffers).into_iter().peekable();
    loop {
        if credit.recv().is_err() {
            return;
        }
        let batch: Vec<Item> = found.by_ref().take(SEARCH_BATCH).collect();
        let last = found.peek().is_none();
        sink(Batch {
            stream,
            items: batch,
            last,
        });
        if last {
            return;
        }
    }
}

/// Stream numbers, never reused in a process (a runtime made by `:source` starts no lower).
pub(crate) static NEXT_STREAM: AtomicU64 = AtomicU64::new(1);

/// One iterator's state on the main thread, from its first `next()` to its last batch or `return()`.
struct Stream {
    /// Gives the worker one more batch; dropping it ends the worker.
    credit: mpsc::Sender<()>,
    /// The `pull` waiting for its batch.
    waiter: Option<Persistent<Function<'static>>>,
}

/// The open streams of one runtime, and what their workers need.
#[derive(Default)]
pub struct Streams {
    map: HashMap<u64, Stream>,
    dir: Option<PathBuf>,
    sink: Option<Sink>,
    /// C-BUFSEARCH: the open `web.buffers.searchContents` requests (bufsearch.rs).
    pub contents: crate::bufsearch::Searches,
}

impl Streams {
    /// Where bookmarks and history are read, and where workers deliver (`Keys::run_init`).
    pub fn set_env(&mut self, dir: Option<PathBuf>, sink: Option<Sink>) {
        self.dir = dir;
        self.sink = sink;
    }

    /// How many streams are open.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.map.len()
    }

    /// Whether stream `id` is open.
    pub fn has(&self, id: u64) -> bool {
        self.map.contains_key(&id)
    }

    /// How many streams wait for a batch from their worker.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.map.values().filter(|s| s.waiter.is_some()).count()
    }

    /// Drops every stream (their workers end, their waiting promises stay pending and go with the runtime).
    pub fn clear(&mut self) {
        self.map.clear();
        self.contents.clear();
    }

    /// The waiting `pull`'s resolver for `b` (None: the stream is gone, or nothing waits: dropped). The
    /// last batch closes the stream.
    pub fn take_waiter(&mut self, b: &Batch) -> Option<Persistent<Function<'static>>> {
        let s = self.map.get_mut(&b.stream)?;
        let w = s.waiter.take();
        if b.last {
            self.map.remove(&b.stream);
        }
        w
    }
}

/// The iterator and `search`'s option checks, made once per source with its natives. With
/// `contents` (C-BUFSEARCH, bufsearch.rs) it makes `web.buffers.searchContents` instead: the same
/// iterator, its own options.
const SEARCH_JS: &str = r#"(name, start, pull, cancel, contents) => {
  const KEYS = contents ? ["query", "searchMode", "maxPerBuffer", "limit"] : ["query", "limit", "searchMode"];
  const MODES = ["fuzzy", "literal", "case"];
  const what = contents ? "web.buffers.searchContents: " : "web." + name + ".search: ";
  const fail = (m) => { throw new TypeError(what + m); };
  const settled = (value, done) => Promise.resolve({ value, done });
  class SearchIterator {
    #id; #args; #buf = []; #at = 0; #done = false; #wait = null;
    constructor(id, args) { this.#id = id; this.#args = args; }
    [Symbol.asyncIterator]() { return this; }
    next() {
      if (this.#at < this.#buf.length) return settled(this.#buf[this.#at++], false);
      if (this.#done) return settled(undefined, true);
      if (this.#wait === null) {
        const args = this.#args;
        this.#args = [];
        this.#wait = pull(this.#id, ...args).then((b) => {
          this.#wait = null;
          if (this.#done) return;
          this.#buf = b.items;
          this.#at = 0;
          if (b.last) this.#done = true;
        });
      }
      return this.#wait.then(() => this.next());
    }
    return(value) {
      this.#buf = [];
      this.#at = 0;
      if (!this.#done) {
        this.#done = true;
        cancel(this.#id);
      }
      return settled(value, true);
    }
  }
  Object.freeze(SearchIterator.prototype);
  const positive = (v, what) => {
    if (v !== undefined && !(Number.isSafeInteger(v) && v > 0)) fail(what + " must be a positive integer");
  };
  const check = (opts) => {
    if (opts === null || typeof opts !== "object") fail("opts must be a plain object");
    const proto = Object.getPrototypeOf(opts);
    if (proto !== Object.prototype && proto !== null) fail("opts must be a plain object");
    for (const k of Object.keys(opts)) {
      if (!KEYS.includes(k)) fail("unknown option " + JSON.stringify(k) + " (known: " + KEYS.join(", ") + ")");
    }
    positive(opts.limit, "limit");
  };
  if (contents) {
    return function searchContents(opts) {
      check(opts);
      if (typeof opts.query !== "string") fail("query must be a string");
      positive(opts.maxPerBuffer, "maxPerBuffer");
      const mode = opts.searchMode === undefined ? "literal" : opts.searchMode;
      if (!MODES.includes(mode)) fail('searchMode must be "literal", "case" or "fuzzy"');
      const per = opts.maxPerBuffer === undefined ? 1 : opts.maxPerBuffer;
      return new SearchIterator(start(), [opts.query, mode, per, opts.limit === undefined ? 0 : opts.limit]);
    };
  }
  return function search(opts) {
    if (opts === undefined) opts = {};
    check(opts);
    const query = opts.query === undefined ? "" : opts.query;
    if (typeof query !== "string") fail("query must be a string");
    const limit = opts.limit;
    const mode = opts.searchMode === undefined ? "fuzzy" : opts.searchMode;
    if (!MODES.includes(mode)) fail('searchMode must be "fuzzy", "literal" or "case"');
    return new SearchIterator(start(), [query, mode, limit === undefined ? 0 : limit]);
  };
}"#;

/// Puts `search` on `obj` (`web.<source>`). `buffers` gives the buffers' snapshot (what
/// `web.buffers.list()` returns) when the iteration starts (the first `next()`).
pub fn install<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    source: Source,
    streams: &Rc<RefCell<Streams>>,
    buffers: Rc<dyn Fn() -> Vec<BufferInfo>>,
) -> rquickjs::Result<()> {
    // A number for a new iterator; nothing is read or registered until its first `next()`.
    let start = Function::new(ctx.clone(), || NEXT_STREAM.fetch_add(1, Ordering::Relaxed) as f64)?;
    let st = streams.clone();
    // `pull(id, query, mode, limit)` (the options on the first call only): a promise of the next batch.
    let pull = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, id: f64, query: Opt<String>, mode: Opt<String>, limit: Opt<f64>| -> rquickjs::Result<Promise<'js>> {
            let (promise, resolve, _reject) = ctx.promise()?;
            let id = id as u64;
            let mut guard = st.borrow_mut();
            let Streams { map, dir, sink, .. } = &mut *guard;
            if let Some(s) = map.get_mut(&id) {
                s.waiter = Some(Persistent::save(&ctx, resolve));
                let _ = s.credit.send(());
                return Ok(promise);
            }
            let first = match (query.0, mode.0.as_deref().and_then(Mode::parse), sink.clone()) {
                (Some(query), Some(mode), Some(sink)) => Some((
                    Query {
                        query,
                        mode,
                        limit: limit.0.filter(|l| *l >= 1.0).map(|l| l as usize),
                    },
                    sink,
                )),
                _ => None,
            };
            // The first `next()`: start the worker with one credit.
            let spawned = first.and_then(|(q, sink)| {
                let snapshot = if source == Source::Buffers { buffers() } else { Vec::new() };
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(());
                let dir = dir.clone();
                std::thread::Builder::new()
                    .name("web-search".into())
                    .spawn(move || run(id, source, q, dir, snapshot, rx, sink))
                    .ok()
                    .map(|_| tx)
            });
            match spawned {
                Some(credit) => {
                    let waiter = Some(Persistent::save(&ctx, resolve));
                    map.insert(id, Stream { credit, waiter });
                }
                None => {
                    // Already returned, or no event loop to deliver on (no sink): the iterator is done.
                    drop(guard);
                    resolve.call::<_, Value>((batch_object(&ctx, Vec::new(), true)?,))?;
                }
            }
            Ok(promise)
        },
    )?;
    let st = streams.clone();
    let cancel = Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<()> {
        // Dropping the stream drops the credit sender: the worker ends at its next wait.
        let w = st.borrow_mut().map.remove(&(id as u64)).and_then(|s| s.waiter);
        if let Some(w) = w {
            w.restore(&ctx)?.call::<_, Value>((batch_object(&ctx, Vec::new(), true)?,))?;
        }
        Ok(())
    })?;
    let search: Value = factory(ctx)?.call((source.name(), start, pull, cancel, false))?;
    obj.set("search", search)
}

/// `SEARCH_JS` compiled (as the built-in `web:search`): call it with `(name, start, pull, cancel,
/// contents)`.
pub fn factory<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Function<'js>> {
    let mut opts = EvalOptions::default();
    opts.strict = true;
    opts.filename = Some("web:search".to_string());
    ctx.eval_with_options(SEARCH_JS, opts)
}

/// `{ items, last }` for a `pull`: `items` a new array of frozen item objects.
pub fn batch_object<'js>(ctx: &Ctx<'js>, items: Vec<Item>, last: bool) -> rquickjs::Result<Object<'js>> {
    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    let arr = Array::new(ctx.clone())?;
    for (i, item) in items.into_iter().enumerate() {
        let o = Object::new(ctx.clone())?;
        match item {
            Item::Buffer { score, info: b } => {
                o.set("source", "buffers")?;
                o.set("score", score)?;
                o.set("title", b.title)?;
                o.set("url", b.url)?;
                o.set("number", b.number)?;
                o.set("description", b.description)?;
                o.set("current", b.current)?;
                o.set("alternate", b.alternate)?;
                o.set("loading", b.loading)?;
                o.set("crashed", b.crashed)?;
                o.set("audible", b.audible)?;
                o.set("unread", b.unread as u32)?;
                o.set("createdAt", b.created_at as f64)?;
                o.set("lastActiveAt", b.last_active_at as f64)?;
            }
            Item::Bookmark { score, url, title } => {
                o.set("source", "bookmarks")?;
                o.set("score", score)?;
                o.set("title", title)?;
                o.set("url", url)?;
            }
            Item::History {
                score,
                url,
                title,
                visits,
                last,
            } => {
                o.set("source", "history")?;
                o.set("score", score)?;
                o.set("title", title)?;
                o.set("url", url)?;
                o.set("visits", visits)?;
                o.set("lastVisit", last as f64)?;
            }
            Item::Content {
                number,
                title,
                url,
                snippet,
                match_count,
                score,
            } => {
                o.set("source", "buffer-contents")?;
                o.set("number", number)?;
                o.set("title", title)?;
                o.set("url", url)?;
                o.set("snippet", snippet)?;
                o.set("matchCount", match_count)?;
                o.set("score", score)?;
            }
        }
        freeze.call::<_, Value>((o.clone(),))?;
        arr.set(i, o)?;
    }
    let b = Object::new(ctx.clone())?;
    b.set("items", arr)?;
    b.set("last", last)?;
    Ok(b)
}

// ---- the shell's side ----

impl Keys {
    /// Where search workers deliver (main.rs: the event loop's channel). Set before the scripts load.
    pub fn set_search_sink(&mut self, sink: Sink) {
        self.search_sink = Some(sink.clone());
        let dir = self.state_dir();
        if let Some(s) = self.scripts.as_mut() {
            s.search_env(dir, Some(sink));
        }
    }

    /// A worker's batch arrived: settle its stream's waiting `next()` in a call of its own (the lines
    /// that call queued run after it). A batch for a stream that is gone is dropped.
    pub fn search_batch(&mut self, b: Batch) {
        if !self.scripts.as_ref().is_some_and(|s| s.search_has(b.stream)) {
            return;
        }
        self.script_sync();
        let Some(s) = self.scripts.as_mut() else { return };
        if let Some(r) = s.search_deliver(b) {
            self.finish_script_call(r);
        }
    }

    /// How many search streams are open, and how many wait for a batch.
    #[cfg(test)]
    pub fn search_streams(&self) -> (usize, usize) {
        self.scripts.as_ref().map(|s| s.search_streams()).unwrap_or((0, 0))
    }
}
