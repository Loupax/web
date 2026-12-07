# tools

Development helpers. **None of them is needed to build, install or run web** (`install.sh` builds
only `shell/` and `host-cef/`). They exist for live testing, for building our own Chromium, and as
the record of investigations.

| Path | What it is | Do we still need it? |
|---|---|---|
| `nest.sh`, `nest/` | A hidden, nested desktop (dwl) for live tests | Yes: live tests and agents use it |
| `nest-test.sh` | Checks that `nest.sh` itself works | Yes, when changing `nest.sh` |
| `inject/` | Sends fake mouse and keyboard input into that desktop | Yes: live tests use it |
| `gpu-nest.sh` | A second hidden desktop (KWin) that renders on the GPU | Only for GPU checks and measurements |
| `cef-build/` | Builds Chromium (CEF) with H.264/AAC | Yes, if you want H.264 (video calls, much web video) |
| `codec-probe/` | A page reporting which codecs and capabilities the browser has | Handy after a CEF build |
| `notify-probe/` | Investigation of web notifications (C-BELL) | Yes: live tests use its bus config, page and fake notification server |
| `demo/` | Headless recorder for the README feature demo (`docs/demo.webp`) | Yes: regenerates the demo WebP/MP4 from real `web` |

## Live testing

Live tests must not open windows on your desktop or type into it, so they run in a nested one.

- **`nest.sh`** starts a headless dwl (no visible window) and prints its Wayland socket name.
  `--stop` ends it, `--windowed` shows it as a window if you want to watch. It builds a patched dwl
  from your dwl source (`DWL_SRC`, default `~/src/dotfiles/dwl`), so it depends on that checkout.
- **`nest/dwl-headless.patch`** is that patch: it lets a dwl with no real input devices accept a
  keyboard and mouse, and sets the output size.
- **`inject/`** is a small Rust program that clicks, scrolls and types inside the nested desktop.
  It can also act as a test input method (`inject ime`) and resize the output (`inject output`).
  Build it with `cd tools/inject && cargo build --release`.
- **`gpu-nest.sh`** runs a headless KWin instead. `nest.sh` renders in software, so it cannot test
  GPU buffer sharing (dmabuf). It takes no injected input.

The tests that use these are in `shell/test/` and `host-cef/test/`.

## Chromium with proprietary codecs

- **`cef-build/`** builds CEF from source with H.264/AAC, which the stock download lacks. It takes
  hours. See its [README](cef-build/README.md). Never commit or publish the result.
- **`codec-probe/`**: `python3 -I tools/codec-probe/serve.py PORT OUT_DIR`, then open
  `http://127.0.0.1:PORT/probe.html?tag=NAME` in web. Findings are saved in `OUT_DIR`.

## Notification probe

**`notify-probe/`** began as the investigation of what happens when a page shows a notification
(report: `notes/C-BELL-SPIKE.md`). It runs the engine host on a **private D-Bus** with a fake
notification server, so nothing reaches your real notifications. Usage is at the top of `run.sh`.
Live tests in `shell/test/` use its bus config, and `c_bell_live.py` also its page and fake server.
`iframes.html` reproduces a renderer crash.
