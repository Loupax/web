//! C-BUFSEARCH (PROTOCOL.md "Searching page text"; SCRIPTING.md `web.buffers.searchContents`): the
//! shell asks every page (or one, `tab`) to search its visible text; each page answers with one
//! `search-result` holding only its matching snippets.
//!
//! Renderer: every main frame's script context gets bufsearch.js before any page script (`install`,
//! renderer.rs step 8). It returns a function, which the renderer keeps per frame (never on
//! `window`: pages can neither call it nor forge its answers); it reads `document.body.innerText`,
//! at most `TEXT_CAP`. The browser process sends `BUFSEARCH_MSG` (request, query, mode, max,
//! snippet length) to the page's main frame; the renderer reads the text, matches it here in Rust
//! (`search_text`, in the renderer process) and answers with `BUFSEARCH_RESULT_MSG`: the total and
//! the best snippets only. The page's full text never leaves the renderer.
//!
//! Browser: a crashed page (its renderer gone until the next load) is answered `skipped: crashed`
//! at once, an `about:blank` page with no matches, an unknown `tab` with `skipped: closed`. This host
//! never discards a page, so it never answers `unloaded` (PROTOCOL.md's contract for other hosts).
//!
//! Neither the query nor any snippet is ever logged (`protocol::event_text`, `command_log_text`).

use std::cell::RefCell;
use std::collections::HashSet;

use cef::*;

use crate::protocol::{Event, SearchMatch, SearchMode, TabId};

/// Browser -> renderer: argument 0 the request (an int), 1 the query, 2 the mode's name, 3 the most
/// snippets, 4 the snippet length in characters.
pub const BUFSEARCH_MSG: &str = "web-host.bufsearch";
/// Renderer -> browser: argument 0 the request, 1 the total, 2 the number of snippets `n`, then for
/// each snippet `i` its text at `3 + 2i` and its score at `4 + 2i`.
pub const BUFSEARCH_RESULT_MSG: &str = "web-host.bufsearch-result";

/// The most text of one page searched, in UTF-8 bytes (a huge page cannot stall its renderer).
pub const TEXT_CAP: usize = 512 * 1024;
/// `max_per_tab` is capped at this many snippets.
pub const MAX_PER_TAB: u32 = 100;
/// `snippet_len` is kept between these (characters).
pub const SNIPPET_MIN: u32 = 16;
pub const SNIPPET_MAX: u32 = 1000;
/// Fuzzy matching goes over blocks of at most this many characters (a long line is cut into
/// several), as the pickers match texts on their first 512 characters.
pub const FUZZY_BLOCK: usize = 512;

const BUFSEARCH_JS: &str = include_str!("bufsearch.js");

// ---- matching (pure, unit tested) ----

/// fzf-style fuzzy matching: the same algorithm and scores as the shell's pickers
/// (web/shell/src/picker.rs `fuzzy_score`, copied: the two crates share no code).
mod fuzzy {
    const SCORE_MATCH: i32 = 16;
    const BONUS_BOUNDARY: i32 = 8;
    const BONUS_CAMEL: i32 = 7;
    const BONUS_CONSECUTIVE: i32 = 4;
    const GAP_START: i32 = 3;
    const GAP_EXTENSION: i32 = 1;

    fn is_separator(c: char) -> bool {
        !c.is_alphanumeric()
    }

    fn position_bonus(text: &[char], i: usize) -> i32 {
        let Some(prev) = i.checked_sub(1).map(|p| text[p]) else {
            return BONUS_BOUNDARY;
        };
        let c = text[i];
        if is_separator(prev) && !is_separator(c) {
            BONUS_BOUNDARY
        } else if prev.is_lowercase() && c.is_uppercase() {
            BONUS_CAMEL
        } else {
            0
        }
    }

    /// Smartcase: case matters only when the pattern has a capital.
    fn folder(pattern: &str) -> impl Fn(char) -> char {
        let case = pattern.chars().any(char::is_uppercase);
        move |c: char| if case { c } else { c.to_lowercase().next().unwrap_or(c) }
    }

