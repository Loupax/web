#!/usr/bin/env python3
"""Reproducible headless recorder for the `web` feature showcase.

Starts an isolated Xvfb display + matchbox-window-manager, local *.demo HTTP
proxy, isolated `web` profile with the Sonar plugin, drives `web` through its
key features with xdotool, and composites keystroke + caption overlays into
MP4 and animated WebP outputs.

Usage:
    python3 tools/demo/record.py [--web ~/.local/bin/web] [--out .qwork/demo]
"""

import argparse
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
WIDTH = 1280
HEIGHT = 720
FPS = 30


def find_free_display(start: int = 99) -> int:
    for d in range(start, start + 50):
        if not os.path.exists(f"/tmp/.X{d}-lock") and not os.path.exists(f"/tmp/.X11-unix/X{d}"):
            return d
    raise RuntimeError("No free X display found")


def wait_for_x(display: str, timeout: float = 10.0):
    env = dict(os.environ, DISPLAY=display)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        r = subprocess.run(["xdotool", "getdisplaygeometry"], env=env, capture_output=True)
        if r.returncode == 0:
            return
        time.sleep(0.1)
    raise RuntimeError(f"Xvfb on {display} did not become ready")


def wait_for_log(log_path: str, needle: str, timeout: float = 25.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(log_path):
            with open(log_path, "r", encoding="utf-8", errors="replace") as f:
                if needle in f.read():
                    return
        time.sleep(0.15)
    raise RuntimeError(f"Timed out waiting for {needle!r} in {log_path}")


class Timeline:
    def __init__(self, t_rec_start: float):
        self.t0 = t_rec_start
        self.trim_start = 0.0
        self.trim_end = None
        self.captions = []
        self.keystrokes = []
        self._active_cap = None

    def now(self) -> float:
        return max(0.0, time.monotonic() - self.t0)

    def mark_start(self):
        self.trim_start = self.now()

    def mark_end(self):
        t = self.now()
        if self._active_cap is not None:
            self._active_cap["end"] = t
            self._active_cap = None
        self.trim_end = t

    def caption(self, title: str, subtitle: str = "", tag: str = ""):
        t = self.now()
        if self._active_cap is not None:
            self._active_cap["end"] = t
        entry = {"start": t, "end": t + 60.0, "title": title, "subtitle": subtitle, "tag": tag}
        self.captions.append(entry)
        self._active_cap = entry

    def keys(self, keys: list[str], duration: float = 1.6, note: str = ""):
        t = self.now()
        # End any earlier overlapping keystroke pill cleanly so badges don't clash
        for prev in self.keystrokes:
            if prev["end"] > t:
                prev["end"] = t
        self.keystrokes.append({
            "start": t,
            "end": t + duration,
            "keys": keys,
            "note": note,
        })

    def to_dict(self) -> dict:
        return {
            "trim_start": self.trim_start,
            "trim_end": self.trim_end,
            "captions": self.captions,
            "keystrokes": self.keystrokes,
        }


class Driver:
    def __init__(self, display: str, signal_file: str):
        self.env = dict(os.environ, DISPLAY=display)
        self.signal_file = signal_file
        self.signals = {"notify": 0, "popup": 0}
        self._write_signals()

    def _write_signals(self):
        tmp = self.signal_file + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(self.signals, f)
        os.replace(tmp, self.signal_file)

    def trigger_notify(self):
        self.signals["notify"] += 1
        self._write_signals()

    def trigger_popup(self):
        self.signals["popup"] += 1
        self._write_signals()

    def key(self, *keysyms: str, delay_ms: int = 35):
        subprocess.run(
            ["xdotool", "key", "--clearmodifiers", "--delay", str(delay_ms), *keysyms],
            env=self.env,
            check=True,
        )

    def type(self, text: str, delay_ms: int = 55):
        subprocess.run(
            ["xdotool", "type", "--clearmodifiers", "--delay", str(delay_ms), "--", text],
            env=self.env,
            check=True,
        )

    def sleep(self, sec: float):
        time.sleep(sec)


def seed_profile(work_dir: str) -> tuple[str, str]:
    xdg_config = os.path.join(work_dir, "config")
    state_dir = os.path.join(work_dir, "state")
    shutil.rmtree(xdg_config, ignore_errors=True)
    shutil.rmtree(state_dir, ignore_errors=True)

    lib_dir = os.path.join(xdg_config, "web", "lib")
    prof_dir = os.path.join(xdg_config, "web", "profiles", "demo")
    os.makedirs(lib_dir, mode=0o700, exist_ok=True)
    os.makedirs(prof_dir, mode=0o700, exist_ok=True)
    os.makedirs(state_dir, mode=0o700, exist_ok=True)

    shutil.copy2(os.path.join(REPO, "plugins", "sonar.js"), os.path.join(lib_dir, "sonar.js"))

    editor_path = os.path.join(HERE, "editor.sh")
    os.chmod(editor_path, 0o755)
    with open(os.path.join(HERE, "init.js"), "r", encoding="utf-8") as f:
        init_src = f.read().replace("__DEMO_EDITOR__", editor_path)
    with open(os.path.join(prof_dir, "init.js"), "w", encoding="utf-8") as f:
        f.write(init_src)

    now_ms = int(time.time() * 1000)
    history_lines = [
        f"{now_ms - 86400_000}\thttp://docs.demo/architecture\tCompositor Architecture — web docs\n",
        f"{now_ms - 72000_000}\thttp://docs.demo/rendering\tRendering Pipeline — web docs\n",
        f"{now_ms - 54000_000}\thttp://notes.demo/issue/42\tRelease Checklist #42 — Notes\n",
        f"{now_ms - 36000_000}\thttp://ci.demo/pipelines\tCI Pipelines — web v1.0.0\n",
        f"{now_ms - 18000_000}\thttp://wiki.demo/modal-browsing\tKeyboard-First Interfaces — Wiki\n",
        f"{now_ms - 12000_000}\thttp://docs.demo/architecture\tCompositor Architecture — web docs\n",
        f"{now_ms - 6000_000}\thttp://notes.demo/issue/42\tRelease Checklist #42 — Notes\n",
    ]
    with open(os.path.join(state_dir, "history"), "w", encoding="utf-8") as f:
        f.writelines(history_lines)
    os.chmod(os.path.join(state_dir, "history"), 0o600)

    bookmark_lines = [
        "http://docs.demo/architecture\tCompositor Architecture — web docs\n",
        "http://wiki.demo/modal-browsing\tKeyboard-First Interfaces — Wiki\n",
        "http://ci.demo/pipelines\tCI Pipelines — web v1.0.0\n",
    ]
    with open(os.path.join(state_dir, "bookmarks"), "w", encoding="utf-8") as f:
        f.writelines(bookmark_lines)
    os.chmod(os.path.join(state_dir, "bookmarks"), 0o600)

    return xdg_config, state_dir


def run_choreography(drv: Driver, tl: Timeline):
    # --- BEAT 1: Vim Modes & Navigation ---
    tl.mark_start()
    tl.caption("Vim Modes & Navigation", "NORMAL mode scrolling · / search + Enter follows links")
    drv.sleep(1.3)

    tl.keys(["j", "j", "j"], duration=1.5, note="scroll down")
    for _ in range(7):
        drv.key("j")
        drv.sleep(0.11)
    drv.sleep(0.45)

    tl.keys(["/", "rendering", "Enter"], duration=2.4, note="in-page search")
    drv.key("slash")
    drv.sleep(0.15)
    drv.type("rendering", delay_ms=55)
    drv.sleep(0.25)
    drv.key("Return")
    drv.sleep(0.7)

    tl.keys(["n"], duration=1.0, note="next match")
    drv.key("n")
    drv.sleep(0.65)

    tl.keys(["Enter"], duration=1.6, note="follow matched link")
    drv.key("Return")
    drv.sleep(1.4)

    tl.keys(["h"], duration=1.2, note="history back")
    drv.key("h")
    drv.sleep(1.0)

    # --- BEAT 2: Command Line Completion & Buffers ---
    tl.caption("Command Line & Buffers", "Ghost completion · numbered buffers · custom labels")
    tl.keys([":new not", "Tab", "Enter"], duration=3.0, note="cycle ghost completion")
    drv.key("colon")
    drv.sleep(0.15)
    drv.type("new not", delay_ms=65)
    drv.sleep(0.55)  # show dimmed ghost suggestion
    drv.key("Tab")   # cycle from site root to notes.demo/issue/42
    drv.sleep(0.50)
    drv.key("Return")
    drv.sleep(1.2)

    tl.keys([":bufferDescribe release notes", "Enter"], duration=2.4, note="label buffer")
    drv.key("colon")
    drv.sleep(0.12)
    drv.type("bufferDescribe release notes", delay_ms=38)
    drv.sleep(0.25)
    drv.key("Return")
    drv.sleep(0.75)

    tl.keys([":new ci.demo/pipelines", "Enter"], duration=2.2, note="new buffer")
    drv.key("colon")
    drv.sleep(0.12)
    drv.type("new ci.demo/pipelines", delay_ms=42)
    drv.sleep(0.2)
    drv.key("Return")
    drv.sleep(1.25)

    tl.keys([":ls", "Enter"], duration=1.8, note="list & switch buffers")
    drv.key("colon")
    drv.sleep(0.12)
    drv.type("ls", delay_ms=55)
    drv.key("Return")
    drv.sleep(1.05)

    tl.keys(["Down", "Enter"], duration=1.3, note="jump to buffer #2")
    drv.key("Down")
    drv.sleep(0.45)
    drv.key("Return")
    drv.sleep(0.95)

    # --- BEAT 3: INPUT Mode & Ctrl-e External Editor ---
    tl.caption("INPUT Mode & External Editor", "gi focuses field · Ctrl-e edits in your $EDITOR (Vim)")
    tl.keys(["g", "i"], duration=1.3, note="focus field → INPUT")
    drv.key("g")
    drv.sleep(0.08)
    drv.key("i")
    drv.sleep(0.8)

    tl.keys(["Ctrl-e"], duration=1.8, note="open field in Vim")
    drv.key("ctrl+e")
    drv.sleep(1.3)  # wait for xterm + vim to appear and take focus

    tl.keys(["G", "o", "…", "Esc", ":wq", "Enter"], duration=3.8, note="edit & write back")
    drv.key("G")
    drv.sleep(0.22)
    drv.key("o")
    drv.sleep(0.18)
    drv.type("- Scriptable QuickJS plugins & floating previews", delay_ms=32)
    drv.sleep(0.45)
    drv.key("Escape")
    drv.sleep(0.25)
    drv.type(":wq", delay_ms=65)
    drv.sleep(0.25)
    drv.key("Return")
    drv.sleep(1.35)  # show "field updated" in status bar and text written into textarea!

    tl.keys(["Esc", "Esc"], duration=1.0, note="back to NORMAL")
    drv.key("Escape")
    drv.sleep(0.08)
    drv.key("Escape")
    drv.sleep(0.65)

    # --- BEAT 4: Built-in Fuzzy Pickers (Bookmarks & History) ---
    tl.caption("Built-in Fuzzy Pickers", "Bookmark pages · fuzzy-search bookmarks & history")
    tl.keys([":bookmarkAdd", "Enter"], duration=1.4, note="save bookmark")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("bookmarkAdd", delay_ms=38)
    drv.key("Return")
    drv.sleep(0.7)

    # Open buffer #4 so buffer #2 keeps the Vim-edited release notes visible in Sonar!
    drv.key("colon")
    drv.type("new", delay_ms=30)
    drv.key("Return")
    drv.sleep(0.25)
    drv.key("Escape")  # dismiss :new's automatic `:go <url>` prompt
    drv.sleep(0.15)

    tl.keys([":bookmarkSearch", "Enter", "wiki", "Enter"], duration=2.8, note="fuzzy bookmarks")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("bookmarkSearch", delay_ms=38)
    drv.key("Return")
    drv.sleep(0.65)
    drv.type("wiki", delay_ms=60)
    drv.sleep(0.65)
    drv.key("Return")
    drv.sleep(1.1)

    tl.keys([":historySearch", "Enter", "arch", "Esc"], duration=2.3, note="fuzzy history")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("historySearch", delay_ms=38)
    drv.key("Return")
    drv.sleep(0.6)
    drv.type("arch", delay_ms=60)
    drv.sleep(0.75)
    drv.key("Escape")
    drv.sleep(0.5)

    # --- BEAT 5: Extendability — Sonar Plugin ---
    tl.caption(
        "Sonar Plugin",
        "Floating windows · live page previews · full-text buffer grep",
        tag="JS PLUGIN",
    )
    tl.keys(["Space", "Space"], duration=1.8, note="open Sonar (init.js)")
    drv.key("space")
    drv.sleep(0.10)
    drv.key("space")
    drv.sleep(1.25)

    tl.keys(["Ctrl-n", "Ctrl-n"], duration=2.6, note="live buffer previews")
    drv.key("ctrl+n")  # highlights buffer #2 (with the Vim edit live!)
    drv.sleep(1.15)
    drv.key("ctrl+n")  # highlights buffer #3 (CI pipelines live!)
    drv.sleep(1.1)

    tl.keys(["Tab", "Tab"], duration=1.3, note="switch to grep source")
    drv.key("Tab")
    drv.sleep(0.28)
    drv.key("Tab")
    drv.sleep(0.45)

    tl.keys(["pipeline", "Ctrl-n", "Enter"], duration=3.6, note="grep open buffers")
    drv.type("pipeline", delay_ms=55)
    drv.sleep(1.45)  # let viewer read green [grep] snippets + live preview
    drv.key("ctrl+n")
    drv.sleep(1.05)
    drv.key("Return")  # jumps to matched buffer
    drv.sleep(1.0)

    # --- BEAT 6: Power Features — Notifications, Popups & :help ---
    tl.caption("Power Features", "Status-bar notifications · popup blocker · built-in :help")
    # Ensure buffer #3 (ci.demo) is in the background so its Web Notification flashes [3!]
    drv.key("colon")
    drv.type("b 1", delay_ms=30)
    drv.key("Return")
    drv.sleep(0.55)

    drv.trigger_notify()
    drv.sleep(1.2)  # status bar flashes #78c8ff and shows [3!]

    tl.keys([":notifications", "Enter", "Enter"], duration=2.6, note="inspect & jump to buffer")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("notifications", delay_ms=38)
    drv.key("Return")
    drv.sleep(1.05)
    drv.key("Return")  # jumps directly to ci.demo/pipelines!
    drv.sleep(0.85)

    drv.trigger_popup()
    drv.sleep(1.1)  # "popup blocked: http://ci.demo/artifacts" appears in status bar

    tl.keys([":popupOpen", "Enter"], duration=2.0, note="open blocked popup")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("popupOpen", delay_ms=42)
    drv.key("Return")
    drv.sleep(1.35)

    tl.keys([":help", "Enter"], duration=2.2, note="built-in reference")
    drv.key("colon")
    drv.sleep(0.1)
    drv.type("help", delay_ms=50)
    drv.key("Return")
    drv.sleep(2.1)

    tl.mark_end()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--web", default=os.path.expanduser("~/.local/bin/web"), help="Path to `web` binary")
    ap.add_argument("--out", default=os.path.join(REPO, ".qwork", "demo"), help="Output/work directory")
    ap.add_argument("--skip-record", action="store_true", help="Only re-run overlay/encoding on existing raw.mkv")
    args = ap.parse_args()

    out_dir = os.path.abspath(args.out)
    os.makedirs(out_dir, exist_ok=True)
    raw_mkv = os.path.join(out_dir, "raw.mkv")
    events_json = os.path.join(out_dir, "events.json")
    mp4_path = os.path.join(out_dir, "web-demo.mp4")
    webp_path = os.path.join(out_dir, "web-demo.webp")

    if not args.skip_record:
        if not os.path.exists(args.web):
            sys.exit(f"web binary not found at {args.web}; build & install first (./install.sh)")

        work_dir = os.path.join(out_dir, "work")
        os.makedirs(work_dir, exist_ok=True)
        xdg_config, state_dir = seed_profile(work_dir)
        signal_file = os.path.join(work_dir, "signals.json")
        port_file = os.path.join(work_dir, "proxy.port")
        web_log = os.path.join(work_dir, "web.log")

        procs = []
        try:
            # 1. Local HTTP forward proxy for *.demo
            proxy = subprocess.Popen(
                [sys.executable, os.path.join(HERE, "server.py"), "--signal-file", signal_file, "--port-file", port_file],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            procs.append(proxy)
            proxy_port = proxy.stdout.readline().strip()
            if not proxy_port:
                raise RuntimeError("Demo proxy failed to start")
            print(f"[demo] proxy listening on 127.0.0.1:{proxy_port}", flush=True)

            # 2. Headless Xvfb + matchbox-window-manager (fullscreen, zero chrome)
            disp_num = find_free_display(99)
            display = f":{disp_num}"
            xvfb = subprocess.Popen(
                ["Xvfb", display, "-screen", "0", f"{WIDTH}x{HEIGHT}x24", "-ac", "-nolisten", "tcp"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            procs.append(xvfb)
            wait_for_x(display)

            wm_env = dict(os.environ, DISPLAY=display)
            wm = subprocess.Popen(
                ["matchbox-window-manager", "-use_titlebar", "no", "-use_cursor", "no"],
                env=wm_env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            procs.append(wm)
            time.sleep(0.4)

            # 3. Launch real `web` inside Xvfb
            runtime_dir = os.path.join(work_dir, "runtime")
            os.makedirs(runtime_dir, mode=0o700, exist_ok=True)
            web_env = dict(
                os.environ,
                DISPLAY=display,
                XDG_CONFIG_HOME=xdg_config,
                XDG_RUNTIME_DIR=runtime_dir,
                LIBGL_ALWAYS_SOFTWARE="1",
                MESA_LOADER_DRIVER_OVERRIDE="llvmpipe",
            )
            web_env.pop("WAYLAND_DISPLAY", None)
            web_env.pop("WAYLAND_SOCKET", None)

            web_cmd = [
                args.web,
                "--profile", "demo",
                "--state-dir", state_dir,
                "--proxy", f"127.0.0.1:{proxy_port}",
                "http://docs.demo/architecture",
                "--",
                "--unsafely-treat-insecure-origin-as-secure=http://ci.demo,http://docs.demo,http://notes.demo,http://wiki.demo",
                "--disable-dev-shm-usage",
            ]
            # Use private dbus session if available so Chromium never stalls on missing session bus
            private_bus = os.path.join(REPO, "tools", "notify-probe", "private-bus.conf")
            if shutil.which("dbus-run-session") and os.path.exists(private_bus):
                web_cmd = ["dbus-run-session", f"--config-file={private_bus}", "--"] + web_cmd

            log_fh = open(web_log, "w", encoding="utf-8")
            web_proc = subprocess.Popen(web_cmd, env=web_env, stdout=log_fh, stderr=subprocess.STDOUT)
            procs.append(web_proc)
            print("[demo] launching web...", flush=True)
            wait_for_log(web_log, "Compositor Architecture", timeout=35.0)
            time.sleep(1.0)  # ensure first full frame is painted cleanly

            # 4. Start lossless x11grab recording
            rec_cmd = [
                "ffmpeg", "-v", "error", "-y",
                "-f", "x11grab",
                "-framerate", str(FPS),
                "-video_size", f"{WIDTH}x{HEIGHT}",
                "-draw_mouse", "0",
                "-i", display,
                "-c:v", "libx264",
                "-preset", "ultrafast",
                "-crf", "0",
                raw_mkv,
            ]
            rec = subprocess.Popen(rec_cmd, stdin=subprocess.PIPE)
            t_rec_start = time.monotonic()
            time.sleep(0.45)

            tl = Timeline(t_rec_start)
            drv = Driver(display, signal_file)
            print("[demo] running choreography...", flush=True)
            run_choreography(drv, tl)
            print(f"[demo] choreography complete ({tl.trim_end - tl.trim_start:.1f}s)", flush=True)

            # Stop ffmpeg cleanly so mkv trailer is flushed
            rec.send_signal(signal.SIGINT)
            rec.wait(timeout=15)

            with open(events_json, "w", encoding="utf-8") as f:
                json.dump(tl.to_dict(), f, indent=2)

            log_fh.close()
        finally:
            for p in reversed(procs):
                try:
                    p.terminate()
                except Exception:
                    pass
            time.sleep(0.5)
            for p in reversed(procs):
                try:
                    p.kill()
                except Exception:
                    pass

    # 5. Composite overlays + encode MP4 & animated WebP
    print("[demo] compositing overlays and encoding MP4 + WebP...", flush=True)
    subprocess.run(
        [
            sys.executable,
            os.path.join(HERE, "overlay.py"),
            "--raw", raw_mkv,
            "--events", events_json,
            "--mp4", mp4_path,
            "--webp", webp_path,
        ],
        check=True,
    )


if __name__ == "__main__":
    main()
