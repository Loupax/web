# Scripting: init.js

A user's own setup (their commands, their keys, the buffers they start with) lives in a
JavaScript file read at start, in the spirit of nvim's `init.lua`. It sets up a *profile*,
not the app: what web is and how it behaves by default stays in `shell/src/config.rs`
(KEYS.md "Configuration"; DECISIONS.md 2026-11-24 "User scripts"). Exceptions, by the user's
choice: `yy` (copy the URL) and Ctrl-^ (`:bufferAlternate`) are user mappings now, so a profile
with no `init.js` has neither (DECISIONS.md 2026-11-27).

Rule for this file: **nothing is exposed to scripts unless the user asked for it.** Every
addition to the API below is a user decision, recorded here with its date.

`./install.sh` installs the bundled plugins (`plugins/*.js`, including `prelude.js`) into
`$XDG_CONFIG_HOME/web/lib/` and creates a starter `profiles/default/init.js` if missing. For
another profile, run `./init-profile.sh [NAME]`: it writes a profile's `init.js` importing
`prelude.js` and installs any missing bundled plugins, without overwriting an existing `init.js`.

## Engine

QuickJS (the `rquickjs` crate), embedded in web-shell. Nothing runs in the engine host: the
shell owns input and the command line, and a script never shares a process with a page.
The runtime has no QuickJS `std`/`os` modules: no network, no timers, no file access beyond
the module imports below. The profile's `init.js` is evaluated as an ES module, so it is always
strict (C-SCRIPT-MODULES, 2026-11-25; C-SCRIPT ran it as a strict classic script so that this could
come without breaking a script) and can `import` other modules (below, "Modules").
`web` is still the only global; the built-in modules `web:api` and `web:url` (C-SCRIPT-URL) are
imported, never globals ("Modules", "Built-in modules").

## Files and profiles

| file | runs |
|---|---|
| `$XDG_CONFIG_HOME/web/profiles/NAME/init.js` (default `~/.config/web/profiles/NAME/init.js`) | with `--profile NAME`; nothing else runs |
| `$XDG_CONFIG_HOME/web/profiles/default/init.js` | without `--profile` (it is `--profile default`) |

