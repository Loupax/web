#!/usr/bin/env python3
"""C-BARCOPY live check: copying from the status bar with the mouse, `:messages` and `<C-y>` in a picker
(KEYS.md T230-T238), in the headless nested dwl (web/tools/nest.sh), never on the user's display or
clipboard, with a TEMPORARY state directory and XDG_CONFIG_HOME under --out, a local 127.0.0.1 page, on a
PRIVATE D-Bus session bus (web/tools/notify-probe/private-bus.conf):

    web/shell/test/c_barcopy_live.py --out .qwork/barcopy --inject .qwork/inject/release/inject

The bar is the window's bottom STATUS_BAR_H (24) logical px; the message is drawn right-aligned, so a press
a few px left of the window's right edge (minus the padding) is on it, and the URL starts after the mode.
The nest's clipboard and primary selection are read with wl-paste (WAYLAND_DISPLAY = the nest's socket).
Screenshots (highlight.png) go into --out for the implementer to look at (never commit them). Exit 0 when
every step passed. `NEST_SCALE=2` (passed on to nest.sh, which needs `--new` for a new scale) runs it HiDPI."""

import argparse
import functools
import os
import re
import shutil
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import live  # noqa: E402
import livelib  # noqa: E402
from c3_live import keys_for  # noqa: E402
from c6_live import DesktopClipboard  # noqa: E402

