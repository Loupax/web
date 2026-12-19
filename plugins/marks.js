// Marks: open start pages at launch and jump to them with '<mark> or :Command.
//
// Install into ~/.config/web/lib/ with:
//   plugins/install.sh
//
// Usage in ~/.config/web/profiles/<profile>/init.js:
//   import { startPages } from "../../lib/marks.js";
//   startPages([
//     { mark: "e", url: "https://example.com", command: "Example" },
//     { mark: "o", url: "https://example.org" },
//   ]);

import web from "web:api";
import { URL } from "web:url";

const host = u => URL.parse(u)?.hostname;

// Load the page and tag the buffer with its mark (bufferDescribe runs after go/new, on that buffer).
function open(p, verb = "new") {
  web.cmd(verb + " " + p.url);
  web.cmd("bufferDescribe '" + p.mark);
}

// The buffer marked 'x, else any buffer on that site, else open the page again.
function jump(p) {
  const bufs = web.buffers.list();
  const b = bufs.find(b => b.description === "'" + p.mark)
         ?? bufs.find(b => host(b.url) === host(p.url));
  if (b) web.cmd("b " + b.number);
  else open(p);
}

// pages: [{ mark, url, command? }] in :ls order. Opens them at start; 'mark and :command jump to them.
export function startPages(pages) {
  web.on("ready", () => {
    pages.forEach((p, i) => open(p, i === 0 ? "go" : "new"));   // the first one reuses the start buffer
  });
  for (const p of pages) {
    web.map("n", "'" + p.mark, () => jump(p), {"timeout": Infinity});
    if (p.command) web.command(p.command, () => jump(p));
  }
}
