#!/usr/bin/env python3
"""C-FIELDEDIT live check: `:fieldEdit` / INPUT's `<C-e>` edit the focused text field in an editor and
write the result back (KEYS.md T208-T217; PROTOCOL.md "Field edit"; issue #799), inside the headless
nested dwl (web/tools/nest.sh), never on the user's display.

    web/shell/test/c_field_edit_live.py --out .qwork/cfieldedit --inject .qwork/inject/release/inject \\
        --web .qwork/target-shell/debug/web --host-bin .qwork/target-host/debug/web-host-cef

The editor is a small script this test writes under --out (`editor.py`, never the user's editor or
terminal): it logs what it got (path, modes, text) to `editor.log` and does what `plan.json` says for the
field's text (append or replace, an exit status, waiting for a `release-<id>` file first). The page
(pages/fieldedit.html) reports its fields' `input` / `change` events (and a Ctrl-e keydown) in the title.
XDG_CONFIG_HOME is a temporary dir under --out; init.js sets `web.settings.editor` to the script. The
temp files go to the real `$XDG_RUNTIME_DIR/web/edit/` (the nest's Wayland socket is there too); the files
this run kept are deleted by name at the end. Exit 0 when every step passed."""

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
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import live  # noqa: E402
import livelib  # noqa: E402
from c3_live import keys_for  # noqa: E402

SHELL = live.SHELL
WEB = live.WEB
Fail = live.Fail
BAR = r"\] bar: "

# Field centres (pages/fieldedit.html: left 10, 300 wide).
FIELDS = {"t1": 25, "ta": 80, "ctl": 135, "pw": 175, "ro": 215, "a1": 255, "a2": 295, "same": 335, "nav": 375}
EMPTY = (700, 700)

