# Keys: input mode, normal mode, search

Carried over from `https://github.com/Loupax/vibe-it/blob/main/archived/scratchy/KEYS.md` (2026-11-23, decision "Architecture C" in
DECISIONS.md). The modes, rows, numbers and decisions are scratchy's, unchanged unless a
note marked **web:** says otherwise. Item names in the decision log (QKEYS-D, QSEARCH-D,
QCOMP-D, ...) refer to `https://github.com/Loupax/vibe-it/blob/main/archived/scratchy/TODO.txt`. "scratchy" below means the shell, `web-shell`.

**web: who sees the keys.** `web-shell` is the Wayland compositor the engine host's
windows live in, so it receives every key and pointer event first and decides what the
host window gets (`wl_keyboard` / `wl_pointer`). "Delivered to the page" means "the
compositor forwards the event to the host window"; "not delivered" means the host never
sees it. No engine API is needed for that. What the compositor cannot know by itself
comes from the host over the control socket (TODO.txt C1): which element has focus
after a click (T29, T32), and find-in-page (Search).

Status: **built in web by C3** (`shell/src/keys.rs`, `config.rs`, `completion.rs`,
`registers.rs`, `statusbar.rs`; tests named after the rows in `shell/src/tests/`, live
check `shell/test/c3_live.py`), Search built by C5 (`shell/src/tests/search_tests.rs`, live
check `shell/test/c5_live.py`), clipboard (`@+`, `:yank`, paste) built by C6 (`shell/src/tests/c6_tests.rs`, live check `shell/test/c6_live.py`), Enter in NORMAL by C-ENTER (`shell/src/tests/c_enter_tests.rs`, live
check `shell/test/c_enter_live.py`), the picker by C-PICK (`shell/src/picker.rs`, `shell/src/tests/c_pick_tests.rs`,
live check `shell/test/c_pick_live.py`), buffers by C4 (`shell/src/buffers.rs`, `shell/src/tests/c4_tests.rs`, live check
`shell/test/c4_live.py`). **This file is the source of truth** for web's keys: when TODO.txt and this
file disagree, this file wins. Rows marked *(proposed)* are Claude's
proposals that the user has not confirmed yet; they are built as written unless the
user changes them before the item starts.

## Why

Before this design, every key went to the page's `keydown` handlers first, and any key
the page did not cancel fell through to scratchy's bare `j k h l g G :`. That fails both
ways: scratchy steals keys pages use without `preventDefault` (YouTube `l` seeks *and*
goes forward in history), and pages steal scratchy's keys (vim.js on social.loupax.com
cancels `:`). The fix is to give the keyboard to exactly one side at a time.

Rejected triggers for switching: holding Ctrl (pages and text fields use Ctrl chords:
Ctrl-K, Ctrl-Enter, Ctrl-A/C/V); tapping a lone modifier twice (impossible with
home-row mods, e.g. a Corne where Ctrl is a held `a`, or a tap-hold Caps Lock).

## Modes

| Mode | Status bar | Kind | Who gets the keys |
|---|---|---|---|
| INPUT | `INPUT` | sticky | the page ("input passthrough"), then the UA defaults |
| NORMAL | `NORMAL` | sticky | scratchy's bindings; the page gets no key events *(proposed, P2)* |
| SEARCH | `/` + the query | one line | the status-bar line editor |
| COMMAND | `:` + the command | one line | the status-bar line editor |
| PICK | `>` + the filter; the list over the page shows `PICK` | one line + a list | the status-bar line editor and the picker's keys (C-PICK, "Picker") |

Two short-lived helper states hold the timing rules: **ESC1** (in INPUT, one Esc seen and held
back from the page, waiting for a second) and **G** (in NORMAL, one `g` seen, waiting for a second). The
status bar shows their parent mode. *(QREG1 planned a third, **Y**, one `y` seen; C-YANK made `y`
one key, so there is none.)*

- scratchy **starts in NORMAL** (user, 2026-11-21, QKEYS5; D4 said "starts in input mode (for now)"). The
  `START_MODE` knob in `src/config.rs` sets it; a click into a text control still switches to INPUT.
- **Sticky** means a mode lasts until a row below changes it. In particular a
  navigation never changes the mode (`h h h` in NORMAL walks back through history).
- The mouse always goes to the page, in every mode.

```mermaid
stateDiagram-v2
    [*] --> INPUT
    INPUT --> ESC1: Esc (held, page does not get it yet)
    ESC1 --> NORMAL: Esc within the map timeout (page gets neither)
    ESC1 --> INPUT: other key or timeout (page gets the held Esc, then the key)
    NORMAL --> INPUT: i, gi, or a click into a text field or select
    NORMAL --> SEARCH: /
    NORMAL --> COMMAND: :
    NORMAL --> G: g
    G --> NORMAL: g = top, other key = handled as in NORMAL
    SEARCH --> NORMAL: Enter = go to the first match, Esc = cancel
    COMMAND --> NORMAL: Enter = run, Esc = cancel
    SEARCH --> INPUT: click into a text field or select
    COMMAND --> INPUT: click into a text field or select
    COMMAND --> PICK: Enter on a picker command (historySearch)
    PICK --> NORMAL: Enter = run the row, Esc or a click = close
    PICK --> INPUT: an editable gains focus
```

## Transition table

"Esc" means Escape with no Ctrl, Alt or Super held. "Key repeat" is an OS auto-repeat
event (`repeat: true`). The Esc Esc wait is the mapping timeout, `web.settings.mapTimeout` (default 250 ms,
`MAP_TIMEOUT_MS`; C-ESCHOLD). Each row is
meant to become at least one test; tests name the row (`keys_t07_...`).

### INPUT and ESC1

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T1 | INPUT | Esc press | not a repeat | ESC1 | **web (C-ESCHOLD, 2026-11-27): NOT delivered.** The shell remembers the Esc's key code and the deadline (now + the mapping timeout). Ctrl-Esc, Alt-Esc and Super-Esc are no Esc here: delivered at once (T5). The Esc's own OS repeat is swallowed |
| T2 | ESC1 | Esc press | before the deadline, not a repeat | NORMAL | neither Esc reaches the page (the first was never sent, so there is nothing to undo). When the Esc Esc leaves a text field, the field keeps the focus: the page never saw an Esc that could blur it |
| T3 | ESC1 | the deadline passes (the mapping timer fires, or the next key or release comes later than the deadline) | none | INPUT | the held Esc is sent to the page now: press, plus release if the key was already released. If the key is still down, the engine repeats it itself and the physical release sends the release later |
| T4 | ESC1 | any other key press before the deadline | none | INPUT | the held Esc is sent first (press, plus release if already released), then this key, in that order. Only this one key goes as an effect (smithay forwards a key the filter accepts before the effects run, which would put it ahead of the Esc), and its release is sent through the held-key list; every key after it goes the normal way (T5) |
| T4b | ESC1 | release of the held Esc | before the deadline | ESC1 | nothing reaches the page yet; remembered, so T3/T4 send press and release |
| T4c | ESC1 | focus loss (`release_all`), or any mode change (`set_key_mode`) | none | idle | the held Esc is dropped: the page never saw it, so no key is stuck |
| T5 | INPUT | any other key press/release | none | INPUT | forwarded to the host window; the engine does the rest (page handlers, text fields, selects, media, Tab focus, its own scroll keys). scratchy's bindings are never consulted. **web:** scratchy's own order list is gone, the engine owns it. **C-INPUTMAP:** unless an `"i"` mapping exists (`web.map("i", ...)`, T187-T196): then a key that may start one waits for it |

The ESC1 wait ends on the mapping timer (`Keys::map_wait` / `map_tick`, the one timer the NORMAL
mapping wait uses); every key event also checks the deadline first, so it holds without the timer.
A lone Esc in INPUT therefore reaches the page up to the map timeout late (accepted, user).
**web:** smithay's winit backend drops the OS key repeats, so the shell sees one press per
key; a press of a key already down is treated as a repeat (`Keys::key`).

