// Hints: keyboard-driven CSS-selector element hints (images -> :contextMenu, links -> click) for web.
//
// Install into ~/.config/web/lib/ with:
//   plugins/install.sh
//
// Usage in ~/.config/web/profiles/<profile>/init.js:
//   import { setupHints } from "../../lib/hints.js";
//   web.settings.leader = "<Space>";
//   setupHints();
//
// Default mappings (all configurable via opts):
//   <Leader>i   HintImages     — label visible images, open :contextMenu on the picked image
//   <Leader>I   HintCopyImage  — label visible images, open :contextMenu filtered to "copy image"
//   <Leader>f   HintLinks      — label visible links/buttons, left-click the picked target
//   <Leader>F   HintLinksNew   — label visible links/buttons, middle-click (open in new buffer)
//   <Leader>c   HintContext    — label images, links, and inputs, open :contextMenu on the picked target

import web from "web:api";

export const DEFAULT_ALPHABET = "asdfghjklqwertyuiopzxcvbnm";

export const SELECTORS = {
  images: "img, canvas",
  links: 'a[href], button, [role="link"], [role="button"], summary, input[type="submit"], input[type="button"]',
  inputs:
    'input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled]), [contenteditable=""], [contenteditable="true"]',
  all: 'img, canvas, a[href], button, [role="link"], [role="button"], summary, input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled]), [contenteditable=""], [contenteditable="true"]',
};

const STYLES = {
  images: { bg: "#ffdd55", fg: "#181818", matchFg: "#998020", border: "#202020" },
  links: { bg: "#7dcfff", fg: "#141820", matchFg: "#3b6e8c", border: "#202020" },
  all: { bg: "#9ece6a", fg: "#141a10", matchFg: "#4d6b2f", border: "#202020" },
};

let activeClose = null;
let openGen = 0;

/**
 * Generates `count` prefix-free labels from `alphabet` (no label is a prefix of another),
 * keeping labels as short as possible so single-key picks work whenever count <= alphabet.length.
 */
export function makeLabels(count, alphabet = DEFAULT_ALPHABET) {
  if (count <= 0) return [];
  const chars = [...alphabet];
  const n = chars.length;
  if (n < 2) {
    throw new TypeError("hints: alphabet must have at least 2 characters");
  }
  if (count <= n) return chars.slice(0, count);
  const queue = chars.slice();
  while (queue.length < count) {
    const prefix = queue.shift();
    for (let i = 0; i < n; i++) {
      queue.push(prefix + chars[i]);
    }
  }
  return queue.slice(0, count);
}

function runAction(action, target, viewport) {
  if (typeof action === "function") {
    action(target, viewport);
    return;
  }
  if (action === "copyImage") {
    web.page.contextMenu({ x: target.cx, y: target.cy, filter: "copy image" });
    return;
  }
  if (action === "contextMenu") {
    web.page.contextMenu({ x: target.cx, y: target.cy });
    return;
  }
  if (action === "middleClick") {
    web.page.click(target.cx, target.cy, { middle: true });
    return;
  }
  web.page.click(target.cx, target.cy);
}

