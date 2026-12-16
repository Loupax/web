# Architecture

web is two programs. **The shell** (`web`, in `shell/`) is what you see and type into. **The engine
host** (`web-host-cef`, in `host-cef/`) is the browser: Chromium, embedded through CEF.

The shell is a small Wayland compositor. To the engine host it is the whole display, and to your
desktop it is one ordinary window.

## Overview

```mermaid
flowchart TB
    user(["You: keyboard and mouse"])

    subgraph desktop["Your desktop (Wayland or X11)"]
        dwm["Compositor or window manager"]
        dsvc["Clipboard, input method, keyboard layout"]
    end

    subgraph shell["Shell: web (Rust)"]
        comp["Nested Wayland compositor"]
        keys["Modes, keys, command line"]
        ui["Status bar, lists, floating windows"]
        script["init.js (QuickJS)"]
        ctl["Control socket (server)"]
    end

    subgraph host["Engine host: web-host-cef (Rust + CEF)"]
        client["Control client"]
        cef["Chromium browser process"]
        render["Renderer processes (the pages)"]
    end

    net(["Internet"])
    proxy["Optional HTTP proxy"]

    user --> dwm
    dwm <-->|"one window: frames out, input in"| comp
    dsvc <--> comp
    comp -->|"key events"| keys
    keys --> ui
    keys <--> script
    keys <-->|"commands and events"| ctl
    ctl <-->|"Unix socket, one JSON object per line"| client
    comp <-->|"Wayland: page frames and input"| cef
    client <--> cef
    cef <--> render
    cef -->|"direct by default"| net
    cef -.->|"with --proxy"| proxy
    proxy -.-> net
```

## Where each part starts and ends

| | Shell | Engine host |
|---|---|---|
| Owns | The window, all input, modes and commands, the status bar and lists, buffers as you see them, history, bookmarks, your scripts | Page loading, rendering, JavaScript, networking, cookies, site storage, cache, downloads |
| Never does | Fetch or render web content | Draw browser UI or handle web's keys |

The shell starts the engine host and gives it two connections:

1. **Wayland** (`WAYLAND_DISPLAY` points at the shell). Each page is a window of the host. The shell
   draws the visible one above its status bar and decides which keys and clicks reach it.
2. **Control socket.** The shell sends commands (open, back, find, new tab, ...) and the host sends
   events (URL, title, loading, popups, notifications, file dialogs, ...). See
   [PROTOCOL.md](PROTOCOL.md). Nothing in the protocol is specific to Chromium, so another engine
   could take its place.

So a key press goes: desktop → shell. The shell either acts on it (NORMAL) or forwards it to the
page (INPUT). Some actions, such as scrolling, are sent to the page as real key presses.

## External things each side talks to

```mermaid
flowchart LR
    shell["Shell"]
    host["Engine host"]

    subgraph files["On disk"]
        config[("~/.config/web: init.js, modules")]
        state[("State directory: history, bookmarks, command history")]
        profile[("Engine profile: cookies, storage, cache")]
        downloads[("Downloads: ~/Downloads (XDG_DOWNLOAD_DIR)")]
    end

    editor["Your editor"]
    other["Another browser"]
    second["A second 'web URL'"]
    keyring["KWallet or Secret Service"]
    sites(["Websites"])

    config --> shell
    shell <--> state
    host <--> profile
    host --> downloads
    shell -->|"Ctrl-e in a text field"| editor
    shell -->|":openExternal"| other
    second -->|"command socket: open URL, forget site"| shell
    host <-->|"cookie encryption key, over D-Bus"| keyring
    host <--> sites
```

- The state directory is `~/.local/state/web/profiles/NAME` ([STASH.md](STASH.md)). The engine
  profile is `engines/cef/` inside it.
- Downloads go to `$XDG_DOWNLOAD_DIR` (`$XDG_CONFIG_HOME/user-dirs.dirs`, fallback `~/Downloads`),
  overridable with `-- --downloads DIR`.
- Web notifications go from the host to the shell, not to your desktop's notification service.
- Files a page asks for are chosen in the shell's own list, not in a system dialog.
- Only one web runs per state directory. A second `web URL` hands the address to the running one.
