//! C4: buffers, the shell's tabs (KEYS.md "Buffers", DECISIONS.md "A picker, bookmarks, buffers as
//! tabs, popups like Chrome").
//!
//! Every buffer is one page of the engine host (PROTOCOL.md "Several pages": `new-tab`, `show-tab`,
//! `close-tab`). The shell shows one buffer, the current one; the host hides every other page. Buffer
//! numbers are the shell's own, 1, 2, 3, ... in the order buffers were opened, never reused in a run
//! (vim's); the host's page ids (`tab`) are another numbering.
//!
//! Per buffer the shell keeps the URL, the title, whether it is loading or crashed, the search (the
//! kept query and the host's find session, KEYS.md "Search"), the mode a popup returns to (T57) and
//! the user's description. While a buffer is current its URL, title, search and popup return live in
//! `Keys` (where the rest of the shell reads them); switching saves them into the buffer it leaves and
//! loads the ones of the buffer it shows (`Keys::switch_to`).
//!
//! Pure: no Wayland. The compositor (`state.rs`) carries out the `Effect`s and shows the page window of
//! the current buffer's tab (`State::sync_page`).

use crate::keys::{Effect, KeyMode, Keys, SearchState};
use crate::picker::{PickAction, Row};
use crate::protocol::{Command, Event};

/// Wall-clock timestamp in milliseconds since the Unix epoch (matches `history.rs`'s `lastVisit`
/// and JS's `Date.now()`).
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One buffer.
#[derive(Debug, Clone, Default)]
pub struct Buffer {
    /// The shell's number (status bar, `:buffer N`, `:bufferList`).
    pub num: u32,
    /// The host's page id, once `tab-created` named it.
    pub tab: Option<u64>,
    /// The `new-tab` request still waiting for its `tab-created`.
    pub req: Option<u64>,
    pub url: String,
    /// The URL requested before redirects for the page now shown (the host's `url` event);
    /// `None` when there were no redirects.
    pub original_url: Option<String>,
    pub title: String,
    /// The user's words for it (`:bufferDescribe`); kept across navigation.
    pub description: String,
    /// A main-frame load started and has not ended.
    pub loading: bool,
    /// The page's renderer died (`crashed`); a new load clears it.
    pub crashed: bool,
    /// C-AUDIBLE: the page is currently playing audible sound.
    pub audible: bool,
    /// The search while the buffer is not current (`Keys::search` while it is).
    pub search: SearchState,
    /// T57's mode to return to while the buffer is not current (`Keys::popup_return` while it is).
    pub popup_return: Option<KeyMode>,
    /// C-POPUPS: the page's blocked popups, oldest first; cleared when it starts another document.
    pub blocked: Vec<crate::popups::BlockedPopup>,
    /// C-BELL: notifications that came while the buffer was not shown, oldest first; cleared when
    /// it is shown (`Keys::switch_to`).
    pub unread: Vec<crate::notify::Note>,
    /// C-AUTOFOCUS: the page focused a field itself and the shell had it blurred: `i` focuses it again.
    /// Ends at a cross-document load and at any later editable focus.
    pub parked: bool,
    /// C-INPUT-BLUR: an editable element currently has focus in this buffer (updated from the host's
    /// `editable-focused` events and cleared on cross-document load or crash).
    pub editable: bool,
    /// C-AUTOFOCUS: the last `blur-field` sent (the refocus guard: at most one per `CLICK_FOCUS_MS`).
    pub blurred_at: Option<std::time::Instant>,
    /// Wall-clock Unix timestamp (ms) when this buffer was created.
    pub created_at: u64,
    /// Wall-clock Unix timestamp (ms) when this buffer was last active (created, entered, or left).
    pub last_active_at: u64,
    /// C-PICK-MIGRATE: not listed (Neovim's `nobuflisted`; `:help`'s page): not in `:ls`,
    /// `web.buffers.list()` or a buffer search, skipped by `:bn`/`:bp`, never the alternate (Ctrl-^), not
    /// matched by `:b <partial>` or `focusExisting`.
    pub unlisted: bool,
}

impl Buffer {
    /// The hostname of its URL ("" when it has none: about:blank, data:, ...).
    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// What `:bufferList` and the messages call it: the title, else the URL, else `[No Name]`.
    pub fn name(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if !self.url.is_empty() {
            self.url.clone()
        } else {
            "[No Name]".to_string()
        }
    }
}