    /// Where a greedy left-to-right placement of `pattern` in `text` starts (None: no placement).
    pub fn first_at(pattern: &str, text: &[char]) -> Option<usize> {
        let fold = folder(pattern);
        let p: Vec<char> = pattern.chars().map(&fold).collect();
        let (mut k, mut start) = (0, None);
        for (j, &c) in text.iter().enumerate() {
            if k < p.len() && fold(c) == p[k] {
                if k == 0 {
                    start = Some(j);
                }
                k += 1;
            }
        }
        (k == p.len()).then_some(start.unwrap_or(0))
    }

    /// The best placement's score of `pattern` in `text` (picker.rs `fuzzy_score`).
    pub fn score(pattern: &str, orig: &[char]) -> Option<i32> {
        let fold = folder(pattern);
        let p: Vec<char> = pattern.chars().map(&fold).collect();
        if p.is_empty() {
            return Some(0);
        }
        let t: Vec<char> = orig.iter().map(|&c| fold(c)).collect();
        first_at(pattern, orig)?;
        let n = t.len();
        const NONE: i32 = i32::MIN / 2;
        let mut prev = vec![NONE; n];
        let mut prev_chunk = vec![0; n];
        for (i, &pc) in p.iter().enumerate() {
            let mut cur = vec![NONE; n];
            let mut cur_chunk = vec![0; n];
            let mut gapped = NONE;
            for j in 0..n {
                if j >= 2 && prev[j - 2] > NONE {
                    gapped = gapped.max(prev[j - 2] - GAP_START);
                }
                if t[j] == pc {
                    let bonus = position_bonus(orig, j);
                    if i == 0 {
                        cur[j] = SCORE_MATCH + 2 * bonus;
                        cur_chunk[j] = bonus;
                    } else {
                        let from_gap = if gapped > NONE { gapped + SCORE_MATCH + bonus } else { NONE };
                        let (from_run, run_bonus) = if j >= 1 && prev[j - 1] > NONE {
                            let b = bonus.max(prev_chunk[j - 1]).max(BONUS_CONSECUTIVE);
                            (prev[j - 1] + SCORE_MATCH + b, if bonus >= BONUS_BOUNDARY { bonus } else { b })
                        } else {
                            (NONE, 0)
                        };
                        if from_run >= from_gap && from_run > NONE {
                            cur[j] = from_run;
                            cur_chunk[j] = run_bonus;
                        } else if from_gap > NONE {
                            cur[j] = from_gap;
                            cur_chunk[j] = bonus;
                        }
                    }
                }
                if gapped > NONE {
                    gapped -= GAP_EXTENSION;
                }
            }
            prev = cur;
            prev_chunk = cur_chunk;
        }
        prev.into_iter().filter(|&s| s > NONE).max()
    }
}

