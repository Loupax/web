#!/usr/bin/env python3
"""Minimal local HTTP forward proxy that serves the curated demo pages.

Passed to `web --proxy 127.0.0.1:<port>` so the browser displays clean URLs
like `http://docs.demo/architecture` without port numbers or external network
traffic.
"""

import argparse
import http.server
import json
import os
import socketserver
from urllib.parse import urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
PAGES = os.path.join(HERE, "pages")

ROUTES = {
    ("docs.demo", "/"): "docs_architecture.html",
    ("docs.demo", "/architecture"): "docs_architecture.html",
    ("docs.demo", "/rendering"): "docs_rendering.html",
    ("docs.demo", "/scripting"): "docs_architecture.html",
    ("docs.demo", "/keymap"): "docs_architecture.html",
    ("notes.demo", "/"): "notes_issue.html",
    ("notes.demo", "/issue/42"): "notes_issue.html",
    ("ci.demo", "/"): "ci_pipelines.html",
    ("ci.demo", "/pipelines"): "ci_pipelines.html",
    ("ci.demo", "/artifacts"): "ci_artifacts.html",
    ("wiki.demo", "/"): "wiki_modal.html",
    ("wiki.demo", "/modal-browsing"): "wiki_modal.html",
}


class ThreadingHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def make_handler(signal_file: str):
    class DemoProxyHandler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _send(self, code: int, content_type: str, body: bytes):
            self.send_response(code)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            parts = urlsplit(self.path)
            host = (parts.hostname or self.headers.get("Host", "").split(":")[0]).lower()
            path = parts.path or "/"

            if host == "ci.demo" and path == "/__signal":
                data = {"notify": 0, "popup": 0}
                if signal_file and os.path.exists(signal_file):
                    try:
                        with open(signal_file, "r", encoding="utf-8") as f:
                            data = json.load(f)
                    except Exception:
                        pass
                self._send(200, "application/json", json.dumps(data).encode("utf-8"))
                return

            if path == "/favicon.ico":
                self._send(204, "image/x-icon", b"")
                return

            filename = ROUTES.get((host, path))
            if not filename:
                filename = ROUTES.get((host, "/"))
            if not filename:
                self._send(404, "text/plain; charset=utf-8", f"Not found: {host}{path}\n".encode())
                return

            with open(os.path.join(PAGES, filename), "rb") as f:
                body = f.read()
            self._send(200, "text/html; charset=utf-8", body)

        def do_CONNECT(self):
            # Refuse external HTTPS tunnels cleanly so nothing leaves the demo sandbox.
            self.send_response(403, "Demo proxy only serves local *.demo pages")
            self.send_header("Content-Length", "0")
            self.send_header("Connection", "close")
            self.end_headers()

    return DemoProxyHandler


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--signal-file", default="")
    ap.add_argument("--port-file", default="")
    args = ap.parse_args()

    srv = ThreadingHTTPServer(("127.0.0.1", args.port), make_handler(args.signal_file))
    port = srv.server_address[1]
    if args.port_file:
        with open(args.port_file, "w", encoding="utf-8") as f:
            f.write(str(port))
    print(port, flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