/// What a `tab-created` meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabCreated {
    /// It is buffer `n`'s page.
    Buffer(u32),
    /// Its buffer was killed before the host answered: close the page.
    Doomed,
    /// Nobody asked for it (a newer host's own page): a new buffer `n` was made for it.
    Adopted(u32),
}

/// Every buffer, in number order, and which one is shown.
#[derive(Debug, Clone)]
pub struct Buffers {
    pub list: Vec<Buffer>,
    /// The current buffer's number.
    pub current: u32,
    /// The buffer shown before the current one (Ctrl-^), if it still exists.
    pub alternate: Option<u32>,
    next_num: u32,
    next_req: u64,
    /// `new-tab` requests of buffers killed before their `tab-created` came.
    doomed: Vec<u64>,
}

impl Default for Buffers {
    fn default() -> Self {
        Buffers::new()
    }
}

impl Buffers {
    /// Buffer 1, the host's first page (its tab comes with the first `tab-created`).
    pub fn new() -> Buffers {
        let now = now_ms();
        Buffers {
            list: vec![Buffer {
                num: 1,
                created_at: now,
                last_active_at: now,
                ..Default::default()
            }],
            current: 1,
            alternate: None,
            next_num: 2,
            next_req: 1,
            doomed: Vec::new(),
        }
    }

    pub fn get(&self, num: u32) -> Option<&Buffer> {
        self.list.iter().find(|b| b.num == num)
    }

    pub fn get_mut(&mut self, num: u32) -> Option<&mut Buffer> {
        self.list.iter_mut().find(|b| b.num == num)
    }

    pub fn by_tab_mut(&mut self, tab: u64) -> Option<&mut Buffer> {
        self.list.iter_mut().find(|b| b.tab == Some(tab))
    }

    pub fn current(&self) -> &Buffer {
        self.get(self.current).expect("the current buffer exists")
    }

    pub fn current_mut(&mut self) -> &mut Buffer {
        let n = self.current;
        self.get_mut(n).expect("the current buffer exists")
    }

    /// The current buffer's page id, once known.
    pub fn current_tab(&self) -> Option<u64> {
        self.current().tab
    }

    /// The buffer `by` places after `num` in number order, wrapping (`:bufferNext` 1,
    /// `:bufferPrev` -1).
    /// C-PICK-MIGRATE: unlisted buffers are skipped (from one, the first or last listed one).
    pub fn step(&self, num: u32, by: i64) -> u32 {
        let listed: Vec<u32> = self.list.iter().filter(|b| !b.unlisted).map(|b| b.num).collect();
        if listed.is_empty() {
            return num;
        }
        let n = listed.len() as i64;
        let i = match listed.iter().position(|&b| b == num) {
            Some(i) => i as i64,
            None if by > 0 => -1,
            None => 0,
        };
        listed[(i + by).rem_euclid(n) as usize]
    }

    /// C-PICK-MIGRATE: how many buffers are listed.
    pub fn listed_count(&self) -> usize {
        self.list.iter().filter(|b| !b.unlisted).count()
    }

    /// A new buffer for `url` (its page not asked for yet): its number and the `new-tab` req.
    pub fn open(&mut self, url: &str) -> (u32, u64) {
        let (num, req) = (self.next_num, self.next_req);
        self.next_num += 1;
        self.next_req += 1;
        let now = now_ms();
        self.list.push(Buffer {
            num,
            req: Some(req),
            url: url.to_string(),
            created_at: now,
            last_active_at: now,
            ..Default::default()
        });
        (num, req)
    }

    /// Takes buffer `num` out of the list (it must not be the current one). Returns its page to
    /// close, if it has one; a buffer still waiting for its page has its req remembered, so the
    /// page is closed when it comes.
    pub fn remove(&mut self, num: u32) -> Option<u64> {
        let i = self.list.iter().position(|b| b.num == num)?;
        let b = self.list.remove(i);
        if self.alternate == Some(num) {
            self.alternate = None;
        }
        if b.tab.is_none() {
            if let Some(r) = b.req {
                self.doomed.push(r);
            }
        }
        b.tab
    }

