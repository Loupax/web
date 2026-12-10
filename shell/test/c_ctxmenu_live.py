#!/usr/bin/env python3
"""C-CTXMENU live check: `:contextMenu` triggers CEF's context menu on the current selection
(or caret / focused element) and lists all items in the shell's picker without showing any native
Chrome popup; mouse right-clicks stay suppressed (C-NOMENU).

    shell/test/c_ctxmenu_live.py --out .qwork/ctxmenu --inject .qwork/inject/release/inject
"""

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
Fail = live.Fail

BUTTONS = {name: (100, 25 + 40 * i) for i, name in enumerate(["para", "link", "input", "none"])}
CUSTOM_BOX = (330, 175)
PLAIN_BG = (700, 350)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build tools/inject)")
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    state = os.path.join(out, "state")
    shutil.rmtree(state, ignore_errors=True)
    os.makedirs(state, mode=0o700)

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    nest_env.pop("DISPLAY", None)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)
    desk = DesktopClipboard(False, nest_env, None)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    page_url = f"http://127.0.0.1:{srv.server_address[1]}/ctxmenu.html"

    unit = f"web-ctxmenu-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin, page_url]
    proc = subprocess.Popen(cmd, env=shell_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    log = live.Log(proc, os.path.join(out, "web.log"))
    results = []

    def step(name, fn):
        t0 = time.monotonic()
        try:
            detail = fn() or ""
            results.append((name, True, detail))
            print(f"  ok   {name} ({time.monotonic() - t0:.1f}s) {detail}")
        except Fail as e:
            results.append((name, False, str(e)))
            print(f"  FAIL {name}: {e}")

    def shot(name):
        p = os.path.join(out, name)
        subprocess.run(["grim", p], env=nest_env, check=True)
        return p

    try:
        log.wait(r'"title":"cm start"', timeout=60)
        geo = livelib.settle(log, shot)
        ow, oh, bx, by = geo.ow, geo.oh, geo.bx, geo.by

        def inject(*cmds):
            args = []
            for c in cmds:
                mm = re.fullmatch(r"move:(-?\d+),(-?\d+)", c)
                args.append(f"move:{int(mm[1]) + bx},{int(mm[2]) + by}" if mm else c)
            subprocess.run([a.inject, str(ow), str(oh)] + args, env=nest_env, check=True)

        def run_cmd(cmdline):
            inject(*keys_for(":" + cmdline), "key:enter")

        def wait_clip(want, timeout=6.0):
            end = time.monotonic() + timeout
            last = ""
            while time.monotonic() < end:
                last = desk.read()
                if last == want:
                    return last
                time.sleep(0.1)
            raise Fail(f"clipboard={last!r}, want {want!r}")

        def click_btn(name):
            since = log.mark()
            x, y = BUTTONS[name]
            inject(f"move:{x},{y}", "click")
            log.wait(rf'"title":"cm {name} n=\d+"', since, timeout=10)

        def step_para_copy():
            desk.write("before-para")
            click_btn("para")
            since = log.mark()
            run_cmd("contextMenu copy")
            line = log.wait(r"pick context menu \[\d+/\d+ of \d+\] item \d+ Copy\b", since, timeout=10)
            if "new_popup" in "\n".join(log.lines[since:]):
                raise Fail("native popup opened during :contextMenu")
            inject("key:enter")
            log.wait(r"context menu \d+: picked item \d+", since, timeout=10)
            got = wait_clip("Alpha beta gamma")
            return f"copied {got!r}; {line.strip()}"

        def step_link_copy():
            desk.write("before-link")
            click_btn("link")
            since = log.mark()
            run_cmd("contextMenu copy link")
            line = log.wait(r"pick context menu \[\d+/\d+ of \d+\] item \d+ Copy link address", since, timeout=10)
            inject("key:enter")
            log.wait(r"context menu \d+: picked item \d+", since, timeout=10)
            got = wait_clip("https://example.test/target")
            return f"copied {got!r}; {line.strip()}"

        def step_input_copy():
            desk.write("before-input")
            click_btn("input")
            # Clicking b-input focuses #inp (INPUT mode); escape to NORMAL to type :contextMenu.
            inject("key:esc", "wait:50", "key:esc")
            since = log.mark()
            run_cmd("contextMenu copy")
            line = log.wait(r"pick context menu \[\d+/\d+ of \d+\] item \d+ Copy\b", since, timeout=10)
            inject("key:enter")
            log.wait(r"context menu \d+: picked item \d+", since, timeout=10)
            got = wait_clip("editable")
            return f"copied {got!r}; {line.strip()}"

        def step_esc_cancels():
            click_btn("para")
            since = log.mark()
            run_cmd("contextMenu")
            log.wait(r"pick context menu \[\d+/\d+ of \d+\]", since, timeout=10)
            inject("key:esc")
            log.wait(r"context menu \d+: cancelled", since, timeout=10)
            return "cancelled cleanly"

        def step_rclick_suppressed_and_custom_works():
            since = log.mark()
            inject(f"move:{PLAIN_BG[0]},{PLAIN_BG[1]}", "rclick")
            log.wait(r"context menu: suppressed \(\d+ items cleared\)", since, timeout=10)
            if any("pick context menu" in l for l in log.lines[since:]):
                raise Fail("mouse right-click opened the picker")
            since2 = log.mark()
            inject(f"move:{CUSTOM_BOX[0]},{CUSTOM_BOX[1]}", "rclick")
            log.wait(r'"title":"cm custom n=\d+"', since2, timeout=10)
            return "plain rclick suppressed, custom contextmenu fired"

        step("selected text -> :contextMenu copy -> clipboard", step_para_copy)
        step("focused link -> :contextMenu copy link -> clipboard", step_link_copy)
        step("editable field selection -> :contextMenu copy -> clipboard", step_input_copy)
        step(":contextMenu -> Esc cancels callback", step_esc_cancels)
        step("mouse right-click stays suppressed and custom handler works", step_rclick_suppressed_and_custom_works)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
        srv.shutdown()
        page_log.close()

    ok = sum(1 for _, p, _ in results if p)
    print(f"\n{ok}/{len(results)} passed")
    sys.exit(0 if ok == len(results) else 1)


if __name__ == "__main__":
    main()