EDITOR = r'''#!/usr/bin/env python3
# The C-FIELDEDIT live check's editor (c_field_edit_live.py): logs what it got, then does what
# plan.json says for the field's text.
import json, os, re, sys, time
d = os.path.dirname(os.path.abspath(__file__))
path = sys.argv[-1]
text = open(path, encoding="utf-8").read()
m = re.search(r"web-edit-\d+-(\d+)-[0-9a-f]{16}\.txt$", path)
sid = m[1] if m else "?"
st, ds = os.lstat(path), os.lstat(os.path.dirname(path))
with open(os.path.join(d, "editor.log"), "a") as f:
    f.write(json.dumps({"id": sid, "path": path, "argv": sys.argv[1:], "mode": oct(st.st_mode & 0o777),
                        "dir_mode": oct(ds.st_mode & 0o777), "text": text}) + "\n")
plan = json.load(open(os.path.join(d, "plan.json"))).get(text, {})
if plan.get("wait"):
    rel = os.path.join(d, "release-" + sid)
    end = time.time() + 60
    while not os.path.exists(rel) and time.time() < end:
        time.sleep(0.05)
if "replace" in plan or "append" in plan:
    new = plan["replace"] if "replace" in plan else text + plan["append"]
    with open(path, "w", encoding="utf-8") as f:
        f.write(new.replace("{id}", sid) + "\n")
sys.exit(plan.get("code", 0))
'''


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
    ed_dir = os.path.join(out, "editor")
    shutil.rmtree(ed_dir, ignore_errors=True)
    os.makedirs(ed_dir)
    editor = os.path.join(ed_dir, "editor.py")
    with open(editor, "w") as f:
        f.write(EDITOR)
    os.chmod(editor, 0o755)
    ed_log = os.path.join(ed_dir, "editor.log")
    init = os.path.join(profile, "init.js")
    editor_js = f"web.settings.editor = [{json.dumps(editor)}, \"%s\"];\n"
    with open(init, "w") as f:
        f.write(editor_js)

    def plan(p):
        with open(os.path.join(ed_dir, "plan.json"), "w") as f:
            json.dump(p, f)

    def release(sid):
        open(os.path.join(ed_dir, f"release-{sid}"), "w").close()

    def editor_runs():
        if not os.path.exists(ed_log):
            return []
        with open(ed_log) as f:
            return [json.loads(l) for l in f if l.strip()]

    kept = []  # files this run expects web to keep (deleted by name at the end)

    wl = subprocess.run([os.path.join(WEB, "tools/nest.sh")], check=True, capture_output=True, text=True).stdout.strip()
    nest_env = dict(os.environ, WAYLAND_DISPLAY=wl)
    nest_env.pop("DISPLAY", None)
    shell_env = dict(os.environ, WAYLAND_DISPLAY=wl, XDG_CONFIG_HOME=config)
    shell_env.pop("WAYLAND_SOCKET", None)
    shell_env.pop("DISPLAY", None)

    page_log = open(os.path.join(out, "pages.log"), "w", buffering=1)
    srv = live.Server(("127.0.0.1", 0), functools.partial(live.Pages, directory=os.path.join(HERE, "pages"), log=page_log))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    page_url = f"http://127.0.0.1:{srv.server_address[1]}/fieldedit.html"

    unit = f"web-cfieldedit-live-{os.getpid()}"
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
        log.wait(r'"title":"fe start"', timeout=60)
        geo = livelib.settle(log, shot)
        ow, oh, bx, by = geo.ow, geo.oh, geo.bx, geo.by

        def inject(*cmds):
            args = []
            for c in cmds:
                mm = re.fullmatch(r"move:(-?\d+),(-?\d+)", c)
                args.append(f"move:{int(mm[1]) + bx},{int(mm[2]) + by}" if mm else c)
            subprocess.run([a.inject, str(ow), str(oh)] + args, env=nest_env, check=True)

        def bar(pattern, since, timeout=8):
            return log.wait(BAR + pattern, since, timeout)

        def bar_now():
            for l in reversed(log.lines):
                if "] bar: " in l:
                    return l.split("bar: ", 1)[1]
            return ""

        def to_normal():
            if not bar_now().startswith("NORMAL"):
                inject("key:esc", "wait:60", "key:esc", "wait:400")
            if not bar_now().startswith("NORMAL"):
                raise Fail(f"Esc Esc left the bar at {bar_now()!r}")

        def click(xy):
            inject(f"move:{xy[0]},{xy[1]}", "wait:150", "click", "wait:300")

        def focus(field):
            """Click into `field` (INPUT)."""
            k = log.mark()
            click((160, FIELDS[field]))
            if not bar_now().startswith("INPUT"):
                bar("INPUT", k)

        def field_edit_line():
            to_normal()
            inject(*keys_for(":fieldEdit"), "key:ret", "wait:200")

        def title_has(entry, since, timeout=10):
            """Waits for a title whose recent events include `entry` (`id|what|urlencoded value`)."""
            return log.wait(r'"event":"title","tab":\d+,"title":"fe n=\d+ [^"]*' + re.escape(entry), since, timeout)

        def titles(since):
            return [l for l in log.lines[since:] if '"title":"fe n=' in l]

        def run_of(text, before, timeout=10):
            """The editor run (from editor.log) that got `text`, after the first `before` runs."""
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                runs = editor_runs()[before:]
                for r in runs:
                    if r["text"] == text:
                        return r
                time.sleep(0.05)
            raise Fail(f"no editor run got {text!r}: {editor_runs()[before:]}")

        enc = urllib.parse.quote

        # The first click into the page window activates it and may not reach the page.
        click(EMPTY)

        def ctrl_e_input():
            plan({"one": {"append": " edited"}})
            before = len(editor_runs())
            focus("t1")
            k = log.mark()
            inject("hold:c", "key:e", "release", "wait:200")
            r = run_of("one", before)
            if r["mode"] != "0o600" or r["dir_mode"] != "0o700":
                raise Fail(f"the file is {r['mode']} in a {r['dir_mode']} directory")
            if not r["path"].startswith(os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/nonexistent"), "web", "edit") + "/"):
                raise Fail(f"the file is at {r['path']}")
            title_has("t1|input:insertReplacementText|" + enc("one edited"), k)
            title_has("t1|change|" + enc("one edited"), k)
            bar(r"INPUT \| field updated", k)
            if any("t1|ctrl-e" in l for l in titles(k)):
                raise Fail("the page got the Ctrl-e")
            if os.path.exists(r["path"]):
                raise Fail(f"{r['path']} is still there after the write-back")
            logged = [l for l in log.lines[k:] if "one edited" in l and '"title"' not in l]
            if logged:
                raise Fail(f"the field's text is in the log: {logged}")
            return f"Ctrl-e in INPUT: {r['path']} ({r['mode']}, dir {r['dir_mode']}), input+change with 'one edited' (vim's trailing newline dropped), file removed, still INPUT"
        step("T208, T212, T214, T215: Ctrl-e round trip on an <input>", ctrl_e_input)

        def textarea_command():
            plan({"two\nlines": {"replace": "two\nlines\nthree"}})
            before = len(editor_runs())
            focus("ta")
            k = log.mark()
            field_edit_line()
            run_of("two\nlines", before)
            title_has("ta|change|" + enc("two\nlines\nthree"), k)
            bar(r"NORMAL \| field updated", k)
            return "Esc Esc (field keeps the focus), :fieldEdit: the textarea holds 'two\\nlines\\nthree'"
        step("T211: :fieldEdit from NORMAL on a <textarea>", textarea_command)

        def controlled():
            plan({"ctl": {"replace": "ctl new"}})
            before = len(editor_runs())
            focus("ctl")
            k = log.mark()
            inject("hold:c", "key:e", "release", "wait:200")
            run_of("ctl", before)
            title_has("ctl|input:insertReplacementText:native|" + enc("ctl new"), k)
            title_has("ctl|change|" + enc("ctl new"), k)
            return "an instance `value` property (React-style tracker) was bypassed: the input event sees a native change"
        step("controlled input: native setter, input + change", controlled)

        def refused():
            before = len(editor_runs())
            out_ = []
            focus("pw")
            k = log.mark()
            inject("hold:c", "key:e", "release", "wait:300")
            bar(r"INPUT \| web: :fieldEdit: refused: a password field", k)
            out_.append("password: refused")
            click((160, FIELDS["ro"]))  # a read-only field may not count as editable (no INPUT)
            k = log.mark()
            field_edit_line()
            bar(r"NORMAL \| web: :fieldEdit: the field is read-only", k)
            out_.append("readonly: refused")
            click(EMPTY)
            k = log.mark()
            field_edit_line()
            bar(r"NORMAL \| web: :fieldEdit: no text field focused", k)
            out_.append("nothing focused: refused")
            time.sleep(0.5)
            if len(editor_runs()) != before:
                raise Fail(f"an editor ran: {editor_runs()[before:]}")
            return "; ".join(out_) + "; no editor started"
        step("T211: password, read-only and no field are refused", refused)

        def unchanged_and_exit():
            plan({"same": {}})
            before = len(editor_runs())
            focus("same")
            k = log.mark()
            inject("hold:c", "key:e", "release", "wait:200")
            r = run_of("same", before)
            bar(r"INPUT \| field unchanged", k)
            plan({"same": {"replace": "not wanted", "code": 1}})
            k2 = log.mark()
            inject("hold:c", "key:e", "release", "wait:200")
            r2 = run_of("same", before + 1)
            bar(r"INPUT \| field edit cancelled \(exit 1\)", k2)
            time.sleep(0.5)
            if any("same|" in l for l in titles(k)):
                raise Fail(f"the page got events: {titles(k)}")
            for p in (r["path"], r2["path"]):
                if os.path.exists(p):
                    raise Fail(f"{p} is still there")
            return "quit without saving: 'field unchanged'; :cq (exit 1): 'field edit cancelled (exit 1)'; no input/change event; files removed"
        step("T213, T214: unchanged and non-zero exit leave the field alone", unchanged_and_exit)

        def concurrent():
            plan({"a1": {"append": " via {id}", "wait": True}, "a2": {"append": " via {id}", "wait": True}})
            before = len(editor_runs())
            focus("a1")
            inject("hold:c", "key:e", "release", "wait:200")
            s1 = run_of("a1", before)
            focus("a2")
            inject("hold:c", "key:e", "release", "wait:200")
            s2 = run_of("a2", before)
            focus("a1")
            inject("hold:c", "key:e", "release", "wait:200")
            s3 = [r for r in editor_runs()[before:] if r["text"] == "a1" and r["id"] != s1["id"]]
            end = time.monotonic() + 10
            while not s3 and time.monotonic() < end:
                time.sleep(0.05)
                s3 = [r for r in editor_runs()[before:] if r["text"] == "a1" and r["id"] != s1["id"]]
            if not s3:
                raise Fail("the second session on a1 never started")
            s3 = s3[0]
            paths = {s1["path"], s2["path"], s3["path"]}
            if len(paths) != 3:
                raise Fail(f"the files collide: {paths}")
            to_normal()
            k = log.mark()
            release(s2["id"])
            title_has("a2|change|" + enc(f"a2 via {s2['id']}"), k)
            release(s3["id"])
            title_has("a1|change|" + enc(f"a1 via {s3['id']}"), k)
            release(s1["id"])
            title_has("a1|change|" + enc(f"a1 via {s1['id']}"), k)
            for p in paths:
                if os.path.exists(p):
                    raise Fail(f"{p} is still there")
            return (f"sessions {s1['id']} (a1), {s2['id']} (a2), {s3['id']} (a1 again), 3 distinct files; released "
                    f"{s2['id']}, {s3['id']}, {s1['id']}: a2 = 'a2 via {s2['id']}', a1 = 'a1 via {s1['id']}' (last writer)")
        step("concurrent sessions route to their own fields", concurrent)

        def navigated():
            plan({"nav": {"append": " lost", "wait": True}})
            before = len(editor_runs())
            focus("nav")
            inject("hold:c", "key:e", "release", "wait:200")
            r = run_of("nav", before)
            to_normal()
            k = log.mark()
            inject(*keys_for(":refresh"), "key:ret")
            log.wait(r'"title":"fe start"', k, timeout=15)
            k = log.mark()
            release(r["id"])
            want = "web: :fieldEdit: field gone; saved at " + r["path"]
            bar(r"NORMAL \| " + re.escape(want), k)
            if not os.path.exists(r["path"]):
                raise Fail(f"{r['path']} was removed")
            kept.append(r["path"])
            with open(r["path"]) as f:
                got = f.read()
            if got != "nav lost\n":
                raise Fail(f"the kept file holds {got!r}")
            if not any(want in l and "bar:" not in l for l in log.lines[k:]):
                raise Fail("the path is not in the log")
            return f"reload while editing: {want!r}; the file holds the edit"
        step("T216: a reload mid-edit keeps the file and shows its path", navigated)

        def closed():
            plan({"nav": {"append": " closed", "wait": True}})
            before = len(editor_runs())
            focus("nav")
            inject("hold:c", "key:e", "release", "wait:200")
            r = run_of("nav", before)
            to_normal()
            k = log.mark()
            inject(*keys_for(":bd"), "key:ret", "wait:800")
            release(r["id"])
            want = "web: :fieldEdit: field gone; saved at " + r["path"]
            bar(r"NORMAL \| " + re.escape(want), k)
            if not os.path.exists(r["path"]):
                raise Fail(f"{r['path']} was removed")
            kept.append(r["path"])
            return f":bd while editing: {want!r}"
        step("T216: a killed buffer mid-edit keeps the file", closed)

        def unmapped():
            with open(init, "w") as f:
                f.write(editor_js + 'web.map("i", "<C-e>", null);\n')
            to_normal()
            k = log.mark()
            inject(*keys_for(":source"), "key:ret", "wait:300")
            bar(r"NORMAL \| sourced 1 file", k)
            k = log.mark()
            inject(*keys_for(":go " + page_url), "key:ret")
            log.wait(r'"title":"fe start"', k, timeout=15)
            time.sleep(0.5)
            before = len(editor_runs())
            focus("t1")
            k = log.mark()
            inject("hold:c", "key:e", "release", "wait:300")
            title_has("t1|ctrl-e|one", k)
            if len(editor_runs()) != before or any('"cmd":"field-read"' in l for l in log.lines[k:]):
                raise Fail("Ctrl-e still ran :fieldEdit")
            return "web.map(\"i\", \"<C-e>\", null), :source: the page's keydown saw Ctrl-e, no field-read"
        step("T217: web.map(\"i\", \"<C-e>\", null) gives Ctrl-e to the page", unmapped)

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
        for p in kept:
            try:
                os.remove(p)
            except FileNotFoundError:
                pass

    failed = [r for r in results if not r[1]]
    print(f"{len(results) - len(failed)}/{len(results)} steps passed; log in {out}/web.log")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
