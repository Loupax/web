#!/usr/bin/env python3
"""C-FOCUSEXISTING-POPUP live check (KEYS.md T170, T240; PROTOCOL.md `set-focus-existing`, "Popups") in the
headless nested dwl (web/tools/nest.sh), never on the user's display. Real clicks through web/tools/inject.

    web/shell/test/c_focusexisting_popup_live.py --out .qwork/c-focusexisting-popup --inject web/tools/inject/target/release/inject

Every web it starts gets a temporary XDG_CONFIG_HOME (with a test profiles/default/init.js), XDG_STATE_HOME,
XDG_DATA_HOME and --state-dir under --out: never the user's. Pages: test/pages/fe-p.html (red; target=_blank
links whose click handler does `e.preventDefault(); window.open(url)`, as Slack's do: to B and to B#x; and one
that opens B with window features, a NEW_POPUP) and fe-b.html (blue; its title says whether it has
window.opener).

Session 1, init.js `web.buffers.focusExisting = true;`:
  - the shell sends `set-focus-existing` true;
  - a click on the B link (no buffer has B): the popup opens as before (`tab-created` with `opener`,
    window.opener kept), buffer 2;
  - back to buffer 1, the same click: the host cancels the popup (`action=BlankLink`), `blank-link`, buffer 2
    is shown with `already open: [2] fe B opener=yes`, no new page;
  - the B#x link (no buffer has it): a popup as before, buffer 3;
  - a middle-click on the B link: `open-link`, a new buffer 4 (the setting is ignored);
  - the popup-window link to B (NEW_POPUP, B is open): a popup as before, buffer 5, no `blank-link`.
Session 2, init.js without the setting: nothing sent; the B link clicked twice opens two popups.
Exit 0 when every step passed. Needs what test/live.py needs, and PIL."""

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
sys.dont_write_bytecode = True  # no __pycache__ in the source tree
import live  # noqa: E402
import livelib  # noqa: E402
from c3_live import keys_for  # noqa: E402

SHELL = live.SHELL
WEB = live.WEB
Fail = live.Fail
RED, BLUE = (255, 0, 0), (0, 0, 255)
# Page coordinates (fe-p.html) of the link centres.
AT = {"tob": (190, 72), "tobx": (190, 172), "popup": (190, 272)}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build web/tools/inject)")
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}"
    urls = {"p": f"{base}/fe-p.html", "b": f"{base}/fe-b.html"}
    results = []
    try:
        session(a, out, "on", "web.buffers.focusExisting = true;\n", wl, nest_env, urls, results, steps_on)
        session(a, out, "off", "web.buffers.deleteConfirmation = true;\n", wl, nest_env, urls, results, steps_off)
    finally:
        srv.shutdown()
    failed = [r for r in results if not r[1]]
    print(f"{len(results) - len(failed)}/{len(results)} steps passed; logs in {out}/<session>/web.log")
    return 1 if failed else 0