    /// The host announced a page.
    pub fn tab_created(&mut self, tab: u64, req: Option<u64>) -> TabCreated {
        if let Some(r) = req {
            if let Some(i) = self.doomed.iter().position(|d| *d == r) {
                self.doomed.remove(i);
                return TabCreated::Doomed;
            }
            if let Some(b) = self.list.iter_mut().find(|b| b.req == Some(r)) {
                b.req = None;
                b.tab = Some(tab);
                return TabCreated::Buffer(b.num);
            }
        }
        // The first page (no req): the first buffer still without a page and without a request.
        if let Some(b) = self.list.iter_mut().find(|b| b.tab.is_none() && b.req.is_none()) {
            b.tab = Some(tab);
            return TabCreated::Buffer(b.num);
        }
        TabCreated::Adopted(self.adopt(tab))
    }

    /// A new buffer for page `tab`, which the host created by itself (a popup, a newer host's own
    /// page): its number.
    pub fn adopt(&mut self, tab: u64) -> u32 {
        let num = self.next_num;
        self.next_num += 1;
        let now = now_ms();
        self.list.push(Buffer {
            num,
            tab: Some(tab),
            created_at: now,
            last_active_at: now,
            ..Default::default()
        });
        num
    }

    /// The buffers whose title, hostname or description holds `text` (case-insensitive).
    pub fn matching(&self, text: &str) -> Vec<u32> {
        let t = text.to_lowercase();
        self.list
            .iter()
            .filter(|b| !b.unlisted)
            .filter(|b| {
                [b.title.as_str(), b.host().as_str(), b.description.as_str()]
                    .iter()
                    .any(|f| f.to_lowercase().contains(&t))
            })
            .map(|b| b.num)
            .collect()
    }
}

/// `:bufferList`'s rows, in number order: label `N name` (`%` after the number of the current
/// buffer, `#` after the alternate, as vim's `:ls`; then `!` when it has unread notifications,
/// C-BELL), detail the hostname and the description (with unread notifications: the latest one's
/// title first).
/// Matched on the title, hostname and description ("keep it minimal": no page content).
pub fn rows(b: &Buffers) -> Vec<Row> {
    infos(b)
        .into_iter()
        .zip(b.list.iter().filter(|x| !x.unlisted))
        .map(|(i, x)| {
            let mark = if i.current {
                "%"
            } else if i.alternate {
                "#"
            } else {
                ""
            };
            let bang = if i.unread > 0 { "!" } else { "" };
            let host = x.host();
            let latest = x.unread.last().map(|n| n.title.as_str()).unwrap_or("");
            let detail = [latest, host.as_str(), i.description.as_str()]
                .iter()
                .filter(|f| !f.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("  ");
            Row {
                label: format!("{}{mark}{bang} {}", i.number, x.name()),
                detail,
                fields: vec![i.title, host, i.description],
                action: PickAction::Buffer(i.number),
            }
        })
        .collect()
}

/// C-SCRIPT-BUFLIST: one buffer as `:ls` and `web.buffers.list()` both see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferInfo {
    pub number: u32,
    pub url: String,
    pub title: String,
    pub description: String,
    pub current: bool,
    pub alternate: bool,
    pub loading: bool,
    pub crashed: bool,
    /// C-AUDIBLE: whether the page is currently playing audible sound.
    pub audible: bool,
    /// Notifications that came while it was not shown.
    pub unread: usize,
    /// Wall-clock Unix timestamp (ms) when this buffer was created.
    pub created_at: u64,
    /// Wall-clock Unix timestamp (ms) when this buffer was last active.
    pub last_active_at: u64,
    /// C-BUFSEARCH: the host's page (None until `tab-created`); not shown to scripts.
    pub tab: Option<u64>,
}

/// Every listed buffer in `:ls` order (number order; C-PICK-MIGRATE: an unlisted one, `:help`'s, is left
/// out). The current buffer's URL and title are in `Keys` until `save_current`: call that first when they
/// must be fresh.
pub fn infos(b: &Buffers) -> Vec<BufferInfo> {
    let now = now_ms();
    b.list
        .iter()
        .filter(|x| !x.unlisted)
        .map(|x| {
            let current = x.num == b.current;
            BufferInfo {
                number: x.num,
                url: x.url.clone(),
                title: x.title.clone(),
                description: x.description.clone(),
                current,
                alternate: b.alternate == Some(x.num) && !current,
                loading: x.loading,
                crashed: x.crashed,
                audible: x.audible,
                unread: x.unread.len(),
                created_at: x.created_at,
                last_active_at: if current { now } else { x.last_active_at },
                tab: x.tab,
            }
        })
        .collect()
}

