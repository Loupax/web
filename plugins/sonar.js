// Sonar: unified fuzzy/literal finder with live read-only page previews for web.
//
// Install into ~/.config/web/lib/ with:
//   plugins/install.sh
//
// Usage in ~/.config/web/profiles/<profile>/init.js:
//   import { setupSonar } from "../../lib/sonar.js";
//   web.settings.leader = "<Space>";
//   setupSonar();                      // defaults to searchMode: "literal" (case-insensitive)
//   // setupSonar({ searchMode: "fuzzy" });

import web from "web:api";
import { URL } from "web:url";

const SOURCES = ["all", "buffers", "grep", "bookmarks", "history"];

const COLORS = {
  buffers: "#7aa2f7",
  "buffer-contents": "#9ece6a",
  bookmarks: "#e0af68",
  history: "#888888",
  dim: "#8a8a8a",
  title: "#e5e5e5",
  accent: "#7dcfff",
};

let activeClose = null;

function hostOf(url) {
  return URL.parse(url)?.hostname || url || "";
}

function formatDate(ms) {
  if (!ms) return "";
  try {
    return new Date(ms).toISOString().replace("T", " ").slice(0, 16);
  } catch {
    return "";
  }
}

function formatRow(item) {
  if (item.source === "buffers") {
    const flags = (item.current ? "*" : "") + (item.alternate ? "#" : "");
    const desc = item.description ? ` (${item.description})` : "";
    return [
      { text: `[buf ${item.number}${flags}] `, fg: COLORS.buffers },
      { text: (item.title || item.url || "(untitled)") + desc, fg: COLORS.title },
      { text: "  " + hostOf(item.url), fg: COLORS.dim },
    ];
  }
  if (item.source === "buffer-contents") {
    return [
      { text: `[grep ${item.number}] `, fg: COLORS["buffer-contents"] },
      { text: item.snippet || "", fg: COLORS.title },
      { text: `  — ${item.title || hostOf(item.url)}`, fg: COLORS.dim },
    ];
  }
  if (item.source === "bookmarks") {
    return [
      { text: "[bmk] ", fg: COLORS.bookmarks },
      { text: item.title || item.url, fg: COLORS.title },
      { text: "  " + hostOf(item.url), fg: COLORS.dim },
    ];
  }
  return [
    { text: "[hist] ", fg: COLORS.history },
    { text: item.title || item.url, fg: COLORS.title },
    { text: "  " + hostOf(item.url), fg: COLORS.dim },
  ];
}

function formatTextPreview(item) {
  if (!item) {
    return [[{ text: "No results", fg: COLORS.dim }]];
  }
  const lines = [];
  const label = {
    buffers: `Open buffer #${item.number}`,
    "buffer-contents": `Match in buffer #${item.number}`,
    bookmarks: "Bookmark",
    history: "History",
  }[item.source] || item.source;

  lines.push([{ text: label, fg: COLORS[item.source] || COLORS.accent }]);
  lines.push([]);
  lines.push([{ text: "Title", fg: COLORS.dim }]);
  lines.push([{ text: item.title || "(untitled)", fg: COLORS.title }]);
  lines.push([]);
  lines.push([{ text: "URL", fg: COLORS.dim }]);
  lines.push([{ text: item.url || "", fg: COLORS.accent }]);

  if (item.source === "history") {
    lines.push([]);
    lines.push([
      { text: `Visits: ${item.visits ?? 0}`, fg: COLORS.dim },
      { text: item.lastVisit ? `   Last: ${formatDate(item.lastVisit)}` : "", fg: COLORS.dim },
    ]);
  }
  if (item.source === "buffer-contents" && item.snippet) {
    lines.push([]);
    lines.push([{ text: `Snippet (${item.matchCount} match${item.matchCount === 1 ? "" : "es"})`, fg: COLORS.dim }]);
    lines.push([{ text: item.snippet, fg: COLORS.title }]);
  }
  return lines;
}