def session(a, out, name, init, wl, nest_env, urls, results, steps):
    """One web, with a fresh config/state/data home and `init` as profiles/default/init.js."""
    d = os.path.join(out, name)
    shutil.rmtree(d, ignore_errors=True)
    for sub in ("config/web/profiles/default", "state", "data", "web-state"):
        os.makedirs(os.path.join(d, sub), mode=0o700)
    with open(os.path.join(d, "config/web/profiles/default/init.js"), "w") as f:
        f.write(init)
    env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=os.path.join(d, "config"),
               XDG_STATE_HOME=os.path.join(d, "state"), XDG_DATA_HOME=os.path.join(d, "data"))
    env.pop("WAYLAND_SOCKET", None)
    env.pop("DISPLAY", None)
    unit = f"web-c-focusexisting-popup-live-{name}-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", os.path.join(d, "web-state"),
           "--host-bin", a.host_bin, urls["p"]]
    proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    log = live.Log(proc, os.path.join(d, "web.log"))

    def step(title, fn):
        t0 = time.monotonic()
        try:
            detail = fn() or ""
            results.append((title, True, detail))
            print(f"  ok   [{name}] {title} ({time.monotonic() - t0:.1f}s) {detail}", flush=True)
        except Fail as e:
            results.append((title, False, str(e)))
            print(f"  FAIL [{name}] {title}: {e}", flush=True)

    def shot(n):
        p = os.path.join(d, n)
        subprocess.run(["grim", p], env=nest_env, check=True)
        return p

    try:
        log.wait(r'"title":"fe P"', timeout=60)
        g = livelib.settle(log, shot)
        from PIL import Image

        def shows(c, n):
            time.sleep(0.4)
            im = Image.open(shot(n)).convert("RGB")
            x, y = (g.bx + g.ww * 2 // 3) * g.scale, (g.by + g.wh // 3) * g.scale
            got = im.getpixel((int(x), int(y)))
            if got != c:
                raise Fail(f"{n}: the page area is {got}, not {c}")

        def inject(*cmds):
            subprocess.run([a.inject, str(g.ow), str(g.oh)] + list(cmds), env=nest_env, check=True)

        def click(sel, button="click"):
            x, y = AT[sel]
            inject(f"move:{g.bx + x},{g.by + y}", "wait:100", button, "wait:300")

        def current(since, num, of, timeout=10):
            log.wait(rf"buffer {num} of {of} is current", since, timeout)

        buffers = [1]

        def back_to_1():
            k = log.mark()
            inject(*keys_for(":b 1"), "key:del", "key:ret", "wait:300")
            current(k, 1, len(buffers))
            shows(RED, f"p-{log.mark()}.png")

        def none_of(since, what, *pats):
            bad = [l for l in log.lines[since:] if any(p in l for p in pats)]
            if bad:
                raise Fail(f"{what}: {bad}")

        def popup(since, url):
            """A popup let through as before: the host's Open, `tab-created` with an opener, window.opener kept."""
            log.wait(r"popup from \d+: url=" + re.escape(url) + r" gesture=1 noopener=0 "
                     r"disposition=CEF_WOD_NEW_(FOREGROUND_TAB|POPUP) action=Open", since, 10)
            m = log.wait(r'host event: \{"event":"tab-created","tab":(\d+),"opener":\d+,"cause":"popup"', since, 15)
            buffers.append(len(buffers) + 1)
            current(since, len(buffers), len(buffers))
            log.wait(r'host event: \{"event":"title","tab":' + m.group(1) + r',"title":"fe B opener=yes"', since, 15)
            shows(BLUE, f"b-{len(buffers)}.png")
            time.sleep(0.5)
            none_of(since, "a blank-link or a new-tab for a popup", '"event":"blank-link"', '"cmd":"new-tab"')
            return m.group(1)

        c = {"log": log, "step": step, "inject": inject, "click": click, "current": current, "shows": shows,
             "buffers": buffers, "urls": urls, "back_to_1": back_to_1, "keys_for": keys_for, "none_of": none_of, "popup": popup}

        # The nest keeps the pointer where the last run left it: move it out and into the page first.
        inject("move:2,2", "wait:100", f"move:{g.bx + g.ww * 2 // 3},{g.by + g.wh // 3}", "wait:300")
        shows(RED, "start.png")
        steps(c)

        def quit_all():
            k = log.mark()
            inject(*keys_for(":q"), "key:del", "key:ret", "wait:200")
            code = proc.wait(timeout=30)
            if code != 0:
                raise Fail(f"web exited {code}")
            log.wait(r"engine host exited: exit status: 0", k, 5)
            return "web and its host exited 0"

        step("quit", quit_all)
    except Fail as e:
        results.append(("session " + name, False, str(e)))
        print(f"  FAIL [{name}] {e}", flush=True)
    finally:
        subprocess.run(["systemctl", "--user", "stop", f"{unit}.scope"], capture_output=True)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass


def steps_on(c):
    log, click, current, buffers, urls = c["log"], c["click"], c["current"], c["buffers"], c["urls"]

    def told():
        log.wait(r'command: \{"cmd":"set-focus-existing","on":true\}', 0, 5)
        log.wait(r"\] focusExisting true", 0, 5)
        return "shell sent set-focus-existing true; the host took it"

    c["step"]("T240 init.js sets focusExisting: the host is told", told)

    def first():
        k = log.mark()
        click("tob")
        tab = c["popup"](k, urls["b"])
        c["back_to_1"]()
        return f"window.open(B), no buffer has B: a popup as before (tab {tab}, buffer 2, window.opener kept)"

    c["step"]("T240 window.open, no buffer has the URL: a popup as before", first)

    def again():
        k = log.mark()
        click("tob")
        log.wait(r"popup from \d+: url=" + re.escape(urls["b"]) + r" gesture=1 noopener=0 "
                 r"disposition=CEF_WOD_NEW_FOREGROUND_TAB action=BlankLink", k, 10)
        log.wait(r'host event: \{"event":"blank-link","tab":\d+,"url":"' + re.escape(urls["b"]) + '"', k, 10)
        current(k, 2, len(buffers))
        log.wait(r"\] bar: NORMAL \| already open: \[2\] fe B opener=yes", k, 8)
        c["shows"](BLUE, "b-switched.png")
        time.sleep(1.0)
        c["none_of"](k, "the second click made a page", '"cmd":"new-tab"', '"event":"tab-created"')
        k = log.mark()
        c["inject"](*c["keys_for"](":b 1"), "key:del", "key:ret", "wait:300")
        current(k, 1, len(buffers))
        c["shows"](RED, "p-again.png")
        return "action=BlankLink, blank-link, buffer 2 shown with `already open: [2] fe B opener=yes`, no new page"

    c["step"]("T240 window.open to a URL a buffer shows: switch to it", again)

    def fragment():
        k = log.mark()
        click("tobx")
        c["popup"](k, urls["b"] + "#x")
        c["back_to_1"]()
        return "window.open(B#x): exact URL only, a popup as before (buffer 3)"

    c["step"]("T240 exact URL only: B#x is a popup as before", fragment)

    def middle():
        k = log.mark()
        click("tob", "mclick")
        log.wait(r'host event: \{"event":"open-link","tab":\d+,"url":"' + re.escape(urls["b"]) + '"', k, 10)
        buffers.append(len(buffers) + 1)
        current(k, len(buffers), len(buffers))
        c["shows"](BLUE, "b-middle.png")
        time.sleep(0.5)
        c["none_of"](k, "a middle-click", '"event":"blank-link"', "popup from")
        c["back_to_1"]()
        return f"middle-click: open-link, a new buffer {len(buffers)} although buffer 2 shows B"

    c["step"]("T105 a middle-click ignores the setting", middle)

    def new_popup():
        k = log.mark()
        click("popup")
        tab = c["popup"](k, urls["b"])
        if not any("disposition=CEF_WOD_NEW_POPUP action=Open" in l for l in log.lines[k:]):
            raise Fail("not a NEW_POPUP")
        return f"window.open(B, features) with B open: NEW_POPUP, a popup as before (tab {tab}, window.opener kept)"

    c["step"]("T240 a NEW_POPUP window is left alone even when a buffer has the URL", new_popup)


def steps_off(c):
    log, click = c["log"], c["click"]

    def twice():
        k0 = log.mark()
        for n in (2, 3):
            k = log.mark()
            click("tob")
            c["popup"](k, c["urls"]["b"])
            c["back_to_1"]()
        c["none_of"](0, "setting off", "set-focus-existing", "already open", "action=BlankLink")
        return f"two window.open(B) clicks: popups, buffers 2 and 3; no set-focus-existing sent (from line {k0})"

    c["step"]("T240 setting off: window.open always opens a popup", twice)


if __name__ == "__main__":
    sys.exit(main())
