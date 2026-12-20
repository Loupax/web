// Cleanup: close stale buffers (skipping current, audible, unread, and marked buffers).
//
// Install into ~/.config/web/lib/ with:
//   plugins/install.sh
//
// Usage in ~/.config/web/profiles/<profile>/init.js:
//   import { cleanupBuffers } from "../../lib/cleanup.js";
//   web.command("Cleanup", (args) => cleanupBuffers(args.join("") || "8h"));

import web from "web:api";
const UNITS = { s: 1_000, m: 60_000, h: 3_600_000, d: 86_400_000, w: 604_800_000 };

function parseDurationMs(input) {
  const s = (input || "").replace(/\s+/g, "").toLowerCase();
  let total = 0;
  let matched = 0;
  for (const m of s.matchAll(/(\d+(?:\.\d+)?)([smhdw])/g)) {
    total += Number(m[1]) * UNITS[m[2]];
    matched += m[0].length;
  }
  return s && matched === s.length ? total : null;
}

export function cleanupBuffers(duration = "8h", by = "lastActiveAt") {
  const maxAgeMs = parseDurationMs(duration);
  if (maxAgeMs === null) {
    return web.cmd("echo usage: :Cleanup 30m|8h|24d");
  }
  const cutoff = Date.now() - maxAgeMs;
  let killed = 0;

  for (const b of web.buffers.list()) {
    if (b.current || b.audible || b.unread > 0) continue;
    if (/^'\S(?:\s|$)/.test(b.description.trim())) continue;
    if (b[by] < cutoff) {
      web.cmd("bd " + b.number);
      killed++;
    }
  }

  web.cmd(`echo cleaned up ${killed} buffer(s) older than ${duration}`);
}