/// `:bufferKill`'s usage line.
pub const NEW_USAGE: &str = "web: usage: :new [url]";
pub const KILL_USAGE: &str = "web: usage: :bufferKill [N]";

impl Keys {
    /// A page event's effect on its buffer: for every buffer whether it is loading or crashed; for a
    /// buffer that is not current also its URL, title and find session (T31: a cross-document load
    /// ends it). Returns true when the event is not the current buffer's: then the status bar, the
    /// search and the mode must not see it (an `editable-focused` in the background never switches
    /// to INPUT). An event of a page with no buffer (killed, its `tab-closed` still to come) is
    /// dropped the same way.
    pub fn page_event(&mut self, tab: u64, ev: &Event) -> bool {
        let current = self.buffers.current_tab() == Some(tab);
        let Some(b) = self.buffers.by_tab_mut(tab) else {
            return true;
        };
        match ev {
            Event::Load { phase, kind, .. } if kind != "same-document" => {
                if phase == "start" {
                    b.loading = true;
                    b.crashed = false;
                    b.audible = false;
                    // C-POPUPS (T96): another document; its blocked popups go (the host's too).
                    b.blocked.clear();
                    // C-AUTOFOCUS: and its parked field.
                    b.parked = false;
                    b.editable = false;
                    b.blurred_at = None;
                    if !current {
                        b.title.clear();
                        b.search.forget_session();
                    }
                } else {
                    b.loading = false;
                }
            }
            Event::Url { url, original, .. } if !current => {
                b.url = url.clone();
                b.original_url = original.clone();
            }
            Event::Title { title, .. } if !current => b.title = title.clone(),
            Event::Audible { audible, .. } => {
                b.audible = *audible;
            }
            Event::Crashed { .. } => {
                b.crashed = true;
                b.loading = false;
                b.audible = false;
                b.parked = false;
                b.editable = false;
                if !current {
                    let n = b.num;
                    self.message = format!("web: the page of buffer {n} crashed (the other buffers are fine)");
                }
            }
            _ => {}
        }
        !current
    }

    /// The buffers showing `domain` or a host under it (`:forget-site` reloads them): number, page,
    /// hostname.
    pub fn buffers_on_site(&mut self, domain: &str) -> Vec<(u32, u64, String)> {
        self.save_current();
        let under = |h: &str| !domain.is_empty() && (h == domain || h.ends_with(&format!(".{domain}")));
        self.buffers
            .list
            .iter()
            .filter_map(|b| Some((b.num, b.tab?, b.host().to_ascii_lowercase())))
            .filter(|(_, _, h)| under(h))
            .collect()
    }

    /// Copies the live per-buffer state (`url`, `title`, `search`, `popup_return`) into the current
    /// buffer, so lists and switches see it.
    pub fn save_current(&mut self) {
        let (url, title, search, ret) = (self.url.clone(), self.title.clone(), self.search.clone(), self.popup_return);
        let original = self.original_url.clone();
        let b = self.buffers.current_mut();
        b.url = url;
        b.original_url = original;
        b.title = title;
        b.search = search;
        b.popup_return = ret;
    }

    /// Makes buffer `num` current (it must exist): the state of the one left is saved, the new one's
    /// loaded, and the host is told to show its page (once it has one: else on its `tab-created`).
    pub fn switch_to(&mut self, num: u32) {
        self.switch_inner(num, true);
    }

    /// C-PICK-MIGRATE: makes buffer `num` current for an interactive page window that took or gave back
    /// the keyboard (`Keys::view_sync`): as `switch_to`, but the alternate stays and no window follows.
    pub(crate) fn switch_view(&mut self, num: u32) {
        self.switch_inner(num, false);
    }

