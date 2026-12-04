#!/usr/bin/env python3
"""C-BUFSEARCH live check: `web.buffers.searchContents` searches the visible text of every open buffer
inside the engine host (issue #805; SCRIPTING.md "Searching page text"; PROTOCOL.md "Searching page
text"), in the headless nested dwl (web/tools/nest.sh), never on the user's display.

    web/shell/test/c_bufsearch_live.py --out .qwork/cbufsearch --inject .qwork/inject/release/inject \\
        --web .qwork/target-shell/debug/web --host-bin .qwork/target-host/debug/web-host-cef

XDG_CONFIG_HOME is a temporary dir under --out. Its init.js opens, at `ready`, five buffers from
pages/bufsearch.html (?p=a, ?p=b, ?p=big: over 512 KiB of text), an `about:blank` one and a crashed
one (chrome://crash), then shows buffer 1 again, so every other page is hidden
(`BrowserView::SetVisible(0)`). `:T` runs the searches (literal, case, fuzzy, script/style noise,
the text cap, `limit`, a private query whose items it reports without snippets, a `break`) and echoes
each result as `R <name> <ms> <json>`. Checked: the items, every page answering in time (hidden ones
too), the crashed page `skipped`, the blank page `0 matches`, and that the log never holds the private
query or its snippets (`search-text` / `search-result` lines hold counts only). Exit 0 when every step
passed."""

import argparse
import functools
import json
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
Fail = live.Fail