/// `text` cut to at most `cap` UTF-8 bytes, at a character boundary.
pub fn cap_text(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn find(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return needle.is_empty().then_some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Where `unit` matches `terms` in `mode` (the first match's character index) and its score; None
/// when it does not match. Literal and case: every term is a substring (score 0); fuzzy: every term
/// matches fuzzily, the score is the sum (as the pickers' `row_score` over one field).
fn match_unit(unit: &[char], terms: &[&str], mode: SearchMode) -> Option<(usize, i32)> {
    match mode {
        SearchMode::Literal | SearchMode::Case => {
            let folded: Vec<char>;
            let hay = if mode == SearchMode::Literal {
                folded = unit.iter().map(|&c| lower(c)).collect();
                &folded
            } else {
                unit
            };
            let mut first = usize::MAX;
            for t in terms {
                let needle: Vec<char> = if mode == SearchMode::Literal {
                    t.chars().map(lower).collect()
                } else {
                    t.chars().collect()
                };
                first = first.min(find(hay, &needle)?);
            }
            Some((first, 0))
        }
        SearchMode::Fuzzy => {
            let mut total = 0;
            for t in terms {
                total += fuzzy::score(t, unit)?;
            }
            Some((fuzzy::first_at(terms[0], unit).unwrap_or(0), total))
        }
    }
}

/// A snippet of `unit` around character `at`: at most `len` characters of it (a quarter of them
/// before `at`), runs of whitespace as one space, `…` where it was cut.
fn snippet(unit: &[char], at: usize, len: usize) -> String {
    let n = unit.len();
    let (start, end) = if n <= len {
        (0, n)
    } else {
        let start = at.saturating_sub(len / 4).min(n - len);
        (start, start + len)
    };
    let mut s = String::new();
    if start > 0 {
        s.push('…');
    }
    let mut space = false;
    for &c in &unit[start..end] {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !s.is_empty() && !s.ends_with('…') {
            s.push(' ');
        }
        space = false;
        s.push(c);
    }
    if end < n {
        s.push('…');
    }
    s
}

/// Searches a page's visible text: the units are its lines (fuzzy: blocks of at most `FUZZY_BLOCK`
/// characters of a line), blank ones skipped. Returns at most `max` snippets (literal and case: the
/// first ones in the page's order; fuzzy: the best scores first, ties in the page's order) and how
/// many units matched. The text is cut to `TEXT_CAP` first; an empty query matches nothing.
pub fn search_text(text: &str, query: &str, mode: SearchMode, max: u32, snippet_len: u32) -> (Vec<SearchMatch>, u32) {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return (Vec::new(), 0);
    }
    let max = max.clamp(1, MAX_PER_TAB) as usize;
    let len = snippet_len.clamp(SNIPPET_MIN, SNIPPET_MAX) as usize;
    let mut total: u32 = 0;
    // (score, snippet); literal and case stop keeping once `max` are kept.
    let mut kept: Vec<(i32, String)> = Vec::new();
    for line in cap_text(text, TEXT_CAP).lines() {
        let chars: Vec<char> = line.trim().chars().collect();
        if chars.is_empty() {
            continue;
        }
        let units: Vec<&[char]> = if mode == SearchMode::Fuzzy {
            chars.chunks(FUZZY_BLOCK).collect()
        } else {
            vec![&chars[..]]
        };
        for unit in units {
            let Some((at, score)) = match_unit(unit, &terms, mode) else {
                continue;
            };
            total = total.saturating_add(1);
            if mode == SearchMode::Fuzzy || kept.len() < max {
                kept.push((score, snippet(unit, at, len)));
            }
        }
    }
    // Stable: ties keep the page's order.
    kept.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    kept.truncate(max);
    (
        kept.into_iter().map(|(score, snippet)| SearchMatch { snippet, score }).collect(),
        total,
    )
}

// ---- the renderer's side ----

thread_local! {
    /// Renderer: per main frame (CEF's frame identifier), its current context and bufsearch.js's function.
    static TEXTS: RefCell<Vec<(String, V8Context, V8Value)>> = const { RefCell::new(Vec::new()) };
    /// Browser: the pages whose renderer is gone (`crashed`) and has not loaded anything since.
    static CRASHED: RefCell<HashSet<TabId>> = RefCell::new(HashSet::new());
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

/// The request travels as a CEF int (32 bits); the shell's numbers count up from 1.
fn req_to_int(req: u64) -> i32 {
    req as u32 as i32
}

fn req_from_int(i: i32) -> u64 {
    i as u32 as u64
}

/// Renderer, OnContextCreated: bufsearch.js in a main frame's context (subframes are not searched).
pub fn install(frame: &Frame, context: &mut V8Context) {
    if frame.is_main() == 0 {
        return;
    }
    let Some(f) = crate::renderer::call_with(context, "bufsearch", BUFSEARCH_JS, &[]).filter(|f| f.is_function() != 0) else {
        return;
    };
    let id = frame_id(frame);
    TEXTS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(i, _, _)| *i != id);
        v.push((id, context.clone(), f));
    });
}