    fn switch_inner(&mut self, num: u32, user: bool) {
        let now = now_ms();
        if num == self.buffers.current {
            self.save_current();
            self.buffers.current_mut().last_active_at = now;
            if user {
                self.message = format!("buffer {num}: {}", self.buffers.current().name());
            }
            return;
        }
        self.save_current();
        // C-INPUTMAP T196: keys waiting for an INPUT mapping were meant for the page left behind.
        if self.key_mode == KeyMode::Input {
            self.drop_map_pending();
        }
        let left = self.buffers.current;
        if let Some(b) = self.buffers.get_mut(left) {
            b.last_active_at = now;
        }
        // C-PICK-MIGRATE: an unlisted buffer is never the alternate.
        if user && self.buffers.get(left).is_some_and(|b| !b.unlisted) {
            self.buffers.alternate = Some(left);
        }
        self.buffers.current = num;
        let cur = self.buffers.current_mut();
        cur.last_active_at = now;
        // C-BELL: shown, so its notifications are read.
        cur.unread.clear();
        self.notices.read_buffer(num);
        let b = self.buffers.current().clone();
        self.url = b.url;
        self.original_url = b.original_url;
        self.title = b.title;
        self.search = b.search;
        self.popup_return = b.popup_return;
        if b.crashed {
            self.message = "web: the page crashed; :refresh loads it again".to_string();
        } else if user {
            self.message.clear();
        }
        if let Some(tab) = b.tab {
            self.effects.push(Effect::Send(Command::ShowTab { tab }));
        }
        if user {
            // C-PICK-MIGRATE: in an interactive page window the window shows the buffer switched to.
            self.view_follow(left, num);
        }
    }

    /// Opens `url` in a new buffer and shows it (a second `web <url>`; the last buffer killed).
    pub fn open_buffer(&mut self, url: &str) -> u32 {
        let (num, req) = self.buffers.open(url);
        let u = (!url.is_empty() && url != "about:blank").then(|| url.to_string());
        self.effects.push(Effect::Send(Command::NewTab { req, url: u }));
        self.switch_to(num);
        num
    }

    /// A link click the host hands over (KEYS.md T105, T170): `open-link` (a middle-click, `blank`
    /// false) or `blank-link` (a plain click on a `target=_blank` link, `blank` true) from page `tab`.
    /// Only the page on screen counts: from another tab it is ignored and false is returned. The mode
    /// goes to NORMAL (the click may have come in INPUT), then as `:new <url>`: a new buffer, current.
    /// C-FOCUSEXISTING: a `blank-link` with `web.buffers.focusExisting` on and a buffer whose current
    /// URL, or the URL its page was requested as before redirects, is `url` byte for byte switches to the first such buffer in `:ls` order instead, as `:b N`
    /// (the one left becomes the alternate; the buffer on screen itself: nothing switches), and says
    /// `already open: [N] TITLE`.
    pub fn link_click(&mut self, tab: u64, url: &str, blank: bool) -> bool {
        if self.buffers.current().tab != Some(tab) {
            return false;
        }
        self.set_key_mode(KeyMode::Normal);
        if blank && self.scripts.as_ref().is_some_and(|s| s.focus_existing()) {
            self.save_current();
            if let Some(n) = self
                .buffers
                .list
                .iter()
                .filter(|b| !b.unlisted)
                .find(|b| b.url == url || b.original_url.as_deref() == Some(url))
                .map(|b| b.num)
            {
                self.switch_to(n);
                self.message = format!("already open: [{n}] {}", self.buffers.current().name());
                return true;
            }
        }
        self.open_buffer(url);
        true
    }

    /// `:new [url]` / `:bufferNew [url]` (C-NEWBUF): a new buffer, current at once (the old one becomes
    /// the alternate). The argument is `:go`'s; none: an `about:blank` buffer and the `:` line open with
    /// `go ` typed, so the address comes straight away.
    pub fn buffer_new(&mut self, args: &[&str]) {
        match args {
            [] => {
                let left = self.url.clone();
                self.open_buffer("about:blank");
                self.open_line_filled("go ", &left); // C-EDITURL: the URL of the buffer just left
            }
            [word] => match self.go_target(word) {
                Ok(url) => {
                    self.open_buffer(&url);
                }
                Err(m) => self.fail(m),
            },
            _ => self.fail(NEW_USAGE.to_string()),
        }
    }

    /// `:buffer N` / `:buffer <partial>` (`:b`).
    pub fn buffer_command(&mut self, args: &[&str]) {
        if args.is_empty() {
            self.save_current();
            let b = self.buffers.current();
            self.message = format!("buffer {}: {}", b.num, b.name());
            return;
        }
        let text = args.join(" ");
        if let Ok(n) = text.parse::<u32>() {
            match self.buffers.get(n) {
                Some(_) => self.switch_to(n),
                None => self.fail(format!("web: no buffer {n}")),
            }
            return;
        }
        self.save_current();
        match self.buffers.matching(&text)[..] {
            [n] => self.switch_to(n),
            [] => self.fail(format!("web: no buffer matches {text}")),
            _ => self.fail(format!("web: more than one buffer matches {text} (:bufferList)")),
        }
    }

