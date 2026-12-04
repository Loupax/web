#!/usr/bin/env python3
"""C-FLOATPAGE live check (SCRIPTING.md "Page buffers in a floating window"; issue #804): an init.js under a
TEMPORARY XDG_CONFIG_HOME (in --out, never the user's ~/.config) defines commands that show page buffers in a
floating window. Two buffers, each a page of one colour (test/pages/floatpage.html): the window shows the
background buffer's picture (the live question of the issue: does a page the host hid keep its last
committed buffer? With CEF 156, no: a page hidden with BrowserView::SetVisible(false) commits a blank
white frame, so the shell asks the host to keep a previewed page drawing, `set-visible`), then the current
buffer's (drawn full size behind and scaled in the window), then
`contain`, a text buffer, a buffer opened and hidden at once, a killed buffer (placeholder) and an unknown
number (TypeError). Pixels are read from grim shots and from the shell's own probe (WEB_PROBE) inside the
window's interior. Local pages only (127.0.0.1), in the headless nested dwl (web/tools/nest.sh), on a PRIVATE
D-Bus session bus.

    web/shell/test/c_floatpage_live.py --out .qwork/c-floatpage --inject .qwork/inject/release/inject

Screenshots go into --out (never commit them). Exit 0 when every step passed; the report says what the
background page showed. Needs what test/live.py needs, and PIL."""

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
RED, BLUE, GREEN = "d02020", "2060d0", "20a040"
# The window's ratios of the page area.
GX, GY, GW, GH = 0.5, 0.05, 0.45, 0.6

INIT_JS = """\
let w = null;
const txt = web.buffers.create();
txt.setLines(["a text buffer"]);
const geom = { x: GX, y: GY, width: GW, height: GH, title: "pv", focusable: false, enter: false };
web.command("Pv", (a) => {
  const n = Number(a[0]);
  const preview = { fit: a[1] || "crop" };
  if (a[2]) preview.scale = Number(a[2]);
  try {
    if (!w) w = web.win.open(n, Object.assign({ preview, interactive: false }, geom));
    else { w.setBuffer(n); w.update({ preview }); }
    web.cmd("echo pv ok " + n);
  } catch (e) { web.cmd("echo pv err " + e.name + " " + e.message); }
});
web.command("Pt", () => { w.setBuffer(txt); web.cmd("echo pv text"); });
web.command("Pc", () => { if (w) w.close(); w = null; web.cmd("echo pv closed"); });
web.command("NewHidden", (a) => { web.cmd("new " + a[0]); web.cmd("b 1"); });
web.command("Pi", (a) => {
  try { web.win.open(Number(a[0]), Object.assign({}, geom, { focusable: true, enter: true })); web.cmd("echo pi ok"); }
  catch (e) { web.cmd("echo pi err " + e.name + " " + e.message); }
});
""".replace("GX", str(GX)).replace("GY", str(GY)).replace("GW", str(GW)).replace("GH", str(GH))


def near(a, b, tol=12):
    return all(abs(x - y) <= tol for x, y in zip(a, b))