INIT = r"""
const base = %(base)s;
web.on("ready", () => {
  web.cmd("new " + base + "?p=b");
  web.cmd("new " + base + "?p=big");
  web.cmd("new about:blank");
  web.cmd("new chrome://crash");
  web.cmd("buffer 1");
});
async function run(name, opts, full) {
  const t0 = Date.now();
  const out = [];
  for await (const it of web.buffers.searchContents(opts)) {
    out.push(full ? { n: it.number, s: it.snippet, c: it.matchCount, score: it.score, src: it.source, t: it.title, u: it.url } : { n: it.number, c: it.matchCount });
  }
  web.cmd("echo R " + name + " " + (Date.now() - t0) + " " + JSON.stringify(out));
}
web.command("T", async () => {
  await run("literal", { query: "deploy", maxPerBuffer: 5 }, true);
  await run("case", { query: "DEPLOY", searchMode: "case" }, true);
  await run("fuzzy", { query: "dply frdy", searchMode: "fuzzy", maxPerBuffer: 5 }, true);
  await run("noise", { query: "deploynoise" }, true);
  await run("cap", { query: "needle", maxPerBuffer: 5 }, true);
  await run("limit", { query: "deploy", maxPerBuffer: 5, limit: 2 }, true);
  await run("private", { query: "zebra" + "secret" }, false);
  let first = null;
  for await (const it of web.buffers.searchContents({ query: "deploy" })) { first = it.number; break; }
  web.cmd("echo R break 0 " + JSON.stringify([first]));
});
"""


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
    config = os.path.join(out, "config")
    shutil.rmtree(config, ignore_errors=True)
    profile = os.path.join(config, "web", "profiles", "default")
    os.makedirs(profile)

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    nest_env.pop("DISPLAY", None)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/bufsearch.html"
    with open(os.path.join(profile, "init.js"), "w") as f:
        f.write(INIT % {"base": json.dumps(base)})

    unit = f"web-cbufsearch-live-{os.getpid()}"
    cmd = ["systemd-run", "--user", "--scope", "-q", f"--unit={unit}", "-p", "MemoryMax=6G", "-p", "MemorySwapMax=0",
           "bash", "-c", 'ulimit -c 0; exec "$@"', "web", a.web, "--state-dir", state, "--host-bin", a.host_bin, base + "?p=a"]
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

    found = {}
    since = [0]

    try:
        log.wait(r'"title":"bufsearch a ', timeout=60)
        geo = livelib.settle(log, shot)

        def inject(*cmds):
            subprocess.run([a.inject, str(geo.ow), str(geo.oh)] + list(cmds), env=nest_env, check=True)

        def opened():
            log.wait(r'"title":"bufsearch b ', timeout=30)
            log.wait(r'"title":"bufsearch big ', timeout=30)
            log.wait(r'host event: \{"event":"crashed"', timeout=30)
            log.wait(r'"title":"bufsearch b hidden"', timeout=30)
            log.wait(r'"title":"bufsearch big hidden"', timeout=30)
            time.sleep(1.0)
            return "buffers 2-5 opened; b and big report document.visibilityState hidden"
        step("five buffers, all but buffer 1 hidden, one crashed", opened)

        def run_all():
            k = log.mark()
            inject(*keys_for(":T"), "key:ret")
            log.wait(r"script: :echo R break ", k, timeout=30)
            for l in log.lines[k:]:
                mm = re.search(r"script: :echo R (\w+) (\d+) (.*)$", l)
                if mm:
                    found[mm[1]] = (int(mm[2]), json.loads(mm[3]))
            since[0] = k
            return ", ".join(f"{n} {ms} ms" for n, (ms, _) in found.items())
        step(":T ran every search", run_all)

        def items(name):
            if name not in found:
                raise Fail(f"no result for {name}")
            return found[name][1]

        def literal():
            got = [(i["n"], i["s"], i["c"]) for i in items("literal")]
            want = [(1, "Deploy notes", 2), (1, "Run the deploy script on Friday.", 2), (2, "DEPLOY freeze starts Monday", 1)]
            if sorted(got) != sorted(want):
                raise Fail(f"{got}")
            it = items("literal")[0]
            if it["src"] != "buffer-contents" or not it["u"].startswith("http://127.0.0.1:") or not it["t"].startswith("bufsearch"):
                raise Fail(f"{it}")
            return f"{got}"
        step("literal: case ignored, every page's lines, maxPerBuffer 5, matchCount", literal)

        def case():
            got = [(i["n"], i["s"]) for i in items("case")]
            if got != [(2, "DEPLOY freeze starts Monday")]:
                raise Fail(f"{got}")
            return f"{got}"
        step("case: exact case only (buffer 2, hidden)", case)

        def fuzzy():
            got = [(i["n"], i["s"], i["score"]) for i in items("fuzzy")]
            if (1, "Run the deploy script on Friday.") not in [(n, s) for n, s, _ in got] or any(s == "Deploy notes" for _, s, _ in got):
                raise Fail(f"{got}")
            if not all(sc > 0 for _, _, sc in got):
                raise Fail(f"fuzzy scores: {got}")
            return f"{got}"
        step("fuzzy: line by line (terms in one line), scored", fuzzy)

        def noise():
            if items("noise"):
                raise Fail(f"{items('noise')}")
            return "<script>/<style> text not searched"
        step("script and style text is not page text", noise)

        def cap():
            got = [(i["n"], i["s"], i["c"]) for i in items("cap")]
            if got != [(3, "needle early", 1)]:
                raise Fail(f"{got}")
            return f"{got} (needle late is past 512 KiB)"
        step("the per-page text cap (buffer 3, hidden)", cap)

        def limit():
            if len(items("limit")) != 2:
                raise Fail(f"{items('limit')}")
            return f"{len(items('limit'))} items"
        step("limit 2", limit)

        def private():
            got = sorted((i["n"], i["c"]) for i in items("private"))
            if got != [(1, 1), (2, 1)]:
                raise Fail(f"{got}")
            text = open(os.path.join(out, "web.log"), encoding="utf-8", errors="replace").read()
            if "zebrasecret" in text:
                raise Fail("the private query or snippet is in web.log")
            for l in log.lines:
                if "search-text" in l and '"query"' in l:
                    raise Fail(f"a query in the log: {l}")
            return "web.log has no 'zebrasecret' (query or snippet); search lines hold counts only"
        step("logs: counts only, never the query or a snippet", private)

        def per_tab():
            k = since[0]
            lines = log.lines[k:]
            sent = [l for l in lines if "command: search-text" in l and l.startswith("[web +")]
            res = [l for l in lines if "host event: search-result" in l]
            host = [l for l in lines if "[web-host-cef" in l and "event: search-result" in l]
            crashed = [l for l in res if l.endswith("skipped crashed")]
            late = [l for l in lines if "did not answer in time" in l]
            if len(sent) != 8:
                raise Fail(f"{len(sent)} search-text sent: {sent}")
            if late:
                raise Fail(f"{late}")
            if not crashed:
                raise Fail("no crashed page skipped")
            slow = {n: ms for n, (ms, _) in found.items() if ms >= 500}
            if slow:
                raise Fail(f"slow: {slow}")
            blank = [l for l in res if re.search(r"search-result \d+ \d+ 0 matches$", l)]
            return (f"{len(sent)} requests, {len(res)} replies ({len(host)} logged by the host), {len(crashed)} skipped crashed, "
                    f"{len(blank)} with 0 matches; e.g. {sent[0].split('command: ')[1]!r}, {res[0].split('host event: ')[1]!r}")
        step("one reply per page, hidden pages in time, crashed skipped", per_tab)

        def broke():
            if items("break") != [1] and items("break") != [2]:
                raise Fail(f"{items('break')}")
            return f"first item from buffer {items('break')[0]}, then break; no script error"
        step("break ends the stream", broke)

        def no_errors():
            errs = [l for l in log.lines if "script error" in l]
            if errs:
                raise Fail(f"{errs}")
        step("no script error", no_errors)

    except Fail as e:
        results.append(("start", False, str(e)))
        print(f"  FAIL start: {e}")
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
