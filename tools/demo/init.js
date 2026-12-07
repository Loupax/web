// Demo profile init.js for `web`
// Demonstrates QuickJS extendability: custom mappings, external editor, and the Sonar plugin.

import web from "web:api";
import { setupSonar } from "../../lib/sonar.js";

web.settings.leader = "<Space>";
web.settings.editor = ["__DEMO_EDITOR__", "%s"];

// Classic vim-style convenience mappings
web.map("n", "yy", ":let @+ = @%<CR>");
web.map("n", "<C-^>", ":bufferAlternate<CR>");

// Sonar: unified fuzzy finder + full-text buffer grep + live page previews
setupSonar({ searchMode: "fuzzy" });
