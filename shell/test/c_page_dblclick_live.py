#!/usr/bin/env python3
"""C-PAGE-DBLCLICK live check: a double click on page text selects the word under the pointer and a triple
click the paragraph, as in Chrome (KEYS.md T260-T261), in the headless nested dwl (web/tools/nest.sh), never
on the user's display. The test page (test/pages/dblclick.html) puts every mousedown's and mouseup's click
count (`event.detail`) and the page's selection in its title.

    web/shell/test/c_page_dblclick_live.py --out .qwork/c-dblclick --inject .qwork/inject/release/inject

Clicks use inject's `dclick` / `tclick` (presses 100 ms apart in one run): one `click` per inject run is ~600 ms
apart, past Chromium's 500 ms (the last step shows it).

Exit 0 when every step passed. Needs what test/live.py needs."""

import argparse
import functools
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True  # no __pycache__ in the source tree
import live  # noqa: E402
import livelib  # noqa: E402

SHELL = live.SHELL
WEB = live.WEB
Fail = live.Fail

TITLE = re.compile(r'"title":"dc (mousedown|mouseup) n=(\d+) detail=(\d+) t=(\d+) sel=([^"]*)"')
# Points (page coordinates) on the words of the first paragraph and on the second paragraph.
ALPHA = (70, 55)
GOLF = (615, 55)
KILO = (400, 215)
PARA1 = "alpha bravo charlie delta echo foxtrot golf hotel india juliet"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build web/tools/inject)")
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

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    page_url = f"http://127.0.0.1:{srv.server_address[1]}/dblclick.html"

    unit = f"web-c-dblclick-live-{os.getpid()}"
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
        log.wait(r'"title":"dc start"', timeout=60)
        geo = livelib.settle(log, shot)
        ow, oh, bx, by = geo.ow, geo.oh, geo.bx, geo.by
        print(f"output {ow}x{oh} at scale {geo.scale}, shell window {geo.ww}x{geo.wh}")

        def inject(*cmds):
            args = []
            for c in cmds:
                mm = re.fullmatch(r"move:(-?\d+),(-?\d+)", c)
                args.append(f"move:{int(mm[1]) + bx},{int(mm[2]) + by}" if mm else c)
            subprocess.run([a.inject, str(ow), str(oh)] + args, env=nest_env, check=True)

        def events(since):
            """[(type, detail, selection, timeStamp)] of the page's titles after `since`."""
            got = []
            for l in log.lines[since:]:
                m = TITLE.search(l)
                if m:
                    got.append((m[1], int(m[3]), urllib.parse.unquote(m[5]), int(m[4])))
            return got

        def clicks(xy, *cmds, n):
            """Move to `xy`, run `cmds` (one inject run) and return the page's events once it reported `n`
            mouseups."""
            k = log.mark()
            inject(f"move:{xy[0]},{xy[1]}", "wait:200", *cmds)
            return wait_ups(k, n)

        def wait_ups(k, n):
            end = time.monotonic() + 6
            while time.monotonic() < end:
                if sum(1 for e in events(k) if e[0] == "mouseup") >= n:
                    time.sleep(0.2)
                    return events(k)
                time.sleep(0.1)
            raise Fail(f"the page reported {events(k)}, wanted {n} mouseups")

        def downs(ev):
            return [d for t, d, *_ in ev if t == "mousedown"]

        def check(ev, n, want):
            if downs(ev) != list(range(1, n + 1)):
                raise Fail(f"click counts (event.detail of each mousedown) {downs(ev)}, wanted {list(range(1, n + 1))}; {ev}")
            sel = ev[-1][2].strip()
            if sel != want:
                raise Fail(f"selection {sel!r}, wanted {want!r}; {ev}")
            return f"event.detail {downs(ev)}, selection {sel!r}"

        def reset():
            # A single click on empty space, well after the last press, drops the selection and starts a new count.
            time.sleep(0.7)
            ev = clicks((850, 600), "click", "wait:100", n=1)
            time.sleep(0.7)
            if downs(ev) != [1] or ev[-1][2]:
                raise Fail(f"a single click on empty space: {ev}")

        def single():
            reset()
            return check(clicks(ALPHA, "click", "wait:100", n=1), 1, "")
        step("T260 single click: count 1, nothing selected", single)

        def double():
            reset()
            got = check(clicks(ALPHA, "dclick", "wait:100", n=2), 2, "alpha")
            # The shell's `y` (C-YANK, T183/T185) copies what the double click selected.
            k = log.mark()
            inject("key:y", "wait:300")
            log.wait(r"selection \d+ \d+ 5 chars", k)
            log.wait(r"\] bar: NORMAL \| Copied to clipboard", k)
            return got + "; y: the host's selection is 5 chars, Copied to clipboard"
        step("T260 double click selects the word; y copies it", double)

        def double_golf():
            reset()
            return check(clicks(GOLF, "dclick", "wait:100", n=2), 2, "golf")
        step("T260 double click on another word", double_golf)

        def triple():
            reset()
            return check(clicks(ALPHA, "tclick", "wait:100", n=3), 3, PARA1)
        step("T261 triple click selects the paragraph", triple)

        def triple_p2():
            reset()
            return check(clicks(KILO, "tclick", "wait:100", n=3), 3, "Second paragraph kilo lima mike")
        step("T261 triple click in the second paragraph", triple_p2)

        def slow():
            reset()
            ev = clicks(ALPHA, "click", "wait:900", "click", "wait:100", n=2)
            if downs(ev) != [1, 1] or ev[-1][2].strip():
                raise Fail(f"two clicks 900 ms apart: {ev}")
            return "two clicks 900 ms apart are two single clicks: nothing selected"
        step("T260 slow clicks are single clicks", slow)

        def two_runs():
            # The C3LIVE-REFRESH trap (the root cause of C-PAGE-DBLCLICK): one `click` per inject run, with the
            # usual waits around it, puts the presses ~600 ms apart, past Chromium's 500 ms: two single clicks.
            reset()
            k = log.mark()
            inject(f"move:{ALPHA[0]},{ALPHA[1]}", "wait:150", "click", "wait:300")
            inject(f"move:{ALPHA[0]},{ALPHA[1]}", "wait:150", "click", "wait:300")
            ev = wait_ups(k, 2)
            ts = [t for typ, _, _, t in ev if typ == "mousedown"]
            gap = ts[1] - ts[0]
            if gap <= 500 or downs(ev) != [1, 1] or ev[-1][2].strip():
                raise Fail(f"two inject runs: presses {gap} ms apart, {ev}")
            return f"presses {gap} ms apart (page timeStamps): event.detail {downs(ev)}, nothing selected; use dclick"
        step("T260 a click per inject run is too slow for a double click", two_runs)
    finally:
        subprocess.run(["systemctl", "--user", "stop", f"{unit}.scope"], capture_output=True)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
        srv.shutdown()

    failed = [r for r in results if not r[1]]
    print(f"{len(results) - len(failed)}/{len(results)} steps passed; log in {out}/web.log")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