One file per start (user, 2026-11-25: "I don't like how the 'default' profile init script gets inherited by
the rest of the profiles, it makes it very easy to accidentally add conflicting functionality"). There is no
global script: code that several profiles share goes in a module they both import (below).

- `web --profile NAME` picks the profile. `NAME` is `[A-Za-z0-9_-]+`. Its state directory
  defaults to `$XDG_STATE_HOME/web/profiles/NAME/` (its own cookies, history, engine
  profile); `--state-dir` still overrides it.
- `default` is special only as the value of `--profile` when it is not given: `web` and
  `web --profile default` are the same thing, with `profiles/default/init.js` and the state directory
  `$XDG_STATE_HOME/web/profiles/default/` like any profile (STASH.md). `$XDG_CONFIG_HOME/web/init.js` is
  not read any more.
- A missing file is not an error. A profile with no `init.js` runs nothing.
- `web --profile NAME URL` hands the URL to the running instance of *that* profile
  (C-SINGLE finds it through the state directory, so this follows from the line above).
- No session restore (user, 2026-11-24): a profile's `ready` handler opens the buffers it
  wants every time; nothing remembers what was open last time.

## Modules (C-SCRIPT-MODULES, 2026-11-25, user)

`init.js` imports other files with `import` (static) or `import()` (dynamic, a promise), as in any ES
module. Shared code goes in `$XDG_CONFIG_HOME/web/lib/`, the documented place for modules that
several profiles use:

```
~/.config/web/
  lib/common.js             export function startBuffers(urls) { ... }
  profiles/default/init.js  import { startBuffers } from "../../lib/common.js";
  profiles/work/init.js     import { startBuffers } from "../../lib/common.js";
```

```js
// ~/.config/web/lib/common.js
import { tag } from "./tag.js";          // a lib module imports its neighbours with ./
export function startBuffers(urls) {
  web.on("ready", () => urls.forEach(u => web.cmd("new " + u)));
}
```

- **Specifiers.** `./x.js` and `../x.js` are relative to the importing file. A bare name
  (`"common.js"`, `"sub/x.js"`) is relative to the profile's folder (`profiles/NAME/`), also inside a
  `lib/` module, which is why `lib/` modules import each other with `./`. An absolute path is used as
  written. The name is taken as it is: no extension is added, no search path, no `index.js`.
- **Confined to `$XDG_CONFIG_HOME/web/`** (user: "I expect a single user to have multiple profiles, so it
  makes sense to allow shared files between them"). The check is made on the real path, with symlinks
  resolved, so a symlink inside (in a cloned config repo, say) cannot point out of it.
- **Regular `.js` files only**, of at most `SCRIPT_MODULE_MAX` (config.rs, 1 MiB): no FIFO, device,
  folder, `.json` or other file. Reading a file is Rust I/O, outside the time budget and the memory
  limit, hence the size cap (it holds for `init.js` too).
- **Built-in modules** (2026-11-26, user; C-SCRIPT-URL). A specifier starting with `web:` is built into
  the shell, the same pattern as Node's `node:url`, and is checked before any file rule: no file can
  shadow one, and it works with no config directory. They are not files, so the confinement, `.js` and
  size rules do not apply. Today there are `web:api` (the `web` object, "API" below) and `web:url`
  (`URL`, "`web:url`" below). Any other `web:` name (`web:nope`, `web:`, `web:URL`: names are
  case-sensitive) is refused: `init.js: import "web:nope": no such built-in module`. A built-in loads
  once per runtime, so every module that imports it gets the same objects (`instanceof URL` holds across
  modules). Only a specifier that *starts* with `web:` is one: `./web:url.js` is a file. A bare `"url"`
  is a file import like any bare name (refused as `not a .js file: .../profiles/NAME/url`), not this.
- A refused import names the rule and the path, and nothing is read:
  `init.js: import "../../../x.js": outside /home/u/.config/web/: /home/u/x.js`. Other refusals:
  `no such file`, `not a .js file`, `not a regular file`, `larger than SCRIPT_MODULE_MAX`.
- A module is known by its real path, so a file imported twice (by two modules, or as `./x.js` and by
  its absolute path) runs once. `:source` makes a new runtime, so edited modules are read again.
- The whole import graph is loaded and evaluated in the one call that runs `init.js`: it all counts
  against `SCRIPT_BUDGET_MS`, and module code against `SCRIPT_MEMORY_MAX`.
- A top-level `await` works. One still waiting when nothing is left to run (it waits for a callback, as
  `await new Promise(r => web.on("ready", r))`) does not fail the start; the rest of the module runs
  when that callback settles it, and an error from it is reported as the file's error.
- **Module scope.** A module is not a classic script: top-level `var` and `function` declarations do
  not become globals (`globalThis.x` is undefined) and top-level `this` is `undefined`. This only
  matters for a script written as a classic one; use `export`/`import`, or `globalThis.x = ...` on
  purpose.

### Plugins are trusted code (C-SCRIPT-MODULES, 2026-11-25)

A module you import runs with everything `init.js` can do; import only code you would put in your
`init.js` yourself. Through `web.cmd` a script can browse as you (`:go` a URL with your cookies, and
put data in that URL), run `:forget-site` and `:bookmarkDelete`, remap NORMAL keys and redefine other
scripts' commands and mappings. Every read API added later (the current URL, the buffers, the history)
becomes something a plugin can send out the same way. (2026-11-25, C-SCRIPT-BUFLIST: `web.buffers.list()` is the
first read API; the URL, title and description of every open buffer can now leave through `web.cmd`, for
instance in `:go` with the data in the URL.) (2026-12-04, C-SEARCH-API: `web.bookmarks.search()` and
`web.history.search()` read the bookmarks and the whole history file: every URL and title you bookmarked or
visited, with visit counts and times, can now leave the same way.) The confinement to `$XDG_CONFIG_HOME/web/`
stops a script from reading arbitrary files through `import`; it does not make a module safe.
(2026-12-04, C-FIELDEDIT: `web.settings.editor` names a program that `:fieldEdit` runs as you, so a
script can make web run any executable with arguments of its choosing, once the user presses `<C-e>` in a
field or runs `:fieldEdit`; it also sees the field's text in that program.) (2026-12-04, C-BUFSEARCH:
`web.buffers.searchContents()` searches the visible text of every open page, hidden ones included: a script
can now read what your open pages say (a mail, a private document), a snippet at a time, and send it out
the same way.) (2026-12-15, C-HINTS: `web.page.queryTargets(selector)` runs a CSS selector — including
attribute selectors and `:has()` — on the current page's DOM, so a script can probe HTML attributes on the
page (such as `href`, `src`, `data-*`, hidden `<input value>` attributes, or `<meta>` tags) via whether
matches are returned, and send what it learns out the same way. It still runs no JS in the page and does
not cross origin boundaries into cross-origin iframes.)

## API (2026-11-24, user)

Everything lives on one global object, `web`.

`web` is also the default export of the built-in module `web:api` (2026-11-26, user; C-SCRIPT-URL),
with one named export per key of `web` (`bookmarks`, `buffers`, `cmd`, `command`, `history`, `map`,
`on`, `overlay`, `page`, `settings`, `win`). It is the very same object (`===` the global) and the same values, not a copy: commands, mappings
and settings made through either are the same. The global is a plain writable property, so a script can
overwrite or delete it (`globalThis.web = null`) for every module; the import always gives the original
back (user: "We should still be able to import it in case the user overwrites it and wants to
reimport it"). The global itself is unchanged. `cmd`, `map`, `command` and `on` do not use `this`, so
an imported `cmd("b 3")` works bare.

```js
import web from "web:api";
import { cmd, map } from "web:api";
```

### `web.cmd(line)`

Runs `line` as if typed after `:` and Enter (a leading `:` is dropped). It is the only way
a script acts on the browser: whatever a `:command` can do, a script can do, and nothing
more. Errors show in the status bar as the command's would.

**Return value (2026-11-25, user; C-CMDRESULT).** It returns a Promise that settles, after the line has run,
with `{ ok, message }`: `ok` is `false` when the command reported an error (an unknown command, its usage,
`:b` matching no buffer or several, a URL it refused, a user command that threw, ...), else `true`;
`message` is the text the command gave the bar (`""` when it gave none). The promise never rejects: a
failed command is a result, not an exception, so a script that ignores it behaves as before and no
unhandled rejection comes from it.

```js
// gs: go to the Slack buffer; open one when there is none.
web.map("n", "gs", async () => {
  const r = await web.cmd("b app.slack.com");
  if (!r.ok) web.cmd("new https://app.slack.com");
});
```

The line still runs after the current call returns, in order with the others. Once it has run, the promise
is settled in a call of its own (same time budget and error report as any call); an `await` that continues
there queues its own lines after the ones already queued. A top-level `await web.cmd(...)` in a file waits
for `ready` like the line itself. `:source` drops a promise still pending, silently. At most
`SCRIPT_CHAIN_MAX` (config.rs, 1000) lines run from one call, awaited continuations included, so an endless
`await` loop ends with an error in the bar. `message` is read as the bar had it when the line finished; the
errors a nested line (one a user command queued) had are that line's, not the command's.

(C-SCRIPT, 2026-11-24, forced by the implementation:) the line runs right after the current call
into the script returns, in order with the others it queued; a line naming a user command runs
that one's function there, so the order is as if each line had run at once. At the top level of
`init.js` there is no engine host yet: those lines run when `ready` fires, before its handlers.

### `web.command(Name, fn)`

Defines the command `:Name`. `Name` must start with an uppercase letter (as nvim's user
commands), so a user command never shadows a built-in one; defining the same name again
replaces it. `:Name a b` calls `fn(["a", "b"])` (the arguments split as built-in commands
split theirs). User commands are offered by the command-line completion with the built-ins.

### `web.map(mode, keys, rhs, opts)`

Maps a key sequence in a mode. `mode`: `"n"` (NORMAL), `"i"` (INPUT, below), or `"p"` (the picker,
below). `rhs`: a string starting with `:`, or a function (called with no arguments). `opts` is
optional: `{ timeout }`, see "A timeout per mapping" below.

A string `rhs` is one `:` line, as in a vim mapping (user, 2026-11-24: "both prefill a
command and run a command use the exact same interface"):

- ending in `<CR>` (also `<Enter>`, `<Return>`; any case): the line runs, as `web.cmd` would.
  `web.map("n", "gh", ":go https://example.com<CR>")`.
- without it: the `:` line opens with the text typed, cursor at the end, and waits for the
  user, so it reaches the line's own behaviour (completion; the URL fill-in of `:go ` and the
  other URL commands, TODO.txt C-EDITURL). `web.map("n", "ge", ":go ")`.
- `web.map("n", "yy", ":let @+ = @%<CR>")`: the URL copy that used to be built in (removed
  2026-11-27, C-YANK; a lone `y` is `:yank`, which then waits the mapping timeout before it yanks).

Nothing else is a key in `rhs`: `<CR>` only at the very end, `<lt>` is a literal `<`, and
any other `<...>` or a `<CR>` before the end is an error when the mapping is made (more than
one command: use a function). Mappings never type keys, so one mapping cannot trigger another
and vim's `noremap` is not needed. `web.cmd` always runs its line.
A user mapping takes precedence over a built-in binding or sequence (config.rs `BINDINGS`,
`KEY_SEQUENCES`) for the same keys; mapping the same keys again replaces the mapping.

`rhs` `null` (2026-12-04, user; C-FIELDEDIT) unmaps: `web.map(mode, keys, null)` removes the user's
mapping on exactly those keys and switches off the built-in binding on them, until `:source` (which
restores every built-in) or a new `web.map` on the same keys. Only `null`: `undefined`, `false`, `0`, `""`
or an object throw `TypeError` (`web.map: rhs must be a ':' line, a function, or null, not ...`; for
`"p"`: `web.map: a "p" mapping's rhs must be a function or null, not ...`). Unmapping keys that have no
mapping is not an error. An options object beside `null` (`web.map("n", "j", null, { timeout: 100 })`, even
`{}`) throws `TypeError` `web.map: unmapping (rhs null) takes no options`; `undefined` there is no options.

```js
web.map("i", "<C-e>", null);              // <C-e> reaches the page again (no :fieldEdit)
web.map("i", "<C-y>", ":fieldEdit<CR>");  // ... and :fieldEdit moves to <C-y>
web.map("n", "y", null);                  // y does nothing (T21) instead of :yank
web.map("p", "<C-d>", null);              // the picker's Ctrl-d deletes nothing
```

- `"i"`: INPUT's built-in mappings (only `<C-e>`, `:fieldEdit<CR>`, KEYS.md T208) are switched off; the keys
  go to the page.
- `"n"`: a built-in key (`y`, `h`) or sequence (`gg`, `gi`) given as `keys` does nothing; a first key (`g`)
  given alone no longer starts its sequences.
- `"p"`: the picker's built-in Ctrl key (`<C-d>`, `<C-n>`, `<C-p>`, `<C-y>`) does nothing. The keys follow the `"p"`
  rule (one Ctrl/Alt chord).

`keys` notation (vim's, extended 2026-12-10):

- Plain characters stand for themselves (`"gh"`, `"G"`, `":"`), `<lt>` is `<`, `<Space>` (or `" "`) is unshifted
  Space, and `<Leader>` is the key `web.settings.leader` holds when `web.map` runs (C-LEADER, below; later changes
  do not touch mappings already made).
- **Named keys**: `<Space>`, `<CR>` (`<Enter>`, `<Return>`), `<Tab>`, `<BS>` (`<BackSpace>`), `<Del>` (`<Delete>`),
  `<Insert>` (`<Ins>`), `<Up>`, `<Down>`, `<Left>`, `<Right>`, `<Home>`, `<End>`, `<PageUp>` (`<Page_Up>`),
  `<PageDown>` (`<Page_Down>`), `<F1>`..`<F12>` (case-insensitive; keypad variants like `KP_Insert`/`KP_Enter` and
  `ISO_Left_Tab` normalize to their main key).
- **Modifiers**: `C-` (Ctrl), `A-` / `M-` (Alt/Meta; canonicalized to `A-`), `S-` (Shift), case-insensitive, in
  any order, with no duplicates (`<C-C-v>` and `<A-M-v>` are refused). Canonical notation order is `C-`, `A-`, `S-`
  (e.g. `<C-A-S-v>`, `<C-S-v>`, `<S-Insert>`).
- **Shift distinction**:
  - For ASCII letters under `C-` or `A-`/`M-`, Shift is distinguished: `<C-v>` (`<c-v>`, `<C-V>`) matches only
    unshifted Ctrl+v, while `<C-S-v>` (`<S-C-v>`, `<c-s-v>`, `<C-S-V>`) matches only Ctrl+Shift+v (explicit `S-`
    required, matching Vim/Neovim). Plain `<S-a>` normalizes to `A`.
  - For non-ASCII-letter characters under `C-` or `A-`/`M-` (e.g. `<C-^>`, `<C-6>`, `<C-lt>`), Shift is already
    encoded in the character and varies by keyboard layout, so `<C-^>` matches whether or not Shift was needed to
    type `^` and `S-` is refused on non-letter punctuation (`<C-S-^>`, `<S-1>`).
  - For named keys, `C-`, `A-`/`M-`, and `S-` all apply independently (`<S-Insert>`, `<S-Tab>`, `<C-Space>`,
    `<S-Space>`, `<A-Space>`, `<C-S-Up>`).
- **Unmappable**: `<Esc>` / `<Escape>` (with or without modifiers) is strictly refused so `Esc Esc` can never be
  overridden, and Super/Logo chords are not mappable.

Any length. While the keys typed so far are a prefix of a longer mapping, the shell waits up to
`web.settings.mapTimeout` ms (default 250; vim's `timeoutlen`) for the next key; on a timeout or a key that
matches nothing, the pending keys are handled as they would have been without the mapping.

**A timeout per mapping** (C-MAPTIMEOUT-EACH, user, 2026-12-03: "allow the user to set their own timeouts per mapping,
with a default to the global setting"). The fourth argument, `{ timeout }`, is how long this mapping waits
between its keys: an integer from 1 to 10000 (milliseconds) or `Infinity` (until the next key comes). Without it
the mapping waits `web.settings.mapTimeout`, read at the time of the wait (setting it after the `web.map` line
still applies).

```js
// Marks: 'a .. 'z wait for the letter as long as it takes (Esc cancels)
for (const k of "abcdefghijklmnopqrstuvwxyz") {
  web.map("n", "'" + k, () => jumpTo(k), { timeout: Infinity });
}
web.map("n", "jk", ":echo hi<CR>", { timeout: 100 });   // a shorter wait than the default
web.map("n", "gh", ":go https://example.com<CR>");       // no option: web.settings.mapTimeout
```

- After each key the wait is the **longest** `timeout` among the mappings the typed keys are a proper prefix of
  (each its own, else the default), so a sibling on the default never cuts a longer wait short. `'a` (`Infinity`)
  with `'b` (default): after `'` the wait is unbounded. A mapping the keys complete runs at once whatever its
  `timeout`. Each new key computes the wait again.
- `Infinity` leaves no deadline: nothing is flushed and no timer runs until a key comes. A key that continues no
  mapping ends the wait as before (KEYS.md T120, vim's rule, kept on purpose: "let's not mess up with muscle
  memory between nvim and web"): `'q` with no `'q` mapping runs `'` (nothing, if unmapped alone), then `q` as
  without mappings. **Esc cancels an unbounded wait**: it continues no mapping, so the pending keys are
  replayed (a lone `'` does nothing) and the Esc does its own job (clears search highlights).
- The bar shows the pending keys at its right end in NORMAL (`'`, `'a`, `<C-x>`, `<C-S-v>`; KEYS.md T197).
- `opts` must be a plain object, else `TypeError: web.map: options must be an object`. Its only key is
  `timeout`; another key throws `TypeError: web.map: unknown option "<name>" (known: "timeout")` (a typo such as
  `timout` does not pass silently). A `timeout` that is not an integer from 1 to 10000 or `Infinity` throws
  `TypeError: web.map: timeout must be an integer from 1 to 10000 (milliseconds) or Infinity`. `undefined` for
  `opts` or `timeout` is the same as leaving it out. A refused `web.map` maps nothing.
- Mapping the same keys again replaces the mapping, its timeout included (no `opts`: back to the default).
- `"i"` mappings take it too; an `Infinity` prefix holds that key in every text field until the next key (no
  warning). `"p"` mappings are one key and never wait: a `timeout` there throws `TypeError: web.map: a "p" mapping
  has no timeout (it is one key)`.

#### Mode `"i"`: keys in INPUT (2026-11-30, user; C-INPUTMAP)

`web.map("i", keys, rhs)` maps keys while a text field (INPUT) has them (KEYS.md T187-T196). `keys` and
`rhs` are written as for `"n"`, with the same errors; `"i"` mappings are a table of their own (an `"n"`
mapping does nothing in INPUT, and the reverse). User, 2026-11-30: "If the user wants to mess up the
default keybindings, let them": any key may be mapped, not only Ctrl chords.

```js
web.map("i", "jk", ":echo hi<CR>");   // jk typed quickly: the bar says hi, the field gets neither key
web.map("i", "<C-l>", ":go ");        // opens the :go line (with the URL); Enter or Esc ends in NORMAL
```

INPUT has one built-in mapping (C-FIELDEDIT, 2026-12-04): `<C-e>` runs `:fieldEdit<CR>` (KEYS.md T208). A
user's `"i"` mapping on `<C-e>` replaces it, `web.map("i", "<C-e>", null)` switches it off.

- **Mapping a plain letter delays that letter in every text field** by up to `web.settings.mapTimeout`
  (with `jk` mapped, a `j` reaches the field when the next key is not `k`, or after the wait). Keys that
  start no mapping go to the page at once. The keys reach the page in the order typed, with the modifiers
  they were typed with.
- A `:` line with `<CR>` or a function runs and the mode stays INPUT (the field keeps the focus), unless the
  command opens the `:` line or the picker, or shows another buffer: then NORMAL. A `:` line without `<CR>`
  leaves INPUT and opens the line, which ends in NORMAL.
- Esc cannot be mapped, so Esc Esc always leaves INPUT. A first Esc while keys wait for a mapping resolves
  them first (as on a timeout).
- With a desktop input method composing (fcitx5, IBus), the keys go to the input method, not to the shell,
  so mappings do not see them.

#### Mode `"p"`: keys in a picker (2026-11-25, user; C-PICKDEL-MAP)

`web.map("p", "<C-x>", fn)` runs `fn(row)` on the picker's selected row (KEYS.md T167-T168). In a picker the
letters type the filter, so a `"p"` mapping is exactly one Ctrl or Alt chord (e.g. `<C-x>`, `<C-S-x>`, `<A-x>`,
`<C-Space>`), and its `rhs` is a function (a `:` line
could not name the row); anything else is an error when the mapping is made. It comes before the picker's
built-in keys, so mapping `<C-d>` replaces the built-in delete and its question (below), and mapping `<C-y>`
the built-in copy of the row (C-BARCOPY, KEYS.md T237). `row` is a plain object: `source` (`"history"`,
`"bookmarks"`, `"buffers"`, `"popups"`, `"notifications"`, `"messages"`), `label`, `detail`, and the one of
`url` (history, bookmarks), `buffer` (buffers), `popup`, `notice`, `message` (`:messages`: the full message,
C-BARCOPY T239) that applies. After `fn` and
its `web.cmd` lines have run, the list is read again (a deleted row disappears). No row selected: `fn` is not
called. A message the function's commands set (or its error) shows beside the filter line like the
picker's own (KEYS.md T169).

```js
// Ctrl-x deletes history rows without asking, and only history rows.
web.map("p", "<C-x>", row => {
  if (row.source === "history") web.cmd("historyDelete " + row.url);
});
```

### `web.history`, `web.bookmarks` (2026-11-25, user; C-PICKDEL)

Each has a setting, `deleteConfirmation`, `true` by default: whether the picker's Ctrl-d asks
`... ? (y/n)` before deleting a row of that source (KEYS.md T158-T166). Set it to `false` to delete at once:

```js
web.bookmarks.deleteConfirmation = false;
```

Only `true` or `false`; any other value is a script error and the setting keeps its value. `:source` puts both
back to `true` before it runs the files again. The setting covers the picker's built-in Ctrl-d only: the
commands (`:historyDelete`, `:bookmarkDelete`, `:bufferKill`) never ask, typed or through `web.cmd`, and a
`"p"` mapping does what its function does. Buffers (`:ls`) never ask for confirmation on Ctrl-d and
`web.buffers` has no `deleteConfirmation` property (2026-12-10). These objects are where later settings of a
source go, never `web` itself (user, 2026-11-25).

### `web.buffers.focusExisting` (2026-11-26, user; C-FOCUSEXISTING)

`false` by default. Set it to `true` and a plain left-click on a `target=_blank` link (or Enter on such a
link) whose absolute URL is, byte for byte, the current URL of an open buffer, or the URL its page was requested
as before redirects, shows that buffer instead of
opening a new one (KEYS.md T170): the first such buffer in `:ls` order, switched to as `:b N` does (the one
left becomes the alternate, `:bufferAlternate` returns), and the bar says `already open: [N] TITLE`. When that buffer is
the one on screen nothing switches; only the message shows. No other match: a new buffer, as with the
setting off.

```js
web.buffers.focusExisting = true;
```

- Exact URLs only: a different `#fragment`, query or trailing slash is another page. A buffer that was
  redirected (`http:` to `https:`, GitHub's `/issues/7` to `/pull/7`) matches the URL it was requested as
  too, as long as it shows that page; once it navigates elsewhere the old URL stops matching.
- A click's `window.open(url)` too (2026-12-04, C-FOCUSEXISTING-POPUP, KEYS.md T240): sites such as Slack
  cancel the link click and open the URL with `window.open`. When a page opens a new tab from a user
  gesture (no window features; also a `rel=opener` link or a `target=_blank` form) to a URL an open buffer
  matches as above, that buffer is shown the same way and no popup opens. With no match it opens as a popup
  as before (`window.opener` and `Referer` kept). Popup windows (`window.open` with features, e.g.
  `"popup,width=500"`: OAuth and payment) and `window.open` without a user gesture are never switched.
- A middle-click (KEYS.md T105) always opens a new buffer, which is the way around it. `:new`, `:go` and a
  `web URL` from outside never look for an open buffer.
- Only `true` or `false`; any other value is a script error and the setting keeps its value. `:source` puts
  it back to `false` before it runs the files again.

### `web.settings` (2026-11-27, user; C-MAPTIMEOUT)

`web.settings` is for settings that belong to no source (a source's own settings stay on its object:
`web.history.deleteConfirmation`, `web.buffers.focusExisting`). It is frozen: no new keys.
`Object.keys(web.settings)` is `["mapTimeout", "leader", "editor", "incsearch", "filePicker"]`.

#### `web.settings.mapTimeout`

Milliseconds the shell waits for the next key while the keys typed are the start of a longer `web.map`
mapping (vim's `timeoutlen`); the default for mappings without their own `timeout` (C-MAPTIMEOUT-EACH), in NORMAL and, for `"i"` mappings, in INPUT (C-INPUTMAP). Default `250` (`MAP_TIMEOUT_MS` in config.rs; vim's is 1000). The getter returns
the current value, the default included.

```js
web.settings.mapTimeout = 400;   // wait up to 400 ms for the rest of a mapping
web.settings.mapTimeout;         // 400
```

- An integer from 1 to 10000; anything else (a string, `1.5`, `0`, `-1`, `20000`, `NaN`, `Infinity`,
  `null`) throws `TypeError` "web.settings.mapTimeout must be an integer from 1 to 10000 (milliseconds)" and
  the setting keeps its value. 0 is refused: a mapping sharing a prefix with a shorter one could then never
  be typed.
- It is also how long the first Esc waits for a second one in INPUT (KEYS.md T1-T4, C-ESCHOLD): Esc Esc within
  it enters NORMAL, a lone Esc reaches the page this late.
- It takes effect on the next wait that starts after the assignment; a wait already running keeps its deadline.
- `:source` puts it back to 250 before it runs the files again. With no `init.js` the default applies.

#### `web.settings.leader`

The key `<Leader>` stands for in `web.map` (C-LEADER, user, 2026-12-04; Neovim's `mapleader`). Default `"\\"` (one
backslash). It is read when `web.map` runs, so set it at the top of `init.js`, before the modules that map; mappings
already made keep the key they got. `<Space>` and `<Leader>` work in `"n"` and `"i"` mappings and are refused in `"p"` ones.
The built-in Space and Shift-Space scroll bindings are gone (use Ctrl-d/Ctrl-u, PageDown/PageUp), so Space is free.

```js
web.settings.leader = "<Space>";
web.map("n", "<Leader>b", ":bookmarkSearch<CR>");
web.map("n", "<Leader><Leader>", openTelescope, { timeout: Infinity });
```

- The value is a string of exactly one key in `web.map` notation (`" "`, `"<Space>"`, `","`, `"\\"`, `"<C-a>"`).
  Anything else (`""`, `"ab"`, `"<Leader>"`, `"<Nope>"`, a number, `null`) throws `TypeError` and the setting keeps its value.
- The getter returns the key in map notation: `"<Space>"` for a space, `"<lt>"` for `<`, else the character.
- `:source` puts it back to `"\\"` before it runs the files again.

#### `web.settings.editor` (2026-12-04, user; C-FIELDEDIT)

The program `:fieldEdit` (INPUT's `<C-e>`, KEYS.md T208-T217) edits a text field with: an argv, run
directly (never through a shell). Each `%s` inside an element becomes the temporary file's path; with no
`%s` anywhere the path is appended as the last element. web has no terminal and does not guess `$EDITOR`,
`$VISUAL` or `$TERMINAL`, nor a GUI editor's wait flag: the editor must not return before it is closed.

```js
web.settings.editor = ["foot", "-e", "nvim", "%s"];   // a terminal editor in its own terminal window
web.settings.editor = ["kitty", "nvim", "%s"];
web.settings.editor = ["code", "--wait", "%s"];      // a GUI editor that waits until the tab is closed
web.settings.editor = ["gvim", "-f", "%s"];
web.settings.editor = null;                          // unset (the default)
```

- `null` (the default) or a non-empty array of non-empty strings. Anything else (a bare string, `[]`,
  `[""]`, an array with a non-string, `undefined`, `false`, a number, an object) throws `TypeError`
  "web.settings.editor must be null or a non-empty array of non-empty strings (...)" and the setting keeps
  its value.
- The getter returns `null` or a fresh copy of the array (changing it changes nothing).
- Unset, `:fieldEdit` fails at once with `web: :fieldEdit: no editor configured (set web.settings.editor
  in init.js, e.g. ["foot", "-e", "nvim", "%s"])`, kept in the bar until the next key.
- A change (or `:source`, which puts it back to `null`) affects the next `:fieldEdit` only; editors already
  running finish as they started.
- The editor gets the field's text in a file of mode 0600 in `$XDG_RUNTIME_DIR/web/edit/` (0700). Your
  editor may still keep its own copies (vim's swap and undo files, shada, an LSP); configure it if that
  matters for what you type in web.

#### `web.settings.incsearch` (2026-12-10, user; C-INCSEARCH)

Live incremental search preview while typing `/` or `:regex` (vim's `incsearch`). Default `false`.

```js
web.settings.incsearch = true;   // highlight & scroll to matches live while typing / or :regex
web.settings.incsearch;          // true
```

- `true` or `false`; anything else throws `TypeError` `"web.settings.incsearch must be true or false"` and
  the setting keeps its value.
- When `true`, typing in `/` or `:regex <delim><pattern>` (immediately after the opening delimiter, and with
  flags once the closing delimiter is typed) highlights matches, scrolls to the first match at or below the
  starting viewport, and shows `[i/N]` (or `Pattern not found` / regex error) on the right side of the bar.
- `Esc`, backspacing to empty, or clicking away restores the starting scroll position and any prior search
  highlights without changing selection or focus. `Enter` commits and autoselects the previewed match.
- `:source` puts it back to `false` before running `init.js` again.

#### `web.settings.filePicker` (2026-12-18, user; C-FILEPREVIEW)

Layout of the built-in file chooser (KEYS.md "File chooser"). Default `"floating"`.

```js
web.settings.filePicker = "floating"; // centered two-pane modal with live previews (default)
web.settings.filePicker = "docked";   // compact bottom strip above the status bar, no preview
```

- `"floating"` or `"docked"`; anything else throws `TypeError` `"web.settings.filePicker must be \"floating\" or \"docked\""` and
  the setting keeps its value.
- In `"floating"` mode, the chooser opens as a centered two-pane modal (directory list on the left, async preview pane on the right showing images, text files, directory listings, opportunistic `$XDG_CACHE_HOME/thumbnails/` lookups for other formats, or metadata). On narrow viewports (`< FILE_PICKER_MIN_PREVIEW_W` logical px) the preview pane auto-hides so filenames stay legible.
- `:source` puts it back to `"floating"` before running `init.js` again.

### `web.buffers.list()` (2026-11-25, user; C-SCRIPT-BUFLIST)

The open buffers, in `:ls` order (by number), as a new array of plain objects:

| field | |
|---|---|
| `number` | the shell's number (`:b N`) |
| `url`, `title`, `description` | strings (`description` is `:bufferDescribe`'s, `""` when none) |
| `current` | the buffer shown |
| `alternate` | the buffer `:bufferAlternate` goes to |
| `loading`, `crashed` | booleans |
| `audible` | boolean: whether the page is currently playing audible sound (2026-12-08, C-AUDIBLE) |
| `unread` | how many notifications came while it was not shown |
| `createdAt` | Unix timestamp (ms, wall-clock) when the buffer was created (2026-12-10) |
| `lastActiveAt` | Unix timestamp (ms, wall-clock) when the buffer was last active: stamped on create, enter and leave; reports the current time while `current` is `true` (2026-12-10) |

It is a function, not a property: it reads the buffers at the moment of the call, and what it returned is
a snapshot that does not change afterwards. The objects are frozen, so a script changes a buffer through
`web.cmd` only. `:ls` is built from the same list, so the two never disagree. Before `ready` (the file's
top level) there are no buffers yet and it returns `[]`; `ready` handlers, commands and mappings see them.

`web.cmd` runs its lines after the current call returns, so a buffer a call opens with `web.cmd("new ...")`
is not in a `list()` made later in that same call; the next call sees it.

```js
import { URL } from "web:url";

// gs: go to the first Slack buffer, or open Slack.
web.map("n", "gs", () => {
  const b = web.buffers.list().find(b => URL.parse(b.url)?.hostname === "app.slack.com");
  web.cmd(b ? "b " + b.number : "new https://app.slack.com");
});

// ga: cycle through buffers currently playing sound.
web.map("n", "ga", () => {
  const audible = web.buffers.list().filter(b => b.audible);
  if (!audible.length) return web.cmd("echo no audible buffer");
  const idx = audible.findIndex(b => b.current);
  web.cmd("b " + audible[(idx + 1) % audible.length].number);
});
```

### Searching: `.search(opts?)` (2026-12-04, user; C-SEARCH-API)

`web.buffers.search(opts?)`, `web.bookmarks.search(opts?)` and `web.history.search(opts?)` share one
contract: each returns an `AsyncIterable` of items, read one at a time with `for await`.

```js
for await (const item of web.history.search({ query: "github", limit: 100 })) {
  // item = { source: "history", score, url, title, visits, lastVisit }
}
```

`opts` is optional; given, it must be a plain object. An unknown key or a bad value throws a `TypeError`
at the call (`web.history.search: unknown option "q" (known: query, limit, searchMode)`).

| option | |
|---|---|
| `query` | string, default `""`. Empty: every item, in the source's own order, `score: 0` |
| `limit` | positive integer, optional: at most this many items |
| `searchMode` | `"fuzzy"` (default), `"literal"` or `"case"` |

- `"fuzzy"`: the pickers' own match (`:historySearch`, `:bookmarkSearch`, `:ls`): every
  whitespace-separated term matches one of the item's fields fuzzily, smartcase (a capital makes case
  matter). `score` is the pickers' score; best first, ties in the source's order.
- `"literal"`: every term is a substring of one of the fields, case ignored.
- `"case"`: the same, case-sensitive.
- In `"literal"` and `"case"` every match has `score: 0` and the items come in the source's order.

Every item is a frozen plain object with `source`, `score`, `title` and `url`, plus:

| source | order (empty query) | matched on | more fields |
|---|---|---|---|
| `web.buffers.search` (`source: "buffers"`) | `:ls` (by number) | title, hostname, description | `number`, `description`, `current`, `alternate`, `loading`, `crashed`, `audible`, `unread`, `createdAt`, `lastActiveAt` (as `web.buffers.list()`) |
| `web.bookmarks.search` (`source: "bookmarks"`) | `:bookmarkSearch` (newest first) | URL without `https://`/`http://`/`www.`, title | none |
| `web.history.search` (`source: "history"`) | `:historySearch` (one item per URL, most visits first, ties newest first) | URL without `https://`/`http://`/`www.`, title | `visits`, `lastVisit` (unix ms) |

The history and bookmark files are read, and the items ranked, on a thread of their own, never on the
shell's main thread; nothing is read until the first `next()`. The buffers are those of `list()` at that
first `next()`. Items arrive in batches of `SEARCH_BATCH` (config.rs, 128), one batch per turn of the
shell's event loop: a `next()` with items still in its batch settles at once, a `next()` that used the
batch up waits for the next one. So even the whole history (up to `HISTORY_MAX_LINES` lines) never holds
the shell up for long, and each turn is far below `SCRIPT_BUDGET_MS`.

Leaving early is cheap: `break` (or `return` from the loop, or `iterator.return()`) stops the search at
once and nothing more is delivered; a `next()` still waiting then gives `{ done: true }`. `:source` drops
every open search the same way, with no error and no unhandled rejection (the `for await` of the old
runtime simply never continues). An iterator that is never iterated reads nothing. Without the shell's
event loop (nothing to deliver on) an iterator ends at once, empty.

```js
// :Go QUERY: the best bookmark or history match.
web.command("Go", async (args) => {
  for (const src of [web.bookmarks, web.history]) {
    for await (const it of src.search({ query: args.join(" "), limit: 1 })) return web.cmd("go " + it.url);
  }
  web.cmd("echo no match");
});
```

`web.buffers.list()` is unchanged.

### Searching page text: `web.buffers.searchContents(opts)` (2026-12-04, user; C-BUFSEARCH)

Searches the visible text of every open buffer's page, live, and streams back the matching snippets:
a Telescope-style picker can match open buffers by what their pages say. Same iterator, `break` and
`:source` behaviour as `.search()` above.

```js
for await (const hit of web.buffers.searchContents({ query: "deploy", maxPerBuffer: 1 })) {
  // hit = { source: "buffer-contents", number, title, url, snippet, matchCount, score }
}
```

`opts` is a plain object; an unknown key or a bad value throws a `TypeError` at the call
(`web.buffers.searchContents: unknown option "q" (known: query, searchMode, maxPerBuffer, limit)`).

| option | |
|---|---|
| `query` | string, **required**. Shorter than 2 characters (`CONTENTS_MIN_QUERY`, spaces around it not counted): nothing, at once, nothing asked |
| `searchMode` | `"literal"` (default), `"case"` or `"fuzzy"` |
| `maxPerBuffer` | positive integer, default 1: at most this many snippets per buffer (1 keeps a unified `<Leader><Leader>` list clean; 5-20 make a `live_grep`-style picker). The engine host caps it at 100 |
| `limit` | positive integer, optional: at most this many items in all; the search ends there |

- Matching is per **line** of the page's text (`innerText`: a block element is a line): `"literal"`:
  every whitespace-separated term is a substring of the line, case ignored; `"case"`: the same,
  case-sensitive; `"fuzzy"`: every term matches the line fuzzily (the pickers' match, smartcase; long lines
  in blocks of 512 characters), never across the whole page.
- Item: a frozen plain object. `number`, `title`, `url`: the buffer as at the first `next()`. `snippet`: up
  to 120 characters (`CONTENTS_SNIPPET_LEN`) of the matching line around the match, whitespace collapsed,
  `…` where cut. `matchCount`: how many lines of that page matched (also beyond `maxPerBuffer`). `score`: 0
  in `"literal"`/`"case"`, the fuzzy score in `"fuzzy"`. A buffer's snippets come in its page's order
  (`"fuzzy"`: best first).
- **Streaming:** the buffers answer one by one, each as soon as its page is searched (the hidden ones
  too); items come in that order, not ranked across buffers. A page that has not answered 500 ms
  (`CONTENTS_TIMEOUT_MS`) after the search started is left out, so one hung or throttled page never stalls
  the loop. Crashed and `about:blank` pages give nothing. A buffer whose page has not been created yet,
  and a buffer opened after the first `next()`, are not searched.
- **What is searched:** each page's main frame, its visible text only (no `<script>`/`<style>`, no
  iframes, no closed shadow DOM), at most 512 KiB of it. The engine host searches inside the page's
  renderer; only the matching snippets reach the shell, never a page's text. Neither the query nor a
  snippet goes to web's log (PROTOCOL.md "Searching page text").

```js
// :Grep WORDS: every buffer that mentions them, with where.
web.command("Grep", async (args) => {
  const lines = [];
  for await (const h of web.buffers.searchContents({ query: args.join(" "), maxPerBuffer: 3 })) {
    lines.push(`[${h.number}] ${h.title}: ${h.snippet}`);
  }
  web.cmd("echo " + (lines.join(" | ") || "no match"));
});
```

### Text buffers and floating windows (2026-12-04, user; C-FLOATWIN)

Neovim's model (`nvim_create_buf` + `nvim_open_win`): a **text buffer** holds lines (and optionally a one-line
prompt editor); a **floating window** shows a buffer in a rectangle over the page. Several windows may be open
at once, and several may show one buffer. This is what a Telescope-style finder (a prompt window over a
results window), a which-key popup or any other small UI is built from. The built-in pickers and `:help` run on
it too (C-PICK-MIGRATE, 2026-12-04): a picker's list is a window docked right above the status bar, on top of
every script window and never focused (its keys are PICK's); `:help` is the help page in an interactive
page window over the whole page area, in an unlisted buffer (`:q` closes it, Esc does not; KEYS.md T250-T256).
Their buffers and windows are the shell's: a script cannot show their buffers (`TypeError`, as a closed one),
they are not in `web.buffers.list()`, `:source` leaves them, and they do not count toward the limits below
(they do take window ids, so a script's ids may skip numbers). A window can also show a page buffer: the live
page, or with `interactive: false` a scaled picture of it (below, "Page buffers in a floating window").

```js
// :Find: a prompt under a list; typing filters, Ctrl-n/Ctrl-p move, Enter shows the buffer.
web.command("Find", () => {
  const all = web.buffers.list();
  let shown = all, sel = 0;
  const list = web.buffers.create();
  const draw = () => { list.setLines(shown.map(b => b.number + " " + b.title)); list.setSelected(sel); };
  const prompt = web.buffers.create({
    editable: true, prompt: "> ",
    onChange: (text) => { shown = all.filter(b => b.title.includes(text)); sel = 0; draw(); },
    onKey: (key) => {
      if (key === "<C-n>" || key === "<Down>") { sel = Math.min(sel + 1, shown.length - 1); draw(); return true; }
      if (key === "<C-p>" || key === "<Up>") { sel = Math.max(sel - 1, 0); draw(); return true; }
      if (key === "<CR>") { if (shown[sel]) web.cmd("b " + shown[sel].number); pw.close(); return true; }
      return false;
    },
  });
  draw();
  const lw = web.win.open(list, { x: 0.2, y: 0.2, width: 0.6, height: 0.5, enter: false, title: "buffers" });
  const pw = web.win.open(prompt, { x: 0.2, y: 0.7, width: 0.6, height: 0.06,
    onClose: () => { lw.close(); list.close(); prompt.close(); } });
});
```

#### `web.buffers.create(opts?)`

A new scratch text buffer. It is not a page buffer: it is never in `:ls` or `web.buffers.list()`, and has no
page buffer number. `opts` (all optional):

| option | |
|---|---|
| `editable` | `true`: the buffer has a prompt editor, drawn as the window's first row (under the title). It edits as the `:` line does: Left/Right, Home/End, Backspace, Ctrl-w, Ctrl-u, the paste chords (Ctrl-v, Ctrl-Shift-v, Shift-Insert), key repeat. Default `false` |
| `prompt` | a string drawn before the editable text (`"> "`). Default `""` |
| `onChange(text)` | called after a key changed the editable text (not after `setText`) |
| `onKey(key)` | called for every key pressed while a window showing this buffer has the keyboard, with the key in Vim's notation (below). Return `true` to take the key: nothing else happens with it |

The handle it returns (frozen):

| member | |
|---|---|
| `id` | the buffer's number among text buffers (not a page buffer's number) |
| `setLines(lines)`, `appendLines(lines)`, `clear()` | replace, extend or empty the lines. A line is a string, or an array of spans `{ text, fg?, bg? }` drawn left to right; a colour is `[r, g, b]` (0-255) or `"#rrggbb"`. Control characters (a newline too) are drawn as spaces: a line is one row. At most `FLOAT_MAX_LINES` (config.rs, 100 000) lines (`RangeError`) |
| `setSelected(index \| null)` | highlights line `index` (from 0); `null`: none. A window keeps the selected line visible, scrolling as little as it can |
| `setScroll(top \| null)` | pins the first line shown to `top`; `null` gives the scrolling back to the selection |
| `setEditable(bool)`, `getText()`, `setText(text)` | turn the prompt editor on or off (a Telescope-like insert/normal switch), read its text, replace it (the cursor goes to the end; `onChange` is not called) |
| `close()` | removes the buffer and closes every window showing it (their `onClose` runs). A second `close()` does nothing; any other method of a closed buffer throws `TypeError` |

#### `web.win.open(buf, opts?)`

Opens a floating window showing `buf`: a text buffer (a handle from `web.buffers.create`) or a page buffer's
number (`number` in `web.buffers.list()`; "Page buffers in a floating window" below). Anything else, a closed
buffer or a number no page buffer has throws `TypeError`. It is drawn over the page area, above the page and its dialogs,
below the picker and the status bar, in the status bar's font at the shell window's scale. `opts` (all
optional):

| option | |
|---|---|
| `x`, `y`, `width`, `height` | the rectangle, as ratios (0 to 1) of the page area: it follows a resize, fullscreen and a scale change. Default `0.1, 0.1, 0.8, 0.8`. A part past the page's right or bottom edge is cut |
| `title` | drawn on the window's first row. Default none |
| `border` | a 1 px border (the focused window's is blue). Default `true` |
| `zIndex` | stacking among floating windows, higher on top; equal ones stack in the order opened. Default 0 |
| `focusable` | whether it can have the keyboard. Default `true` |
| `enter` | give it the keyboard now. Default: `focusable`. `enter: true` on a window that is not focusable is a `TypeError` |
| `onClose()` | called once when it closes: Esc, `:q`, `win.close()`, its buffer's `close()`, a click outside. A window closed from inside a call runs its `onClose` after that call returned. An interactive page window closes only by `:q`, `win.close()`, its buffer going, or `:b` to the buffer on screen |
| `onOutsideClick()` | called for a click on the page outside every floating window while this one has the keyboard. Without it such a click closes the window (an interactive page window only loses the keyboard). The click reaches the page either way |
| `interactive` | for a page buffer (C-PICK-MIGRATE): `true` (default) shows the live page, which takes the keys; `false` shows C-FLOATPAGE's read-only picture (below). Set when opening only (`update` ignores it) |
| `preview` | how a page buffer is drawn with `interactive: false`: `{ fit, scale }` (below). Default `{ fit: "crop", scale: 0.5 }` |

The handle (frozen): `id`, `setBuffer(buf)` (show another buffer, text or page, as `web.win.open` takes it),
`update(opts)` (any of `x`, `y`, `width`, `height`, `title`, `border`, `zIndex`, `focusable`, `preview`;
the rest stays, and in `preview` only `fit` or `scale` if only one is given), `focus()` (`TypeError` when it
is not focusable), `blur()` (the keyboard goes to the window focused before it, or to the page), `close()`
(nothing the second time). `setBuffer`, `update` and `focus` on a closed window throw `TypeError`.
At most `FLOAT_MAX_WINDOWS` (64) windows and `FLOAT_MAX_BUFFERS` (256) buffers of the scripts exist at once (`RangeError`).

#### Page buffers in a floating window (2026-12-04, user; C-FLOATPAGE, C-PICK-MIGRATE)

`web.win.open(n)` / `win.setBuffer(n)` with a page buffer's number shows that page. By default
(`interactive: true`, the user's review of #818, DECISIONS.md "Interactive page windows") it is the **live
page**, laid out to the window's interior (inside the border and title), and it is a page like any other
(KEYS.md T250-T256):

- While the window has the keyboard its buffer is the current one: the bar shows its URL and NORMAL or INPUT
  (not `FLOAT`), and keys, clicks, the wheel, `/`, `yy`, `i`, links and every page command are its page's.
  **Esc keeps its usual job**; `:q` closes the window. The page under the windows keeps drawing.
- The keyboard leaving it (`:q`, a click on the page outside it, `blur()`, another window focused) makes the
  buffer on screen current again, unchanged. A click inside the window gives it the keyboard back.
- `:b N` / `:bn` / `:bp` with it focused show N in the window (as a Neovim window); N being the buffer on screen,
  the window closes. Its buffer killed: it closes.
- It cannot show the buffer on screen (one page in one place): `web.win.open`/`setBuffer` throw `TypeError`;
  use `interactive: false` for that.

```js
// :Side: buffer N live in the right half; :q closes it.
web.command("Side", (a) => web.win.open(Number(a[0]), { x: 0.5, y: 0, width: 0.5, height: 1 }));
```

With **`interactive: false`** it shows a **picture** of that page: the compositor draws the page's last frame
again, scaled and cut to the window (no reflow, no second copy of the page, nothing read back). A
Telescope-style finder can show the hovered buffer beside its list and switch the same window to a text buffer
when a bookmark or history entry is hovered:

```js
const pv = web.win.open(web.buffers.list()[0].number,
  { x: 0.5, y: 0.1, width: 0.45, height: 0.8, focusable: false, enter: false, interactive: false,
    preview: { fit: "contain" } });
// on hover: pv.setBuffer(item.number) for an open buffer, pv.setBuffer(textBuf) for anything else
```

What follows is about pictures (`interactive: false`):

- **Read-only.** No key or click reaches the page shown (KEYS.md T218): a focused window showing a page has
  no `onKey` and no editor (Esc closes it, `:` opens the line, the rest is dropped). It does not scroll:
  the picture is the page's viewport as it is.
- **The current buffer** can be shown too: the page is drawn full size behind and scaled in the window.
- **`preview`** (`web.win.open` and `update` options): `fit` `"crop"` (default): the page at `scale` times
  its size on screen (default `0.5`, `config.rs` `PREVIEW_SCALE`), from the window's top-left corner, what
  does not fit cut; `"contain"`: the whole page as large as fits, centred (aspect ratio kept; `scale` is not
  used). `scale` is a number above 0 and at most 4 (`PREVIEW_MAX_SCALE`). Anything else (another `fit`, a
  `scale` of 0, a `preview` that is not an object) throws `TypeError`. A text buffer's window keeps its
  `preview` for when it shows a page.
- **No picture.** A page that has not drawn yet, is loading its first page, has crashed, or (with another
  engine host) was discarded in the background shows a placeholder the shell draws: its number and title,
  its URL and why (`[loading]`, `[crashed (:refresh reloads it)]`, `[no picture yet]`). A page buffer killed
  while shown: the window stays and says `[buffer N is closed]`; showing that number again throws.
- **Background pages.** The engine host stops drawing a page that is not shown; while a window shows one,
  the shell asks the host to keep it drawing (PROTOCOL.md `set-visible`), and lets it rest again when no
  window shows it. A background page shown in a window therefore runs as a shown page does (animations,
  timers at full rate) for as long as it is shown.

#### The keyboard (KEYS.md "Floating windows", T200-T207)

The focused window takes **every** key; the page gets none, and no NORMAL binding or `web.map` mapping runs
(`j`, `k`, `i`, `/`, ... never scroll or reach the page). The status bar's mode reads `FLOAT`. A window that
takes the keyboard while INPUT is on leaves INPUT. For each key press:

1. the buffer's `onKey(key)`, if any; `true` back: done. An error in it shows in the bar as any script error,
   and the key goes on as if it returned `false`;
2. Esc closes the window (so a script can never trap the keyboard);
3. a buffer that is not editable: `:` opens the `:` line for this window (`:q` there closes it; Esc on the
   line comes back to the window);
4. an editable buffer: the prompt editor's keys, then `onChange(text)`;
5. anything else is dropped.

Closing the focused window gives the keyboard to the window focused before it, else back to the page
(NORMAL). `:q` / `:quit` (typed or `web.cmd("q")`) close the focused window; with none, they work as before.

Keys in Vim's notation: a character is itself (`j`, `J`, `:`), `<lt>` is `<`, and `<Space>`, `<CR>`,
`<Esc>`, `<Tab>`, `<S-Tab>`, `<BS>`, `<Del>`, `<Up>`, `<Down>`, `<Left>`, `<Right>`, `<Home>`, `<End>`,
`<PageUp>`, `<PageDown>`, `<Insert>`, `<F1>`..`<F12>`; with Ctrl or Alt `<C-n>`, `<A-x>`, `<C-Down>` (a
letter under Ctrl is lower case; Shift is named only on keys that type nothing, `<S-Up>`). A modifier's own
press and keys with Super are not passed.

#### The mouse, `:source`

A click inside a floating window never reaches the page; a focusable window clicked gets the keyboard. A
click outside every window, with one focused, runs that window's `onOutsideClick` (or closes it) and then
reaches the page. The wheel and pointer motion still go to the page under the pointer.

`:source` closes every window and buffer the scripts made, without calling `onClose` (the runtime that would
run it is the one being replaced), and the keyboard goes back to the page.

### Badge overlay: `web.overlay` (2026-12-15, user; C-HINTS)

A single lightweight transparent compositor layer for drawing compact hint badges over the page area
(above the page, below floating windows, the picker, and the status bar). Coordinates are `0..1` ratios
of the page area, matching `web.win.open` so badges track resizes and HiDPI scales automatically.

- **`web.overlay.set(badges)`**: replaces all badges (at most `OVERLAY_MAX_BADGES`, 512; `RangeError`
  above it). Each entry is `{ x, y, text, matched?, fg?, bg?, matchFg?, border? }`:
  - `x`, `y`: numbers in `0..1` (ratios of the page area; badges are clamped inside the page edge).
  - `text`: single-line string (control characters become spaces).
  - `matched`: optional non-negative integer — how many leading characters are drawn in `matchFg`
    (to dim an already-typed hint prefix).
  - `fg`, `bg`, `matchFg`, `border`: optional colours (`[r, g, b]` or `"#rrggbb"`).
- **`web.overlay.clear()`**: removes all badges (also cleared automatically on `:source`).

### Page targets and actions: `web.page` (2026-12-15, user; C-HINTS)

Primitives for building hint, selection, and copy plugins (see `plugins/hints.js`, `plugins/prelude.js`)
on the current page buffer:

- **`web.page.queryTargets(selector, opts?)`**: returns a `Promise` that settles with a frozen
  `{ viewport: { width, height }, targets: [{ x, y, width, height, cx, cy, tag }], error }`
  (`error` is `null` on success, or a string on timeout / invalid selector / no page).
  - `selector`: **required** non-empty CSS selector string (matched across the main document,
    open shadow roots, and same-origin iframes; broken `<img>` elements are skipped automatically).
  - `opts` (optional): `{ minSize? }`, where `minSize` is an integer (`0..10000`, minimum visible
    width/height in CSS px; default `1`).
- **`web.page.contextMenu(opts?)`**: opens the shell's `:contextMenu` picker on the current page.
  `opts` (optional): `{ x?, y?, filter? }`. When both integer `x` and `y` (CSS viewport px) are given,
  triggers Chromium's context menu directly at `(x, y)` (skipping DOM selection lookup); `filter`
  prefills the picker filter (e.g. `"copy image"`).
- **`web.page.click(x, y, opts?)`**: sends a synthetic left click (or middle click with `{ middle: true }`)
  at CSS viewport `(x, y)` on the current page.
- **`web.page.selectAll()`**: invokes the engine's native select-all editing command on the current
  page's focused frame (else its main frame). Queued in FIFO order with other `web.page.*` calls so
  `web.page.selectAll(); await web.page.copy();` is race-free.
- **`web.page.copy()`**: invokes the engine's native copy editing command on the current page's
  focused frame (else its main frame), preserving all MIME types (rich `text/html`, `text/plain`,
  custom app formats) through the Wayland clipboard bridge. Returns a `Promise` that settles with
  a frozen `{ ok, error }` (`ok: true, error: null` once the page writes to the clipboard; `ok: false`
  with `"nothing selected"`, `"no page"`, `"superseded"`, or `"cancelled"` otherwise).
- **`web.page.clearSelection()`**: best-effort clears the DOM selection (`getSelection().removeAllRanges()`)
  in the current page's focused frame (else its main frame). Safe to call right after
  `await web.page.copy()` since `copy()` settles after the clipboard write lands.

### `web:url` (2026-11-26, user; C-SCRIPT-URL)

```js
import { URL } from "web:url";
```

A `URL` class that behaves like the browser's, read-only for now. It is an import, not a global (user:
"it has to be global? can't we make it importable?"), and the only export (`import URL from "web:url"`
is a module error). It is backed by the `url` crate, the WHATWG parser the shell itself uses, so a
script and the shell parse a URL the same way.

`new URL(input, base?)`: `input` and `base` are converted with `String(...)`, so a `URL` works as either.
With `base`, `input` is parsed against it (`new URL("../x?y", "https://a.test/b/c/d")` is
`https://a.test/b/x?y`). Bad input or a bad base throws a `TypeError` with the message
`Invalid URL: <input>`; calling `URL(...)` without `new` throws a `TypeError`. An uncaught one shows at the
script's own line (`init.js:3: Invalid URL: x`).

| property | value |
|---|---|
| `href` | the whole URL, serialized |
| `protocol` | the scheme and `:` (`https:`) |
| `username`, `password` | `""` when none |
| `hostname` | the host (IDN as punycode, `xn--...`; IPv6 in brackets), `""` when none |
| `port` | `""` when none or the scheme's default (`https://a.test:443/` gives `""`) |
| `host` | `hostname`, plus `:port` when `port` is not empty |
| `origin` | `https://a.test:8080`; `"null"` for an opaque origin (`about:blank`, `data:`, `file:`) |
| `pathname` | the path |
| `search` | `?` and the query; `""` when the query is empty (`https://a.test/?` too) |
| `hash` | `#` and the fragment; `""` when empty |

- `toString()` and `toJSON()` give `href`, so `String(u)`, `` `${u}` `` and `JSON.stringify({ u })` do.
- `URL.canParse(input, base?)`: a boolean, never throws. `URL.parse(input, base?)`: a `URL` or `null`.
- **Read-only for now**: the properties are getters with no setters, so `u.hostname = "x"` throws a
  `TypeError` (modules are strict). No `searchParams`/`URLSearchParams`. `URL` and `URL.prototype` are
  frozen, so one module cannot change `URL` for the others.
- The URL is parsed once, when made; reading a property does not parse again.

### Commands for scripts: `:echo` and `:source`

Not on `web`: they are `:` commands (user, 2026-11-24), so a script reaches them through `web.cmd`.

`:echo TEXT` shows TEXT in the status bar (the rest of the line, verbatim) and writes
`[web] echo: TEXT` to the log. There is no `console` object; this is how a script shows a value
while the user is testing an `init.js`:

```js
web.command("Where", () => web.cmd("echo profile " + "work" + ", " + 2 + " buffers"));
web.on("ready", () => web.cmd("echo init.js ran"));
```

`:source` runs the script again, as at start but clean (user, 2026-11-24): every user command,
mapping and `ready` handler is dropped with the old QuickJS runtime, a new one runs the profile's
`init.js` again (the profile is the one the shell started with; C-SCRIPT-MODULES: that file only, and
every module it imports is read again) and the bar says `sourced 1 file(s)` (`sourced 0 file(s)` when
the profile has no `init.js`). `ready` handlers are registered again but not fired, so the start
buffers are not opened a second time; `web.cmd` lines at the top level of a file, which at start wait
for `ready`, run at once (the host is connected). Errors show as at start and what ran before the
error stays. `:source` is a command for the user: `web.cmd("source")` (a user command, a mapping
function, `ready`) is an error, because a reload from inside a call would drop the code that is
running; `web.map("n", "gs", ":source<CR>")` works, as the line is the user's. `:source FILE` does not
exist yet.

### `web.on("ready", fn)`

Calls `fn` once per start of the shell, when the engine host is connected and the first
buffer exists. This is where default buffers are opened (`web.cmd("go https://...")`,
`web.cmd("new https://...")`). When `web <url>` starts a fresh instance and `ready`
navigates or closes the first buffer (e.g. via `go`), the incoming URL is opened
afterwards as `:new <url>` instead of being overridden; otherwise it loads in the first
buffer. What the event passes to `fn` is decided as it gets used (user, 2026-11-24); today
it passes nothing. A URL later handed over by `web URL` (C-SINGLE) does not fire it again.

## Errors and limits

- A script that fails (syntax error, uncaught exception) stops at that point; what it set
  up before the error stays. web starts anyway. The status bar shows
  `init.js:LINE: message` (every profile's `init.js` is called `init.js` there); the full
  error goes to the log.
- An error inside an imported module shows that module's real path and line
  (`/home/u/.config/web/lib/common.js:3: message`). An import that fails (no such file, a refused
  specifier, a syntax error in the module) is the init file's error with the module's path in the
  message (`init.js: import "./x.js": no such file: /home/u/.config/web/profiles/work/x.js`); nothing
  of `init.js` runs then, as with a syntax error in it.
- An error in a mapped function, a user command or the `ready` handler shows in the
  status bar the same way.
- **Sticky messages** (C-SCRIPT-ERRBAR): a script's error, and the text of an `:echo`, stay in the bar
  until the user's next key. Loading a page clears the bar's message as always, except these (without
  this an `init.js` error at start was gone as soon as the first page loaded). After the next key such a
  message is an ordinary one again.
- Every call into the script (the file itself, a mapping, a command, `ready`) has a time
  budget, `SCRIPT_BUDGET_MS` (config.rs); QuickJS's interrupt handler ends a call that
  overruns it with an error, so a stray loop cannot freeze the shell.
- The script heap is limited to `SCRIPT_MEMORY_MAX` (config.rs, 64 MiB). A script that allocates past it
  gets QuickJS's `out of memory` error, shown like any other (`init.js:LINE: out of memory`); web keeps
  running, the garbage is collected, and later calls (commands, mappings, `ready`) work as before. A script
  can catch the error itself with `try`/`catch`.
- A promise that is rejected and has no handler by the time the call (and its promise jobs) finished is
  reported once, in the bar and the log: `init.js:LINE: unhandled rejection: message`. This covers `async`
  functions in commands, mappings and `ready`, and rejected promises in the file itself. A rejection that
  gets a `.catch` or `try`/`await` in time is not reported.
- `web.cmd` calls nested through user commands have a depth limit (an error, not a hang).