/// Renderer, OnContextReleased: forget that context's function.
pub fn released(context: &mut V8Context) {
    TEXTS.with(|v| v.borrow_mut().retain(|(_, c, _)| c.is_same(Some(&mut context.clone())) == 0));
}

/// Renderer: the frame's visible text (bufsearch.js), "" when it has no script or no body.
fn page_text(frame: &Frame) -> String {
    let id = frame_id(frame);
    let found = TEXTS.with(|v| v.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, c, f)| (c.clone(), f.clone())));
    let Some((mut context, f)) = found else { return String::new() };
    let cap = [v8_value_create_int(TEXT_CAP.min(i32::MAX as usize) as i32)];
    f.execute_function_with_context(Some(&mut context), None, Some(&cap))
        .filter(|r| r.is_string() != 0)
        .map(|r| CefString::from(&r.string_value()).to_string())
        .unwrap_or_default()
}

/// Renderer: a `BUFSEARCH_MSG` for `frame`: search its text here, send back only the snippets.
/// Returns false for other messages.
pub fn renderer_message(frame: Option<&mut Frame>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != BUFSEARCH_MSG {
        return false;
    }
    let Some(frame) = frame else { return true };
    let Some(a) = msg.argument_list() else { return true };
    let req = a.int(0);
    let query = CefString::from(&a.string(1)).to_string();
    let mode = SearchMode::parse(&CefString::from(&a.string(2)).to_string()).unwrap_or_default();
    let max = a.int(3).max(1) as u32;
    let len = a.int(4).max(0) as u32;
    let text = page_text(frame);
    let (matches, total) = search_text(&text, &query, mode, max, len);
    if let Some(mut reply) = process_message_create(Some(&CefString::from(BUFSEARCH_RESULT_MSG))) {
        if let Some(r) = reply.argument_list() {
            r.set_int(0, req);
            r.set_int(1, total.min(i32::MAX as u32) as i32);
            r.set_int(2, matches.len() as i32);
            for (i, m) in matches.iter().enumerate() {
                r.set_string(3 + 2 * i, Some(&CefString::from(m.snippet.as_str())));
                r.set_int(4 + 2 * i, m.score);
            }
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut reply));
    }
    true
}

// ---- the browser's side ----

/// Browser: page `tab`'s renderer died (`true`) or it started a new load (`false`).
pub fn set_crashed(tab: TabId, crashed: bool) {
    CRASHED.with(|c| {
        let mut c = c.borrow_mut();
        if crashed {
            c.insert(tab);
        } else {
            c.remove(&tab);
        }
    });
}

/// Browser: a page closed.
pub fn forget_tab(tab: TabId) {
    set_crashed(tab, false);
}

fn answer(tab: TabId, req: u64, skipped: Option<&str>) {
    crate::control::emit(Event::SearchResult {
        tab,
        req,
        matches: Vec::new(),
        total: 0,
        skipped: skipped.map(str::to_string),
    });
}

/// Browser, `search-text`: asks each of `pages` (`tab`, its browser; None: no such page) to search
/// its text. Every page answers with exactly one `search-result`: crashed, blank and unknown pages
/// at once, the others from their renderer.
pub fn start(req: u64, query: &str, mode: SearchMode, max: u32, snippet_len: u32, pages: Vec<(TabId, Option<Browser>)>) {
    log!("search-text {req}: {} page(s), {}", pages.len(), mode.name());
    for (tab, browser) in pages {
        let Some(browser) = browser else {
            answer(tab, req, Some("closed"));
            continue;
        };
        if CRASHED.with(|c| c.borrow().contains(&tab)) {
            answer(tab, req, Some("crashed"));
            continue;
        }
        let Some(frame) = browser.main_frame() else {
            answer(tab, req, None);
            continue;
        };
        let url = CefString::from(&frame.url()).to_string();
        if url.is_empty() || url == "about:blank" {
            answer(tab, req, None);
            continue;
        }
        let Some(mut msg) = process_message_create(Some(&CefString::from(BUFSEARCH_MSG))) else {
            answer(tab, req, None);
            continue;
        };
        if let Some(a) = msg.argument_list() {
            a.set_int(0, req_to_int(req));
            a.set_string(1, Some(&CefString::from(query)));
            a.set_string(2, Some(&CefString::from(mode.name())));
            a.set_int(3, max.clamp(1, MAX_PER_TAB) as i32);
            a.set_int(4, snippet_len.clamp(SNIPPET_MIN, SNIPPET_MAX) as i32);
        }
        frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
    }
}

