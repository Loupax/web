//! C-BUFSEARCH (issue #805; SCRIPTING.md "Searching page text: `web.buffers.searchContents`";
//! PROTOCOL.md "Searching page text"; DECISIONS.md 2026-12-04): a script searches the visible text
//! of every open buffer. The engine host does the searching, inside each page's renderer, and
//! answers per page with only the matching snippets; the shell streams them to the script.
//!
//! The pieces:
//! - **JS**: the same iterator as `web.*.search` (`script_search::SEARCH_JS`, made with `contents`),
//!   its own options. Nothing happens until the first `next()`.
//! - **The first `pull`** takes the buffers' snapshot (those with a page), keeps a `Search` with the
//!   pages still to answer, and queues one `search-text` (no `tab`: the host searches every page)
//!   in the runtime's outbox. After the call into JS, `Keys::contents_flush` turns the outbox into
//!   `Effect::Send` plus `Effect::SearchTimeout` (`CONTENTS_TIMEOUT_MS`).
//! - **Each `search-result`** (`Keys::search_text_result`) adds that page's snippets to the queue and
//!   marks it done; a `next()` waiting is settled in a budgeted call of its own. A page the snapshot
//!   does not have (one opened since, a page that is no buffer) is ignored.
//! - **The timeout** (`Keys::search_text_timeout`) marks every page still silent as done (an
//!   unresponsive or throttled renderer never stalls the stream). The stream ends when every page
//!   is done or `limit` items were given.
//! - **Cancellation**: `return()` (`break`) removes the search; replies for its `req` that come later
//!   find nothing and are dropped. `:source` drops every search (`Streams::clear`).
//!
//! Neither the query nor a snippet is logged (protocol.rs `log_line`, `log_text`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, Object, Persistent, Promise, Value};

use crate::buffers::BufferInfo;
use crate::config::{CONTENTS_MIN_QUERY, CONTENTS_SNIPPET_LEN, CONTENTS_TIMEOUT_MS};
use crate::keys::{Effect, Keys};
use crate::protocol::{Command, SearchMatch};
use crate::script_search::{batch_object, factory, Item, Streams, NEXT_STREAM};

/// The buffer a page belongs to, as the snapshot had it.
#[derive(Debug, Clone)]
struct Page {
    number: u32,
    title: String,
    url: String,
}

/// One `searchContents` iterator from its first `next()` to its end.
struct Search {
    /// The `pull` waiting for items.
    waiter: Option<Persistent<Function<'static>>>,
    /// Items that came while nothing waited, oldest first.
    queue: Vec<Item>,
    /// The pages that have not answered yet, by the host's page id.
    pending: HashMap<u64, Page>,
    /// Items still to give before `limit` (None: no limit).
    left: Option<usize>,
}

/// A `next()` to settle: its resolver, the items, whether they are the last.
pub type Settle = (Persistent<Function<'static>>, Vec<Item>, bool);

/// The open `searchContents` requests of one runtime (`Streams::contents`).
#[derive(Default)]
pub struct Searches {
    map: HashMap<u64, Search>,
    /// `search-text` commands queued by a call into JS (`Keys::contents_flush` sends them).
    outbox: Vec<(u64, Command)>,
}

impl Searches {
    /// Drops every search (`:source`); their waiting `next()`s go with the runtime.
    pub fn clear(&mut self) {
        self.map.clear();
        self.outbox.clear();
    }

    /// Whether request `req` is open.
    pub fn has(&self, req: u64) -> bool {
        self.map.contains_key(&req)
    }

    /// How many requests are open (tests).
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.map.len()
    }

    /// The queued commands of requests still open.
    pub fn take_outbox(&mut self) -> Vec<(u64, Command)> {
        let out = std::mem::take(&mut self.outbox);
        out.into_iter().filter(|(req, _)| self.map.contains_key(req)).collect()
    }

    /// The waiting `next()` of `req`, when it has something to get: the queued items, or the end.
    /// The end removes the search.
    fn settle(&mut self, req: u64) -> Option<Settle> {
        let s = self.map.get_mut(&req)?;
        let last = s.pending.is_empty();
        if s.waiter.is_none() || (s.queue.is_empty() && !last) {
            return None;
        }
        let w = s.waiter.take()?;
        let items = std::mem::take(&mut s.queue);
        if last {
            self.map.remove(&req);
        }
        Some((w, items, last))
    }

    /// Page `tab`'s answer to `req`: its snippets join the queue (up to the limit) and it is done.
    /// Returns the `next()` to settle, if one waits.
    pub fn result(&mut self, req: u64, tab: u64, matches: Vec<SearchMatch>, total: u32) -> Option<Settle> {
        let s = self.map.get_mut(&req)?;
        let page = s.pending.remove(&tab)?;
        for m in matches {
            if s.left == Some(0) {
                break;
            }
            s.queue.push(Item::Content {
                number: page.number,
                title: page.title.clone(),
                url: page.url.clone(),
                snippet: m.snippet,
                match_count: total,
                score: m.score,
            });
            s.left = s.left.map(|l| l - 1);
        }
        if s.left == Some(0) {
            // The limit is reached: the other pages' answers are not needed.
            s.pending.clear();
        }
        self.settle(req)
    }

    /// `req`'s time is up: the pages that have not answered are done. Returns how many there were
    /// and the `next()` to settle, if one waits.
    pub fn timeout(&mut self, req: u64) -> (usize, Option<Settle>) {
        let Some(s) = self.map.get_mut(&req) else { return (0, None) };
        let silent = s.pending.len();
        s.pending.clear();
        (silent, self.settle(req))
    }
}

