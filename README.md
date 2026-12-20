# web

A keyboard-driven web browser for Linux. A small Rust shell (a Wayland compositor with a vim-like
status bar and command line) runs Chromium, through CEF, as its engine. It works on Wayland and X11
desktops.

![web demo](docs/demo.webp)

## Requirements

- Linux with a Wayland or X11 desktop
- Rust (CI uses 1.96.1)
- A C++ compiler, CMake and Ninja (to build the CEF bindings)
- libxkbcommon with its development files
- The usual runtime libraries of a Chromium browser

## Install

    git clone https://github.com/Loupax/web.git
    cd web
    ./install.sh

No root needed. The first build downloads CEF (about 380 MB) into `~/.cache/web-spike/cef`, and the
build output takes a few GB. Then run:

    web https://example.com

`~/.local/bin` must be on your `PATH`. A menu entry, the bundled plugins (`~/.config/web/lib/`),
and a starter `~/.config/web/profiles/default/init.js` (when none exists yet) are installed too.
To initialize another profile later, run `./init-profile.sh NAME`.

| Option | Effect |
|---|---|
| `--prefix DIR` | Install under `DIR` instead of `~/.local` (the menu entry still goes to `~/.local/share/applications`) |
| `--no-build` | Install what is already built |
| `WEB_BUILD_DIR=DIR` | Put the build output in `DIR` |

To update, pull and run `./install.sh` again. A running `web` keeps working, the previous
version is kept, bundled plugins are updated, and your `init.js` is left untouched.

### Default browser

To open links from other programs in web, run `./set-default-browser.sh` after installing. It marks
the menu entry as a handler for http, https and HTML files and sets it as your default in
`~/.config/mimeapps.list` (through `xdg-settings` if you have it). Later `./install.sh` runs keep it.
To go back, choose another browser in your desktop's settings.

### Video (H.264/AAC)

The downloaded CEF cannot play H.264 or AAC, which some video sites and video calls need. You can
build your own CEF that does (it takes hours): see [tools/cef-build](tools/cef-build/README.md).

### Uninstall

    rm -f ~/.local/bin/web ~/.local/share/applications/web.desktop
    rm -rf ~/.local/lib/web
    rm -rf ~/.local/state/web      # optional: history, bookmarks, cookies

Your scripts in `~/.config/web` are left alone.

## Running

    web [--proxy HOST:PORT] [--profile NAME] [URL]

`--proxy` sends everything through an HTTP forward proxy. `--profile` gives a separate script,
history and cookies. `web --help` lists all options.

## Documentation

- [Navigation](NAVIGATION.md): modes, keys and commands
- [Scripting](SCRIPTING.md): your own commands and key mappings

For development:

- [Architecture](ARCHITECTURE.md): diagrams of the parts and how they connect
- [KEYS.md](KEYS.md): the exact behaviour of every key
- [STASH.md](STASH.md): what is kept on disk
- [PROTOCOL.md](PROTOCOL.md): how the shell talks to the engine
- [shell/](shell/README.md) and [host-cef/](host-cef/README.md): the two programs
- [tools/](tools/README.md): live testing and other helpers
- [DECISIONS.md](DECISIONS.md) and [TODO.txt](TODO.txt): why things are as they are, and what is next

web grew out of [scratchy](https://github.com/Loupax/vibe-it/tree/main/archived/scratchy) and was
developed in [vibe-it](https://github.com/Loupax/vibe-it) until December 2026.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT),
at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in web by
you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional
terms or conditions.

One exception: `tools/nest/dwl-headless.patch` follows [dwl's license](tools/nest/README.md).
CEF and Chromium, downloaded at build time, have their own licenses.