### NORMAL and G

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T6 | NORMAL | `i` | none | INPUT | nothing else. **web, 2026-11-24 (user, C-AUTOFOCUS):** if the current buffer has a parked field (T32), the host focuses it again (`focus-field last`), so typing lands in the field the page picked. A park ends at a cross-document load and at any later editable focus, so `i` after Esc Esc out of a field you clicked does not jump to an old one. **web, 2026-12-10 (user, C-INPUT-BLUR):** restoring a parked field or re-entering an already-focused field enters field-entered INPUT (`InputState::Field`, returns to NORMAL on blur/navigation); otherwise enters sticky INPUT (`InputState::Sticky`, only Esc Esc leaves) |
| T7 | NORMAL | Esc | none | NORMAL | clear search highlights (the query is kept). Never changes mode. **web:** sends `find-clear` only when a find session is open; the match stays selected in the page (host), the bar's `[i/N]` goes; `n` afterwards starts a new session where the engine picks (usually the match after the one that was active) |
| T8 | NORMAL | `/` | none | SEARCH | empty search line. **web:** built (C5): the bar shows `/` and the query like the `:` line (no ghost, Tab does nothing) |
| T9 | NORMAL | `:` | none | COMMAND | empty command line |
| T10 | NORMAL | `g` | none | G | nothing |
| T11 | G | `g` | none | NORMAL | scroll to the top |
| T12 | G | any other key | none | NORMAL | handle that key as in NORMAL (it may itself be `:`, `/`, `j`, ...; `i` is `gi`, T111) |
| T111 | G | `i` (`gi`, as Vimium) | none | NORMAL, then INPUT when the focus arrives | **2026-11-24 (user, C-AUTOFOCUS: "include gi too"):** focus the last text field focused in this document (the parked one included) if it is still connected and rendered, else the first visible text field (input text/search/url/tel/email/password/number, textarea, contenteditable; not disabled or read-only; the first in the viewport, else the first in the document). INPUT when a field has the focus (also one that already had it). No field: status bar `gi: no text field on this page`, the mode stays. **web:** `focus-field last`, its `field-result` false -> `focus-field first`; a `KEY_SEQUENCES` row. The first field is looked for in the main frame only (not in iframes or shadow roots) |
| T54 | NORMAL | `y` | not a repeat | NORMAL | `:yank`: copy the page's selection (C-YANK) |
| T55 | (removed 2026-11-27, C-YANK) | | | | the built-in yy is gone; map it: web.map("n", "yy", ":let @+ = @%<CR>") |
| T56 | G | a key that is not the sequence's second key | none | NORMAL | as T12: handled as in NORMAL (g y: g is dropped, y yanks) |
| T57 | INPUT, entered by T29 from a popup | the popup closes (option picked, Esc, click outside; the xdg_popup is destroyed) | the click did not focus a field | the mode before the click | the user's decision (DECISIONS.md, "Popups return to the previous mode"). A click that focused a field (`editable-focused true`) stays INPUT. Nested popups (submenus) are one session: the return happens when the last one closes. A popup with no user click (T32) never changed the mode, so nothing returns. An open `:` or `/` line was cancelled by T29, so the return is plain NORMAL. **web:** `Keys::popup_opened` / `popup_closed`, called from the shell's `new_popup` / `popup_destroyed`; `popup_return` holds the mode, `user_focused_control` (the `editable-focused` path) clears it |
| T13 | NORMAL | `j` `k` Ctrl-d Ctrl-u `G` Home End | none | NORMAL | scroll (repeats keep scrolling). **web:** done by sending the host window real input (arrow/PageDown/Home/End keys or wheel steps), not through a page API; which event each binding becomes is a `config.rs` table. Built (C3): `SCROLL_INPUTS`; a key row (`ScrollInput::Key`) is pressed in the page window while the bound key is held and released with it, so the engine's own key repeat keeps scrolling; a `ScrollInput::Wheel(n)` row sends wheel steps at the pointer (only over the page). Defaults: `j`/`k`/arrows -> arrow keys, Ctrl-d/PageDown -> PageDown, Ctrl-u/PageUp -> PageUp (**Changed 2026-12-04, C-LEADER:** Space and Shift-Space no longer scroll, so Space can be a leader key; unmapped they do nothing, T21) (Chromium has no half-page key), `gg`/Home -> Home, `G`/End -> End. A key goes to whatever has the focus. **Changed 2026-11-24 (user, C-AUTOFOCUS):** a field the page focuses itself is blurred (parked, T32), so `j` scrolls the page instead of moving that field's caret. A field the user focused and left with Esc Esc keeps the focus (as before), and so does a field of a page that refocuses on blur (T32's guard): there `j` moves the caret |
| T14 | NORMAL | `h` `l` | not a repeat | NORMAL | history back / forward (**web:** `back` / `forward` on the control socket) |
| T15 | NORMAL | `n` / `N` | a query exists, it has matches on this page | NORMAL | next / previous match in document order, wrapping with "search hit BOTTOM, continuing at TOP" (or TOP/BOTTOM); bring the screen to it (S4). **web:** `find <query> next|prev` (`n` = next, `N` = prev), the same query so the host steps; the wrap is derived from the `find-result` indices (next: new index not above the old one; previous: not below), and the bar shows `[i/N]`, after the wrap message when there is one (`search hit BOTTOM, continuing at TOP  [1/5]`). One match: every press wraps. Replies are matched to presses in order. No session on this page yet (after Esc or a navigation): the engine starts a new one, no wrap is told |
| T16 | NORMAL | `n` / `N` | a query exists, no matches here | NORMAL | status bar: `Pattern not found: <query>`. **web:** `find-result` with count 0 |
| T17 | NORMAL | `n` / `N` | no query yet | NORMAL | status bar: `No previous search` |
| T18 | NORMAL | Enter (no modifier; keypad Enter too) | a find session is open (after `/`, `n`, `N`; also when the last search found nothing) | NORMAL | end the find as T7 does (`find-clear`: the highlights and `[i/N]` go, the query is kept), then give the page an Enter `ENTER_AFTER_FIND_CLEAR_MS` (50) later, held until the real key is released. No shell-side click: the engine decides. Ending the find is what makes Chromium focus the link or control holding the active match (or select the match's text), so the Enter follows that link or presses that button. A match in a text field: the field gets focus, T29 switches to INPUT (C-ENTER live check) |
| T19 | NORMAL | Enter | no find session | NORMAL | the press and its release are delivered to the page, as in INPUT; the engine acts on whatever has focus (a link or button focused by an earlier find + Esc, by Tab in INPUT, by the page, or by caret browsing's caret). Nothing focused: the page gets a `keydown` and nothing happens |
| T20 | NORMAL | Ctrl/Alt/Super/Shift + Enter | none | NORMAL | nothing (T21) |
| T21 | NORMAL | any other key | none | NORMAL | nothing. Not delivered to the page *(proposed, P2)*; that includes Tab and Space, and keys for a focused text field or video. Enter is the exception (T18/T19, user 2026-11-23) |

### SEARCH and COMMAND

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T22 | SEARCH | text editing keys, paste | repeats (C-BARREPEAT) | SEARCH | edit the query (`TextEditBuffer`, same as `:`); paste as in "Paste" below |
| T23 | SEARCH | Enter | query not empty | NORMAL | the query becomes the kept query; find matches; current = the first match whose top is at or below the top of the screen, in document order (none below: wrap to the first match, with the wrap message); bring the screen to it (S4); `[i/N]` in the status bar. No matches: T16's message. **web (C5b, exact):** the shell sends `find-clear` (if a session is open) and then the new query with `screen_top`, so the same query again starts fresh. Chromium's find starts from the selection, and left alone CEF picked its own first match (with the screen at y=1710 and matches at 1300/2200/..., match 2, the one above the screen). So the host first collapses the selection at the first text (text node or text-field value, in document order) with a line whose top is at or below the top of the screen (`host-cef/src/find_start.js`) and then starts the find: the current match is the first one at or below the top of the screen. None at or below, one above: the selection goes to the document start, the first match is current and the host's `find-result` says `wrapped`, so the bar shows `search hit BOTTOM, continuing at TOP  [1/N]`. Only `/` Enter does this; `n`/`N` step the open session, and `n` after Esc or a navigation still starts where the engine picks (T7, T15). Limits: matches split over elements, in shadow DOM or in iframes are not seen by the page walk (the engine still finds them; no wrap is claimed for them) |
| T24 | SEARCH | Enter | query empty | NORMAL | same as Esc (T25) |
| T25 | SEARCH | Esc | none | NORMAL | cancel: highlights and the kept query as they were before `/`. **web:** nothing is sent while typing, so nothing has to be restored |
| T26 | COMMAND | text editing keys, paste | repeats (C-BARREPEAT) | COMMAND | as today; **web:** a held key repeats in the `:` line, the `/` line and the picker filter (winit/smithay drop the OS's repeats, so the shell repeats it itself at the desktop's rate and delay: `wl_keyboard.repeat_info` on Wayland, XKB controls on X11, `config.rs` KEY_REPEAT_* until known; never modifiers, Enter or Esc; stops on release, focus loss and mode change);  paste as in "Paste" below (a paste is an edit for T45). **web:** Left, Right, Home, End, Backspace, Ctrl-w (delete the word before the cursor), Ctrl-u (delete to the start); Ctrl/Alt/Super chords type nothing |
| T27 | COMMAND | Enter | none | NORMAL | run the command (`:q` may quit) |
| T28 | COMMAND | Esc | none | NORMAL | cancel |

### Completion: ghost suggestion (see "Completion" below)

User, 2026-11-20: completion is a suggestion shown AS YOU TYPE after the cursor, e.g.
`:go https://google|.com` (`|` = cursor, `.com` drawn dimmed: "ghost text"). Tab cycles
the suggestion through the other matches; Enter runs the line WITH the suggestion.
These rows replace T35-T44 (the external menu, DROPPED by the user the same day).

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T45 | COMMAND | an edit (insert, Backspace, paste, Ctrl-w ...) | cursor at the end of the line, the word under it is not empty, its source has 1+ matches | COMMAND | ghost = the rest of the FIRST match in the source's order (history: the C7 ranking); match index 0 |
| T46 | COMMAND | an edit or a cursor move | otherwise (no match, empty word, cursor not at the end) | COMMAND | no ghost |
| T47 | COMMAND | Tab | a ghost is shown, 2+ matches | COMMAND | ghost = the next match (wraps to the first); the typed text does not change |
| T53 | COMMAND | Tab | a ghost is shown, exactly 1 match | COMMAND | like bash: the match is selected, i.e. the ghost becomes typed text; after a command name or a `:set` argument a space follows (`:se` Tab -> `:set `), after a URL none. Then T45 for the new word (user, 2026-11-20) |
| T48 | COMMAND | Shift-Tab | a ghost is shown, 2+ matches | COMMAND | ghost = the previous match (wraps) |
| T49 | COMMAND | Tab / Shift-Tab | no ghost | COMMAND | nothing |
| T50 | COMMAND | Enter | a ghost is shown | NORMAL | run the typed text + the ghost (`:go https://google.com/`) |
| T51 | COMMAND | Right / End | a ghost is shown | COMMAND | the ghost becomes typed text (keep typing after it); then T45 for the longer word (user, 2026-11-20) |
| T52 | COMMAND | Delete | a ghost is shown | COMMAND | hide the ghost until the next edit, so Enter runs only what was typed (user, 2026-11-20). Needed to go to a URL that is a prefix of a history entry |

T35-T44 are DROPPED (user, 2026-11-20): T35-T38 and T42-T44 were the external dmenu-style
menu (tofi) and its MENU state, T39-T41 the `o` key. The ghost rows above replace them.
Numbers are not reused.

### Events that are not keys

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T29 | NORMAL, G, SEARCH, COMMAND, PICK | an editable element gains focus because of the user (a click, a key the shell gave the page, `gi`), a left-click lands on an already-focused editable, or a click opens a popup (select menu, context menu) | the focus comes within `CLICK_FOCUS_MS` (1000) of that mouse press, of an Enter given to the page (T19; T18's find + Enter, timed from the real press: Chromium moves the focus at `find-clear`), or of `gi` (T111) | INPUT | the click goes to the page as usual; an open SEARCH/COMMAND line or the picker (T68) is cancelled first. A click on a button that makes the page focus a field (a "Reply" opening a textarea) counts. **Changed 2026-11-24 (user, C-AUTOFOCUS):** "moving to INPUT mode when input elements get focus confuses me [...] I'm thinking of not changing modes on autofocus, but should make sure that once I hit i, the autofocused input gets focus"; "include gi too". The page's own focus is T32. A cross-document load start ends the window (a field the new document autofocuses is the page's, even right after the click that loaded it). **Changed 2026-12-10 (user, C-INPUT-BLUR):** enters field-entered INPUT (`InputState::Field`, as opposed to explicit sticky `i` when no field is focused/parked). Leaving the field (`editable-focused false`) returns field-entered INPUT to NORMAL — immediately after a click in INPUT, after `BLUR_RETURN_MS` (50 ms) otherwise, or stays in `InputState::FormTab` if within `TAB_FOCUS_MS` (250 ms) of `Tab`/`Shift-Tab` (a later page click or cross-document load returns `FormTab` to NORMAL; `editable-focused true` returns it to `Field`). **web:** the host reports `editable-focused true` after the engine moved focus and on a trusted left-click into an already-focused editable (`field.js` capture `mousedown`); the shell decides with `Keys::editable_focused` / `Keys::editable_blurred` / `Keys::page_clicked`. A `<select>` is not editable, so a new popup (xdg_popup) within `CLICK_FOCUS_MS` (1000) of a mouse press also switches (it is the select's menu, or a context menu, whose keys must reach the page); that mode returns when the popup closes (T57) |
| T30 | any | other mouse input | none | same | goes to the page as today (C-INPUT-BLUR: in `InputState::FormTab`, a page click returns to NORMAL; T29 re-enters if it hits an editable or popup) |
| T260 | any | double click on page text (two left presses within 500 ms and 4x4 px) | none | same | the page selects the word under the pointer, as in Chrome (`mousedown` `event.detail` 2); `y` copies it (T183/T185). The shell does not count clicks (C-PAGE-DBLCLICK, 2026-12-04): it passes each press on as a `wl_pointer` button event (T30) and Chromium counts them itself (`ui::MouseEvent::GetRepeatCount`: `kDoubleClickTimeMs` 500, a 4x4 px box), timing each press by when it ARRIVES at the engine host (Ozone Wayland ignores the event time). So the limits are Chromium's constants, not the desktop's double-click setting, and not the bar's `MULTI_CLICK_MS` 400 (T231). Live: `test/c_page_dblclick_live.py`, `test/c3_live.py` (inject `dclick`) |
| T261 | any | triple click on page text (as T260, a third press) | none | same | the page selects the paragraph (`event.detail` 3), as in Chrome; a fourth press within the limits counts 3 again (`GetRepeatCount` caps the count at 3) |
| T31 | any | navigation (any cause: `:go`, `h`/`l`, a followed link or click, page script) | none | same (field-entered INPUT -> NORMAL) | highlights and the current match cleared; the kept query stays (`n` on the new page searches again); an open SEARCH/COMMAND line stays open. **Changed 2026-12-10 (C-INPUT-BLUR):** a cross-document `load start` returns field-entered INPUT (`Field`, `BlurWait`, `FormTab`) to NORMAL; explicit sticky `i` stays INPUT. **web:** cleared on the host's `load start` of a cross-document load (the host drops its session itself and the shell forgets the index and `[i/N]`); same-document navigations (a `#fragment`, `history.pushState`) get no load callbacks, so the host's `load start ... same-document` is the signal: the shell sends `find-clear` and forgets the index and `[i/N]` (C5-FRAG). A `find-result` is matched to its `find` by id; one nobody asked for (CEF's stale `0 0` at a load start) is ignored (C5-STALE) |
| T32 | NORMAL, G, SEARCH, COMMAND, PICK | page script focuses an element (`el.focus()`, `autofocus`), or a background buffer's page focuses one | the element is editable and the user did not cause it (T29's window) | same | **changed 2026-11-24 (user, C-AUTOFOCUS):** "moving to INPUT mode when input elements get focus confuses me [...] I'm thinking of not changing modes on autofocus, but should make sure that once I hit i, the autofocused input gets focus"; "include gi too". The mode stays (an open line or the picker is no longer cancelled), and the shell asks the host to blur the field and remember it ("parked", `blur-field`), so NORMAL's scroll keys, which are real arrow/PageDown keys to whatever has focus (T13), scroll the page; `i` focuses it again (T6). Refocus guard: at most one blur per buffer per `CLICK_FOCUS_MS`; a page that takes the focus back after that keeps it (and NORMAL stays). The blur runs the page's own blur handlers (seen live: a "required" validation message appears; suggestion lists would close). In INPUT nothing happens (the user is typing; the page may move its focus). (2026-11-23, replaced: any editable focus switched to INPUT.) **Changed 2026-12-10 (C-INPUT-BLUR):** a blur (`editable-focused false`) returns field-entered INPUT to NORMAL (see T29); in NORMAL or explicit sticky INPUT it changes nothing. **web:** `Keys::editable_focused` -> `FocusOutcome::Parked` / `Kept`; the buffer's `parked` and `blurred_at` |
| T33 | NORMAL, G, SEARCH, COMMAND, PICK | key release | none | same | not delivered to the page *(proposed, P2)*. **web:** a release goes to the page exactly when its press did: a key pressed in INPUT and released after Esc Esc is released in the page too (no stuck keys); the held Esc of T1 gets its release in the page only if its press was sent (T3/T4), and is dropped with both on focus loss (T4c); a press in NORMAL is never followed by a release in the page (T34). C-INPUTMAP: a key held back for an INPUT mapping and replayed later (T191) follows the same rule: its press and its release, each once; a key a mapping took gets neither (T190), nor does one dropped by T196. When the shell window loses the desktop's keyboard focus (C-FOCUSKEYS: smithay's winit backend drops winit's synthetic releases) the shell releases, in the page, every key whose press it delivered and has no release for, and forgets what it saw held; a physical release that comes after the refocus is then not delivered (T33 still holds). The held modifiers are the desktop's (C3-SHIFTSYNC): its `wl_keyboard.modifiers` (X11: XKB StateNotify) set the seat's modifier state while no key is down, so a Shift held at focus-in or set by a modifiers event alone still makes `;` a `:` and `g` a `G`; the page is told of it only in INPUT |
| T34 | INPUT | release of a key whose press was NOT delivered to the page (the `i` of T6, either Esc of T2, a held Esc dropped by T4c, a key of an INPUT mapping, T190, or one dropped by T196) | none | INPUT | not delivered either, so the page never sees a `keyup` without its `keydown` |

## Accesskey (QWPT7c)

**web:** in INPUT the chord goes to the engine, which implements accesskey itself. In
NORMAL it is not forwarded (T21) unless a `config.rs` row says otherwise. scratchy's
text below is kept as the record of its own implementation.

Alt+Shift+<key> (Ctrl and Super not held) activates the element whose `accesskey` lists that character, in
both modes (`input_host::accesskey_chord`, before the mode's own handling; no match = the key goes on to the
mode as before). Chosen: the Firefox convention on Linux/Windows, and what WPT's `pressAccessKey` sends (Shift+Alt;
Chrome uses plain Alt). Plain Alt+key is left to the window manager and menu mnemonics, and Alt+Shift
is never part of a vim binding, so every NORMAL-mode key keeps working. A button/link/checkbox/radio/label gets
focus and a click with no pointer or mouse events (client coordinates 0); a text field, textarea or select only
takes focus.

## Search (S1-S7)

**web:** `web-host-cef` searches and paints highlights through a unified renderer-side JS
finder (`find.js`, `CSS.highlights`), with native `CefBrowserHost::Find` fallback for literal `/`
on `application/pdf` pages; the shell keeps the keys, the query and the status-bar messages
(T15-T25). Built by C5 and extended by C-REGEX (2026-12-10): `/` stays literal with smartcase
(regex-escaped under the hood), while `:regex <delim><pattern><delim>[flags]` (e.g.
`:regex /foo\d+/i`, `:regex #a/b#i`) runs a raw JavaScript `RegExp` with no smartcase assumptions
(standard JS defaults: case-sensitive unless `i` is given; flags `i`, `m`, `s`, `u`, `v`). Both
autoselect the active match immediately (so `y` / `:yank` copies it at once) and share `n`/`N`,
`Esc` and `Enter` (T18: the shell ends the find, focusing the match's link, button or field, and
the page gets the Enter). With `web.settings.incsearch = true` (C-INCSEARCH, 2026-12-10; default
`false`), both `/` and `:regex <delim><pattern>` preview matches live as you type (immediately
after the opening delimiter for `:regex`, with flags once closed), highlighting matches, scrolling
from the starting viewport, and showing `[i/N]` on the right of the bar; `Esc` cancels and restores
scroll and any prior highlights without changing selection or focus. S7 below is scratchy's and is
not built.

- **What is searched:** the rendered text of the laid-out top-level document (the
  layout's text runs), not DOM text. Hidden text never matches; every match already has
  rectangles to scroll to and paint. A match may cross inline boundaries (`foo<b>bar</b>`
  matches "foobar"), not block boundaries. Plain text, smartcase (case-insensitive unless
  the query has a capital letter). No regex. Not inside iframes or text fields.
- **Highlights:** chrome painted over the page, like the scrollbar. Every match one
  colour, the current match a stronger one. Recomputed after every relayout; the current
  match stays the nearest one to where it was.
- **Bringing the screen to a match (S4):** on T15 and T23, if the match is not fully
  visible the page scrolls so it is vertically centred (clamped at the page ends); if it
  is fully visible nothing scrolls. A match inside a scrollable box scrolls that box
  first, then the page.
- **Click (S7; scratchy only, replaced in web by T18, C-ENTER):** a real click, through the same path as a mouse click (page click
  handlers, then the default action), never a direct navigation to an `href`, so a site's
  own router (YouTube, GitHub) handles its links. Target: let L be the set of distinct
  nearest `a[href]` / `area[href]` ancestors of the match's text runs. L empty: click the
  element holding the match's first character. L has one link: click the element holding
  the first matched character inside that link (handlers on inner spans run and the event
  bubbles to the link). L has two or more: T19. There is no "on screen" requirement
  (user 2026-11-20).
- **Not now** (each only on request): `?` backward search, `*`/`#`, search in iframes.

## Status bar

Always visible at the bottom, and it takes its own height: the page's viewport (layout
height, `innerHeight`, maximum scroll, hit-testing, the JS thread's viewport) is the
window minus the bar. **web:** the compositor sizes the host window to the shell window
minus the bar; the page never overlaps it. It shows the mode (or the SEARCH/COMMAND line being typed), the
current URL and the last message (`[i/N]`, wrap messages, T16/T17 messages,
errors). A script's error and an `:echo` stay through page loads until the next key (T148-T150). Other fields (load progress, hovered link target, pending `g`) only on request.
C-BELL: `[N!]` before the buffer number counts the buffers with unread notifications, and the bar
flashes for a notification ("Notifications").

## Completion

In COMMAND, the word under the cursor gets a **ghost suggestion** as you type (T45-T52):
the rest of the best match, drawn dimmed after the cursor; Tab / Shift-Tab cycle it
through the other matches, Enter runs the line with it. Where the matches come from is
set per command, like bash's `complete`:

- **The first word** completes from the command names (built in).
- **Later words** ask the command's **source**, from the `COMPLETERS` table in
  `src/config.rs`: one row per command, either a built-in Rust function or an external
  program. No row: no completion for that command.
  ```rust
  pub(crate) const COMPLETERS: &[(&str, Source)] = &[
      ("set", Source::Builtin(complete_set_args)),
      ("go",  Source::Builtin(complete_history_urls)),
      // ("go", Source::Cmd(&["my-url-source"])),
  ];
  ```
  **web:** scratchy's `:set js`/`motion` (engine settings) are dropped; `:set` has
  `caret`, `nocaret` and `caret?` (C-CARETCMD, below). The rows are `go` (the bookmarks, then the history), `bookmarkDelete` (the bookmarks),
  `refresh` (`hard`) and `set` (`config::SET_ARGS`; a selected `:set` argument gets a space,
  T53). The commands are `:go`, `:refresh [hard]`, `:historyBack`, `:historyFront`, `:historySearch` (the picker, C-PICK), `:bookmarkAdd`, `:bookmarkDelete [url]`, `:bookmarkSearch` (C-BOOKMARKS, "Bookmarks"), `:openExternal [url]` (C-EXTERNAL, "Opening a page in another browser"; completes like `:go`), `:help`,
  `:let`, `:set`, `:q`/`:quit`.
  `:go` without a scheme means `https://` (scratchy's QCOMP6); the ghost still continues
  exactly what was typed. C3-GOHTTP: when the run line's URL (typed + accepted ghost) equals
  a history entry's URL with `https://`/`http://` and `www.` stripped, `:go` puts that
  entry's own scheme before the word, so a ghost taken from an `http://` entry typed without its scheme stays
  `http://` (`:go 127` Tab Enter -> `http://127.0.0.1:8000/`). A typed `http://`/`https://`
  always wins; with no history match `https://` is assumed.
- **An external source** is run with no shell (argv as written) and gets the context
  in its environment, like bash's `COMP_LINE`: `SCRATCHY_LINE` (the whole line),
  `SCRATCHY_WORD` (the word being completed), `SCRATCHY_ARG` (its index, 1 = first
  argument), `SCRATCHY_URL` (the current page), `SCRATCHY_STATE_DIR`. **web:** the
  names become `WEB_LINE`, `WEB_WORD`, `WEB_ARG`, `WEB_URL`, `WEB_STATE_DIR`. It prints one
  candidate per line on stdout. Non-zero exit or nothing printed = no candidates.
- **Matching and the ghost text.** A candidate matches when the typed word is a prefix
  of it. For `:go` both sides are compared with `https://`/`http://` and `www.` removed,
  and the ghost is the candidate's rest after that point, so it always continues exactly
  what was typed: typed `https://google`, candidate `https://www.google.com/`, ghost
  `.com/`, Enter runs `:go https://google.com/`.
- **Per keystroke cost.** Built-in sources answer from memory: the history is read and
  ranked once when the `:go` argument is first edited and kept while the line is open.
  An external source runs once per line and argument position, on a thread; its output
  is kept and filtered by scratchy per keystroke (it is not re-run per key).
- **The built-in `:go` source** (`complete_history_urls`) reads the history file and
  ranks it (`STASH.md` "History" / "Ranking"): site roots by visits to the site, then
  pages by their own visits, ties by recency. That order is the ghost order: the first
  match is shown, Tab walks down the list. It keeps the entries whose URL, with
  `https://`/`http://` and `www.` stripped, starts with the word. No fuzzy matching.
- **No menu** (user, 2026-11-20): an external dmenu-style menu (tofi) was planned and
  DROPPED in favour of the ghost; there is no `MENU_CMD`.
- **Safety:** nothing from a page or the history is put into an argv or a shell; an
  external source gets its context only in environment variables, and runs without a
  shell.
- External sources run on a thread; scratchy keeps drawing and handling events while
  they run, and the result arrives as an `AppEvent`. A result that arrives after its
  command line was closed, or for another argument position, is dropped.

## Paste

**web:** built (C6). The `:` and `/` lines read the desktop's clipboard directly, as text (the
shell window is a client of the desktop: smithay-clipboard on Wayland, x11-clipboard on X11); a
clipboard without text (an image) pastes nothing there. In INPUT the paste keys go to the page.
On Wayland the page's clipboard always holds the desktop's, with every type (an image too;
C-CLIPTYPES, DECISIONS.md 2026-11-26). On X11 (text only), just before a paste key reaches the
page the shell offers it the desktop's text if it changed since it was last carried across
(same before a middle click, for the primary selection). An unreadable clipboard changes
nothing and says nothing.

Every status-bar mode you type into (today COMMAND and SEARCH; user, 2026-11-20) takes a
paste: Ctrl-v, Ctrl-Shift-v (terminal habit) and Shift-Insert insert the system
clipboard's text at the cursor. Newlines, tabs and other control characters in the
pasted text become a space and trailing whitespace is dropped (a copied URL often ends
in a newline, and the bar is one line). An empty or unreadable clipboard changes
nothing. The clipboard is the Wayland one (scratchy is a Wayland window; item QPASTE1).
**web:** the shell is both a client of the host display (whose clipboard is "the system
clipboard") and the compositor of the engine host; it bridges the two, so a copy in the
page reaches the host clipboard and a paste in the page reads it (C6; every type on Wayland,
C-CLIPTYPES; text only on X11; the
primary selection is bridged too: a selection in the page becomes the desktop's primary.
Middle-click paste inside the page does nothing: CEF does not do it, even for its own
selection).

## Registers

Vim-style registers (user 2026-11-21: "copy the URL", keeping vim parity for the
later page cursor and visual mode). Like vim, copying goes through a register, and the
system clipboard is the register `+`.

| Register | Read | Write |
|---|---|---|
| `%` | the current URL, exactly what the status bar shows (never asks the page, so it works with JS off) | no: `scratchy: register @% is read-only` |
| `+` | the system clipboard (Wayland, as in "Paste") | yes |

**web (C3, C6):** `%` is the URL of the host's last `url` event. `+` is the desktop's
clipboard as text (C6; it stays text even where the page's clipboard carries every type,
C-CLIPTYPES), read and written directly by the shell, so `:let @+ = @%` and `:yank` work in
any mode the page is in; `@+` is readable (`:let @+ = @+` says `web: the clipboard is
empty` for an empty one). Messages start with `web:` instead of `scratchy:` (`Copied to
clipboard` stays). `:let @+ = <JS expression>` (QREG2) is not carried (usage line). `*`
(primary) is not a register yet (its own item, as in scratchy).

- `:let @<dst> = @<src>` copies a register into another (spaces optional), as vim's
  `:let @+ = @%` copies the file name. The status bar says `Copied to clipboard`, or
  `scratchy: no URL to copy` (a stdin start page), `scratchy: no register @x`,
  `scratchy: the clipboard is empty`, `scratchy: could not reach the system clipboard`,
  or the usage line for anything else.
- `:yank` and `y` write the page's selection to `+` (C-YANK); the built-in `yy` was removed
  2026-11-27, and `web.map("n", "yy", ":let @+ = @%<CR>")` brings it back.

### Yank (C-YANK)

What is copied is whatever the page has selected now: made with the mouse, or the active match
that `/foo` Esc leaves selected (Chromium keeps it selected when the find ends; vim would not copy
a search match, the user accepted the difference, 2026-11-27). In a focused `<input>` or
`<textarea>` it is the field's selected part; a password field gives nothing. The host asks the
page's focused frame (an iframe clicked into), else its main frame (PROTOCOL.md "Selection").
If the DOM selection is empty and the focused element is not a password field, the host falls back
to a native copy (`frame.copy()`), firing a trusted `copy` event so canvas/custom-selection apps
(Google Docs, Sheets, Figma, …) can write their own clipboard data (including rich MIME types).
A keyboard way to make a selection (visual mode) is out of scope (C5-ENTER / QCURSOR-D).

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T183 | COMMAND | `:yank` Enter | no argument | NORMAL | ask the host for the current buffer's selection (`selection`; no buffer page: `web: nothing selected`) |
| T184 | COMMAND | `:yank <anything>` Enter | an argument | NORMAL | error `web: usage: :yank` (`:yank link` and `:yank image` are reserved for the parked C-CMDS) |
| T185 | any | the host's `selection` answer | for the current buffer and the latest request | same | non-empty text: written to `+` as is (newlines kept), message `Copied to clipboard`; empty with `fallback: true`: wait up to `YANK_FALLBACK_TIMEOUT_MS` (200 ms) for the engine's clipboard write (`Copied to clipboard`, else `web: nothing selected`); empty without `fallback`: error `web: nothing selected`; the clipboard cannot be written: error `web: could not reach the system clipboard` |
| T186 | any | the host's `selection` answer | another buffer, an older request, or after a navigation | same | ignored |

- After QREG1, each its own item: `:let @+ = <JS expression>` (QREG2), `*` (primary selection),
  `"`/`0`/`a`-`z`, `/` (the kept query), `:registers`.

## Copying from the status bar (C-BARCOPY)

The user's decisions, 2026-12-04 (issue #800, DECISIONS.md "Copying from the status bar"): the URL and the
message on the bar can be selected with the mouse (PRIMARY, as a terminal), a triple click takes the whole
segment **unelided** (the bar elides long text with `…`), `y` or Ctrl-C copy the selection to `+`, and
`:messages` lists this session's messages in full, to copy without the mouse. In every picker `<C-y>` copies the
selected row. Built by `shell/src/barcopy.rs`; the painter (`statusbar.rs`) keeps where it drew each segment
and the caret positions in it, at the output's scale (C6b). Only the normal strip (no `:`, `/` or `>` line
open) and only the URL and the message (not the mode, not the pending keys). The copied text is never logged.

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T230 | NORMAL or INPUT | left press on the URL or the message, drag, release | no line or picker open | same | the dragged range of that segment (as drawn; a drag that leaves the segment stops at its edge) is highlighted in `SELECTION_BG`/`SELECTION_FG`. A press without a drag selects nothing and drops any selection |
| T231 | NORMAL or INPUT | double click (presses within `MULTI_CLICK_MS` 400 ms and `MULTI_CLICK_SLOP` 4 px) | on a segment | same | the alphanumeric word (letters, digits, `_`) under the pointer, e.g. `example` or `a_b` in a URL (on punctuation or a space: nothing). A triple click: the whole segment is highlighted and the copy is the **full, unelided** text: the page's URL (without the `[N]` buffer number) or the whole message. A fourth click is a single one again |
| T232 | NORMAL or INPUT | the release of T230/T231 | the selection is not empty | same | its text goes to the desktop's PRIMARY selection (middle-click pastes it elsewhere); `+` is untouched. The log says `bar-select <url\|message> A..B [full] (N chars)`, never the text |
| T233 | NORMAL (`y`, `:yank` run from a mapping) or NORMAL/INPUT (Ctrl-C) | the key | a selection on the bar | same | the selection's text goes to `+`, the selection goes, message `Copied to clipboard` (no clipboard: `web: could not reach the system clipboard`). `y` does not ask the page (T54/T183); Ctrl-C does not reach the page. Taken before anything else of the key press, so a sticky message (T148-T150, `:echo`) is copied as it is. Without a bar selection both are as before |
| T234 | any | Esc in NORMAL; a mode change (INPUT's Esc Esc, `i`, T29); `:`, `/` or a picker opening; a press anywhere but the bar's segments; the selected segment's text changing (a navigation, another buffer, `[N!]` appearing, a new message) | a selection on the bar | same | the selection goes. That Esc does nothing else (no `find-clear`, T7 is the next Esc) |
| T235 | COMMAND | Enter on `:messages [filter]` | - | PICK or NORMAL | the picker (T58-T68) over the status-bar messages shown this session, newest first, full text (a row is elided only when drawn; the filter matches the whole message). Also those shown beside a picker's filter line (T169). Kept in memory only, at most `MESSAGE_LIST_MAX` (100, config.rs); a message shown again after another is listed again. None yet: stays NORMAL, `web: no messages`. In `:` completion |
| T236 | PICK | Enter on a `:messages` row | - | NORMAL | the full message goes to `+`, `Copied to clipboard` |
| T237 | PICK | Ctrl-y | a row is selected; not replaced by a `"p"` mapping on `<C-y>` (T167) nor switched off (`web.map("p", "<C-y>", null)`, T217) | PICK | the row's value goes to `+` and the picker stays open, the message beside the filter line (T169): history, bookmarks: the URL; buffers: the buffer's URL (none: its label); popups: the popup's URL (none: its label); notifications: `title: body` (or the one that is not empty); messages: the full message; the file chooser: the full path. No row: nothing. A row with nothing to copy (`[open N selected]`): `web: nothing to copy` |
| T238 | any | a mouse press or release on the bar | T230's | - | neither reaches the page, and it is not a click for T29 (no INPUT from it). Other buttons on the bar are as before (nothing) |
| T239 | - | a `"p"` mapping's `row` on `:messages` | - | - | `{ source: "messages", label, detail, message }` (SCRIPTING.md "web.map") |

Not done (issue #800 "Out of scope"): selecting text in the `:`/`/`/`>` line with the mouse, a bar that wraps
or scrolls, `:messages` kept across runs.

## Configuration

Everything a user may want to change lives in **one file, `src/config.rs`**, in the dwm
`config.h` spirit: edit, rebuild (user, 2026-11-20). That includes the key bindings
(today the `match` in `resolve_binding`), `COMPLETERS`, the
history settings and the scroll steps. Moving the existing knobs there is its own
refactoring item (QCONF1, no behaviour change) and comes first; every later item adds
its knobs there. Exception (user, 2026-11-20): the tracker block/allow lists stay in
QCFG1's separate runtime file, updated independently of the code.

**2026-11-24 (user):** a profile's own commands, key mappings and start buffers come from
`init.js` scripts (one per profile, `profiles/NAME/init.js`; no global one since C-SCRIPT-MODULES,
2026-11-25: profiles share code through ES modules), not config.rs: SCRIPTING.md. config.rs keeps
web's own defaults; a user mapping takes precedence over a built-in binding.

## Caret browsing (experiment, C-CARETCMD)

User, 2026-11-23: "Expose caret browsing from a command mode command, so I can experiment
with it but don't change the defaults." `:set caret` turns on Chromium's own caret browsing
(F7 in Chrome; host command `caret on`, PROTOCOL.md), `:set nocaret` turns it off, `:set
caret?` says `caret` or `nocaret`. Off at every start, not kept between runs (the host turns
the engine preference off when it starts). It takes effect at once, no reload. The NORMAL
bindings are unchanged, so with caret on they move the caret instead of scrolling, because
they send real keys (measured with `c_enter_live.py`):

- `j`/`k`, Down/Up: caret one line down/up; the page scrolls only when the caret leaves the
  screen. A caret moved into a link focuses the link (Enter then follows it, T19).
- Left/Right: caret one character.
- `gg`/Home and `G`/End: start/end of the caret's LINE, not of the page (no scrolling).
- Ctrl-d/Ctrl-u, PageDown/PageUp: scroll the page; the caret stays where it was.
- `/word` then Esc (T7) puts the caret at the match; `/word` then Enter (T18) also does, but
  gives the page an Enter.
- A text field: `j` moves the caret past an `<input>` without focusing it (no
  `editable-focused`, the mode stays NORMAL). A click into a field still focuses it (T29).
- Nothing in the shell draws the caret; Chromium draws it as a text caret.

The rest of caret mode (our own caret, C5-ENTER) is parked.

## Picker (C-PICK)

Built by C-PICK (`shell/src/picker.rs`). Decided 2026-11-23 (DECISIONS.md "A picker, bookmarks, buffers
as tabs, popups like Chrome"); the rows below are the implementer's, from the user's words in that
decision ("a list the shell draws over the page, above the status bar", "fuzzy filtering, the same keys
in every list (move, Enter runs the row, Esc closes) and a mode of its own").

- A list the shell draws over the page, right above the status bar; the page is not resized. Opened only by
  dedicated commands: `:historySearch` (built), `:bookmarkSearch` (C-BOOKMARKS), `:bufferList`/`:ls` (C4),
  `:popupSearch` (C-POPUPS). Context-menu actions (C-CMDS, parked) may become a source later.
- It is a mode of its own, **PICK**: the status bar shows `>` and the filter being typed (with a caret, like
  the `:` line); the list's header shows `PICK`, the source's name and `matches/total`; the page gets no keys.
- Each row is a label plus a dimmed detail; what is matched is the source's choice (history and bookmarks:
  URL and title; buffers: title, hostname, description). It never shows Tab candidates: the ghost
  (T45-T53) stays the only completion of the `:` line.
- **Matching** (the same in every list, `picker::fuzzy_score`): fzf-style. Each whitespace-separated term
  of the filter must appear in one of the row's fields with its letters in order (not necessarily
  together); smartcase as in Search. Score: every matched letter counts, a match at a word start (after a
  non-alphanumeric character, or the text's start) or a camelCase hump scores more, a run of consecutive
  matches keeps the bonus of its first letter, a gap between matches costs; the best placement of the term
  is found. A row's score is the sum over the terms (each in its best field). **Best first**, ties in the
  source's own order (history: the `:go` ranking, STASH.md "Ranking"). An empty filter lists everything in
  the source's order.
- **Drawn** at the window's scale like the bar (C6b): painted at the framebuffer's resolution with the bar's
  font and paddings; at most `PICKER_MAX_ROWS` (12) rows of `PICKER_ROW_H` (22) logical px under a header row
  of the same height, fewer when the page is shorter; the list scrolls to keep the selection shown. Colours
  and sizes are `config.rs` `PICKER_*`. Since C-PICK-MIGRATE (2026-12-04) the list is a floating window
  (C-FLOATWIN) the shell owns: a text buffer with the rows shown, in a window docked right above the status
  bar, on top of every script window, never focused (the keys stay PICK's); it looks as before (T257-T259).
- **`:historySearch [filter]`**: the history file (STASH.md "History"): only URLs that have a line in it, one
  row per URL, ranked by that URL's own visits, ties newest first (no made-up site roots; the `:go` ranking is
  separate, C-HISTREAL). Label: the newest title recorded for exactly that URL (none: the URL, and no detail); detail: the URL. Matched on the URL without
  `https://`/`http://`/`www.`, and the title. Enter loads the URL in the current page (`open`). An argument
  is typed into the filter *(proposed)*.

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T58 | COMMAND | Enter on `:historySearch [filter]` (also `:bookmarkSearch`, `:bufferList`, `:popupSearch`) | the source has rows | PICK | the list opens with every row matching the filter (none typed: all, in the source's order), the first selected. No rows: stays NORMAL, status bar `web: the history is empty` |
| T59 | PICK | text editing keys, paste | repeats (C-BARREPEAT) | PICK | edit the filter (the `:` line's keys, T26: Left, Right, Home, End, Backspace, Ctrl-w, Ctrl-u, paste); after a change the list is re-ranked (fuzzy, best first) and the best match selected. The page gets no keys, `i` and `j` are typed |
| T60 | PICK | Ctrl-n, Down | not on the last row | PICK | the next row is selected; the list scrolls to keep it shown. On the last row nothing happens (no wrap) |
| T61 | PICK | Ctrl-p, Up | not on the first row | PICK | the previous row is selected (no wrap) |
| T61a | PICK | PageDown, PageUp (keypad too) | none | PICK | the selection moves a screenful (`PICKER_MAX_ROWS` rows) down or up, stopping at the last or first row (no wrap); the list scrolls to keep it shown *(C-PICK-PAGE)* |
| T62 | PICK | Enter (keypad Enter too) | a row matches | NORMAL | the picker closes, then the selected row's action runs (history: `open <url>` in the current page) |
| T63 | PICK | Enter | no row matches | PICK | nothing: edit the filter or Esc |
| T64 | PICK | Esc | none | NORMAL | the picker closes; nothing runs |
| T65 | PICK | Tab, Shift-Tab, Delete, other Ctrl/Alt/Super chords (not Ctrl-d, T158; not Ctrl-y, T237) | none | PICK | nothing (no Tab candidates in a picker) |
| T66 | PICK | a mouse press | over the list | NORMAL | the picker closes; the press and its release are not delivered to the page (it was under the list) (the rows are not clickable, keyboard only) |
| T67 | PICK | a mouse press | elsewhere (the page outside the list, the bar) | NORMAL | the picker closes; the click goes to the page as usual (as T29 for the `:` line) |
| T68 | PICK | an editable gains focus, or a click opens a popup | none | INPUT | as T29: the picker closes first; a popup's return (T57) is to NORMAL |

### Deleting from a picker (C-PICKDEL)

The user's decision, 2026-11-25 (DECISIONS.md "Deleting from a picker"), updated 2026-12-10: Ctrl-d deletes the
selected row in `:historySearch` and `:bookmarkSearch` after a y/n question in the status bar (each has a script
switch `deleteConfirmation`, default `true`; SCRIPTING.md "web.history, web.bookmarks"), and kills the selected
buffer immediately without confirmation in `:bufferList`/`:ls`. A script can map its own picker keys
(`web.map("p", ...)`, T167). *(Built: C-PICKDEL, T158-T166, C-PICKDEL-MAP, T167-T168.)*

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T158 | PICK | Ctrl-d | a row is selected; source history or bookmarks; its `deleteConfirmation` is `true` | PICK (asking) | the bar asks `delete history entry <url>? (y/n)` / `delete bookmark <url>? (y/n)` in place of the filter line; the list stays as it is |
| T159 | PICK | Ctrl-d | a row is selected; source buffers, or source history/bookmarks with its `deleteConfirmation` `false` | PICK | the row is deleted at once (history: `:historyDelete <url>`; bookmarks: `:bookmarkDelete <url>`; buffers: `:bufferKill <n>`), the bar shows that command's message beside the filter line (T169), the list refreshes (T163) |
| T160 | PICK (asking) | `y` (`Y` too) | none | PICK | the row is deleted as in T159 |
| T161 | PICK (asking) | any other key (Esc, `n`, a letter, Enter, Ctrl-n, ...); a modifier alone (Shift, Ctrl, ...) is not a key here and keeps the question | none | PICK | nothing is deleted; the bar says `not deleted` beside the filter line (T169); the key does nothing else (not typed into the filter, the picker stays open) |
| T162 | PICK | Ctrl-d | another source (`:popupSearch`, `:notifications`) | PICK | the bar says `web: nothing to delete in <name>` beside the filter line (T169). No row matches: nothing |
| T163 | PICK | a row was deleted (T159, T160, T168) | none | PICK | the source's rows are read again and re-ranked with the same filter; the selection stays at the same position (the row below moves up into it), or the new last match if it was the last; the last row of the source deleted: the picker closes (NORMAL), the delete's message stays |
| T164 | COMMAND | Enter on `:historyDelete [url]` | none | NORMAL | removes every visit of exactly that URL from `DIR/history` (no URL: the page's); `history entry removed: <url> (<n> visits)`, or `web: not in the history: <url>`. A site's root and its pages are separate URLs: deleting the root leaves the pages |
| T165 | PICK | Ctrl-d on the current buffer (`:ls`) | a row is selected | PICK | kills immediately (no confirmation), as `:bd`: the page behind the list switches to the alternate (or next) buffer; the only buffer is replaced by `about:blank` (one row stays) |
| T166 | any | a script sets `web.history` or `web.bookmarks` `.deleteConfirmation` | the value is `true` or `false` | same | the switch is set for the session; `:source` puts both switches back to `true` before running the files again. Any other value: a script error (`must be true or false`), the switch keeps its value |
| T167 | PICK | a key mapped with `web.map("p", "<C-x>", fn)` | a row is selected | PICK | before every built-in picker key (Ctrl-d, Ctrl-n, Ctrl-p included): `fn(row)` runs (`row`: `source`, `label`, `detail` and one of `url`, `buffer`, `popup`, `notice`), then its `web.cmd` lines in order. The shell asks nothing. No row: nothing. A message its commands set shows beside the filter line (T169) *(C-PICKDEL-MAP)* |
| T168 | PICK | after T167 | still in PICK | PICK | the list refreshes as T163; a script error shows beside the filter line too *(C-PICKDEL-MAP)* |
| T169 | PICK | a message is set while the picker is open (T159-T162's `not deleted`, `history entry removed: ...`, `bookmark removed: ...`, `buffer <n> killed`, `web: nothing to delete in <name>`, a delete's error) | none | PICK | the bar draws the filter line as usual and the message right-aligned after it, elided with `…` in the room the filter text leaves (the filter text wins); it goes at the next key that changes the filter or moves the selection (a key that does neither keeps it), when the picker closes, and it is not carried into a picker opened later *(C-PICKMSG)* |

**Adding a source** (C-BOOKMARKS, C4, C-POPUPS): a function returning `Vec<picker::Row>` (label, detail, the
fields to match, a `PickAction`) in the source's own order, opened from its command with
`Keys::open_picker(name, rows, filter, empty_message)`; a new kind of action is a `PickAction` variant and its
arm in `Keys::run_pick_action`.

## Bookmarks (C-BOOKMARKS)

Built by C-BOOKMARKS (`shell/src/bookmarks.rs`). The user's decision, 2026-11-23 (DECISIONS.md "A picker,
bookmarks, buffers as tabs, popups like Chrome"): "A plain file `DIR/bookmarks` (`url<TAB>title`, editable by
hand); `:bookmarkAdd`, `:bookmarkDelete [url]`, `:bookmarkSearch`; bookmarks also feed `:go`'s ghost, above
history." The rows below are the implementer's reading of it. The file format is STASH.md "Bookmarks".

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T69 | COMMAND | Enter on `:bookmarkAdd` | the page has a URL (not empty, not `about:blank`) | NORMAL | appends `url<TAB>title` to `DIR/bookmarks` (the title the host reported; none when it is only the URL); status bar `bookmarked: <url>`. No page: `web: no page to bookmark` |
| T70 | COMMAND | Enter on `:bookmarkAdd` | the URL is already bookmarked | NORMAL | the title is replaced, the line keeps its place; `bookmark updated: <url>` |
| T71 | COMMAND | Enter on `:bookmarkDelete [url]` | the URL (the page's when none is given) is bookmarked | NORMAL | the line is removed; `bookmark removed: <url>` |
| T72 | COMMAND | Enter on `:bookmarkDelete [url]` | not bookmarked | NORMAL | nothing changes; `web: not bookmarked: <url>` |
| T73 | COMMAND | Enter on `:bookmarkSearch [filter]` | there are bookmarks | PICK | the picker (T58-T68) over the bookmarks, newest first; label = title (a bookmark without one: its URL), detail = URL; matched on the URL without scheme/`www.` and the title; Enter loads the URL in the current page (T62) |
| T74 | COMMAND | Enter on `:bookmarkSearch` | no bookmarks | NORMAL | `web: no bookmarks (:bookmarkAdd adds the page)` |
| T75 | COMMAND | typing `:go <word>` | a bookmark and a history entry match | COMMAND | the ghost lists the bookmarks (in the order they were added) before the history's ranking (T45-T53, "Completion") |
| T76 | COMMAND | typing `:bookmarkDelete <word>` | a bookmark's URL continues the word | COMMAND | the ghost offers the bookmarked URLs only (same matching as `:go`) |

The file is written as a temp file `DIR/.bookmarks.tmp-<pid>` renamed over `bookmarks`, under the history's lock;
a failed write says `web: bookmark failed: <error>` and leaves the old file. Without a state directory the
commands say `web: no state directory: bookmarks are off`. `--forget-site` does not touch bookmarks.

## Buffers (C4)

Built by C4 (`shell/src/buffers.rs`; host side PROTOCOL.md "Several pages"). Replaces the deferred tabs
(DECISIONS.md "A picker, bookmarks, buffers as tabs, popups like Chrome"). Commands are camelCase with vim
aliases; the ghost offers the long names only, an alias typed in full still runs.

| command | alias | what it does |
|---|---|---|
| `:new [url]` | `:bufferNew` | a new buffer, current at once (the old one is `:bufferAlternate`'s); the URL is `:go`'s (same completion, `https://` assumed, relative forms); no URL: an `about:blank` buffer and the `:` line open with `go ` typed |
| `:bufferList [filter]` | `:ls` | the picker over the buffers: number, title, hostname, description; `!` after `%`/`#` on a buffer with unread notifications, whose detail starts with the latest one's title (C-BELL, T109) |
| `:buffer N`, `:buffer <partial>` | `:b` | switch to buffer N, or to the one whose title, hostname or description matches |
| `:bufferNext`, `:bufferPrev` | `:bn`, `:bp` | the next / previous buffer (wraps) |
| `:bufferKill [N]` | `:bd` | kill the current buffer (or N); killing the last one leaves an empty `about:blank` buffer |
| `:bufferDescribe [text]` | | set the current buffer's description (kept across navigation); no text clears it |
| `:bufferAlternate` | | the previously shown buffer (no default key; map one in init.js) |

Every buffer is a page of the one engine host (each page has a window of its own; the host hides every
page but the shown one, so a buffer in the background runs like a background tab in Chrome: no
animation frames, timers at most once a second, audio keeps playing). Buffer numbers are the shell's:
1, 2, 3, ... in the order buffers were opened, never reused in a run (vim's). Per buffer the shell keeps
the URL, the title, whether it is loading or crashed, the search (kept query, find session, `[i/N]`), the
mode a popup returns to (T57) and the description. When a new listed buffer starts while the shell window
does not have desktop focus (a second `web <url>`, a popup, a script, or a host-adopted page — not the
initial startup buffer or unlisted `:help`), the shell asks the desktop WM/compositor for user attention
(X11 `XUrgencyHint` / Wayland `xdg_activation_v1`, cleared when the window regains focus). Not now (the
user's decision): searching page contents, restoring buffers after a restart.

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T77 | COMMAND | Enter on `:bufferList [filter]` / `:ls` | none | PICK | the picker (T58-T68) over the buffers in number order; label `N name` with vim's `%` after the current buffer's number and `#` after the alternate's (name: the title, else the URL); detail: the hostname, then the description; matched on the title, hostname and description; an argument is typed into the filter; Enter shows the buffer (T78) |
| T78 | COMMAND | Enter on `:buffer N` / `:b N` | buffer N exists | NORMAL | buffer N becomes current: the host shows its page (`show-tab`) and hides the others; the bar shows its URL, its last message is gone (a crashed page says so, T89). The current one: `buffer N: <name>`. No such buffer: `web: no buffer N`. `:buffer` alone names the current buffer |
| T79 | COMMAND | Enter on `:buffer <partial>` / `:b <partial>` | not a number | NORMAL | the buffers whose title, hostname or description contains the text (case-insensitive, the words as one string): exactly one becomes current (T78); none: `web: no buffer matches <text>`; several: `web: more than one buffer matches <text> (:bufferList)` (vim's rule) |
| T80 | COMMAND | Enter on `:bufferNext` / `:bn`, `:bufferPrev` / `:bp` | none | NORMAL | the next / previous buffer in number order becomes current, wrapping at the ends; with one buffer nothing changes |
| T81 | COMMAND | Enter on `:bufferKill [N]` / `:bd [N]` | another buffer remains | NORMAL | buffer N (default: the current one) goes and its page is closed (`close-tab`); `buffer N killed`. If it was current, the alternate buffer (`:bufferAlternate`'s) becomes current, else the next one. A buffer killed before its page existed has its page closed when it comes. No such buffer: `web: no buffer N`; a word that is not a number: `web: usage: :bufferKill [N]` |
| T82 | COMMAND | Enter on `:bufferKill` / `:bd` | it is the last buffer | NORMAL | a new buffer with an empty `about:blank` page becomes current first, then the old one goes as in T81 (the user does not have to know it was the last one). The new buffer has no alternate |
| T83 | COMMAND | Enter on `:bufferDescribe [text]` | none | NORMAL | the current buffer's description becomes the text (`buffer N: <text>`); no text clears it (`buffer N: description cleared`). Kept across navigation in that buffer; never written to disk |
| T84 | COMMAND | Enter on `:bufferAlternate` | an alternate buffer exists | NORMAL | the buffer shown before the current one becomes current (so `:bufferAlternate` twice comes back). None: `web: no alternate buffer`. No built-in key (user 2026-11-27, #770): `web.map("n", "<C-^>", ":bufferAlternate<CR>")` gives vim's |
| T85 | any | the current buffer changes | none | same | the status bar shows `[N]` before the URL (N: the current buffer's number) |
| T86 | any | a second `web <url>` (C-SINGLE) | none | NORMAL | the URL opens in a new buffer (`new-tab`), which becomes current; the bar says `opened <url> (from another web) in buffer N`. An open `:` line or picker is closed |
| T87 | any | switching buffers; an event of a page that is not current | none | same | the URL, title, search (query, find session, `[i/N]`), loading state and popup return (T57) are the buffer's own: `n` in another buffer uses that buffer's query (`No previous search` if it has none), coming back `n` continues where it was. A page in the background updates only its buffer: its `editable-focused` never switches to INPUT, its find results, load errors and titles never reach the bar |
| T88 | COMMAND | `forgot` (after `:forget-site`, `web --forget-site`) | none | same | every buffer whose page is on the forgotten site (the domain or a host under it) reloads, shown or not |
| T89 | any | `crashed` | none | same | only that buffer's page is gone (the others keep running); the buffer stays. Current: as before, `web: the page crashed; :refresh loads it again`; in the background: `web: the page of buffer N crashed (the other buffers are fine)`, and switching to it shows the first message |
| T90 | COMMAND | typing a command name | none | COMMAND | the ghost offers `bufferList`, `buffer`, `bufferNext`, ... but never `ls`, `b`, `bn`, `bp`, `bd`; a word that is an alias in full has no ghost text, so Enter runs it as typed (`:b` stays `:b`, not the first `b...` name); Tab still cycles the long names |
| T91 | COMMAND | Enter on `:q` / `:quit` | no floating window is focused (T204; `:help` and interactive page windows are, T252) | (exit) | the shell sends `close-all` (C-CLOSE-POLITE): every page closes politely (a "Leave site?" dialog may keep one open) and the host exits when the last one is gone; the shell opens no page meanwhile |
| T92 | any | Ctrl-click, Shift-click, Ctrl+Shift-click on a link | none | same | nothing opens (C-NOTAB stays): no buffer, no page, no navigation, in NORMAL as in INPUT. **Amended 2026-11-24 (C-MIDCLICK, user: "Middle click on links should basically do a :new")**: the middle-click is no longer in this row, see T105. In NORMAL a click with no modifier held also tells the page "none held" first, since a buffer switch (Ctrl-^) left the new page believing Ctrl+Shift was down. **C-NORMALMODS** (user 2026-11-23): in NORMAL a pointer click carries the modifiers actually held (the shell tells the page the held modifiers just before the press and puts them back, unmodified, after the release), so the host's rules apply there too; NORMAL's own keys still reach the page unmodified (`G` is End, T21). A middle-click: see T105. C-POPUPS kept this, see "Popups" |
| T103 | COMMAND | Enter on `:new <url>` / `:bufferNew <url>` | one word | NORMAL | a new buffer (`new-tab` with the URL, as `:go` would resolve it: `https://` assumed, `/x` `./x` `#x` `?x` relative to the page on screen, a history URL minus its scheme keeps that scheme) becomes current (`show-tab` when its page exists); the buffer left becomes the alternate (`:bufferAlternate` returns). A word `:go` refuses (relative with no page): its message, no buffer. Two or more words: `web: usage: :new [url]`. The argument completes as `:go`'s |
| T105 | NORMAL, INPUT | middle-click on a link (`a[href]`, `area[href]`; no modifier held) | the pointer is over the link | NORMAL | as `:new <url>` (T103) with the link's absolute URL: a new buffer, current at once, the old one the alternate (`:bufferAlternate` returns); the clicked page does not navigate; the new page has no `window.opener` and no popup blocking applies. From INPUT too: the new buffer starts in NORMAL. A middle-click on anything else does nothing (no paste, DECISIONS.md "No middle-click paste"); a middle-click with Ctrl/Shift/Alt held, a `javascript:` link, or a URL that is not `http:`/`https:`/`file:` opens nothing. The host tells Ctrl+click from middle-click by the DOM event (`auxclick` button 1), not by Chromium's disposition (the same for both). A middle-click ignores `web.buffers.focusExisting` (T170): it always opens a new buffer, even for a URL a buffer already shows (user 2026-11-26: the way around that setting) |
| T104 | COMMAND | Enter on `:new` / `:bufferNew` | no argument | COMMAND | as T103 with an empty `about:blank` page, then the `:` line opens again with `go ` already typed (cursor after it), so typing the address and Enter navigates the new buffer (Esc leaves an empty buffer). **Amended 2026-11-24 (C-EDITURL)**: when the buffer left had a page, its URL is filled in after `go `, selected (T129), so Enter opens a copy of it; typing replaces it. |

## Popups (C-POPUPS)

Built by C-POPUPS (`shell/src/popups.rs`; host side PROTOCOL.md "Popups"). DECISIONS.md "A picker,
bookmarks, buffers as tabs, popups like Chrome": "a `window.open` from a user gesture opens a new buffer
with `window.opener` kept (OAuth/payment logins work); one without a gesture is blocked, the status bar
says `popup blocked: <url>` (or that it had no URL), and `:popupOpen` (latest) / `:popupSearch` (the
buffer's list, cleared when it navigates away) open it in a new buffer. A `target=_blank` link opens a new
buffer." The engine host is the popup blocker: it tells a click's popup from a script's by the user
gesture.

| command | what it does |
|---|---|
| `:popupOpen` | open the current buffer's latest blocked popup in a new buffer (`window.opener` kept) |
| `:popupSearch [filter]` | the picker over the current buffer's blocked popups; Enter opens one |

| # | From | Event | Guard | To | Effect |
|---|---|---|---|---|---|
| T93 | any | the page calls `window.open` from a user gesture (a click, a key in INPUT) | none | same | a new buffer for the popup (the next number), shown at once: the host shows its page, `buffer N: popup from buffer M` (the popup's first load then clears the message, as any load does). The opener's buffer becomes the alternate (`:bufferAlternate` goes back). `window.opener` works in the popup, so it can post to its opener or call it (login and payment popups); its size and position features are ignored (every page fills the page area). Not a mode change. **Amended 2026-12-04 (C-FOCUSEXISTING-POPUP)**: with `web.buffers.focusExisting` on, a `window.open(url)` without window features to a URL a buffer already shows is T240 instead |
| T94 | any | a click on a `target=_blank` link (or Enter in a `target=_blank` form) | none | same | a new buffer, as T93 (`window.opener` is null in it: Chromium's implicit `noopener`, as in Chrome). The current page is not navigated. **Amended 2026-11-26 (C-FOCUSEXISTING)**: a plain left-click (or Enter) on a `target=_blank` link is T170 now (the shell opens it, not the popup path); this row keeps forms, `rel=opener` links (their `window.opener` works) and `download` links. **Amended 2026-12-04 (C-FOCUSEXISTING-POPUP)**: with `web.buffers.focusExisting` on, a form or `rel=opener` link whose target URL a buffer already shows is T240 |
| T170 | any | a plain left-click on a link whose target is `_blank` (its `target`, else `<base target>`; any case), or Enter on such a link (NORMAL's Enter, Enter after a `/` search): a trusted click, no modifier held, not cancelled by the page | `web.buffers.focusExisting` is `true` and an open buffer's current URL, or the URL its page was requested as before redirects (the `original` of the host's `url` event), equals the link's absolute URL byte for byte | NORMAL | the first such buffer in `:ls` order is shown as `:b N` (the buffer left becomes the alternate, `:bufferAlternate` returns) and the bar says `already open: [N] TITLE` (the title, else the URL); no new page. The match is the buffer on screen: nothing switches, only the message. The setting off (the default), or no buffer at that URL: a new buffer, current at once, the old one the alternate, as `:new <url>` (T103); the new page has no `window.opener` (as before), no `Referer` and no copy of the page's `sessionStorage`. The current page is not navigated either way. Not for a middle-click (T105), `download` links (T94), `:new`, `:go` or a `web URL` from outside; `window.open`, forms and `rel=opener` links only as T240 (**amended 2026-12-04, C-FOCUSEXISTING-POPUP**: Slack's links). A URL that differs only by a `#fragment`, a query or a trailing slash is another page; a buffer whose page was redirected matches by its current URL or by the URL it was requested as, not by older history entries or by redirects the page did itself (`location = ...`) *(C-FOCUSEXISTING, user 2026-11-26; C-FOCUSEXISTING-REDIRECT)* |
| T240 | any | the page on screen opens a new tab from a user gesture: `window.open(url)` without window features (Slack's link clicks: `e.preventDefault(); window.open(url)`), a `rel=opener` `target=_blank` link, a `target=_blank` form (Chromium's NEW_FOREGROUND_TAB) | `web.buffers.focusExisting` is `true`, the URL is `http:`/`https:`/`file:`, and an open page's current URL, or the URL it was requested as before redirects, equals it byte for byte | NORMAL | as T170 with a match: the host cancels the popup (the page's `window.open` returns `null`) and sends `blank-link`; the first matching buffer in `:ls` order is shown as `:b N`, `already open: [N] TITLE`; no new page. No match, the setting off, no gesture (T96), or a popup window (`window.open` with features, e.g. `popup,width=...`: OAuth and payment, Chromium's NEW_POPUP): a popup as T93 / T94, `window.opener` and `Referer` kept. A middle-click is T105 (always a new buffer). The host decides (it is told the setting with `set-focus-existing`, PROTOCOL.md "Popups"; the journal line `popup from N: ... action=BlankLink`). A form posted to an open URL is switched to, not submitted *(C-FOCUSEXISTING-POPUP, user 2026-12-04, DECISIONS.md)* |
| T95 | any | a popup calls `window.close()` | none | same | only its buffer goes, as `:bufferKill` of it (T81: the alternate, usually the opener, becomes current): `buffer N closed by the page`. The opener is not touched |
| T96 | any | the page calls `window.open` (or opens a `target=_blank` link) without a user gesture (a timer, page load, a script after the click's activation expired) | none | same | blocked: the page's `window.open` returns null, the popup joins the buffer's blocked list and the bar says `popup blocked: <url>` (`popup blocked (no URL)` for `window.open()` with no URL). A blocked popup of a buffer that is not current only joins that buffer's list. The list is cleared when the page starts another document (a link, `:go`, back/forward, `:refresh`); a same-document navigation keeps it |
| T97 | COMMAND | Enter on `:popupOpen` | the current buffer has a blocked popup | NORMAL | the latest one leaves the list (`opening blocked popup: <url>`); the host re-runs the page's `window.open` in the frame that asked (an iframe too) and lets it through, so it opens as T93 with `window.opener` = that frame: `buffer N: blocked popup opened from buffer M`. If that frame is gone the URL loads fresh: `buffer N: blocked popup loaded fresh from buffer M (its frame is gone: no window.opener)`. None: `web: no blocked popup in this buffer`. An argument: `web: usage: :popupOpen` |
| T98 | COMMAND | Enter on `:popupSearch [filter]` | the current buffer has a blocked popup | PICK | the picker (T58-T68) over the buffer's blocked popups, newest first: label the URL (`(no URL)`), detail the target name and `in a frame`; matched on the URL and the name; Enter opens the row's popup as T97 (it leaves the list). None: stays NORMAL, `web: no blocked popup in this buffer` |

Modifier clicks (C1-INPUT's open case, decided here by the user's words "Ctrl/middle-click on links still
open nothing", DECISIONS.md): in INPUT the page gets the modifiers with the keys; in NORMAL (user
2026-11-23, C-NORMALMODS) a click carries the modifiers held (the page is told just before the press and
unmodified again after the release), so Ctrl/Shift/Ctrl+Shift-click are dropped by the
host in both modes (T92); a middle-click on a link opens it as `:new` (T105, amended 2026-11-24). NORMAL's keys are unaffected: the page's modifiers are never changed by a key
there. Not now (DECISIONS.md): a per-site "always allow popups" list.

## File chooser (C-FILEPICK, C-FILEPREVIEW)

A page's `<input type=file>` (and a save) opens the shell's own chooser, not Chromium's GTK/portal dialog
(user, 2026-11-26: no dependency on portals, GTK or kdialog; the same on every system). It is the picker
(T58-T68) over a directory's entries, in PICK, answering the host's `file-dialog` (PROTOCOL.md "File
choosers"). By default (`web.settings.filePicker = "floating"`), it opens as a centered two-pane floating
modal with the directory list on the left and an async preview pane on the right (images decoded in-shell,
text files, directory listings, opportunistic `$XDG_CACHE_HOME/thumbnails/` lookups for other formats, and
metadata fallback; preview auto-hides on narrow viewports); `web.settings.filePicker = "docked"` uses the
compact bottom strip without a preview. Rows: `../`, the directories (`name/` with mtime), then the files
with their size and mtime; for open-folder a first row `[choose this folder]`; for open-multiple with files
marked a first row `[open N selected]`. Files that do not pass the page's `accept` are not listed (Alt-a
shows them). Dotfiles are listed while the filter starts with `.`. The page keeps getting no keys, as in any picker.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T171 | any | the page on screen asks for a chooser (`file-dialog`) | no chooser is open | PICK | the chooser opens at the page's default path (a directory, or a file in one: its directory, and for save its name typed on the line), else the directory the last chooser ended in, else `$HOME`, else `/`. An open `:`/`/` line or picker is replaced. The header names the dialog (the page's title for it, else `open file`, `open files`, `open folder`, `save as`) and the directory (`~` for the home directory, plus `[newest]` when sorted newest-first); for open-multiple a dimmed hint after the count notes `Tab/Shift-Tab: select multiple` (or `N selected (Tab/Shift-Tab)` once files are marked) |
| T172 | any | a chooser is asked for | the page is not the one on screen (a background buffer), or a chooser is already open, or no directory can be listed | same | cancelled at once (the host gets an empty `file-dialog-result`); nothing opens |
| T173 | PICK (chooser) | typing, Backspace, Ctrl-w, Ctrl-u | open modes | PICK | fuzzy-filters the directory's entries as any picker (T59); typing a path (`~`, `~/...`, `/...`, `./...`, `../...`) and pressing Enter (or Tab for a directory) jumps to that directory or chooses that file directly |
| T174 | PICK (chooser) | Enter | open or open-multiple: the selected row is a directory (or `../`) | PICK | the directory is listed (an unreadable one: `web: cannot read ...`, stays). Going up with `../` selects the directory just left |
| T175 | PICK (chooser) | Enter | open: the selected row is a file | NORMAL | the file is the answer. open-multiple: the files marked with Tab/Shift-Tab plus this one (T176). open-folder: the `[choose this folder]` row answers with the directory listed |
| T176 | PICK (chooser) | Tab / Shift-Tab | open-multiple, the selected row is a file | PICK | marks it (`* ` before its name) or unmarks it and moves down (`Tab`) or up (`Shift-Tab`); marks stay while directories are entered. `[open N selected]` (Enter) answers with the marked files. In the other modes Tab/Shift-Tab do nothing, except Tab in T178 and directory path jumping in T173 |
| T177 | PICK (chooser) | Backspace | the filter line is empty, not save | PICK | up one directory (as `../`) |
| T178 | PICK (chooser) | typing; Enter; Tab | save: the line is the file name (not a filter) | PICK / NORMAL | Enter with a name: `name` under the directory listed, `~/x` under `$HOME`, an absolute path as it is; a name that is a directory enters it; a name that exists says `PATH exists: Enter again to overwrite` and the next Enter (any other key forgets it) answers; a missing parent directory is `web: no such directory: ...`. Enter with an empty line on a directory row enters it, on a file row saves over it (with the same overwrite question). Tab enters the selected directory |
| T179 | PICK (chooser) | Esc, a click outside or on the list/preview | any | NORMAL | cancelled: the host gets an empty `file-dialog-result` and the page sees no file |
| T180 | PICK (chooser) | the page closes (`tab-closed`, the host already cancelled its dialog) | the chooser is of that page | NORMAL | the chooser closes, no answer is sent |
| T181 | PICK (chooser) | Alt-a | any open mode | PICK | the page's `accept` list on or off (`showing all files` / `showing the accepted files`) |
| T181a | PICK (chooser) | Alt-s | any | PICK | toggles sort order between name (default) and newest-first (`mtime` descending; directories stay first; persists across directory changes) |
| T182 | PICK (chooser) | Ctrl-n, Ctrl-p, Down, Up, PageUp, PageDown | any | PICK | as T60, T61, T61a |

The chooser answers the host exactly once: whatever closes it (Enter, Esc, a click, a new chooser's
replacement) sends the result; when the shell is gone the host cancels the dialog itself.

## Opening a page in another browser (C-EXTERNAL)

User, 2026-11-23, after C-WEBEX (#718) showed Webex needs WebRTC H.264, which the prebuilt CEF lacks: "Let's do both.
Create :openExternal but let's also build chromium" (DECISIONS.md). A cheap way out for sites web cannot play (Webex now, DRM sites).

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T99 | COMMAND | Enter on `:openExternal [url]` | the URL (the buffer's own when none is given; else normalised as `:go`: `https://` assumed, `/x` `./x` `#x` `?x` relative to the page) has the scheme http, https or file | NORMAL | runs the other browser with that URL as ONE argv element and does not wait for it: `opened externally: <url> (<program>)`. The `:` line completes the argument like `:go` (bookmarks, then history) |
| T100 | COMMAND | Enter on `:openExternal [url]` | any other scheme (`javascript:`, `data:`, `about:`, `mailto:`), no page, or no program | NORMAL | nothing is run: `web: :openExternal: refused javascript: URLs (only http, https, file are handed over)`, `web: :openExternal: no page to open`, or `web: :openExternal: <program>: not found (...)`. Two arguments: `web: usage: :openExternal [url]` |
| T101 | - | which program | - | - | `config::EXTERNAL_BROWSER` (an argv; `%s` becomes the URL, else the URL is appended) when set; else `$BROWSER`: its `:`-separated entries (each may carry arguments and `%s`) in order, the first whose program exists; else `xdg-open` |
| T102 | - | how it is started | - | - | never through a shell, so the URL is not interpreted; a new session (`setsid`), stdio on /dev/null, reaped by a thread (no zombie); it outlives web |

## Notifications (C-BELL)

User, 2026-11-24: "We should plan a discreet notification feedback. Maybe a visual bell that causes the
status bar to flash? :ls should show which buffers have unread notifications"; "focus on catching notify
events if possible". Only a page's own Web Notifications count (no title-counter or audio heuristics).
They reach the shell as the host's `notify` event (PROTOCOL.md "Notifications"); no sound, no desktop
popup, ever. Shell side: `shell/src/notify.rs`; knobs in config.rs (`NOTIFY_SITES`, `BELL_*`,
`NOTIFY_UNREAD_MAX`).

| ID | Mode | Event | Condition | Next | Action |
|---|---|---|---|---|---|
| T106 | any | a page notifies (`notify`) | its buffer is not the one shown | same | the notification is kept as unread on that buffer (at most `NOTIFY_UNREAD_MAX`, the oldest go; one with the same non-empty tag as an unread one replaces it); the bar shows `[N!]` before the buffer number, N = the buffers with unread notifications (`[1!] [2] https://...`); the bell (T110). The mode, the `:` line, the picker and the message are untouched |
| T107 | any | a page notifies | its buffer is the one shown | same | the bell only: it is on screen, so nothing becomes unread (also when the shell window is not focused) |
| T108 | any | a buffer is shown (`:buffer`, `:bn`/`:bp`, `:bufferAlternate`, `:ls` Enter, `:bd` moving on, a popup) | it has unread notifications | - | they are read: cleared, the buffer leaves `[N!]`'s count (none left: no `[N!]`) |
| T109 | COMMAND | Enter on `:ls` / `:bufferList` | a buffer has unread notifications | PICK | its label gets `!` after vim's `%`/`#` (`1#! Chat`, `3! Mail`) and its detail starts with the latest unread notification's title, then the hostname and the description |
| T110 | any | the visual bell | a notification of any buffer, and no flash in the last `BELL_MIN_INTERVAL_MS` (1000) | same | the status bar takes `BELL_BG`/`BELL_FG` (the mode colour, inverted) for `BELL_FLASH_MS` (150; 0 = no bell), then its own colours again. Sites: `NOTIFY_SITES` = `All` (default: every page sees permission "granted" without a prompt) or `Only(&[hostnames])` (exact; others see "denied" and send nothing); a change needs a rebuild and restart. Notifications from inside a worker are lost silently |
| T112 | COMMAND | Enter on `:notifications [filter]` (C-NOTIFLIST) | none | PICK | the picker (T58-T68) over this session's notifications, newest first (the rows of every buffer, shown or not): label `N title` (N the buffer's number; `N! title` while unread), detail the body, the notifier's hostname and `(closed)` when the buffer is gone; typing filters on the title, body and hostname. None yet: stays, message `web: no notifications this session`. A notification of the shown buffer is listed already read (T107); showing a buffer reads all of its notifications in the list too (T108). Kept in memory only, at most `NOTIFY_LIST_MAX` (100, config.rs; the oldest go); not saved across runs |
| T113 | PICK | Enter on a `:notifications` row | its buffer still exists | NORMAL | that buffer is shown as `:buffer N` (T77: the old one becomes `:bufferAlternate`'s) and the notification is read, as are the buffer's others (T108) |
| T114 | PICK | Enter on a `:notifications` row | its buffer was killed | NORMAL | the notification is read; the buffer's URL as of the notification (else the notifier's origin) is opened in a new buffer through `:new`'s path (T103), the bar says `buffer N is closed: reopened <url> as buffer M`; with no URL at all only `web: buffer N is closed and the notification has no page URL` |

## User commands (C-SCRIPT)

User, 2026-11-24 (DECISIONS.md "User scripts", SCRIPTING.md): `init.js` defines commands with
`web.command(Name, fn)` and runs `:` lines with `web.cmd(line)`.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T115 | COMMAND | Enter on `:Name [args]` | a script defined `Name` (it starts with an uppercase letter, so it never shadows a built-in) | NORMAL | calls the script's function with the arguments as one array of strings, split as built-ins split theirs (`:Name a b` -> `["a", "b"]`; none -> `[]`). The `:` lines it hands to `web.cmd` run after it returns, in order, each as typed after `:` (a leading `:` dropped); a line naming a user command runs that one's function there, so the order is as if `web.cmd` had run each line at once. A line's error shows in the bar as the command's would. An exception: `init.js:LINE: message` in the bar, the stack in the log. A call longer than `SCRIPT_BUDGET_MS` (100) is interrupted: `init.js:LINE: interrupted: ran longer than SCRIPT_BUDGET_MS (100 ms)` (QuickJS gives an interrupted call the line its function starts on). User commands nested through `web.cmd` deeper than `SCRIPT_DEPTH_MAX` (16): `web.cmd: :Name: user commands nested deeper than 16; stopped`, and the rest of that chain is dropped. Not defined: T27's `web: unknown command` |
| T116 | COMMAND | the first word | - | - | the ghost (T45) offers the user commands after the built-in names (`:H` -> `Hello`); names are case-sensitive, so `:h` offers only built-ins |
| T117 | - | start | the profile's `$XDG_CONFIG_HOME/web/profiles/NAME/init.js` exists (default `~/.config/web/profiles/NAME/init.js`; NAME is `--profile`'s, `default` without it) | - | C-SCRIPT-MODULES: runs that file and no other, as an ES module (always strict; its `import`s confined to `$XDG_CONFIG_HOME/web/`, SCRIPTING.md "Modules"); a failing file stops where it failed (a failed import: nothing of it runs, `init.js: import "SPEC": RULE: PATH`; C-SCRIPT-URL: a `web:` specifier is a built-in module, `web:api` or `web:url`, checked before the file rules, any other `web:` name gives `init.js: import "web:nope": no such built-in module`), what it set up stays, web starts anyway (`init.js:LINE: message`). Lines it hands to `web.cmd` at its top level wait for `ready`. `ready` fires once when the engine host's first tab exists: those lines run, then each `web.on("ready")` handler in order (an error in one does not stop the next). A URL handed over later (C-SINGLE) does not fire it again |

## Key mappings (C-SCRIPT-MAP)

User, 2026-11-24 (SCRIPTING.md "web.map"; DECISIONS.md "A mapping's `:` line runs with `<CR>`"; extended 2026-12-10):
`init.js` maps NORMAL keys with `web.map("n", keys, rhs)`. `keys`: characters, `<lt>`, `<Space>`, `<Leader>`,
named keys (`<CR>`/`<Enter>`/`<Return>`, `<Tab>`, `<BS>`/`<BackSpace>`, `<Del>`/`<Delete>`, `<Insert>`/`<Ins>`,
`<Up>`/`<Down>`/`<Left>`/`<Right>`, `<Home>`/`<End>`, `<PageUp>`/`<PageDown>`, `<F1>`..`<F12>`), and modifier
chords combining `C-`, `A-`/`M-`, and `S-` (case-insensitive, any order, no duplicates; e.g. `<C-v>`,
`<C-S-v>`, `<A-v>`, `<M-v>`, `<S-Insert>`, `<C-Space>`, `<S-Space>`), any length. Under Ctrl/Alt, ASCII
letters distinguish Shift: `<C-v>` (`<c-v>`, `<C-V>`) matches only unshifted Ctrl+v, while `<C-S-v>`
(`<S-C-v>`, `<C-S-V>`) matches only Ctrl+Shift+v; non-ASCII-letter characters (`<C-^>`, `<C-lt>`) encode
Shift in the character itself so `<C-^>` matches regardless of keyboard layout. `<Esc>`/`<Escape>` and Super/Logo
are never mappable.
`rhs`: one `:` line, or a function. Without any mapping, NORMAL is exactly T6-T21 (the matcher is not
consulted at all); with mappings, keys that start none of them are handled at once, as before.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T118 | NORMAL | the keys of a mapping | typed in NORMAL (C-LEADER: `<Space>` is a space, `<Leader>` the key `web.settings.leader` had when `web.map` ran, default `\`; neither is bound by default; not in INPUT, the `:`/`/` lines or the picker; this is about `"n"` mappings, INPUT has its own `"i"` ones, T187-T196), each before the mapping's wait (T119) after the one before | per rhs | the mapping runs instead of any built-in binding or sequence for those keys (T6-T21, T54, T56, T111: `j`, `gg`, `y`, even `:`; vim allows that too, so mapping `:` hides the command line unless the rhs opens it, e.g. `web.map("n", ";", ":")`; no guard. Esc cannot be mapped, so Esc Esc, T7 and T28 stay). A modifier key's own press (Shift for the `T` of `gT`) does not break the sequence. C-YANK: a mapping `yy` (the URL copy that used to be built in) makes a lone `y` wait the mapping timeout before it yanks, and `y` followed by a key that completes no mapping runs `y` (yank) and then that key (`y` `j`: yank, then scroll) |
| T119 | NORMAL | the keys typed so far | they start a longer mapping | NORMAL (waiting) | nothing yet: wait for the next key. C-MAPTIMEOUT-EACH: the wait is the **longest** `timeout` among the mappings the keys are a proper prefix of, each its own `web.map(.., { timeout })` (1..10000 ms or `Infinity`), else `web.settings.mapTimeout` as read now (default 250, `MAP_TIMEOUT_MS`; vim's `timeoutlen`). `Infinity` leaves no deadline (`map_wait` is `None`; the keys stay pending until a key comes). Each new key computes the wait again. The `timeout` of a mapping the keys complete does not matter (T120). A `'` mapped alone plus `'a` with `Infinity`: `'` alone runs only when a key arrives that continues no mapping (Neovim's `notimeout`) |
| T120 | NORMAL (waiting) | a key that continues no mapping, or the timeout | - | per keys | the longest mapping the pending keys start with runs, else the first pending key is handled as without mappings (T6-T21: a `j` held all along scrolls until released; a `j` released meanwhile scrolls one step); the keys after it are matched again. A key of a mapping that opened the `:` line goes into the line. A replayed key never reaches the page (only a press handled at once can). A key after a half-typed built-in sequence (`g`, `@`) completes it unmapped, as vim reads the second key of `gg` with mappings off: with `gh` mapped, `gg` still scrolls to the top at once. An OS key repeat ends the wait at once. INPUT (a click into a field) or losing the keyboard focus drops the pending keys. With an unbounded wait (`timeout: Infinity`) only a key ends it; Esc is such a key (it can't be mapped, so the pending keys are replayed, then T7 handles the Esc: a lone `'` does nothing and Esc clears search highlights) |
| T121 | NORMAL | a mapping whose rhs is a `:` line ending in `<CR>` (`<Enter>`, `<Return>`; any case) | - | as the line's command | the line runs as `web.cmd` runs it (T115 for a user command); its error shows in the bar as the command's would |
| T122 | NORMAL | a mapping whose rhs is a `:` line without `<CR>` | - | COMMAND | the `:` line opens with that text typed, cursor at the end (`":go "`), with its ghost (T45); the URL fill-in of `:go ` (C-EDITURL) applies there once built |
| T123 | NORMAL | a mapping whose rhs is a function | - | as the function's lines | calls it with no arguments, under `SCRIPT_BUDGET_MS`; the lines it hands to `web.cmd` run after it returns (T115); an exception: `init.js:LINE: message` |
| T124 | - | start | `web.map` with a bad argument | - | refused when the mapping is made, nothing is mapped: `init.js:LINE: web.map: ...` (the script stops there, T117). Bad: a mode other than `"n"`, `"i"` (C-INPUTMAP) or `"p"` (C-PICKDEL-MAP); no keys; unknown `<...>` in `keys`, `<Esc>`/`<Escape>` (with or without modifiers), duplicate modifiers (`<C-C-v>`, `<A-M-v>`), `S-` on non-letter punctuation (`<C-S-^>`, `<S-1>`), modifiers on `<Leader>`, a lone `<`; in `"p"`, anything other than a single Ctrl/Alt chord (or `<Space>`/`<Leader>`); an rhs neither a function nor a string starting with `:`; in the rhs any `<...>` but `<lt>` and a final `<CR>`, a `<CR>` before the end, a lone `<`; C-MAPTIMEOUT-EACH, the fourth argument: not a plain object (`web.map: options must be an object`), a key other than `timeout` (`unknown option "x" (known: "timeout")`), a `timeout` that is not an integer 1..10000 or `Infinity` (`timeout must be an integer from 1 to 10000 (milliseconds) or Infinity`), any `timeout` on a `"p"` mapping (`a "p" mapping has no timeout (it is one key)`); `undefined` is the same as none. Mapping the same keys again replaces the mapping, its timeout included. C-FIELDEDIT: an rhs `null` unmaps (T217); a fourth argument beside `null` throws (`web.map: unmapping (rhs null) takes no options`) |
| T125 | COMMAND | Up / Down (KP too) | - | COMMAND | C-CMDHIST: Up recalls the newest older `:` line that Enter ran and that starts with what was typed when browsing began (nothing typed: every line); Down the next newer one; past the newest the typed text comes back. The cursor goes to the end. A repeat of a line moves it to the end of the list. Held keys repeat (C-BARREPEAT) |
| T126 | COMMAND | Up / Down | no line matches, or Down while not browsing | COMMAND | nothing changes |
| T127 | COMMAND | any other key | browsing | COMMAND | browsing ends, the recalled text stays as typed (the next Up filters by it). A recalled line shows no ghost, so Enter runs exactly it |
| T128 | COMMAND | Enter | a non-empty line | NORMAL | the line (ghost included, T50) is appended to `DIR/cmdhistory` (STASH.md "Command history"; 0600, kept across restarts, `CMD_HISTORY_MAX` lines, per profile). Lines run by a binding, `web.cmd` or a mapping (T115, T118-T123) are not kept. A line opened with text (`open_line_with`: `:new`, a mapping without `<CR>`) filters by that text. The `/` line has no history |
| T140 | NORMAL | `@` | none | A | nothing |
| T141 | A | `:` | a `:` line ran before (kept across restarts, T128) | NORMAL | C-REPEAT, vim's `@:`: the last `:` line runs again as typed (a user command runs its function, T115). Only `:` lines, never NORMAL keys; `.` stays unbound (`web.map("n", ".", ":@:<CR>")` makes it). No counts |
| T142 | A | `:` | no `:` line ran yet | NORMAL | `web: no previous command line` (vim's E30) |
| T143 | A | `@` | an `@:` ran since start | NORMAL | vim's `@@`: the last `@:` again |
| T144 | A | `@` | no `@:` ran yet | NORMAL | `web: no previously used register` (vim's E748) |
| T145 | A | any other key | none | NORMAL | handle that key as in NORMAL (no other registers) |
| T146 | COMMAND | Enter | the line is `@:` or `@@` (the commands `:@:`, `:@@`) | NORMAL | the same as the keys T141-T144, so a mapping can use `:@:<CR>`. A repeat is not the last line (vim: the `:` register keeps the repeated line), so repeating twice repeats the same line, not itself; a `:@:` line stays in the Up/Down list (T125) but `@:` skips it. These rows take T140+ so C-EDITURL's T129+ do not clash |
| T147 | A | a modifier's own press (Shift) | none | A | the pending `@` stays: a keyboard holds Shift for the `@` and again for the `:` of `@:`, so Shift's press between them must not end the sequence (the live run found it). Applies to every two-key sequence (`g`, `y` too; `g` Shift `g` is now `gg`) |
| T129 | COMMAND | Space, or Tab completing the name (T53), or a line opened with text (`:new`/`:bufferNew` with no argument T104; a `web.map` rhs without `<CR>`, T118-T123) | the line is exactly `go `, `new `, `bufferNew ` or `openExternal ` (cursor at the end) and the page has an address (not empty, `about:blank`, the help page) | COMMAND | C-EDITURL: the page's URL (`Keys::url`) is inserted after the space and SELECTED (`TextEditBuffer.sel`, a byte range; cursor at its end; the bar draws it in `SELECTION_BG`/`SELECTION_FG`, `BarView.line` carries the range); no ghost while it is selected (T45 waits for the first edit). `:new` with no argument fills the URL of the buffer it left (the new `about:blank` buffer is current by then), so Enter opens a copy of that page there. NOT filled: Backspace/Delete/Ctrl-w that leave `go `, Ctrl-u, a paste, a history recall (T125), cursor not at the end, other text before the command, the `/` line |
| T130 | COMMAND | a character, a paste | a selection is shown | COMMAND | replaces the selection (a paste with an empty clipboard changes nothing); Backspace, Delete, Ctrl-w remove it (cursor after `go `); Ctrl-u removes it and what is before it. None of these refills |
| T131 | COMMAND | Right, End / Left, Home | a selection is shown | COMMAND | the selection is dropped, the text kept: Right/End put the cursor at the end of the URL, Left/Home at its start (the GUI address bar's contract, not vim's) |
| T132 | COMMAND | Enter / Esc / Tab, Shift-Tab, other Ctrl/Alt chords | a selection is shown | NORMAL / NORMAL / COMMAND | Enter runs the line as it is (`:go <url>` navigates, reloading the page), Esc cancels; Tab and the unbound chords do nothing and the selection stays |
| T133 | COMMAND | Up / Down | a selection is shown | COMMAND | as T125 with the text BEFORE the selection (`go `) as the filter (not the URL); a match replaces the line as plain text (no selection, no fill), no match changes nothing. Decided by the implementer (not specified)
| T148 | any | any key press | the message is a script's error or an `:echo` (T150) shown since no key was pressed | same | C-SCRIPT-ERRBAR: the key ends the message's protection from a page load (T149); the message itself stays until something replaces it or the next load clears it, as any other |
| T149 | - | a page finished loading (first load of a navigation, no error) | the message is a script's error (`init.js:LINE: message`, also an error of a command, mapping or `ready` handler) or an `:echo`, and no key was pressed since | - | C-SCRIPT-ERRBAR: the message stays (every other message is cleared by the load as before). Found live: an init.js `throw` at start flashed in the bar and the first page load wiped it |
| T150 | COMMAND | Enter on `:echo TEXT` | - | NORMAL | C-ECHO: TEXT (the rest of the line after the name and the spaces following it, verbatim: inner spacing kept) is the bar's message and the log line `echo: TEXT`; protected as T149 describes, typed or from a script (`web.cmd("echo " + x)`). No TEXT: the message is empty. No console object exists; this is how a script shows a value |
| T151 | COMMAND | Enter on `:source` | no `web.cmd` is running | NORMAL | C-SOURCE: clean reload. The old script runtime goes with every user command, mapping and `ready` handler; a new one runs the profile's `init.js` again (C-SCRIPT-MODULES: that file only; the modules it imports are read again), as at start. `ready` handlers are registered but NOT fired (no duplicate start buffers). `web.cmd` lines a file queues at its top level run now (the host is connected). Bar `sourced 1 file(s)` (`0` when the profile has no init.js) |
| T152 | COMMAND | Enter on `:source` | a file fails | NORMAL | the error shows as at start (T117, protected as T149), what ran before the error stays; the old setup is gone |
| T153 | COMMAND | Enter on `:source` | run by `web.cmd` (a user command, mapping function or `ready` handler) | NORMAL | error `web.cmd: :source: a script cannot reload itself; ...`; nothing is reloaded. A mapping `web.map("n", "gs", ":source<CR>")` is not a script call: it reloads (T154) |
| T154 | NORMAL | the keys of a mapping whose rhs is `:source<CR>` | - | NORMAL | reloads as T151; keys waiting for a longer mapping are matched again against the new mappings, and no mapping timer outlives them |
| T155 | COMMAND | Enter on `:source ARGS` | any argument | NORMAL | `web: usage: :source (no arguments yet)`; nothing is reloaded (`:source FILE` is left out until asked) |
| T156 | COMMAND | Enter on `:source` | the profile has no init.js | NORMAL | `sourced 0 file(s)`; the commands and mappings of the old runtime are gone. A file that appears later loads, without firing `ready` |
| T157 | COMMAND | the first word | - | - | the ghost (T45) offers `echo` and `source` among the built-in names |

## INPUT mappings (C-INPUTMAP)

User, 2026-11-30 (issue #782; DECISIONS.md "INPUT mappings map any key"): "yes, spec it but don't
enforce modifier chords only. If the user wants to mess up the default keybindings, let them."

`web.map("i", keys, rhs)` maps keys in INPUT. `keys` and `rhs` are written as for `"n"` (T118-T124),
the errors are the same, and mapping the same keys again replaces the mapping. The `"i"` mappings are
a table of their own: an `"n"` mapping does nothing in INPUT, an `"i"` one nothing in NORMAL. Any key
`"n"` can map can be mapped, plain letters too (`jk`): such a mapping delays that letter in every text
field by up to `web.settings.mapTimeout`. That is the user's choice; the shell neither warns nor
refuses. Esc cannot be mapped (`<Esc>`/`<Escape>` are refused), so Esc Esc always leaves INPUT; Super/Logo
chords cannot be mapped either. Out of scope: while a desktop input method
composes (fcitx5, IBus; C6e) the keys go to it, not to the shell, so mappings do not see them.

Ordering: a key that goes to the page at once is forwarded as usual. A key held back and then sent
(T191, T193) goes as an effect, after anything sent before it; once one has gone in an event, the key
being pressed goes as an effect too (as T4), so the page gets the keys in the order they were typed,
each press once and with its release (T33/T34). A replayed key is sent with the modifiers it was typed
with (`j` then Shift+`O` gives the page `jO`, not `JO`), then the page is told the current modifiers
again; a replayed paste chord (Ctrl-v, Shift-Insert) first offers the desktop's clipboard, as a
forwarded one does (C6).

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T187 | INPUT | any key | no `"i"` mapping exists | INPUT | exactly T1-T5: the matcher is not consulted |
| T188 | INPUT | a key press | it starts no `"i"` mapping, nothing pending | INPUT | goes to the page at once, as T5. No delay |
| T189 | INPUT | a key press | it is a proper prefix of an `"i"` mapping (`j` with `jk` mapped) | INPUT (waiting) | **not delivered**: the key waits, as T119 does in NORMAL (the same wait: the longest `timeout` of the candidates, else `web.settings.mapTimeout`; `Infinity` holds the key in every text field until the next key, no warning) |
| T190 | INPUT (waiting) | a key press | the keys typed so far are a whole mapping and no longer mapping starts with them | per rhs | the mapping runs. **The page gets none of its keys**: no press, no release |
| T191 | INPUT (waiting) | a key that continues no mapping, or the deadline passes | - | INPUT | as T120: the longest mapping the pending keys start with runs; otherwise the first pending key goes to the page (its press, plus its release if it was already released; still down, its release follows the physical one) and the rest are matched again. Keys reach the page in the order they were typed. A deadline that passed with no timer tick is checked at the next key, whose keys go first. An OS repeat of a pending key ends the wait at once; the repeat itself is not delivered (the engine repeats a key that is down by itself) |
| T192 | INPUT (waiting) | a modifier's own press or release (Shift, Ctrl, ...) | - | INPUT (waiting) | goes to the page at once and does not break the sequence (Shift for the `K` of `jK`) |
| T193 | INPUT (waiting) | a plain Esc press | - | ESC1 | the pending keys are resolved first as on a timeout (T191: a full mapping runs, otherwise they go to the page), then the Esc is handled as T1 (held). If the mapping that ran left INPUT (T195), the Esc goes where the keys now go (it closes the `:` line) |
| T194 | INPUT | the keys of a mapping whose rhs is a `:` line ending in `<CR>`, or a function | - | INPUT, unless the command changes it | runs as in NORMAL (T121, T123); the mode stays INPUT and the field keeps the focus. A command that opens the `:` line or the picker (`:new` with no argument types `go `) or shows another buffer (`:new URL`, `:bn`; the new page has no field focused, as T105) ends in NORMAL |
| T195 | INPUT | the keys of a mapping whose rhs is a `:` line without `<CR>` | - | COMMAND | leaves INPUT (as Esc Esc: the field keeps the focus), then opens the `:` line with the text, as T122 (with the URL fill-in, T129). Enter or Esc on the line ends in NORMAL, **not** INPUT. Keys typed after the mapping go into the line |
| T196 | INPUT (waiting) | focus loss (`release_all`), a buffer switch, any mode change | - | as before | the pending keys are dropped. The page never saw them, so it gets no stuck key (as T4c drops a held Esc); their releases are not delivered (T34) |
| T197 | NORMAL (waiting) | keys wait for a mapping (T119) | - | NORMAL (waiting) | C-MAPTIMEOUT-EACH (proposed, the user decides): the bar shows them at its right end, as vim's `showcmd`, written as `web.map` writes keys (`'`, `'a`, `<C-x>`, `<lt>`); the message and the URL give way. They are cleared when the wait ends (a mapping runs, T120 replays, Esc, a timeout, INPUT, focus loss). NORMAL only: INPUT shows nothing (`BarView.pending`) |

## Floating windows (C-FLOATWIN)

User, 2026-12-04 (issue #803; DECISIONS.md "Text buffers and floating windows"). A script's floating
windows (SCRIPTING.md "Text buffers and floating windows": `web.buffers.create`, `web.win.open`) are drawn
over the page. One of them may have the keyboard ("focused"; the status bar's mode reads `FLOAT`); then
every key is the window's and the page gets none. Since C-PICK-MIGRATE (2026-12-04) the built-in pickers are
drawn as a floating window (never focused, "Picker"). A window showing a page buffer is interactive by
default and is not `FLOAT`: its page takes the keys ("Help and interactive page windows", T250-T256); these
rows are about text buffers and `interactive: false` pictures.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T200 | FLOAT | any key press | a floating window is focused | FLOAT | **not delivered** to the page; no NORMAL binding, sequence or mapping runs (`j`, `k`, `i`, `/`, Enter do nothing to the page). The buffer's `onKey` gets it first (Vim notation, T207); `true` back ends it there. A window that takes the keyboard while INPUT is on leaves INPUT (NORMAL underneath). Key repeat is the shell's, as in the lines (C-BARREPEAT) |
| T201 | FLOAT | `:` | the buffer is not editable, `onKey` did not take it | COMMAND | opens the `:` line for the window: Enter runs the line with the window still focused (so `:q` closes it, T204); Esc on the line goes back to FLOAT |
| T202 | FLOAT | an editing key | the buffer is editable, `onKey` did not take it | FLOAT | the prompt editor edits as the `:` line does (T22, T26: Left/Right, Home/End, Backspace, Ctrl-w, Ctrl-u, paste, typed characters; `:` is typed); `onChange(text)` after each change. Enter and Tab type nothing (an `onKey` handles them) |
| T203 | FLOAT | Esc | `onKey` did not take it (it returned anything but `true`, or threw) | FLOAT or NORMAL | the window closes (`onClose` runs). The safety hatch: a script with a broken `onKey` cannot keep the keyboard |
| T204 | FLOAT | Enter on `:q` / `:quit` (typed or `web.cmd("q")`) | a floating window is focused | FLOAT or NORMAL | that window closes (`onClose` runs) and web does not quit (no T91). The keyboard goes to the window focused before it, else to the page (NORMAL). With no window focused, `:q` is as before (T91). `:help`'s and interactive windows' too (T252) |
| T205 | any | mouse press | over a floating window (the picker not open) | same, or FLOAT | neither the press nor its release reaches the page; a focusable window clicked gets the keyboard |
| T206 | FLOAT | mouse press | outside every floating window | as the click makes it | the focused window's `onOutsideClick` runs, or without one the window closes; the press then reaches the page as usual (T29 may enter INPUT) |
| T207 | FLOAT | - | - | - | the notation `onKey` gets: a character as itself (`j`, `J`), `<lt>`, `<Space>`, `<CR>`, `<Esc>`, `<Tab>`, `<S-Tab>`, `<BS>`, `<Del>`, the arrows `<Up>` ..., `<Home>`, `<End>`, `<PageUp>`, `<PageDown>`, `<Insert>`, `<F1>`..`<F12>`; Ctrl and Alt as `<C-n>`, `<A-x>`, `<C-Down>`. A modifier's own press is not passed |
| T218 | FLOAT | any key press | the focused window shows a page buffer with `interactive: false` (C-FLOATPAGE: a picture of the page) | FLOAT, COMMAND or NORMAL | the picture is read-only: no key reaches that page or the page on screen (there is no `onKey` and no editor): Esc closes the window (T203), `:` opens the line (T201, `:q` closes it, T204), anything else is dropped. A click on it is kept from every page (T205) |

`:source` closes the scripts' windows without `onClose` and gives the keyboard back to the page.

C-FIELDEDIT: INPUT has one built-in mapping, `<C-e>` (T208). For T187 it is an `"i"` mapping (the matcher
is consulted), but as one Ctrl chord it makes no other key wait: typing is exactly T1-T5.

## Help and interactive page windows (C-PICK-MIGRATE)

User, 2026-12-04 (issue #806 and the review of PR #818; DECISIONS.md "Interactive page windows; `:help` as
the real page in its own window"): "Floating windows rendering HTML/page buffers shouldn't be fundamentally
different from normal page buffers"; "**Close with `:q` only — do not close on `Esc`.** `Esc` is an important
key and should keep its normal responsibilities instead of closing `:help` / interactive page windows."

A floating window showing a page buffer is **interactive** by default (`web.win.open(n, { interactive })`,
SCRIPTING.md): the page itself is in the window's interior, laid out to its size. While the window has the
keyboard its buffer is the current one: the bar shows its URL and the mode (NORMAL / INPUT, never `FLOAT`),
and every key, click, wheel, `/`, `yy`, `i`, link and page command is that page's, as on the page area
(T1-T99). `interactive: false` is C-FLOATPAGE's read-only picture (T218). `:help` is the shell's `help.html`
in such a window over the whole page area. The rows T257-T259 are the pickers on the floating windows.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T250 | COMMAND | Enter on `:help` | none | NORMAL | the help page (`help.html`) opens in a new page (`new-tab`) in an unlisted buffer (T253), shown in an interactive window with no border and no title over the whole page area (the status bar stays), with the keyboard; the page underneath is not navigated. Open already: it gets the keyboard again (no second page) |
| T251 | NORMAL, INPUT (help or an interactive window) | any key, click, wheel | the window has the keyboard | as on a page | the keys are its page's (T1-T99: `j`/`k`, Ctrl-d, `gg`/`G`, `/` and `n`, `i`, `yy`, links, the wheel, selecting). **Esc keeps its usual job** (INPUT's Esc Esc, closing a line) and never closes the window |
| T252 | COMMAND | Enter on `:q` / `:quit` | the help (or an interactive window) has the keyboard | NORMAL | the window closes through the floating windows' `:q` (T204): no `back`, web does not quit; the help's page is closed (`close-tab`) and its buffer goes. The buffer underneath is current again. The old special case (`:q` on the help page went back) is gone; with no window focused `:q` quits (T91) |
| T253 | - | `:ls`, `:bn`/`:bp`, Ctrl-^, `:b <partial>`, `web.buffers.list()` | the help is open | - | the help's buffer is unlisted (Neovim's `nobuflisted`): not in `:ls`, `web.buffers.list()` or a buffer search, skipped by `:bn`/`:bp` (from it: the first / last listed buffer), never the alternate (Ctrl-^), not matched by `:b <partial>` or `focusExisting`; scripts cannot show it in a window |
| T254 | any | mouse press | an interactive window is open | as the click makes it | a press inside its interior gives it the keyboard and reaches its page (T29 may enter INPUT); on its border or title it is kept from every page (T205); on the page area outside it, the keyboard goes back to the page there (the window stays open; an `onOutsideClick` runs instead, T206) |
| T255 | any | - | an interactive window has the keyboard, then loses it | - | its buffer is current while it has the keyboard (the host shows and focuses its page; the page under it keeps drawing); losing it (`:q`, a click outside, `blur()`, another window focused) makes the buffer underneath current again, unchanged (URL, scroll, search). Neither changes the alternate buffer |
| T256 | NORMAL | `:b N`, `:bn`, `:bp`, Ctrl-^ | an interactive window has the keyboard | NORMAL | the window shows buffer N (as a Neovim window); N being the buffer under the windows, the window closes instead (one page, one place). A window whose buffer is killed closes. `web.win.open` refuses (`TypeError`) an interactive window on the buffer on screen |
| T257 | PICK | a picker opens (`:historySearch`, `:bookmarkSearch`, `:ls`, `:popupSearch`, `:notifications`, `:messages`, the file chooser) | none | PICK | its list is a shell-owned floating window: docked on the status bar's top edge, the page's width, the header plus the rows shown tall (as T58-T68 always drew it), never focused, above every script window; not in the log's `floats [...]` (its ` pick ...` part says it) |
| T258 | PICK | any picker key (T59-T65, T61a, T158-T163, T167, T173-T182, T236-T237) | none | as the key's row | the floating window shows the rows, selection and scroll the picker has after the key (the keys, the filter, `pick_msg`, the delete question and `"p"` mappings are unchanged); it closes with the picker (Enter, Esc, a click) at once |
| T259 | any | - | - | - | the picker's and `:help`'s buffers and windows are the shell's: a script cannot show their buffers (`web.win.open` throws `TypeError` as for a closed buffer), `:source` leaves them, `FLOAT_MAX_WINDOWS`/`FLOAT_MAX_BUFFERS` count only the scripts'. A script window focused when a picker opens keeps its focus underneath and gets the keys back when the picker closes |

## Editing a field in an editor (C-FIELDEDIT)

User, 2026-12-04 (issue #799; DECISIONS.md "`:fieldEdit` edits a field in your editor"): `:fieldEdit`
(INPUT's `<C-e>`) puts the focused text field's text in a private temporary file, runs the editor
`init.js` set (`web.settings.editor`, SCRIPTING.md), and when the editor exits writes the file's text back
into that same field. Fields: `<textarea>` and `<input>` of type text, search, url, email, tel, number,
neither disabled nor read-only; never a password field, never contenteditable (out of scope).
`web.map(mode, keys, null)` (SCRIPTING.md "web.map") unmaps keys, built-in ones included.

The host reads the field (`field-read`, PROTOCOL.md "Field edit") from the page's focused frame and keeps
the element; the write-back (`field-write`) goes to exactly that element, re-checked (still in the
document, still an allowed field), through the native `value` setter, then `input`
(`insertReplacementText`) and `change` events, so framework-controlled fields (React, Vue) see it.
Sessions are independent: several may run at once, on different fields or the same one (the last
editor to exit writes last). The file is `$XDG_RUNTIME_DIR/web/edit/web-edit-<pid>-<id>-<random>.txt`
(mode 0600, directory 0700; without `$XDG_RUNTIME_DIR`: `<state dir>/edit/`). web exiting leaves a
running editor and its file alone.

| ID | Mode | Key | Condition | Next | Action |
|---|---|---|---|---|---|
| T208 | INPUT | Ctrl-e | not replaced by an `"i"` mapping on `<C-e>`, not switched off (`web.map("i", "<C-e>", null)`) | INPUT | the built-in `"i"` mapping `:fieldEdit<CR>` runs (T194: the mode stays INPUT); the page gets neither the press nor the release |
| T209 | any | `:fieldEdit` (typed, `<C-e>`, `web.cmd`, a mapping) | `web.settings.editor` is `null` (no `init.js`, or not set) | same | error `web: :fieldEdit: no editor configured (set web.settings.editor in init.js, e.g. ["foot", "-e", "nvim", "%s"])`, kept as T149 describes; nothing is asked of the page |
| T210 | COMMAND | `:fieldEdit <anything>` Enter | an argument | NORMAL | error `web: usage: :fieldEdit` |
| T211 | any | `:fieldEdit` | an editor is set | same | the current buffer's page is asked for its focused field (`field-read`); a refusal is an error naming why, kept as T149: `no text field focused`, `refused: a password field`, `the field is disabled`, `the field is read-only`, `the field is larger than 4 MiB` (`EDIT_FIELD_MAX`), `not a plain text field (...)` |
| T212 | any | the field's text arrives | - | same | the file is made with the text, the editor starts (`%s` in its argv replaced by the path, else the path appended; no shell, stdio on /dev/null) and the bar says `editing the field in PROGRAM (save and quit to write it back)`. web stays usable meanwhile. A file that cannot be made: error, the page lets the field go |
| T213 | any | the editor exits | status not 0 (vim's `:cq`), killed by a signal, or it could not start | same | cancelled: the file is removed, the page lets the field go (`field-cancel`), bar `field edit cancelled (exit N)` (could not start: the error, kept as T149). The field is untouched |
| T214 | any | the editor exits | status 0 | same | the file is read (a regular file, UTF-8, at most `EDIT_FIELD_MAX`). One trailing newline is taken off when the field's text had none (editors add one). The same text as before: `field unchanged`, the file removed, no event reaches the page. Changed: `field-write` |
| T215 | any | the write-back answer | written | same | `field updated`; the file is removed |
| T216 | any | the write-back answer, or T214 | the field is gone (page closed, navigated, element removed, turned disabled/read-only/password), its buffer was killed, or the file is larger than `EDIT_FIELD_MAX` or unreadable | same | the file is **kept**; error `web: :fieldEdit: field gone; saved at PATH` (or the size / read reason with the path), kept as T149, and in the log |
| T217 | - | start, `:source` | `web.map(mode, keys, null)` | - | unmaps (SCRIPTING.md "web.map"): `"i"` the user's mapping and the built-in `<C-e>` (the page gets it again); `"n"` the user's mapping, and the built-in key or sequence on those keys does nothing (T21); `"p"` the user's mapping and the picker's built-in Ctrl key. No mapping there: no error. Any rhs other than a `:` line, a function or `null` (`undefined`, `false`, `0`, `""`): `TypeError`, as T124. `:source` restores every built-in |

## What went away in scratchy (QKEYS3)

`:set vim` / `:set novim` (`App::vim_enabled`), the SIGUSR1 toggle
(`AppEvent::ToggleVimMode`) and QCFG1's `vim` config key. Input mode takes no key except
Esc Esc, so there is nothing left to switch off, and Esc Esc cannot be locked out (T2).

## Decision log

- 2026-12-08 (user): when a new listed buffer starts while the shell window is not focused on the desktop,
  request user attention via winit (`XUrgencyHint` on X11, `xdg_activation_v1` on Wayland) and clear it on
  focus gain. Applies to all new listed buffers (excludes the initial startup buffer, doomed buffers, and
  unlisted `:help`). DECISIONS.md "Desktop attention when a new buffer starts unfocused".
- 2026-12-04 (user, C-PICK-MIGRATE, issue #806): "Dogfood the floating window + text buffer layer under the
  existing built-in pickers"; "Treat `:help` as its own window so `:q` closes it through the standard
  window-closing path instead of a hardcoded `help_url` `Back` check." T250-T259; T91 and T204 amended (the
  C3 note below, "`:q` on it goes back", no longer holds). DECISIONS.md "The pickers and `:help` on floating
  windows". Revised the same day by the user's review of #818: "`:help` should not be rewritten into a
  shell-rendered text buffer"; "**Close with `:q` only — do not close on `Esc`.**"; page windows interactive by
  default. T250-T256 rewritten; T218 is `interactive: false`.
- 2026-12-03 (user, C-MAPTIMEOUT-EACH): marks in `init.js` "sometimes work and sometimes don't": a letter typed after
  the 250 ms wait runs as a plain key. "I think it would be simpler to allow the user to set their own timeouts per
  mapping, with a default to the global setting ... (esc should be able to cancel timeouts for such cases)":
  `web.map(mode, keys, rhs, { timeout })`, T119/T120/T124/T189/T191/T197 above. T120 stays as it is: "No, keep the
  original behavior. Let's not mess up with muscle memory between nvim and web." DECISIONS.md "A timeout per mapping".
- 2026-11-27 (user, C-ESCHOLD): "Let's go with A": the first Esc in INPUT is held; the page gets it only if
  no second Esc follows. "I think we already have a configuration item for the buffer between motion keys,
  can't we use that?": the wait is the mapping timeout; `ESC_ESC_MS` is gone. On Esc Esc out of a text field
  the field keeps the focus: "yes that's fine". T1-T4c above; DECISIONS.md "The first Esc in INPUT is held".
- 2026-11-27 (user, C-MAPTIMEOUT): "the delay is a whole second by default?", then "expose it via
  web.settings.mapTimeout and set a default of 250ms". T118's wait is `web.settings.mapTimeout`
  (integer 1..10000 ms, default 250 = `MAP_TIMEOUT_MS`; was 1000). Takes effect on the next wait.
  DECISIONS.md "The mapping timeout".
- 2026-11-27 (user, C-YANK): "I want to introduce a yank command, so I can copy selections from
  normal mode." `:yank` and `y` (T54, T183-T186) copy the page's selection to `+`. The built-in
  `yy` (T55) is removed: "I think we should also remove the built in yy and have it done in js
  only, since all the functionality is already there"; users map it with
  `web.map("n", "yy", ":let @+ = @%<CR>")`. This amends the 2026-11-21 line below (`yy` copies the
  URL); that line stays as history. A search match left selected by `/foo` Esc is copied too (vim
  would not): "I say accept it." DECISIONS.md "Yank the page's selection".
- 2026-11-24 (C-SCRIPT-MAP): key mappings (T118-T124). The implementer's choices, not asked:
  `MAP_TIMEOUT_MS` 1000 (vim's `timeoutlen` default; C-MAPTIMEOUT 2026-11-27: now 250, `web.settings.mapTimeout`); the second key of a half-typed built-in
  sequence is not mapped (vim's rule); modifier presses are ignored by the matcher; an OS repeat ends
  the wait; keys after a mapping that opened the `:` line go into it; mapping `:` is allowed (vim's
  behaviour, no guard; PR #735's question). DECISIONS.md "Key mappings: vim's matcher".
- 2026-11-24 (C-SCRIPT): user commands (T115-T117). The implementer's choices, not asked:
  `SCRIPT_BUDGET_MS` 100 and `SCRIPT_DEPTH_MAX` 16; `web.cmd` queues its line and the shell runs it
  right after the call returns (DECISIONS.md "web.cmd queues"); top-level `web.cmd` lines wait for `ready`;
  user commands complete after the built-ins; `web` is frozen.
- 2026-11-24 (C-NOTIFLIST): `:notifications` (T112-T114). The implementer's choices, not asked: a closed
  buffer's notification reopens the page's URL in a new buffer (the URL of its buffer at the time, else the
  notifier's origin) and says so, rather than doing nothing; read = Enter on it or showing its buffer; the
  list is kept in memory only, capped at 100; no dismiss key and no `click` event to the page (the host's
  `Notification` replacement never fires `onclick`: follow-up C-NOTIFCLICK, a host command `notify-click`).

- 2026-11-24 (user, C-AUTOFOCUS): "moving to INPUT mode when input elements get focus confuses me [...] I'm thinking of not changing modes on autofocus, but should make sure that once I hit i, the autofocused input gets focus"; "include gi too". Only a focus the user caused switches to INPUT (T29:
  a mouse press, an Enter given to the page or `gi` within `CLICK_FOCUS_MS`); the page's own focus is
  parked (T32: blurred by the host, `i` focuses it again, T6); `gi` added (T111); T13's note follows.
  The implementer's choices, not asked: a cross-document load start ends the user-caused window (a
  page that autofocuses right after the click that loaded it stays NORMAL); a background buffer's page
  that focuses a field is parked too; an editable focus in INPUT changes nothing; `gi` with a field
  that already has the focus enters INPUT (no `editable-focused` comes); `gi`'s first field is looked
  for in the main frame only; scroll keys and keys other than Enter never count as given to the page.

- 2026-11-24 (C-BELL): notifications built as "Notifications" says (T106-T110). The implementer's choices,
  not asked: a notification of the buffer on screen is never unread, even when the shell window is not
  focused; `[N!]` counts buffers, not notifications, and comes before `[N]`; no status-bar message for a
  notification (the flash, `[N!]` and `:ls` are the feedback; C-NOTIFLIST will list them); the bell is
  rate-limited to one flash a second and inverts the bar to the mode colour; unread lists are capped at
  20 per buffer and a same-tag notification replaces an unread one; the host also rate-limits (burst 5,
  then one every 2 s per page).

- 2026-11-23 (C-NORMALMODS, the user's words in DECISIONS.md): a pointer click in NORMAL carries the held
  modifiers: the shell sends the page `wl_keyboard.modifiers` with the held state just before a press and
  the unmodified state after the release (INPUT: the desktop's); the seat's own state and NORMAL's keys are
  untouched, so `G` is still End. Ctrl/Shift/Ctrl+Shift-click open nothing in either mode (T92); middle-click on a link is `:new` (T105).

- 2026-11-23 (C-POPUPS): popups built as "Popups" says (T93-T98). The implementer's choices, not asked:
  the shell switches to every popup, also one a background buffer opened; a blocked popup that is
  opened leaves the list (as Chrome's blocked-popup list); `:popupSearch` lists newest first; no hint
  after `popup blocked: <url>` (the decision's exact words); a background buffer's blocked popup is not
  announced in the bar (T87's rule). Modifier clicks in NORMAL stay plain clicks (see "Popups").

- 2026-11-23 (C4): buffers built as "Buffers" says (T77-T92). The implementer's choices, not asked: buffer
  numbers never reused (vim's); `:buffer <partial>` needs exactly one match (vim's) and is a substring match,
  not the picker's fuzzy one; `:bufferKill` of the current buffer goes to the alternate, else the next; the
  bar shows `[N]` before the URL; `:bufferList` marks `%`/`#` as vim's `:ls`; a crash keeps the buffer (the
  page stays, `:refresh` loads it) rather than killing it; a second `web <url>` shows the new buffer at once.

- 2026-11-23 (C-PICK): the picker built as "Picker" says (T58-T68). The implementer's choices, not asked:
  the bar prompt `>`, no wrap at the list's ends (T60/T61), Enter with no match does nothing (T63), a press
  over the list is kept from the page (T66), `:historySearch <filter>` pre-types the filter, fzf-style
  scoring with ties in the source's order, the list's best row at the top under a header.

- 2026-11-23 (user, planning): a picker for dedicated searches (`:historySearch`, `:bookmarkSearch`,
  `:bufferList`), bookmarks, buffers as tabs with camelCase commands and vim aliases, popups like
  Chrome ("Picker", "Buffers" above; DECISIONS.md). The 2026-11-20 "no menu" decision was about `:go`'s
  completion only (user: "that decision was specific about the autocompletion of the :go command"); it
  stays, and the picker never shows Tab candidates.

- 2026-11-23 (user, C-ENTER + C-CARETCMD): "Enter in NORMAL forwards to the page. Expose caret
  browsing from a command mode command, so I can experiment with it but don't change the
  defaults." T18-T20 rewritten: no shell-side click and no `Match spans N links`; the engine
  decides. Found live (C-ENTER): Chromium moves focus to the match's link only when the find
  ENDS (CEF `StopFinding` keeping the selection, what `find-clear` does), not while the find is
  open, so T18 ends the find before the Enter; sent at once, the Enter overtook the focus change
  in 1 of 4 runs, so it goes 50 ms later (10/10 runs). `:set caret` / `nocaret` / `caret?`
  added ("Caret browsing").

- 2026-11-23 (user, C3-RCLICK): "when input elements gain focus, we should automatically switch to Input
  Mode. No auto-return on blur since the exit of the form context isn't that clear." This reverses T32
  ("a page cannot pull the user out of NORMAL"); T32 and T29 rewritten. Popups opened by a click return
  to the previous mode when they close unless a field got focus (T57).

- 2026-11-23 (C3): built in web as described in the **web:** notes. The shell's own
  choices (not asked): Ctrl-d/Ctrl-u scroll a page; a popup right after a click switches to
  INPUT (T29 for selects); releases follow their presses (T33); `:help` is a file the shell
  writes next to its control socket and the host loads; `:q` on it goes back.

- 2026-11-23 (user): web adopts this file from scratchy for the compositor shell
  (DECISIONS.md "Architecture C"). The **web:** notes above are the only changes.

- 2026-11-21 (user): copying the URL goes through vim registers: `:let @+ = @%` and `yy`
  (QREG1). Clicking the status bar to copy and mouse-selecting in the status bar were
  dropped/deferred (plan only, nothing built yet); a keyboard page cursor (hjkl, n/N move it, Enter acts on it, visual
  mode + `y`) is the long-term way to copy text (QCURSOR-D, design first).
- QKEYS-D D1-D8, QSEARCH-D S1-S7: `TODO.txt` (user, 2026-11-20).
- 2026-11-20 (user): completion is per-command sources, built in or scripts (QCOMP-D),
  shown as a ghost suggestion while typing; Tab cycles, one match is selected, Enter
  accepts, Right/End take it, Delete hides it (T45-T53). The dmenu menu and `o` were
  planned and dropped the same day. Configuration stays in code, in `src/config.rs`.
- 2026-11-20: "page mode" is called **INPUT** mode ("input passthrough"); first match
  after a search = first at or below the top of the screen; a match touching 2+ links
  warns and does nothing; this file written as the state machine (user).