/// Puts `searchContents` on `obj` (`web.buffers`). `buffers` gives the buffers' snapshot when the
/// iteration starts (the first `next()`).
pub fn install<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    streams: &Rc<RefCell<Streams>>,
    buffers: Rc<dyn Fn() -> Vec<BufferInfo>>,
) -> rquickjs::Result<()> {
    let start = Function::new(ctx.clone(), || NEXT_STREAM.fetch_add(1, Ordering::Relaxed) as f64)?;
    let st = streams.clone();
    // `pull(id, query, mode, maxPerBuffer, limit)` (the options on the first call only).
    let pull = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>,
              id: f64,
              query: Opt<String>,
              mode: Opt<String>,
              per: Opt<f64>,
              limit: Opt<f64>|
              -> rquickjs::Result<Promise<'js>> {
            let (promise, resolve, _reject) = ctx.promise()?;
            let id = id as u64;
            let mut guard = st.borrow_mut();
            let c = &mut guard.contents;
            if let Some(s) = c.map.get_mut(&id) {
                s.waiter = Some(Persistent::save(&ctx, resolve));
                let ready = c.settle(id);
                drop(guard);
                if let Some((w, items, last)) = ready {
                    w.restore(&ctx)?.call::<_, Value>((batch_object(&ctx, items, last)?,))?;
                }
                return Ok(promise);
            }
            // The first `next()`: ask the host, unless there is nothing to search.
            let pages: HashMap<u64, Page> = match (&query.0, &mode.0) {
                (Some(q), Some(_)) if q.trim().chars().count() >= CONTENTS_MIN_QUERY => buffers()
                    .into_iter()
                    .filter_map(|b| {
                        b.tab.map(|t| {
                            (
                                t,
                                Page {
                                    number: b.number,
                                    title: b.title,
                                    url: b.url,
                                },
                            )
                        })
                    })
                    .collect(),
                _ => HashMap::new(),
            };
            let (Some(query), Some(mode), false) = (query.0, mode.0, pages.is_empty()) else {
                drop(guard);
                resolve.call::<_, Value>((batch_object(&ctx, Vec::new(), true)?,))?;
                return Ok(promise);
            };
            let max_per_tab = per.0.filter(|p| *p >= 1.0).map(|p| p.min(u32::MAX as f64) as u32).unwrap_or(1);
            let left = limit.0.filter(|l| *l >= 1.0).map(|l| l as usize);
            c.map.insert(
                id,
                Search {
                    waiter: Some(Persistent::save(&ctx, resolve)),
                    queue: Vec::new(),
                    pending: pages,
                    left,
                },
            );
            c.outbox.push((
                id,
                Command::SearchText {
                    req: id,
                    query,
                    mode,
                    max_per_tab,
                    snippet_len: CONTENTS_SNIPPET_LEN,
                },
            ));
            Ok(promise)
        },
    )?;
    let st = streams.clone();
    let cancel = Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<()> {
        // Replies that come later for this request find nothing and are dropped.
        let w = st.borrow_mut().contents.map.remove(&(id as u64)).and_then(|s| s.waiter);
        if let Some(w) = w {
            w.restore(&ctx)?.call::<_, Value>((batch_object(&ctx, Vec::new(), true)?,))?;
        }
        Ok(())
    })?;
    let f: Value = factory(ctx)?.call(("buffers", start, pull, cancel, true))?;
    obj.set("searchContents", f)
}

// ---- the shell's side ----

impl Keys {
    /// After a call into JS: the `search-text` commands it queued go to the host, each with its
    /// timeout.
    pub(crate) fn contents_flush(&mut self) {
        let Some(s) = self.scripts.as_ref() else { return };
        for (req, cmd) in s.contents().take_outbox() {
            self.effects.push(Effect::Send(cmd));
            self.effects.push(Effect::SearchTimeout {
                req,
                ms: CONTENTS_TIMEOUT_MS,
            });
        }
    }

    /// A page's `search-result`: its snippets go to the request's iterator. A reply for a request
    /// that is gone (returned, `:source`) or a page it did not ask is dropped.
    pub fn search_text_result(&mut self, tab: u64, req: u64, matches: Vec<SearchMatch>, total: u32) {
        if !self.scripts.as_ref().is_some_and(|s| s.contents().has(req)) {
            return;
        }
        self.script_sync();
        let Some(s) = self.scripts.as_mut() else { return };
        let ready = s.contents().result(req, tab, matches, total);
        if let Some((w, items, last)) = ready {
            let r = s.contents_deliver(w, items, last);
            self.finish_script_call(r);
        }
    }

    /// Request `req`'s time is up (`Effect::SearchTimeout`): the pages still silent are done.
    pub fn search_text_timeout(&mut self, req: u64) {
        if !self.scripts.as_ref().is_some_and(|s| s.contents().has(req)) {
            return;
        }
        self.script_sync();
        let Some(s) = self.scripts.as_mut() else { return };
        let (silent, ready) = s.contents().timeout(req);
        if silent > 0 {
            self.effects
                .push(Effect::Log(format!("search-text {req}: {silent} page(s) did not answer in time")));
        }
        if let Some((w, items, last)) = ready {
            let r = s.contents_deliver(w, items, last);
            self.finish_script_call(r);
        }
    }

    /// How many `searchContents` requests are open (tests).
    #[cfg(test)]
    pub fn contents_open(&self) -> usize {
        self.scripts.as_ref().map(|s| s.contents().count()).unwrap_or(0)
    }
}
