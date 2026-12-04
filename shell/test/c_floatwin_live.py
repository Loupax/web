#!/usr/bin/env python3
"""C-FLOATWIN live check (SCRIPTING.md "Text buffers and floating windows", KEYS.md T200-T206): an init.js
under a TEMPORARY XDG_CONFIG_HOME (in --out, never the user's ~/.config) maps `gf` to open a floating
window over the page; the window is drawn where its ratios say (border in the focused colour, the
selected row highlighted, grim screenshot), `j` goes to the window's onKey and not to the page, `:q`
closes the window (onClose runs) without quitting web, Esc closes a window again opened, and a click
outside closes it while a click inside does not. Local pages only (127.0.0.1), in the headless nested dwl
(web/tools/nest.sh), on a PRIVATE D-Bus session bus.

    web/shell/test/c_floatwin_live.py --out .qwork/c-floatwin --inject .qwork/inject/release/inject

Screenshots go into --out (never commit them). Exit 0 when every step passed. Needs what test/live.py
needs, and PIL."""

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
PROBE = os.path.join(WEB, "tools/notify-probe")
Fail = live.Fail
BAR_H = 24
ROW_H = 22  # config.rs PICKER_ROW_H
SEL_BG = (60, 72, 96)  # PICKER_SEL_BG
BORDER = (120, 200, 255)  # FLOAT_BORDER_FOCUSED
# The window's ratios of the page area.
GX, GY, GW, GH = 0.1, 0.1, 0.5, 0.4

INIT_JS = """\
const list = web.buffers.create({
  onKey: (k) => { if (k === "j") { web.cmd("echo float key j"); return true; } return false; },
});
list.setLines(["first line", "second line (selected)", "third line"]);
list.setSelected(1);
web.map("n", "gf", () => web.win.open(list, {
  x: GX, y: GY, width: GW, height: GH, title: "floatwin",
  onClose: () => web.cmd("echo float closed"),
}));
""".replace("GX", str(GX)).replace("GY", str(GY)).replace("GW", str(GW)).replace("GH", str(GH))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build web/tools/inject)")
    a = ap.parse_args()
    if not os.environ.get("C_FLOATWIN_PRIVATE_BUS"):
        env = dict(os.environ, C_FLOATWIN_PRIVATE_BUS="1")
        conf = os.path.join(PROBE, "private-bus.conf")
        os.execvpe("dbus-run-session", ["dbus-run-session", f"--config-file={conf}", "--", sys.executable, "-I"] + sys.argv, env)
    bus = os.environ.get("DBUS_SESSION_BUS_ADDRESS", "")
    if not bus or re.search(r"/run/user/\d+/bus", bus):
        print(f"refusing: not a private bus ({bus!r})", file=sys.stderr)
        return 2
    from PIL import Image

    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    state = os.path.join(out, "state")
    shutil.rmtree(state, ignore_errors=True)
    os.makedirs(state, mode=0o700)
    config = os.path.join(out, "config")
    os.makedirs(os.path.join(config, "web", "profiles", "default"), exist_ok=True)
    with open(os.path.join(config, "web", "profiles", "default", "init.js"), "w") as f:
        f.write(INIT_JS)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    hostport = f"127.0.0.1:{srv.server_address[1]}"
    start = f"http://{hostport}/pick.html"

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)

    unit = f"web-c-floatwin-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin, start]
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
        log.wait(r"init\.js: ran in \d+ ms", timeout=30)
        log.wait(r'"title":"[^"]+"', timeout=30)
        g = livelib.settle(log, shot)
        print(f"output {g.ow}x{g.oh} at scale {g.scale}, shell window {g.ww}x{g.wh} at {g.bx},{g.by}")
        ph = g.wh - BAR_H
        # The window's logical rectangle in the output (as float::win_rect).
        x0, y0 = g.bx + round(GX * g.ww), g.by + round(GY * ph)
        x1, y1 = g.bx + round((GX + GW) * g.ww), g.by + round((GY + GH) * ph)

        def inject(*cmds):
            subprocess.run([a.inject, str(g.ow), str(g.oh)] + list(cmds), env=nest_env, check=True)

        def command(line):
            k = log.mark()
            inject(*keys_for(":" + line), "key:del", "key:ret", "wait:200")
            return k

        def px(img, x, y):
            s = g.scale
            return img.getpixel((int(x * s), int(y * s)))[:3]

        def opened():
            k = log.mark()
            inject(*keys_for("gf"), "wait:400")
            log.wait(r"\] bar: FLOAT \| .* floats \[1\*\]", k, 10)
            img = Image.open(shot("open.png")).convert("RGB")
            edge = px(img, x0, (y0 + y1) / 2)
            sel = px(img, x1 - 4, y0 + 1 + ROW_H + ROW_H + ROW_H / 2)  # title row, first line, then the selected one
            if edge != BORDER:
                raise Fail(f"left border at ({x0},{(y0 + y1) / 2}) is {edge}, want {BORDER}")
            if sel != SEL_BG:
                raise Fail(f"selected row is {sel}, want {SEL_BG}")
            return f"drawn at {x0},{y0}..{x1},{y1}: border {edge}, selected row {sel}"

        step("T200 gf opens a focused floating window where its ratios say", opened)

        def isolation():
            k = log.mark()
            inject("key:j", "wait:300")
            log.wait(r"\] bar: FLOAT \| float key j floats \[1\*\]", k, 10)
            inject("key:i", "wait:200", "key:k", "wait:200")
            time.sleep(0.3)
            bad = [l for l in log.lines[k:] if "bar: INPUT" in l or "command: " in l]
            if bad:
                raise Fail(f"a key reached the page or changed the mode: {bad}")
            return "j went to onKey; i and k did nothing"

        step("T200 the focused window takes the keys", isolation)

        def quit_closes_window():
            k = command("q")
            log.wait(r"float 1: onClose", k, 10)
            log.wait(r"\] bar: NORMAL \| float closed", k, 10)
            time.sleep(0.5)
            if any("quit" in l and "command:" in l for l in log.lines[k:]):
                raise Fail("web asked the host to quit")
            if proc.poll() is not None:
                raise Fail("web exited")
            return ":q closed the window, onClose ran, web is still running"

        step("T204 :q closes the focused window, not web", quit_closes_window)

        def esc_closes():
            k = log.mark()
            inject(*keys_for("gf"), "wait:300")
            log.wait(r"floats \[2\*\]", k, 10)
            inject("key:esc", "wait:300")
            log.wait(r"float 2: onClose", k, 10)
            return "Esc closed window 2"

        step("T203 Esc closes the window", esc_closes)

        def clicks():
            k = log.mark()
            inject(*keys_for("gf"), "wait:300")
            log.wait(r"floats \[3\*\]", k, 10)
            k = log.mark()
            inject(f"move:{(x0 + x1) // 2},{(y0 + y1) // 2}", "click", "wait:300")
            time.sleep(0.3)
            if any("onClose" in l for l in log.lines[k:]):
                raise Fail("a click inside closed the window")
            inject(f"move:{x1 + 40},{y1 + 40}", "click", "wait:300")
            log.wait(r"float 3: onClose", k, 10)
            return "a click inside kept it; outside closed it"

        step("T205/T206 clicks inside and outside", clicks)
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
