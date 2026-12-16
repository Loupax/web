# web-shell (`web`)

The browser's shell (TODO.txt C2, C3; Architecture C in `../DECISIONS.md`): a small
Wayland compositor built on smithay, shown as **one window** on the user's desktop
through winit (a Wayland window on a Wayland desktop, an X11 window on an X11 one). It
starts the engine host (`web-host-cef`, the only one for now) with `WAYLAND_DISPLAY` set
to its own socket, so the page is a Wayland client of the shell on either desktop, and
drives it over the control socket it listens on (`../PROTOCOL.md`).

The binary is called `web`, the name the user types (`web --forget-site`, STASH.md,
already assumes it). The crate is its own workspace root, like host-cef; unlike
host-cef it is in CI (it needs only libxkbcommon to link).

## What C2 does

- **The page** is the host's toplevel, paired with its `tab-created` event (either can
  come first; `src/pairing.rs`). One page only (DECISIONS.md "No tabs yet"): the first
  parentless toplevel is the page; any other toplevel is shown centred over it as a
  dialog. The page is configured to the shell window minus the 24 px status bar at the
  bottom (KEYS.md "Status bar"), maximized and tiled (`src/layout.rs`). The window
  title is the page title.
- **Input**: a key goes to the focused window (the page, a dialog, or a popup that
  grabbed) when the key model lets it (C3, below); every pointer event goes to the
  surface under it (`src/input.rs`). When the shell window loses the desktop's
  focus, the page loses keyboard focus and its activated state.
- **Popups** (xdg_popup: `<select>` menus, context menus, tooltips) are placed by their
  positioner, constrained to the whole shell window (a menu may cover the bar).
  Chromium does not ask for popup grabs; it closes its menus itself (Esc, a click
  outside). Grabs are honoured if a client asks.
- **JS dialogs and permission bubbles** are drawn by CEF inside the page window (no
  surface of their own), so they need nothing from the shell.
- **Cursors**: named shapes (cursor-shape-v1, which Chromium uses) are passed to the
  desktop through winit; an image cursor (CSS `cursor: url(...)`) arrives as a surface
  and the shell draws it, hiding the desktop's cursor over the page.
- **Fullscreen**: when the page asks (`requestFullscreen`), the shell window goes
  fullscreen on the desktop and the page gets all of it (no bar). Leaving fullscreen
  from the page (Esc) or from the desktop's window manager both end it.
- **Lifetime** (C-CLOSE-POLITE): the window's X button, `:q`/`:quit` and SIGINT (Ctrl-C)
  close politely: the shell sends `close-all`, so each page may confirm with its
  `beforeunload` dialog; a page whose user chooses "Stay" stays open (with its buffer) and
  web keeps running, the others close. SIGTERM closes without waiting: the shell forwards
  it as SIGTERM to the host, which closes every page without asking and ends within about
  2 s at most. In every case the shell exits only when the host has, with the host's
  exit status; it never kills the host on a timer. If the host exits on its
  own, the shell exits too.

## What C3 adds (KEYS.md)

- **The key model** (`src/keys.rs`, pure, no Wayland): INPUT / NORMAL / COMMAND, Esc Esc,
  the NORMAL bindings and the `gg` sequence, the `:` line with its ghost completion
  (`src/completion.rs`), the commands `:go`, `:refresh [hard]`, `:historyBack`,
  `:historyFront`, `:help`, `:let`, `:yank` / `y` (C-YANK), `:q`. The compositor's keyboard filter asks it about
  every key event (modifiers included) and forwards only what it allows; a release goes
  to the page exactly when its press did. Starts in NORMAL.
- **Settings** in `src/config.rs` (dwm `config.h`: edit and rebuild): `BINDINGS`,
  `KEY_SEQUENCES`, `SCROLL_INPUTS` (what each scroll binding sends the page: a key held
  while the binding is held, or wheel steps), `START_MODE`,
  `CLICK_FOCUS_MS`, the bar's sizes and colours, `COMPLETERS`, history.
