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
| `notify-probe/` | Investigation of web notifications (C-BELL) | `private-bus.conf` yes (live tests use it); the rest only to recheck |
| `wallet-probe/` | Investigation of what asks KWallet at startup (C-WALLET) | Only to reproduce or recheck it |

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

## Investigation probes

Both run the engine host on a **private D-Bus** with fake services, so nothing reaches your real
notifications or wallet. Usage is at the top of each `run.sh`.

- **`notify-probe/`**: what happens when a page shows a notification. Includes the reproduction of a
  renderer crash (`iframes.html`). Report: `notes/C-BELL-SPIKE.md`.
- **`wallet-probe/`**: what the host asks KWallet or the Secret Service for, and how cookies end up
  stored. Report: `notes/C-WALLET.md`.

`wallet-probe/` could be deleted if you don't expect to revisit that question: the report keeps the
findings, and git history keeps the code. `notify-probe/` cannot go as it is: several live tests in
`shell/test/` use its `private-bus.conf`.