export function openSonar(initialSource = "all", { searchMode = "literal" } = {}) {
  if (activeClose) {
    activeClose();
    return;
  }

  let sourceIdx = Math.max(0, SOURCES.indexOf(initialSource));
  let items = [];
  let sel = 0;
  let gen = 0;
  let closed = false;
  let previewFit = "crop";
  let lastPreviewKey = null;
  let activeIters = [];

  const resultsBuf = web.buffers.create();
  const previewBuf = web.buffers.create();

  function cancelSearches() {
    for (const it of activeIters) {
      try {
        it.return?.();
      } catch {}
    }
    activeIters = [];
  }

  function currentSource() {
    return SOURCES[sourceIdx];
  }

  function updateTitles() {
    if (closed) return;
    const src = currentSource();
    resultsWin.update({ title: `Sonar [${src}] (${items.length})` });
    const item = items[sel];
    if (item && (item.source === "buffers" || item.source === "buffer-contents")) {
      const extra = item.source === "buffer-contents" ? ` — ${item.snippet}` : "";
      previewWin.update({ title: `Preview [${previewFit}] #${item.number}${extra}` });
    } else {
      previewWin.update({ title: "Preview" });
    }
  }

  function updatePreview() {
    if (closed) return;
    const item = items[sel] ?? null;
    const isPage = item && (item.source === "buffers" || item.source === "buffer-contents");
    const key = isPage
      ? `page:${item.number}:${previewFit}`
      : `text:${item?.source ?? "none"}:${item?.url ?? ""}:${item?.snippet ?? ""}`;

    if (key !== lastPreviewKey) {
      lastPreviewKey = key;
      if (isPage) {
        try {
          previewWin.setBuffer(item.number);
        } catch {
          previewBuf.setLines(formatTextPreview(item));
          previewWin.setBuffer(previewBuf);
        }
      } else {
        previewBuf.setLines(formatTextPreview(item));
        previewWin.setBuffer(previewBuf);
      }
    }
    updateTitles();
  }

  function renderResults() {
    if (closed) return;
    if (items.length === 0) {
      resultsBuf.setLines([[{ text: "  (no matches)", fg: COLORS.dim }]]);
      resultsBuf.setSelected(null);
      sel = 0;
    } else {
      sel = Math.max(0, Math.min(sel, items.length - 1));
      resultsBuf.setLines(items.map(formatRow));
      resultsBuf.setSelected(sel);
    }
    updatePreview();
  }

  function move(delta) {
    if (items.length === 0) return;
    sel = Math.max(0, Math.min(sel + delta, items.length - 1));
    resultsBuf.setSelected(sel);
    updatePreview();
  }

  function activate(inNewTab) {
    const item = items[sel];
    if (!item) return;
    closeAll();
    if (item.source === "buffers" || item.source === "buffer-contents") {
      web.cmd("b " + item.number);
    } else if (item.url) {
      web.cmd((inNewTab ? "new " : "go ") + item.url);
    }
  }

  async function collect(iterable, myGen, onItem) {
    const iter = iterable[Symbol.asyncIterator]();
    activeIters.push(iter);
    try {
      while (!closed && myGen === gen) {
        const { value, done } = await iter.next();
        if (done || closed || myGen !== gen) break;
        onItem(value);
      }
    } catch {
      // Ignore cancellation / closed errors.
    }
  }

  async function runSearch(query) {
    const myGen = ++gen;
    cancelSearches();
    items = [];
    sel = 0;
    lastPreviewKey = null;

    const src = currentSource();
    const q = query.trim();

    if (src === "buffers") {
      await collect(web.buffers.search({ query, searchMode }), myGen, (it) => items.push(it));
      if (!closed && myGen === gen) renderResults();
      return;
    }

    if (src === "bookmarks") {
      await collect(web.bookmarks.search({ query, searchMode, limit: 100 }), myGen, (it) => items.push(it));
      if (!closed && myGen === gen) renderResults();
      return;
    }

    if (src === "history") {
      await collect(web.history.search({ query, searchMode, limit: 150 }), myGen, (it) => items.push(it));
      if (!closed && myGen === gen) renderResults();
      return;
    }

    if (src === "grep") {
      if (q.length < 2) {
        if (!closed && myGen === gen) {
          resultsBuf.setLines([[{ text: "  Type at least 2 characters to grep open buffers...", fg: COLORS.dim }]]);
          resultsBuf.setSelected(null);
          previewBuf.setLines([[{ text: "Live grep across open buffers", fg: COLORS.dim }]]);
          previewWin.setBuffer(previewBuf);
          updateTitles();
        }
        return;
      }
      renderResults();
      await collect(
        web.buffers.searchContents({ query, searchMode, maxPerBuffer: 5, limit: 100 }),
        myGen,
        (hit) => {
          items.push(hit);
          renderResults();
        },
      );
      return;
    }

    // Unified "all" source: buffers -> bookmarks -> history -> live buffer contents
    await collect(web.buffers.search({ query, searchMode }), myGen, (it) => items.push(it));
    if (closed || myGen !== gen) return;
    renderResults();

    await collect(web.bookmarks.search({ query, searchMode, limit: 40 }), myGen, (it) => items.push(it));
    if (closed || myGen !== gen) return;
    renderResults();

    await collect(web.history.search({ query, searchMode, limit: 60 }), myGen, (it) => items.push(it));
    if (closed || myGen !== gen) return;
    renderResults();

    if (q.length >= 2) {
      await collect(
        web.buffers.searchContents({ query, searchMode, maxPerBuffer: 1, limit: 30 }),
        myGen,
        (hit) => {
          items.push(hit);
          renderResults();
        },
      );
    }
  }

  const promptBuf = web.buffers.create({
    editable: true,
    prompt: "> ",
    onChange: (text) => {
      runSearch(text).catch(() => {});
    },
    onKey: (key) => {
      if (key === "<C-n>" || key === "<Down>" || key === "<C-j>") {
        move(1);
        return true;
      }
      if (key === "<C-p>" || key === "<Up>" || key === "<C-k>") {
        move(-1);
        return true;
      }
      if (key === "<PageDown>") {
        move(10);
        return true;
      }
      if (key === "<PageUp>") {
        move(-10);
        return true;
      }
      if (key === "<Tab>") {
        sourceIdx = (sourceIdx + 1) % SOURCES.length;
        runSearch(promptBuf.getText()).catch(() => {});
        return true;
      }
      if (key === "<S-Tab>") {
        sourceIdx = (sourceIdx + SOURCES.length - 1) % SOURCES.length;
        runSearch(promptBuf.getText()).catch(() => {});
        return true;
      }
      if (key === "<A-p>") {
        previewFit = previewFit === "crop" ? "contain" : "crop";
        previewWin.update({ preview: { fit: previewFit, scale: 0.5 } });
        lastPreviewKey = null;
        updatePreview();
        return true;
      }
      if (key === "<CR>") {
        activate(false);
        return true;
      }
      if (key === "<S-CR>" || key === "<C-t>") {
        activate(true);
        return true;
      }
      if (key === "<C-c>") {
        closeAll();
        return true;
      }
      return false;
    },
  });

  function closeAll() {
    if (closed) return;
    closed = true;
    activeClose = null;
    cancelSearches();
    try { promptWin.close(); } catch {}
    try { resultsWin.close(); } catch {}
    try { previewWin.close(); } catch {}
    try { promptBuf.close(); } catch {}
    try { resultsBuf.close(); } catch {}
    try { previewBuf.close(); } catch {}
  }

  const resultsWin = web.win.open(resultsBuf, {
    x: 0.06,
    y: 0.08,
    width: 0.45,
    height: 0.74,
    focusable: false,
    enter: false,
    title: `Sonar [${currentSource()}]`,
  });

  const previewWin = web.win.open(previewBuf, {
    x: 0.51,
    y: 0.08,
    width: 0.43,
    height: 0.82,
    focusable: false,
    enter: false,
    interactive: false,
    preview: { fit: previewFit, scale: 0.5 },
    title: "Preview",
  });

  const promptWin = web.win.open(promptBuf, {
    x: 0.06,
    y: 0.82,
    width: 0.45,
    height: 0.08,
    focusable: true,
    enter: true,
    title: "Tab: source | C-n/p: move | Enter/S-Enter: open/new | A-p: fit",
    onClose: closeAll,
  });

  activeClose = closeAll;
  runSearch("").catch(() => {});
}

export function setupSonar(opts = {}) {
  const searchMode = opts.searchMode ?? "literal";
  const open = (src) => openSonar(src, { searchMode });

  web.command("Sonar", (args) => open(args[0] || "all"));
  web.command("SonarBuffers", () => open("buffers"));
  web.command("SonarGrep", () => open("grep"));
  web.command("SonarBookmarks", () => open("bookmarks"));
  web.command("SonarHistory", () => open("history"));

  web.map("n", "<Leader><Leader>", () => open("all"), { timeout: Infinity });
  web.map("n", "<Leader>b", () => open("buffers"), { timeout: Infinity });
  web.map("n", "<Leader>g", () => open("grep"), { timeout: Infinity });
  web.map("n", "<Leader>m", () => open("bookmarks"), { timeout: Infinity });
  web.map("n", "<Leader>h", () => open("history"), { timeout: Infinity });
}