- **Scrolling** is real input: `j` presses Down in the page window until `j` is released
  (the engine repeats it), `G` End, `gg` Home, Ctrl-d PageDown, ...
- **INPUT by click** (T29): the host's `editable-focused true`, or a new popup (a select's
  menu), within `CLICK_FOCUS_MS` of a mouse press; later it was the page's own focus()
  (T32) and the mode stays.
- **The status bar** (`src/statusbar.rs`): mode, URL (from `url`), last message (load
  errors from `load-error`, crashes, command answers) or the `:` line with caret and
  ghost; cosmic-text + tiny-skia into a memory buffer drawn in the bar strip. Every
  change is logged as `bar: ...`.
- **History** (`src/history.rs`, STASH.md): `DIR/history`, one line per visit, decided
  from the host's `url`/`title`/`load` events; `:go` completes from it (ranked).
- **`:help`**: `src/help.html`, built in, written next to the control socket at start
  and loaded by the host as a `file://` URL in its own unlisted page, shown in a window over the page
  area (C-PICK-MIGRATE); `:q` closes it.
- **Search** (C5, `src/keys.rs` `SearchState`, KEYS.md Search): `/` opens the `/` line (the
  `:` line's editor, no ghost), Enter sends `find` (smartcase -> `match_case`), `n`/`N` step
  it, `find-result` gives `[i/N]` and the wrap messages (derived from the indices),
  `Pattern not found: <q>`, `No previous search`; Esc in NORMAL sends `find-clear` (the
  query stays); a cross-document load start forgets the session (T31). Tests
  `src/tests/search_tests.rs`, live check `test/c5_live.py`.
- **The clipboard** (C6, `src/clipboard.rs` the desktop's side, `src/selection.rs` the page's):
  the shell bridges the page's wl_data_device / zwp_primary_selection (on its own seat) and
  the desktop's clipboard and primary selection.
  - **Wayland: every type** (C-CLIPTYPES, DECISIONS.md 2026-11-26, `src/desktop_selection.rs`):
    the shell window's own wl_data_device and zwp_primary_selection_device_v1 on winit's
    connection (a `web-selection` thread). Each desktop `selection` becomes the page's selection
    with the desktop's types; a page read passes the page's fd to the desktop's offer. A copy in
    the page becomes the shell's source on the desktop with the page's types (while the window
    has the desktop's keyboard focus); a desktop read passes that client's fd to the page. The
    shell never reads the data. Its sources also offer a per-instance marker
    (`application/x-web-shell-own-<pid>-<token>`), so a shell's own selection coming back is not
    carried to the page again while selections from another `web` instance are carried across
    normally (markers are never shown to the page).
  - **X11** (and Wayland without wl_data_device_manager): **text only**. A copy in the page is
    read (a text type) and written to the desktop (x11-clipboard); the desktop's text is offered
    to the page (a compositor selection served from memory) when the window gains focus, before
    a paste key reaches the page and before a middle click, only when it changed since it was
    last carried across.
  - `:let @+ = @%`, `:yank` / `y` (C-YANK), `@+` as a source, and paste (Ctrl-v, Ctrl-Shift-v, Shift-Insert) into
    the `:` and `/` lines read and write the desktop's clipboard as text through copypasta
    (smithay-clipboard on Wayland, x11-clipboard on X11; a worker thread, every wait bounded to
    1 s). While the desktop's clipboard is the page's own (Wayland), they read the page's copied
    text from memory instead of asking the desktop (which would ask the waiting shell).
  Tests `src/tests/c6_tests.rs`, `src/tests/c_cliptypes_tests.rs`, live check `test/c6_live.py`
  (Wayland, with an image, text/html and the primary selection; and `--x11`, text only).
- **Enter in NORMAL** (C-ENTER, KEYS.md T18-T20): goes to the page; with a find open the shell
  sends `find-clear` first (Chromium then focuses the match's link) and the Enter 50 ms later
  (`Effect::Pause`, `input.rs`). **`:set caret|nocaret|caret?`** (C-CARETCMD): the host's
  `caret` command, Chromium's caret browsing, off at start. Tests `src/tests/c_enter_tests.rs`,
  live check `test/c_enter_live.py`.
- **The picker** (C-PICK, `src/picker.rs`, KEYS.md "Picker", T58-T68): `:historySearch [filter]`
  opens a list over the page right above the bar (the page is not resized), mode PICK: the bar
  shows `>` and the filter, typing filters fuzzily (fzf-style, best first, ties in the source's
  order), Ctrl-n/Down and Ctrl-p/Up move, Enter runs the row (history: `open <url>`), Esc or a
  click closes. Drawn by the floating windows (C-PICK-MIGRATE, `Keys::pick_float_sync`): a
  shell-owned text buffer in a window docked above the bar, painted in the picker's look
  (`float::Look::Picker`). `:help` is the help page in an interactive page window over the page area, in an unlisted buffer (`Keys::help_open`, `State::sync_float_pages`, KEYS.md "Help and interactive page windows"). Other lists (bookmarks, buffers, popups) add a source: rows + a
  `PickAction`. Tests `src/tests/c_pick_tests.rs`, live check `test/c_pick_live.py`.
- **Popups** (C-POPUPS, `src/popups.rs`, KEYS.md "Popups", T93-T98): a `tab-created` with
  `opener` (a page's popup, or a blocked one opened) becomes a new buffer, shown at once
  (`Keys::popup_created`); `popup-blocked` joins its buffer's `blocked` list (cleared at the
  page's next cross-document `load start`) and, for the current buffer, the bar says `popup
  blocked: <url>`; `:popupOpen` / `:popupSearch` (picker, `PickAction::Popup`) send `popup-open`.
  A popup's `window.close()` is a page the host closed: `Keys::tab_gone`. Tests
  `src/tests/c_popups_tests.rs`, live check `test/c_popups_live.py` (real clicks).
- **Notifications** (C-BELL, `src/notify.rs`, KEYS.md "Notifications", T106-T110): the host's
  `notify` event (any buffer) rings the visual bell (`Bell`: the bar in `BELL_BG`/`BELL_FG` for
  `BELL_FLASH_MS`, a calloop timer ends it, at most one flash per `BELL_MIN_INTERVAL_MS`) and, for
  a buffer not shown, joins its `unread` list, cleared by `Keys::switch_to`; the bar shows `[N!]`,
  `:ls` marks `!`. `NOTIFY_SITES` goes to the host as `--notify-sites`. Tests
  `src/tests/c_bell_tests.rs`, live check `test/c_bell_live.py` (on a private D-Bus with a fake
  notification server).
- **User scripts** (C-SCRIPT, `src/script.rs`, SCRIPTING.md, KEYS.md "User commands", T115-T117):
  QuickJS (rquickjs, no std/os modules) runs the profile's `$XDG_CONFIG_HOME/web/profiles/NAME/init.js`
  (`default` without `--profile`) at start, that file only, as an ES module (`Keys::load_scripts`,
  `Scripts::eval_module`). C-SCRIPT-MODULES: rquickjs's `loader` feature with our own resolver/loader
  (`ModuleDirs`, `WebModules`, `read_script`): `./`/`../` from the importing file, bare names from the
  profile's folder, confined to `$XDG_CONFIG_HOME/web/` on the real path, regular `.js` files up to
  `SCRIPT_MODULE_MAX`; tests `src/tests/c_script_modules_tests.rs`. `web.cmd` only queues its line
  and `Keys` runs the lines after each call into JS returns (DECISIONS.md "web.cmd queues"), so no
  borrow is held across a call; `web.command` names reach `dispatch_command` and the completion;
  `ready` fires at the first `tab-created`. `SCRIPT_BUDGET_MS` via the interrupt handler,
  `SCRIPT_DEPTH_MAX`. Tests `src/tests/c_script_tests.rs`, live check `test/c_script_live.py`
  (a temporary XDG_CONFIG_HOME, private D-Bus).
- **Key mappings** (C-SCRIPT-MAP, KEYS.md "Key mappings", T118-T124): `web.map` checks its
  arguments at map time (`parse_map_keys`, `parse_map_rhs` in keys.rs) and stores the mapping in the
  script registry. `Keys::normal_key_mapped` sits in front of `normal_key` and is skipped while no
  mapping exists; otherwise vim's matcher (`resolve_mapping`): wait while the keys start a longer
  mapping (`MAP_TIMEOUT_MS`, a calloop timer `State::arm_map_timer`), else run the longest mapping
  matched, else replay the first key into `normal_key` (KEY_SEQUENCES untouched). Tests
  `src/tests/c_script_map_tests.rs` (incl. key streams compared with and without mappings), live
  check `test/c_script_map_live.py`.
- **Buffers** (C4, `src/buffers.rs`, KEYS.md "Buffers", T77-T92): every buffer is a page of the
  host (PROTOCOL.md "Several pages"); `Keys::buffers` holds them, `Keys` keeps the current one's
  URL, title, search and popup return and swaps them on a switch. The compositor keeps every page
  window (`State::pages`, paired FIFO by `pairing.rs`), sizes them all to the page area and maps
  only the current buffer's (`State::sync_page`); events of other pages update their buffer only
  (`Keys::page_event`). When `State::refocus` focuses a page in NORMAL mode (or leaving INPUT),
  `State::clear_page_mods` clears Shift/Ctrl/Alt/Super on the page (`keymap::clear_normal_mods`,
  preserving locks and layout group) so modifiers held during a buffer-switch chord (e.g. `>`/`:bn`,
  `<`/`:bp`, `<C-^>`) or WM focus switch do not stay stuck on the page. When a new listed buffer
  starts while the shell window is unfocused, the shell calls `winit`'s `request_user_attention`
  (`State::request_attention` / `clear_attention`: X11 `XUrgencyHint`, Wayland `xdg_activation_v1`),
  cleared on regaining focus. The host's `audible` event (C-AUDIBLE, PROTOCOL.md) updates each
  buffer's `audible` flag (cleared on cross-document `load start` and `crashed`), exposed on
  `web.buffers.list()` and `web.buffers.search()` (SCRIPTING.md). Tests `src/tests/c4_tests.rs`,
  `src/tests/c_script_tests.rs`, `state::tests`, `c_focuskeys_tests`, live checks `test/c4_live.py`
  and `test/c_audible_live.py`.
- **HiDPI and fractional scale** (C6b): the inner output takes the shell window's scale factor
  (winit's, from the desktop; its `Resized` events carry changes, e.g. the window moved to
  another monitor). The output's mode is the window's framebuffer in pixels and its scale the
  window's (`Scale::Fractional`: wl_output.scale gets it rounded up, xdg_output the logical
  size); every page surface gets fractional-scale-v1's preferred scale and wl_surface v6's
  preferred_buffer_scale (`State::send_scale`, on creation, on commit and after a change).
  Everything the shell lays out is logical (`layout.rs`: the page, the 24 px bar, pointer
  positions, popup constraints); the Space draws the page at the scale, and the bar is
  painted at the framebuffer's resolution (font, paddings and caret times the scale) and drawn
  1:1 (`Layout::bar_physical`). Each change is logged as `window WxH, page ..., scale S (PxQ
  px)` and `scale A -> B`. CEF 156 (Ozone/Wayland) binds wp_fractional_scale_manager_v1 and
  uses it: at 1.5 it draws 1.5x buffers (1434x1467 for a 956x978 page) with a wp_viewport
  destination of the logical size and never calls wl_surface.set_buffer_scale; at 1 it
  unsets the viewport. Without fractional-scale-v1 it takes the integer scale (wl_output /
  preferred_buffer_scale: 2 at 1.5) and still draws through the viewport, which the shell then
  shrinks. devicePixelRatio is the scale. An X11 shell window sees whatever winit's X11
  backend reports (1 under the nest's Xwayland, which then scales the window up). Tests
  `src/tests/c6b_tests.rs`, live check `test/c6b_live.py`.

- **Input methods** (C6e, `src/ime.rs`): the shell is the text-input-v3 server for the page
  (`zwp_text_input_manager_v3` on its display; `enter`/`leave` follow the keyboard focus) and a
  text-input-v3 client of the desktop (a `zwp_text_input_v3` of its own on the shell window's
  Wayland connection; winit's IME stays off). The host is started with `--enable-wayland-ime
  --wayland-text-input-version=3` (Chromium's Wayland IME is off without them). The pure `Relay`
  forwards enable/disable, surrounding text, change cause, content type and the cursor rectangle
  up (moved by the page window's origin; both sides are logical, so it is right at any scale)
  and preedit, commit and delete-surrounding down. Only in INPUT: in NORMAL (and the `:`/`/`
  lines and the picker) the desktop's input method is disabled and a preedit in the page is
  cleared. Wayland only: an X11 shell window has no input method (winit's XIM is not wired).
  Chromium commits its new surrounding text and caret only with its next text-input commit,
  i.e. one input-method round late (a real input method's next key catches it up). Tests
  `src/tests/c6e_tests.rs`, live check `test/c6e_live.py` (a scripted input-method-v2 client,
  `tools/inject ime`, through the nest dwl's relay; also at `NEST_SCALE=2`).

Not in C2/C3/C5/C6 (later items): frame pacing, dmabuf.

The desktop's keyboard layout (C-KEYMAP, `src/keymap.rs`): the shell's seat (and so the page and the
shell's own keysym bindings) uses the desktop's keymap, read on a worker thread: on Wayland a second
`wl_keyboard` on the window's own connection (keymap on start and on every change, plus the active
layout group of its `modifiers`), on X11 the XKB extension and libxkbcommon-x11 (`NewKeyboardNotify`,
`MapNotify`, group `StateNotify`). Without a desktop keymap it falls back to xkbcommon's default
(`XKB_DEFAULT_*` or us). Live check `test/c_keymap_live.py` (de, fr, layout groups, X11 with setxkbmap).

## Build and test

    cd shell
    CARGO_BUILD_JOBS=4 nice -n 19 ionice -c3 cargo build
    cargo test            # args, protocol, layout and popups, pairing, host command line; C3: src/tests/ (KEYS.md rows)

## Run

    web [--engine cef] [--proxy HOST:PORT] [--state-dir DIR] [--host-bin PATH] [URL] [-- HOST-ARGS...]

- `--state-dir`: default `$WEB_STATE_DIR`, else `$XDG_STATE_HOME/web`; the CEF profile is
  `DIR/engines/cef/` (STASH.md "State directory").
- `--host-bin`: default `$WEB_HOST_CEF`, else `web-host-cef` next to `web`, else on PATH.
  For development: `--host-bin host-cef/target/debug/web-host-cef`.
- `--proxy` is optional and passed to the host; without it the engine connects directly.
- Downloads go to `$XDG_DOWNLOAD_DIR`, else `XDG_DOWNLOAD_DIR` from
  `$XDG_CONFIG_HOME/user-dirs.dirs` (default `~/.config/user-dirs.dirs`), else `~/Downloads`
  (override with `-- --downloads DIR`).
- After `--`: passed to the host unchanged (Chromium switches).
- The control socket is `$XDG_RUNTIME_DIR/web-<pid>/control.sock`, removed at exit.
- `--forget-site SITE` (P-FORGET-SHELL, `src/forget.rs`): no window. If a web runs on the
  same state dir (pid in `DIR/web.pid`, a live `web`), the request goes to its
  `$XDG_RUNTIME_DIR/web-<pid>/forget.sock` and the host's `forgot` line comes back; else the
  host runs `--no-window --forget-site`. Exit 0 ok, 1 partial, 2 refused. In the shell,
  `:forget-site [site]` does it for the page's site, shows `forgot ...` and reloads the page.
  Check: `test/forget_live.py` (running instance, `:forget-site`, no instance, SIGKILL).
- At start the shell removes `web-<pid>` run directories whose pid is not a running web
  (C-SOCKDIR; a hard-killed shell leaves its directory), by explicit file names.
- Log lines go to stderr as `[web +<ms>ms] ...` (every host event and command, cursor
  changes, popups, fullscreen, the page window's size, the status bar).

For development run it in a memory-capped scope (it starts CEF) and in the nested
compositor, never on the user's display:

    tools/nest.sh                                   # prints e.g. wayland-1
    WAYLAND_DISPLAY=wayland-1 systemd-run --user --scope -p MemoryMax=6G -p MemorySwapMax=0 \
        shell/target/debug/web --state-dir .qwork/state \
        --host-bin host-cef/target/debug/web-host-cef https://example.com/
    # as an X11 window: env -u WAYLAND_DISPLAY DISPLAY=$(tools/nest.sh --x11-display) ...
    tools/nest.sh --stop

## The C2 check

`test/live.py` browses `test/pages/` in the shell inside the nested dwl with injected
input (`tools/inject`): the page fills the window minus the bar, pairing, a click,
typing into a field, cursor shapes (pointer, crosshair, an image cursor, default over
the bar), a `<select>` popup chosen with the keyboard, wheel scrolling, a `<select>` flush with the right edge (its dropdown
slid inside the window, closed by Esc and by a click outside), page
fullscreen and back, a JS alert, a permission bubble, a form submitted with Enter, a
link, `--proxy` passed through, and quitting on SIGTERM. Screenshots of the test page
land in `--out` (never commit them).

    (cd tools/inject && CARGO_TARGET_DIR=$PWD/../../../.qwork/inject cargo build --release)
    shell/test/live.py --out .qwork/c2-wayland --inject .qwork/inject/release/inject
    shell/test/live.py --out .qwork/c2-x11 --x11 --inject .qwork/inject/release/inject
    shell/test/live.py --out .qwork/c2-proxy --proxy --inject .qwork/inject/release/inject
    tools/nest.sh --stop

`--x11` runs the shell on the nested dwl's Xwayland (`tools/nest.sh --x11-display`),
so winit opens an X11 window while the engine host still speaks Wayland to the shell.

## The C3 check

`test/c3_live.py` drives the keys for real in the headless nest (19 steps, each naming
its KEYS.md rows): starts in NORMAL with the bar drawn; `j`/`k`/`G`/`gg`/Ctrl-d/Home
scroll by real keys while the page never sees the bound keys; `/` opens the search line; `i`,
typing, Esc Esc (the page sees exactly the first Esc), a slow Esc Esc; a click into a
field enters INPUT, the page's own focus() does not; `:go`, `h`/`l`, the `:go` ghost from
history with Tab and Enter, `:refresh [hard]`, `:help` and `:q` on it, `:let` (C6),
Esc cancelling the line, a load error in the bar, the history file, `:q` quitting.
Shifted characters are typed with a held Shift key (`hold:s`): inject's `type:` sends
modifier state alone, which the shell (smithay's winit backend) does not see.

    shell/test/c3_live.py --out .qwork/c3 --inject .qwork/inject/release/inject

## The C6b check

`test/c6b_live.py` runs at the nest's scale (`NEST_SCALE`, passed on to `tools/nest.sh`,
which replaces a nest of another scale; the output then has NEST_SIZE times the scale pixels):
the shell takes the output's scale; the page's devicePixelRatio is the scale and its CSS
viewport the page window; a click lands on the CSS pixel aimed at; a 1 CSS px line is pure
black device pixels with no grey (drawn at the scale, not stretched); the bar is 24 logical px
with text; then the output's scale is changed while the shell runs (`inject output W H S`,
wlr-output-management) and the page follows (devicePixelRatio, CSS size, clicks, crispness),
and the scale is put back. live.py and c3_live.py run at any `NEST_SCALE` too (coordinates
logical; screenshot checks multiply by the nest's scale).

    NEST_SCALE=1.5 shell/test/c6b_live.py --out .qwork/c6b-1.5 --inject .qwork/inject/release/inject
    NEST_SCALE=2 shell/test/c6b_live.py --out .qwork/c6b-2 --inject .qwork/inject/release/inject
    NEST_SCALE=2 shell/test/live.py --out .qwork/c2-s2 --inject .qwork/inject/release/inject

## C6c: frame pacing

The page's frame callbacks (`wl_surface.frame` done) are sent only right after a shell render,
and a render happens at most once per outer frame (`src/pacing.rs`): on a Wayland desktop
winit holds `RedrawRequested` back until the desktop's frame callback for the window
(smithay's `submit` calls `pre_present_notify`; the EGL swap interval is 0, so swapping never
blocks), so the page runs at the desktop's rate (a 30 Hz output gives a 30 Hz
requestAnimationFrame); on X11 nothing holds a redraw back, so a timer spaces renders by one
interval of the monitor's refresh rate. The inner output reports the outer monitor's refresh
rate (winit; 60 Hz if unknown). An idle page costs nothing: no dirty flag, no timer.
`WEB_FRAME_STATS=1` logs `frames: N renders in 5 s`. `test/c6c_bench.py` measures cadence and
CPU (run it under `flock /tmp/scratchy-perf.lock`); `NEST_REFRESH=Hz` for tools/nest.sh sets
the headless output's refresh (default 60).

## C6d: dmabuf

The shell offers `zwp_linux_dmabuf_v1` (v5, one feedback tranche: every format/modifier its
GlesRenderer imports, main device = the renderer's DRM render node) and imports each client
dmabuf as a texture (`src/dmabuf.rs`, `DmabufHandler` in state.rs). Chromium's Ozone/Wayland
then composites on the GPU and hands the shell GPU buffers; without the global it falls back
to software compositing in its GPU process and wl_shm, and every frame is copied by the CPU
(and uploaded again by the shell). Nothing to configure in the engine: CEF switches by itself.
wl_shm stays offered. The global is NOT offered (log line `dmabuf: not offered, wl_shm only:
<why>`) when the shell's renderer is software (llvmpipe), imports no dmabufs, has no DRM
device, or `WEB_NO_DMABUF=1` is set; then everything is as before. A failed import is logged
and takes the global away for clients that bind later. The start log says `dmabuf: offered (N
formats on /dev/dri/renderD128)`, and the first imported page buffer is logged once.

Headless: tools/nest.sh's dwl renders with pixman and offers no dmabuf (the user's wlroots
is built without GLES/Vulkan), so the shell inside it is llvmpipe and stays on wl_shm.
`tools/gpu-nest.sh` runs KWin's virtual backend instead (no display, own D-Bus session,
memory-capped scope; it renders on the GPU and offers linux-dmabuf, like a Plasma desktop):
`c6c_bench.py --wayland $(tools/gpu-nest.sh)` exercises the dmabuf path headless,
`tools/gpu-nest.sh --shot f.png` screenshots it, `--stop` ends it. It has no input injection.
`c6c_bench.py` now also has a `scroll` mode (a long page scrolled 40 px per frame), reports the
engine's GPU-process / renderer / total CPU, and with `--wayland-debug` counts the page's
wl_shm pools and dmabufs. On the real desktop: `shell/test/c6d_desktop_check.sh` (PASS/FAIL
plus CPU with and without dmabuf).

Measured 2026-11-23 on the GPU nest (960x1006, release, % of one core, 2 runs averaged):

| mode   | shell before | shell dmabuf | engine GPU process before | dmabuf | engine total before | dmabuf |
|--------|-------------:|-------------:|--------------------------:|-------:|--------------------:|-------:|
| scroll |          7.5 |          3.0 |                      27.5 |    3.5 |                36.5 |    8.0 |
| video  |          2.7 |          1.6 |                       3.0 |    2.5 |                 8.8 |    6.6 |
| css    |          4.2 |          3.2 |                       2.4 |    3.8 |                 8.7 |    8.9 |

### C-FLICKER: buffer sync for dmabufs

User bug (2026-11-23, NVIDIA desktop): scrolling YouTube made its fixed header and sidebar flicker,
only with dmabuf (`WEB_NO_DMABUF=1` cured it). Cause: the engine commits a dmabuf as soon as its
drawing is *queued* on the GPU, and the shell sampled it straight away, before the GPU had finished:
the layers drawn last (fixed and absolutely positioned elements, on top of the scrolled content)
were missing from such frames. Nothing to do with subsurfaces (CEF 156 creates none here: one
surface, three dmabufs in rotation, full damage). Fix (`src/sync.rs`, `src/syncobj.rs`):

- **Acquire**: a commit attaching a dmabuf is held (smithay commit blocker) until the buffer is
  ready: its explicit acquire point when the client uses `wp_linux_drm_syncobj_manager_v1`
  (offered on the dmabuf's render node when the kernel driver has syncobj eventfds; CEF 156 uses it:
  `set_acquire_point`/`set_release_point` on every commit), else its implicit fence (the dmabuf fd
  polls readable).
- **Release**: the dmabufs a render read stay referenced (`sync::Held`) until that render's GPU
  fence is reached, so wl_buffer.release (or the explicit release point) never lets the engine draw
  into a buffer the shell's GPU is still reading; a 1 ms timer polls while renders are pending.

Start log: `explicit sync: offered (linux-drm-syncobj-v1 on /dev/dri/renderD128)` or `explicit
sync: not offered: <why>`. `WEB_NO_SYNCOBJ=1` keeps only the implicit fence; `WEB_NO_BUFFER_SYNC=1`
turns both guards (and explicit sync) off, i.e. the shell before C-FLICKER (A/B checks).

`WEB_PROBE=x,y,w,h[;...]` (logical shell-window rectangles, `src/probe.rs`) makes the shell read
those pixels back from every frame it renders (glReadPixels in a frame of its own; checks only) and
log `probe: frame N | min r,g,b max r,g,b | ...`. The live check `test/c_flicker_live.py` runs
`test/pages/flicker.html` (magenta fixed header and sidebar under 24 full-window backdrop-blur
layers, so each engine frame costs the GPU milliseconds) on the GPU nest, wheel-scrolls it over
Chromium's DevTools protocol (`--remote-debugging-port`, the GPU nest has no input injection) and
requires every probed frame to show both fixed parts; `--compare` also runs it with
`WEB_NO_BUFFER_SYNC=1` and expects torn frames. Measured 2026-11-23 (GPU nest 960x1006, 20 s):
383 frames / 0 torn with explicit sync, 392 / 0 with the implicit fence only; without the guards 270 of 379
frames had no header. Cost (c6c_bench, release, 2 runs): shell CPU +0.2-0.4 % of a core in scroll,
video and raf; rAF cadence unchanged (sd ~1 ms); the 30 fps test video's frame intervals got less
regular (vsd 6.3 -> 11 ms, mean 33.4 unchanged): a frame whose GPU work is not finished at the
shell's render is now shown one outer frame later instead of half drawn.

    tools/gpu-nest.sh                       # the check starts it itself when --wayland is not given
    shell/test/c_flicker_live.py --out .qwork/c-flicker --compare
    tools/gpu-nest.sh --stop
