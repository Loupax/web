#!/usr/bin/env python3
"""C-AUDIBLE live check: HTML <audio>, muted/unmuted toggle, detached new Audio(), silent video-only
MediaStream, Web Audio (OscillatorNode + silence holdoff while AudioContext stays running), iframe
audio + iframe removal, and an init.js keystroke (`ga`) cycling across multiple audible buffers.

    shell/test/c_audible_live.py --out .qwork/c-audible --inject .qwork/inject/release/inject

Runs in the headless nested dwl (tools/nest.sh) on a private D-Bus session bus, local pages only."""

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

SHELL = live.SHELL
WEB = live.WEB
PROBE = os.path.join(WEB, "tools/notify-probe")
Fail = live.Fail

INIT_JS = """\
web.map("n", "ga", () => {
  const audible = web.buffers.list().filter(b => b.audible);
  if (!audible.length) return web.cmd("echo audible:none");
  const idx = audible.findIndex(b => b.current);
  const next = audible[(idx + 1) % audible.length];
  web.cmd("b " + next.number);
});
web.command("AudibleState", () => {
  const s = web.buffers.list().map(b => b.number + ":" + (b.audible ? "1" : "0") + (b.current ? "*" : "")).join(",");
  web.cmd("echo state=" + s);
});
"""


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--web", default=os.path.join(SHELL, "target/debug/web"))
    ap.add_argument("--host-bin", default=os.path.join(WEB, "host-cef/target/debug/web-host-cef"))
    ap.add_argument("--inject", required=True)
    a = ap.parse_args()

    if not os.environ.get("C_AUDIBLE_PRIVATE_BUS"):
        env = dict(os.environ, C_AUDIBLE_PRIVATE_BUS="1")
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
    os.makedirs(os.path.join(config, "web", "profiles", "default"), exist_ok=True)
    with open(os.path.join(config, "web", "profiles", "default", "init.js"), "w") as f:
        f.write(INIT_JS)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/audible.html"

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)

    unit = f"web-c-audible-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin,
           f"{base}?mode=audio"]
    proc = subprocess.Popen(cmd, env=shell_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    log = live.Log(proc, os.path.join(out, "web.log"))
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

    def shot(name):
        p = os.path.join(out, name)
        subprocess.run(["grim", p], env=nest_env, check=True)
        return p

    try:
        log.wait(r'"title":"audible-audio"', timeout=60)
        g = livelib.settle(log, shot)
        cx, cy = g.ow // 2, g.oh // 2
        top_y = g.oh // 4
        bot_y = (g.oh * 3) // 4

        def inject(*cmds):
            subprocess.run([a.inject, str(g.ow), str(g.oh)] + list(cmds), env=nest_env, check=True)

        def command(line):
            k = log.mark()
            inject(*keys_for(":" + line), "key:del", "key:ret", "wait:200")
            return k

        def click(x, y):
            # Move slightly off-target first so newly mapped pages always receive a fresh enter.
            inject(f"move:{x - 10},{y - 10}", "wait:40", f"move:{x},{y}", "wait:80", "click:left", "wait:150")

        def open_mode(mode, tab):
            k = command(f"new {base}?mode={mode}")
            log.wait(r'"event":"load","tab":' + str(tab) + r',"phase":"end"', k, 20)
            time.sleep(0.3)
            return k

        def html_audio():
            # Initially no audible buffer: ga echoes audible:none.
            k = log.mark()
            inject(*keys_for("ga"), "wait:200")
            log.wait(r"echo: audible:none", k, 5)

            # Click 1: start <audio> -> audible true.
            k = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":1,"audible":true', k, 10)

            # Click 2: mute -> audible false.
            k = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":1,"audible":false', k, 10)

            # Click 3: unmute -> audible true (keep playing in background).
            k = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":1,"audible":true', k, 10)
            return "play -> mute -> unmute tracked on buffer 1"

        step("HTML <audio> play/mute/unmute", html_audio)

        def silent_video():
            k = open_mode("silent-video", 2)
            time.sleep(1.5)
            # Tab 1's 1-second looping WAV must NOT flicker audible=false across loop seeks.
            flickers = [l for l in list(log.lines)[k:] if '"event":"audible","tab":1,"audible":false' in l]
            if flickers:
                raise Fail(f"looping tab 1 flickered audible=false: {flickers}")
            k2 = command("AudibleState")
            log.wait(r"echo: state=1:1,2:0\*", k2, 10)
            return "video-only MediaStream stays audible=false; looping tab 1 stayed steady audible=true"

        step("Silent video-only MediaStream + steady looping audio", silent_video)

        def webaudio_and_cycle():
            open_mode("webaudio", 3)
            k2 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":3,"audible":true', k2, 10)

            # Now buffers 1 and 3 are audible, 2 is silent, 3 is current.
            k3 = command("AudibleState")
            log.wait(r"echo: state=1:1,2:0,3:1\*", k3, 10)

            # Press ga from 3 -> cycles to 1.
            k4 = log.mark()
            inject(*keys_for("ga"), "wait:250")
            log.wait(r"buffer 1 of 3 is current", k4, 10)

            # Press ga from 1 -> cycles to 3.
            k5 = log.mark()
            inject(*keys_for("ga"), "wait:250")
            log.wait(r"buffer 3 of 3 is current", k5, 10)

            # Switch to silent buffer 2, press ga -> jumps to 1, then ga -> 3.
            k6 = command("b 2")
            log.wait(r"buffer 2 of 3 is current", k6, 10)
            k7 = log.mark()
            inject(*keys_for("ga"), "wait:250")
            log.wait(r"buffer 1 of 3 is current", k7, 10)
            k8 = log.mark()
            inject(*keys_for("ga"), "wait:250")
            log.wait(r"buffer 3 of 3 is current", k8, 10)

            # Click on buffer 3 to stop oscillator while leaving AudioContext running -> silence holdoff clears audible.
            k9 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":3,"audible":false', k9, 10)
            return "Web Audio detected, ga cycled 3->1->3 and 2->1->3, silence holdoff cleared tab 3"

        step("Web Audio + ga cycling across multiple audible buffers + silence holdoff", webaudio_and_cycle)

        def detached_audio():
            open_mode("detached", 4)
            k2 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":4,"audible":true', k2, 10)
            k3 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":4,"audible":false', k3, 10)
            return "detached new Audio().play() and pause tracked"

        step("Detached new Audio() playback", detached_audio)

        def iframe_audio():
            open_mode("iframe", 5)
            # Click top half (inside iframe) -> parent tab 5 becomes audible.
            k2 = log.mark()
            click(cx, top_y)
            log.wait(r'"event":"audible","tab":5,"audible":true', k2, 10)
            # Click bottom half (remove iframe button) -> tab 5 becomes non-audible.
            k3 = log.mark()
            click(cx, bot_y)
            log.wait(r'"event":"audible","tab":5,"audible":false', k3, 10)
            # Only buffer 1 is still audible; ga jumps straight back to buffer 1.
            k4 = log.mark()
            inject(*keys_for("ga"), "wait:250")
            log.wait(r"buffer 1 of 5 is current", k4, 10)
            return "iframe audio detected, iframe removal cleared audible, ga jumped back to buffer 1"

        step("Iframe audio + iframe removal cleanup + ga to remaining audible buffer", iframe_audio)

        def mse_video():
            open_mode("mse-video", 6)
            # Click 1: synthesize WebM + play via MSE-in-Workers (MediaSourceHandle on video.srcObject).
            k2 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":6,"audible":true', k2, 15)

            # Click 2: dispatch network `stalled` while playing -> must stay audible past 500ms.
            k3 = log.mark()
            click(cx, cy)
            time.sleep(0.8)
            drops = [l for l in list(log.lines)[k3:] if '"event":"audible","tab":6,"audible":false' in l]
            if drops:
                raise Fail(f"network stalled cleared audible on playing MSE video: {drops}")

            # Click 3: pause -> audible false.
            k4 = log.mark()
            click(cx, cy)
            log.wait(r'"event":"audible","tab":6,"audible":false', k4, 10)
            return "MSE-in-Workers <video> (MediaSourceHandle srcObject) detected, survived stalled, cleared on pause"

        step("Audible MSE-in-Workers <video> + stalled immunity", mse_video)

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