    /// `:bufferNext` / `:bufferPrev` (`:bn`, `:bp`): wraps; one buffer stays.
    pub fn buffer_step(&mut self, by: i64) {
        let n = self.buffers.step(self.buffers.current, by);
        self.switch_to(n);
    }

    /// Ctrl-^: the buffer shown before this one.
    pub fn buffer_alternate(&mut self) {
        match self.buffers.alternate.filter(|a| self.buffers.get(*a).is_some()) {
            Some(a) => self.switch_to(a),
            None => self.fail("web: no alternate buffer".to_string()),
        }
    }

    /// `:bufferKill [N]` (`:bd`): the buffer goes, its page is closed. The current one is replaced by
    /// the alternate (else the next); the last one by a new `about:blank` buffer.
    pub fn buffer_kill(&mut self, args: &[&str]) {
        let num = match args {
            [] => self.buffers.current,
            [n] => match n.parse::<u32>() {
                Ok(n) if self.buffers.get(n).is_some() => n,
                Ok(n) => {
                    self.fail(format!("web: no buffer {n}"));
                    return;
                }
                Err(_) => {
                    self.fail(KILL_USAGE.to_string());
                    return;
                }
            },
            _ => {
                self.fail(KILL_USAGE.to_string());
                return;
            }
        };
        if self.buffers.listed_count() == 1 && self.buffers.get(num).is_some_and(|b| !b.unlisted) {
            self.open_buffer("about:blank");
            self.buffers.alternate = None;
        } else if num == self.buffers.current {
            let next = self
                .buffers
                .alternate
                .filter(|a| *a != num && self.buffers.get(*a).is_some())
                .unwrap_or_else(|| self.buffers.step(num, 1));
            self.switch_to(next);
        }
        if let Some(tab) = self.buffers.remove(num) {
            self.effects.push(Effect::Send(Command::CloseTab { tab }));
        }
        self.message = format!("buffer {num} killed");
    }

    /// The host closed a page by itself (not through `:bufferKill`): its buffer goes as if killed,
    /// without a `close-tab`.
    pub fn tab_gone(&mut self, tab: u64) {
        let Some(num) = self.buffers.list.iter().find(|b| b.tab == Some(tab)).map(|b| b.num) else {
            return;
        };
        if let Some(b) = self.buffers.get_mut(num) {
            b.tab = None;
            b.req = None;
        }
        self.buffer_kill(&[&num.to_string()]);
        self.message = format!("buffer {num} closed by the page");
    }

    /// A `tab-closed` from the host (C-CLOSE-POLITE). The buffer of a page that closed goes
    /// (`tab_gone`), also while the shell is `closing` (a polite close: the buffers whose page
    /// stayed are kept). The one exception: while closing, the only buffer left is not killed,
    /// since that would open an `about:blank` buffer and send `new-tab` to a host that is exiting.
    /// Returns whether a buffer went.
    pub fn tab_closed(&mut self, tab: u64, closing: bool) -> bool {
        self.file_dialog_tab_closed(tab);
        self.context_menu_tab_closed(tab);
        if !self.buffers.list.iter().any(|b| b.tab == Some(tab)) {
            // Killed by the shell (`:bufferKill`): its buffer is already gone.
            return false;
        }
        if closing && self.buffers.list.len() == 1 {
            return false;
        }
        self.tab_gone(tab);
        true
    }

    /// `:bufferDescribe [text]`: the current buffer's description; no text clears it.
    pub fn buffer_describe(&mut self, args: &[&str]) {
        let text = args.join(" ");
        let b = self.buffers.current_mut();
        b.description = text.clone();
        let n = b.num;
        self.message = if text.is_empty() {
            format!("buffer {n}: description cleared")
        } else {
            format!("buffer {n}: {text}")
        };
    }

    /// `:bufferList` (`:ls`) [filter]: the picker over the buffers.
    pub fn buffer_list(&mut self, filter: &str) {
        self.save_current();
        let rows = rows(&self.buffers);
        self.open_picker("buffers", rows, filter, "web: no buffers");
    }
}
