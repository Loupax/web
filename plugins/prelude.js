// Prelude: opinionated default setup for web (settings, mappings, :Cleanup, Sonar, and Hints).
//
// Install into ~/.config/web/lib/ with:
//   plugins/install.sh
//
// Usage in ~/.config/web/profiles/<profile>/init.js:
//   import { startPages } from "../../lib/prelude.js";

import web from "web:api";
import { setupHints } from "./hints.js";
import { startPages } from "./marks.js";
import { cleanupBuffers } from "./cleanup.js";
import { setupSonar } from "./sonar.js";

web.settings.leader = "<Space>";
web.buffers.focusExisting = true;
web.settings.incsearch = true;
web.settings.editor = ["foot", "-e", "nvim", "%s"];

web.map("n", ".", ":@:<CR>");
web.map("n", "<lt>", ":bp<CR>");
web.map("n", ">", ":bn<CR>");
web.map("n", "<C-^>", ":bufferAlternate<CR>");
web.map("i", "<C-^>", ":bufferAlternate<CR>");
web.map("n", "y", async () => {
  const r = await web.page.copy();
  web.cmd("echo " + (r.ok ? "Copied to clipboard" : (r.error || "nothing selected")));
});
web.map("n", "ya", async () => {
  web.page.selectAll();
  const r = await web.page.copy();
  web.page.clearSelection();
  web.cmd("echo " + (r.ok ? "Copied to clipboard" : (r.error || "nothing selected")));
});
web.map("n", "y%", ":let @+ = @%<CR>");
web.map("n", "ga", () => {
  const audible = web.buffers.list().filter(b => b.audible);
  if (!audible.length) return web.cmd("echo no audible buffer");
  const idx = audible.findIndex(b => b.current);
  web.cmd("b " + audible[(idx + 1) % audible.length].number);
});

web.command("Cleanup", (args) => cleanupBuffers(args.join("") || "8h"));
setupSonar();
setupHints();

export { startPages, cleanupBuffers };