/// Browser: a `BUFSEARCH_RESULT_MSG` from page `tab`. Returns false for other messages.
pub fn result_message(tab: Option<TabId>, msg: &ProcessMessage) -> bool {
    if CefString::from(&msg.name()).to_string() != BUFSEARCH_RESULT_MSG {
        return false;
    }
    let (Some(tab), Some(a)) = (tab, msg.argument_list()) else {
        return true;
    };
    let n = a.int(2).clamp(0, MAX_PER_TAB as i32) as usize;
    let matches = (0..n)
        .map(|i| SearchMatch {
            snippet: CefString::from(&a.string(3 + 2 * i)).to_string(),
            score: a.int(4 + 2 * i),
        })
        .collect();
    crate::control::emit(Event::SearchResult {
        tab,
        req: req_from_int(a.int(0)),
        matches,
        total: a.int(1).max(0) as u32,
        skipped: None,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippets(m: &[SearchMatch]) -> Vec<&str> {
        m.iter().map(|m| m.snippet.as_str()).collect()
    }

    const PAGE: &str = "Deploy notes\n\n  Run the deploy script on Friday.\nNothing else here.\nDEPLOY freeze starts Monday\n";

    #[test]
    fn literal_ignores_case_and_keeps_the_page_order() {
        let (m, total) = search_text(PAGE, "deploy", SearchMode::Literal, 5, 120);
        assert_eq!(total, 3);
        assert_eq!(
            snippets(&m),
            ["Deploy notes", "Run the deploy script on Friday.", "DEPLOY freeze starts Monday"]
        );
        assert!(m.iter().all(|m| m.score == 0));
        // Every term, in any order, in the same line.
        let (m, total) = search_text(PAGE, "friday DEPLOY", SearchMode::Literal, 5, 120);
        assert_eq!((snippets(&m), total), (vec!["Run the deploy script on Friday."], 1));
        assert_eq!(search_text(PAGE, "deploy monday friday", SearchMode::Literal, 5, 120).1, 0);
    }

    #[test]
    fn case_matches_the_exact_case() {
        let (m, total) = search_text(PAGE, "DEPLOY", SearchMode::Case, 5, 120);
        assert_eq!((snippets(&m), total), (vec!["DEPLOY freeze starts Monday"], 1));
        assert_eq!(search_text(PAGE, "Deploy", SearchMode::Case, 5, 120).1, 1);
        assert_eq!(search_text(PAGE, "dEPLOY", SearchMode::Case, 5, 120).1, 0);
    }

    #[test]
    fn fuzzy_matches_line_by_line_best_first() {
        // "dply" in three lines; the line where it starts a word and runs scores best.
        let (m, total) = search_text(PAGE, "dply", SearchMode::Fuzzy, 5, 120);
        assert_eq!(total, 3);
        assert!(m.windows(2).all(|w| w[0].score >= w[1].score), "best first");
        assert!(m[0].score > 0);
        // Never across lines: "notes" + "friday" are on two lines.
        assert_eq!(search_text(PAGE, "notesfriday", SearchMode::Fuzzy, 5, 120).1, 0);
        // Terms are matched in the same line, each fuzzily.
        let (m, _) = search_text(PAGE, "frz mndy", SearchMode::Fuzzy, 5, 120);
        assert_eq!(snippets(&m), ["DEPLOY freeze starts Monday"]);
        // Smartcase: a capital makes the case matter.
        assert_eq!(search_text(PAGE, "DPL", SearchMode::Fuzzy, 5, 120).1, 1);
    }

    #[test]
    fn fuzzy_scores_equal_the_pickers() {
        // The same numbers as web/shell/src/picker.rs's fuzzy_score tests and examples.
        let c = |s: &str| s.chars().collect::<Vec<char>>();
        assert_eq!(fuzzy::score("abc", &c("abc")), Some(16 * 3 + 2 * 8 + 8 + 8));
        assert_eq!(fuzzy::score("x", &c("abc")), None);
        assert!(fuzzy::score("docs", &c("a/docs")) > fuzzy::score("docs", &c("d-o-c-s")));
    }

    #[test]
    fn max_per_tab_caps_the_snippets_not_the_total() {
        let page = "match one\nmatch two\nmatch three\n";
        let (m, total) = search_text(page, "match", SearchMode::Literal, 1, 120);
        assert_eq!((snippets(&m), total), (vec!["match one"], 3));
        let (m, total) = search_text(page, "match", SearchMode::Fuzzy, 2, 120);
        assert_eq!((m.len(), total), (2, 3));
        // At most MAX_PER_TAB, whatever is asked.
        let many = "x\n".repeat(500);
        assert_eq!(
            search_text(&many, "x", SearchMode::Literal, 10_000, 120).0.len(),
            MAX_PER_TAB as usize
        );
    }

    #[test]
    fn the_text_is_cut_at_the_cap() {
        // A match past TEXT_CAP bytes is not found; one just before it is.
        let filler = "a".repeat(TEXT_CAP - 20);
        let page = format!("{filler}\nneedle early\n{}\nneedle late\n", "b".repeat(100));
        let (m, total) = search_text(&page, "needle", SearchMode::Literal, 5, 120);
        assert_eq!((snippets(&m), total), (vec!["needle early"], 1));
        // Never in the middle of a character.
        let s = "é".repeat(10);
        assert_eq!(cap_text(&s, 5), "éé");
        assert_eq!(cap_text("abc", 10), "abc");
    }

    #[test]
    fn a_snippet_is_cut_around_the_match_and_its_whitespace_collapsed() {
        let line = format!("{} deploy {}", "word ".repeat(100), "tail ".repeat(100));
        let (m, _) = search_text(&line, "deploy", SearchMode::Literal, 1, 40);
        let s = &m[0].snippet;
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.contains("deploy"), "{s}");
        assert!(s.chars().count() <= 42, "{s}");
        let (m, _) = search_text("a \t  b   deploy", "deploy", SearchMode::Literal, 1, 120);
        assert_eq!(m[0].snippet, "a b deploy");
        // The length is kept within its bounds.
        let (m, _) = search_text(&line, "deploy", SearchMode::Literal, 1, 0);
        assert!(m[0].snippet.chars().count() <= SNIPPET_MIN as usize + 2);
    }

    #[test]
    fn an_empty_query_matches_nothing() {
        assert_eq!(search_text(PAGE, "", SearchMode::Literal, 5, 120), (Vec::new(), 0));
        assert_eq!(search_text(PAGE, "   ", SearchMode::Fuzzy, 5, 120), (Vec::new(), 0));
        assert_eq!(search_text("", "x", SearchMode::Literal, 5, 120), (Vec::new(), 0));
    }

    #[test]
    fn req_survives_the_int() {
        for req in [1u64, 7, i32::MAX as u64 + 1, u32::MAX as u64] {
            assert_eq!(req_from_int(req_to_int(req)), req);
        }
    }

    #[test]
    fn the_script_keeps_its_own_references() {
        assert!(BUFSEARCH_JS.trim_start().starts_with("//"));
        assert!(BUFSEARCH_JS.contains("innerText"));
        assert!(!BUFSEARCH_JS.contains("window."), "never on window");
    }
}