export async function openHints(opts = {}) {
  if (activeClose) {
    activeClose();
    return;
  }
  const myGen = ++openGen;

  const selector = opts.selector ?? SELECTORS.images;
  const label = opts.label ?? "targets";
  const minSize = opts.minSize;
  const action = opts.action ?? "contextMenu";
  const alphabet = opts.alphabet ?? DEFAULT_ALPHABET;
  const style = opts.style ?? STYLES.images;
  const validChars = new Set([...alphabet.toLowerCase()]);

  const queryOpts = minSize !== undefined ? { minSize } : undefined;
  const res = await web.page.queryTargets(selector, queryOpts);
  if (myGen !== openGen || activeClose) return;
  if (res.error) {
    web.cmd("echo hints: " + res.error);
    return;
  }
  const targets = res.targets || [];
  const vp = res.viewport || { width: 0, height: 0 };
  if (targets.length === 0 || vp.width <= 0 || vp.height <= 0) {
    web.cmd("echo hints: no visible " + label);
    return;
  }

  const labels = makeLabels(targets.length, alphabet);
  const items = targets.map((target, i) => ({
    label: labels[i].toLowerCase(),
    display: labels[i],
    target,
    rx: Math.max(0, Math.min(1, target.x / vp.width)),
    ry: Math.max(0, Math.min(1, target.y / vp.height)),
  }));

  let typed = "";
  let closed = false;

  function render() {
    if (closed) return;
    const matching = items.filter((it) => it.label.startsWith(typed));
    web.overlay.set(
      matching.map((it) => ({
        x: it.rx,
        y: it.ry,
        text: it.display,
        matched: typed.length,
        bg: style.bg,
        fg: style.fg,
        matchFg: style.matchFg,
        border: style.border,
      })),
    );
    const labelName = typeof action === "string" ? `${label} -> ${action}` : label;
    const promptText = typed ? ` [${typed}]` : "";
    statusBuf.setLines([
      [
        { text: `Hints (${labelName}): `, fg: "#7dcfff" },
        { text: `${matching.length}/${items.length}`, fg: "#e5e5e5" },
        { text: promptText, fg: "#ffdd55" },
        { text: "  (Esc to cancel)", fg: "#888888" },
      ],
    ]);
  }

  function closeAll() {
    if (closed) return;
    closed = true;
    activeClose = null;
    web.overlay.clear();
    try { statusWin.close(); } catch {}
    try { statusBuf.close(); } catch {}
  }

  const statusBuf = web.buffers.create({
    onKey: (key) => {
      if (key === "<C-c>") {
        closeAll();
        return true;
      }
      if (key === "<BS>") {
        if (typed.length > 0) {
          typed = typed.slice(0, -1);
          render();
        }
        return true;
      }
      if (key.length === 1) {
        const ch = key.toLowerCase();
        if (!validChars.has(ch)) return true;
        const next = typed + ch;
        const exact = items.find((it) => it.label === next);
        if (exact) {
          closeAll();
          runAction(action, exact.target, vp);
          return true;
        }
        if (items.some((it) => it.label.startsWith(next))) {
          typed = next;
          render();
        }
        return true;
      }
      return false;
    },
  });

  const statusWin = web.win.open(statusBuf, {
    x: 0.01,
    y: 0.92,
    width: 0.48,
    height: 0.07,
    focusable: true,
    enter: true,
    onClose: closeAll,
  });

  activeClose = closeAll;
  render();
}

export function setupHints(opts = {}) {
  const alphabet = opts.alphabet ?? DEFAULT_ALPHABET;
  const minImageSize = opts.minImageSize ?? 16;
  const selectors = { ...SELECTORS, ...(opts.selectors || {}) };

  web.command("HintImages", () => {
    openHints({
      selector: selectors.images,
      label: "images",
      action: "contextMenu",
      minSize: minImageSize,
      style: STYLES.images,
      alphabet,
    }).catch(() => {});
  });
  web.command("HintCopyImage", () => {
    openHints({
      selector: selectors.images,
      label: "images",
      action: "copyImage",
      minSize: minImageSize,
      style: STYLES.images,
      alphabet,
    }).catch(() => {});
  });
  web.command("HintLinks", () => {
    openHints({
      selector: selectors.links,
      label: "links",
      action: "click",
      style: STYLES.links,
      alphabet,
    }).catch(() => {});
  });
  web.command("HintLinksNew", () => {
    openHints({
      selector: selectors.links,
      label: "links",
      action: "middleClick",
      style: STYLES.links,
      alphabet,
    }).catch(() => {});
  });
  web.command("HintContext", () => {
    openHints({
      selector: selectors.all,
      label: "elements",
      action: "contextMenu",
      style: STYLES.all,
      alphabet,
    }).catch(() => {});
  });

  if (opts.mappings !== false) {
    const keys = {
      images: "<Leader>i",
      copyImage: "<Leader>I",
      links: "<Leader>f",
      linksNew: "<Leader>F",
      context: "<Leader>c",
      ...(opts.mappings || {}),
    };
    if (keys.images) web.map("n", keys.images, ":HintImages<CR>", { timeout: Infinity });
    if (keys.copyImage) web.map("n", keys.copyImage, ":HintCopyImage<CR>", { timeout: Infinity });
    if (keys.links) web.map("n", keys.links, ":HintLinks<CR>", { timeout: Infinity });
    if (keys.linksNew) web.map("n", keys.linksNew, ":HintLinksNew<CR>", { timeout: Infinity });
    if (keys.context) web.map("n", keys.context, ":HintContext<CR>", { timeout: Infinity });
  }
}