SHELL = live.SHELL
WEB = live.WEB
PROBE = os.path.join(WEB, "tools/notify-probe")
Fail = live.Fail
BAR_H = 24
PAD = 6


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build web/tools/inject)")
    a = ap.parse_args()
    if not os.environ.get("C_BARCOPY_PRIVATE_BUS"):
        env = dict(os.environ, C_BARCOPY_PRIVATE_BUS="1")
        conf = os.path.join(PROBE, "private-bus.conf")
        os.execvpe("dbus-run-session", ["dbus-run-session", f"--config-file={conf}", "--", sys.executable, "-I"] + sys.argv, env)
    bus = os.environ.get("DBUS_SESSION_BUS_ADDRESS", "")
    if not bus or re.search(r"/run/user/\d+/bus", bus):
        print(f"refusing: not a private bus ({bus!r})", file=sys.stderr)
        return 2

    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    state = os.path.join(out, "state")
    shutil.rmtree(state, ignore_errors=True)
    os.makedirs(state, mode=0o700)
    config = os.path.join(out, "config")
    shutil.rmtree(config, ignore_errors=True)
    os.makedirs(os.path.join(config, "web"), mode=0o700)

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)
    clip = DesktopClipboard(False, nest_env, None)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/c4.html?c=blue&n=one"

    results = []

    def step(name, fn):
        t0 = time.monotonic()
        try:
            detail = fn() or ""
            results.append((name, True, detail))
            print(f"  ok   {name} ({time.monotonic() - t0:.1f}s) {detail}", flush=True)
        except Fail as e:
            results.append((name, False, str(e)))
            print(f"  FAIL {name}: {e}", flush=True)

    def shot(n):
        p = os.path.join(out, n)
        subprocess.run(["grim", p], env=nest_env, check=True)
        return p

    unit = f"web-c-barcopy-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin, base]
    proc = subprocess.Popen(cmd, env=shell_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        log = live.Log(proc, os.path.join(out, "web.log"))
        log.wait(r'"title":"[^"]+"', timeout=60)
        g = livelib.settle(log, lambda n: shot(f"start-{n}"))
        bar_y = g.by + g.wh - BAR_H // 2
        msg_x = g.bx + g.ww - PAD - 4  # on the message's last characters (right-aligned)
        url_x = g.bx + 140  # past the mode (`NORMAL`), on the URL

        def inject(*cmds):
            subprocess.run([a.inject, str(g.ow), str(g.oh)] + list(cmds), env=nest_env, check=True)

        def echo(text):
            k = log.mark()
            inject(*keys_for(":echo " + text), "key:del", "key:ret", "wait:300")
            log.wait(r"\] bar: NORMAL \| " + re.escape(text) + "$", k, 5)

        clip.set("old")
        clip.set("oldp", primary=True)

        def triple_message():
            text = "saved at /tmp/web-fieldedit-1/field.txt"
            echo(text)
            k = log.mark()
            inject(f"move:{msg_x},{bar_y}", "click", "click", "click", "wait:300")
            m = log.wait(r"bar-select message 0\.\.\d+ full \((\d+) chars\)", k, 5)
            if int(m[1]) != len(text):
                raise Fail(f"selected {m[1]} chars")
            shot("highlight.png")
            clip.wait_for(text, primary=True)
            if clip.get() != "old":
                raise Fail(f"+ changed: {clip.get()!r}")
            return "PRIMARY has the whole message, + untouched (see highlight.png)"

        step("T231/T232 triple click on the message: PRIMARY, + untouched", triple_message)

        def y_copies():
            k = log.mark()
            inject("key:y", "wait:300")
            log.wait(r"\] bar: NORMAL \| Copied to clipboard$", k, 5)
            clip.wait_for("saved at /tmp/web-fieldedit-1/field.txt")
            return "`y` copied the bar selection to +"

        step("T233 y copies the selection to +", y_copies)

        def double_url():
            k = log.mark()
            inject(f"move:{url_x},{bar_y}", "click", "click", "wait:300")
            m = log.wait(r"bar-select url (\d+)\.\.(\d+) \((\d+) chars\)", k, 5)
            got = clip.get(primary=True)
            if not got or not all(c.isalnum() or c == "_" for c in got) or got not in base:
                raise Fail(f"PRIMARY is not one alphanumeric word of the URL: {got!r}")
            return f"double click on the URL: {m[0]}; PRIMARY = the word {got!r}"

        step("T231 double click on the URL selects one alphanumeric word", double_url)

        def drag_url():
            k = log.mark()
            time.sleep(0.5)  # not a triple click
            inject(f"move:{url_x},{bar_y}", "down", f"move:{url_x + 40},{bar_y}", "wait:100",
                   f"move:{url_x + 80},{bar_y}", "wait:100", "up", "wait:300")
            m = log.wait(r"bar-select url (\d+)\.\.(\d+) \((\d+) chars\)", k, 5)
            if int(m[3]) < 3:
                raise Fail(f"only {m[3]} chars")
            time.sleep(0.4)
            got = clip.get(primary=True)
            if not got or got not in "[1] " + base:
                raise Fail(f"PRIMARY {got!r} is not part of the bar's URL")
            shot("drag.png")
            k = log.mark()
            inject("key:esc", "wait:300", "key:y", "wait:300")
            # Esc dropped it: `y` asks the page (C-YANK), which has nothing selected.
            log.wait(r"\] bar: NORMAL \| web: nothing selected$", k, 5)
            return f"dragged {m[0]} -> PRIMARY {got!r}; Esc dropped it (y went to the page)"

        step("T230/T234 a drag selects part of the URL; Esc drops it", drag_url)

        def no_page_click():
            k = log.mark()
            time.sleep(0.5)
            inject(f"move:{url_x},{bar_y}", "click", "wait:500")
            lines = log.lines[k:]
            if any("INPUT" in l and "] bar: " in l for l in lines):
                raise Fail("a bar click entered INPUT")
            return "a plain click on the bar: still NORMAL"

        step("T238 a click on the bar is not the page's", no_page_click)

        def long_unelided():
            text = "web: :fieldEdit: field gone; saved at /run/user/1000/web/" + "d" * 30 + "/" + "x" * 150 + ".txt"
            echo(text)
            k = log.mark()
            inject(f"move:{msg_x},{bar_y}", "click", "click", "click", "wait:300")
            log.wait(r"bar-select message 0\.\.\d+ full \(%d chars\)" % len(text), k, 5)
            clip.wait_for(text, primary=True)
            k = log.mark()
            inject("hold:c", "key:c", "release", "wait:300")
            log.wait(r"\] bar: NORMAL \| Copied to clipboard$", k, 5)
            clip.wait_for(text)
            return f"the elided message ({len(text)} chars) copied in full; Ctrl-C to +"

        step("T231/T233 triple click copies an elided message unelided; Ctrl-C", long_unelided)

        def messages_enter():
            k = log.mark()
            inject(*keys_for(":messages tmp"), "key:del", "key:ret", "wait:300")
            log.wait(r"pick messages \[1/1 of \d+\]", k, 5)
            k = log.mark()
            inject("key:ret", "wait:300")
            log.wait(r"\] bar: NORMAL \| Copied to clipboard$", k, 5)
            clip.wait_for("saved at /tmp/web-fieldedit-1/field.txt")
            return "`:messages tmp` Enter copied the message"

        step("T235/T236 :messages [filter], Enter copies", messages_enter)

        def pick_ctrl_y():
            clip.set("old")
            k = log.mark()
            inject(*keys_for(":messages gone"), "key:del", "key:ret", "wait:300")
            log.wait(r"pick messages \[1/1 of \d+\]", k, 5)
            k = log.mark()
            inject("hold:c", "key:y", "release", "wait:300")
            log.wait(r"msg: Copied to clipboard", k, 5)
            got = clip.get()
            if not got.startswith("web: :fieldEdit: field gone") or not got.endswith(".txt"):
                raise Fail(f"+ holds {got!r}")
            inject("key:esc", "wait:200")
            return f"<C-y> copied {len(got)} chars and the picker stayed"

        step("T237 <C-y> in PICK copies the row and stays", pick_ctrl_y)
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
        subprocess.run(["systemctl", "--user", "stop", f"{unit}.scope"], capture_output=True)
        clip.stop()

    bad = [r for r in results if not r[1]]
    print(f"{len(results) - len(bad)}/{len(results)} steps passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