def rgb(hexs):
    return tuple(int(hexs[i:i + 2], 16) for i in (0, 2, 4))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True, help="the inject binary (build web/tools/inject)")
    a = ap.parse_args()
    if not os.environ.get("C_FLOATPAGE_PRIVATE_BUS"):
        env = dict(os.environ, C_FLOATPAGE_PRIVATE_BUS="1")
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

    def url(c):
        return f"http://{hostport}/floatpage.html?c={c}"

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    # The probe: a 16x16 square inside the window's interior, in shell-window coordinates, assuming the
    # shell window fills the nested output inside dwl's border (checked after it settled).
    reg = os.path.join(os.path.dirname(WEB), ".qwork", "nest")
    with open(os.path.join(reg, "size")) as f:
        nw, nh = (int(v) - 4 for v in f.read().strip().split("x"))  # dwl draws a 2 px border round the shell window
    nph = nh - BAR_H
    probe_x = round(GX * nw) + 1 + 20
    probe_y = round(GY * nph) + 1 + ROW_H + 20
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config, WEB_PROBE=f"{probe_x},{probe_y},16,16")
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)

    unit = f"web-c-floatpage-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin, url(RED)]
    proc = subprocess.Popen(cmd, env=shell_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    log = live.Log(proc, os.path.join(out, "web.log"))
    results = []
    findings = []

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
        log.wait(r'"title":"fp ' + RED, timeout=30)
        g = livelib.settle(log, shot)
        print(f"output {g.ow}x{g.oh} at scale {g.scale}, shell window {g.ww}x{g.wh} at {g.bx},{g.by}")
        probe_ok = (g.ww, g.wh) == (nw, nh)
        ph = g.wh - BAR_H
        x0, y0 = g.bx + round(GX * g.ww), g.by + round(GY * ph)
        x1, y1 = g.bx + round((GX + GW) * g.ww), g.by + round((GY + GH) * ph)
        ix, iy = x0 + 1, y0 + 1 + ROW_H  # the interior's top-left corner

        def inject(*cmds):
            subprocess.run([a.inject, str(g.ow), str(g.oh)] + list(cmds), env=nest_env, check=True)

        def command(line):
            k = log.mark()
            inject(*keys_for(":" + line), "key:del", "key:ret", "wait:200")
            return k

        def px(img, x, y):
            s = g.scale
            return img.getpixel((int(x * s), int(y * s)))[:3]

        def probe_after(k, want, frames=3):
            """The probe's last entry after mark k: every pixel of the square near `want`."""
            if not probe_ok:
                return "probe skipped (window is not the whole output)"
            end = time.monotonic() + 5
            while time.monotonic() < end:
                lines = [l for l in log.lines[k:] if "probe: frame" in l]
                if len(lines) >= frames:
                    m = re.search(r"min (\d+),(\d+),(\d+) max (\d+),(\d+),(\d+)", lines[-1])
                    if m:
                        lo, hi = tuple(int(v) for v in m.groups()[:3]), tuple(int(v) for v in m.groups()[3:])
                        if near(lo, want) and near(hi, want):
                            return f"probe {lo}..{hi}"
                time.sleep(0.1)
            raise Fail(f"probe at {probe_x},{probe_y}: last {lines[-1:] if lines else 'none'}, want {want}")

        def open_blue():
            k = command("new " + url(BLUE))
            log.wait(r"buffer 2 shown: page window of tab", k, 15)
            log.wait(r'"title":"fp ' + BLUE, k, 15)
            time.sleep(1.0)
            img = Image.open(shot("two.png")).convert("RGB")
            p = px(img, 20, 20)
            if not near(p, rgb(BLUE)):
                raise Fail(f"buffer 2's page is {p}, want #{BLUE}")
            return "buffer 2 (blue) current, buffer 1 (red) hidden by the host"

        step("setup: two buffers", open_blue)

        def background():
            time.sleep(1.0)  # buffer 1 has been hidden for a while
            k = command("Pv 1")
            log.wait(r"pv ok 1", k, 10)
            m = log.wait(r"float \d+: page buffer 1: (.*)", k, 10)
            findings.append(f"background buffer 1 (hidden by the host): {m[1]}")
            time.sleep(0.5)
            img = Image.open(shot("background.png")).convert("RGB")
            inside = px(img, ix + 20, iy + 20)
            behind = px(img, 20, 20)
            if not m[1].startswith("picture"):
                raise Fail(f"the hidden page has no picture: {m[1]} (window pixel {inside})")
            if not near(inside, rgb(RED)):
                raise Fail(f"window interior is {inside}, want buffer 1's #{RED}")
            if not near(behind, rgb(BLUE)):
                raise Fail(f"the page behind is {behind}, want #{BLUE}")
            return f"{m[1]}; interior {inside}, page behind {behind}; " + probe_after(k, rgb(RED))

        step("a hidden background buffer keeps its picture", background)

        def current():
            k = command("Pv 2")
            log.wait(r"pv ok 2", k, 10)
            m = log.wait(r"float \d+: page buffer 2: (picture.*)", k, 10)
            time.sleep(0.5)
            img = Image.open(shot("current.png")).convert("RGB")
            inside = px(img, ix + 20, iy + 20)
            behind = px(img, 20, 20)
            if not near(inside, rgb(BLUE)) or not near(behind, rgb(BLUE)):
                raise Fail(f"interior {inside}, behind {behind}, want both #{BLUE}")
            # Crop at 0.5: the page's picture ends at half the page height; below it, the window's own colour.
            below = px(img, ix + 20, iy + ph * 0.5 + 20)
            if near(below, rgb(BLUE)) and y1 > iy + ph * 0.5 + 30:
                raise Fail(f"below the half-size picture is still the page's colour {below}")
            return f"{m[1]}; interior {inside}, below the picture {below}; " + probe_after(k, rgb(BLUE))

        step("the current buffer, scaled 0.5 and cut (crop)", current)

        def contain():
            k = command("Pv 2 contain")
            log.wait(r"float \d+: page buffer 2: picture .*Contain", k, 10)
            time.sleep(0.5)
            img = Image.open(shot("contain.png")).convert("RGB")
            mid = px(img, (x0 + x1) / 2, (iy + y1) / 2)
            if not near(mid, rgb(BLUE)):
                raise Fail(f"centre of the interior is {mid}, want #{BLUE}")
            # The interior is narrower than the page's shape, so the page is fitted to its width and centred:
            # the band at the top of the interior is the window's own colour.
            top = px(img, (x0 + x1) / 2, iy + 3)
            if near(top, rgb(BLUE)):
                raise Fail(f"no letterbox band at the top of the interior ({top})")
            return f"centre {mid}, band at the top {top}"

        step("contain fits the whole page, centred", contain)

        def text():
            k = command("Pt")
            log.wait(r"pv text", k, 10)
            time.sleep(0.5)
            img = Image.open(shot("text.png")).convert("RGB")
            inside = px(img, ix + 200, iy + ROW_H + 10)
            if near(inside, rgb(BLUE)) or near(inside, rgb(RED)):
                raise Fail(f"the text buffer's window still shows a page there ({inside})")
            k = command("Pv 1")
            log.wait(r"float \d+: page buffer 1: picture", k, 10)
            return f"text buffer drawn ({inside}), then back to buffer 1's picture"

        step("setBuffer switches between a text buffer and a page buffer", text)

        def new_hidden():
            k = command("NewHidden " + url(GREEN))
            log.wait(r"tab \d+ is buffer 3's page", k, 15)
            log.wait(r"buffer 1 of 3 is current", k, 15)
            time.sleep(2.0)
            k = command("Pv 3")
            log.wait(r"pv ok 3", k, 10)
            m = log.wait(r"float \d+: page buffer 3: (.*)", k, 10)
            findings.append(f"buffer 3 opened and hidden at once: {m[1]}")
            time.sleep(0.5)
            img = Image.open(shot("newhidden.png")).convert("RGB")
            inside = px(img, ix + 20, iy + 20)
            if m[1].startswith("picture"):
                return f"{m[1]}; interior {inside}"
            if near(inside, rgb(GREEN)):
                raise Fail(f"placeholder logged but the page's colour is drawn {inside}")
            return f"{m[1]} (placeholder drawn, {inside})"

        step("a buffer opened and hidden at once", new_hidden)

        def killed():
            k = command("bd 3")
            m = log.wait(r"float \d+: page buffer 3: (placeholder .*closed.*)", k, 10)
            log.wait(r"host event: .*tab-closed", k, 10)
            time.sleep(0.5)
            errors = [l for l in log.lines[k:] if "set-visible" in l and "error" in l]
            if errors:
                raise Fail(f"the host refused a set-visible: {errors}")
            return m[1]

        step("a killed buffer leaves a placeholder", killed)

        def unknown():
            k = command("Pv 99")
            m = log.wait(r"pv err (.*)", k, 10)
            if "TypeError" not in m[1] or "99" not in m[1]:
                raise Fail(f"want a TypeError naming 99, got {m[1]}")
            return m[1]

        step("an unknown buffer number throws TypeError", unknown)

        def closed():
            k = command("Pv 2")
            log.wait(r"float \d+: page buffer 2: picture", k, 10)
            k = command("Pc")
            log.wait(r"pv closed", k, 10)
            # Buffer 2 is not the current one (buffer 1 is, after NewHidden): the host hides it again.
            log.wait(r'command: \{"cmd":"set-visible","tab":\d+,"visible":false\}', k, 10)
            m = log.wait(r"web-host-cef .*tab (\d+) kept hidden", k, 10)
            return f"set-visible false sent, tab {m[1]} hidden by the host"

        step("closing the window lets the host hide the page again", closed)

        def interactive():
            # C-PICK-MIGRATE (#818 review): `interactive` (the default) puts buffer 2's live page in the window's
            # interior; buffer 2 is current while the window has the keyboard, Esc keeps it, `:q` closes it.
            k = command("Pi 2")
            log.wait(r"pi ok", k, 10)
            m = log.wait(r"interactive page windows: \[float \d+ at (.*)\]", k, 10)
            log.wait(r"\] bar: NORMAL \|.* floats \[\d+\*\]", k, 10)
            time.sleep(1.0)
            img = Image.open(shot("interactive.png")).convert("RGB")
            inside = px(img, ix + 20, iy + 20)
            behind = px(img, 20, 20)
            if not near(inside, rgb(BLUE)) or not near(behind, rgb(RED)):
                raise Fail(f"interior {inside} (want #{BLUE}), behind {behind} (want #{RED})")
            k = log.mark()
            inject("key:esc", "wait:500")
            if any(re.search(r"\] bar: (?!.* floats \[)", l) for l in log.lines[k:]):
                raise Fail("Esc closed the interactive window")
            k = command("q")
            log.wait(r"interactive page windows: \[\]", k, 10)
            if any("quitting" in l for l in log.lines[k:]):
                raise Fail(":q quit web")
            time.sleep(0.8)
            img = Image.open(shot("interactive-closed.png")).convert("RGB")
            after = px(img, ix + 20, iy + 20)
            if not near(after, rgb(RED)):
                raise Fail(f"after :q the page area there is {after}, want buffer 1's #{RED}")
            return f"live page at {m[1]}: interior {inside}, behind {behind}; Esc kept it; :q closed it ({after})"

        step("an interactive window shows the live page; Esc keeps it, :q closes it", interactive)
    finally:
        subprocess.run(["systemctl", "--user", "stop", f"{unit}.scope"], capture_output=True)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
        srv.shutdown()

    for f in findings:
        print(f"finding: {f}")
    failed = [r for r in results if not r[1]]
    print(f"{len(results) - len(failed)}/{len(results)} steps passed; log in {out}/web.log")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
