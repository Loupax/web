// C-REGEX (KEYS.md Search, PROTOCOL.md `find` / `find-clear`): unified in-page finder for both
// literal `/` (smartcase, regex-escaped) and `:regex /pattern/[flags]` (raw JS RegExp).
//
// Installed in every main frame's V8 context before any page script (renderer.rs, find.rs). Keeps
// clean references to built-ins so page scripts cannot tamper with it, and exposes nothing on
// `window`. Returns a single dispatcher function:
//   f("find", query, dir, matchCase, screenTop, regex, flags, again, previewMode) -> JSON result string
//   f("clear") -> ""
//   f("cancel") -> ""
//   f("field") -> active unfocused field match text (for selection.rs `:yank`), or ""
(function () {
  var RegExpCtor = RegExp;
  var MapCtor = Map;
  var mapHas = Map.prototype.has;
  var mapSet = Map.prototype.set;
  var mapForEach = Map.prototype.forEach;
  var HighlightCtor = typeof Highlight === "function" ? Highlight : null;
  var StyleSheetCtor = typeof CSSStyleSheet === "function" ? CSSStyleSheet : null;
  var cssHighlights = typeof CSS !== "undefined" && CSS ? CSS.highlights : null;
  var jsonStringify = JSON.stringify;
  var call = Function.prototype.call;
  var strReplace = String.prototype.replace;
  var strSlice = String.prototype.slice;
  var strTest = RegExp.prototype.test;
  var regexExec = RegExp.prototype.exec;
  var arrPush = Array.prototype.push;
  var mathMax = Math.max;
  var mathMin = Math.min;
  var getSelection = window.getSelection;
  var getComputedStyle = window.getComputedStyle;
  var scrollTo = window.scrollTo;
  var createRange = Document.prototype.createRange;
  var doc = document;
  var win = window;

  function run(fn, self, a, b, c) {
    return call.call(fn, self, a, b, c);
  }

  var MAX_MATCHES = 10000;
  var HIGHLIGHT_ALL = "web-find";
  var HIGHLIGHT_ACTIVE = "web-find-active";
  var HIGHLIGHT_CSS =
    "::highlight(web-find) { background-color: #ffea00; color: #000000; }\n" +
    "::highlight(web-find-active) { background-color: #ff9632; color: #000000; }\n";

  var SKIP_TAGS = {
    SCRIPT: 1,
    STYLE: 1,
    NOSCRIPT: 1,
    TEMPLATE: 1,
    HEAD: 1,
    TITLE: 1,
    META: 1,
    LINK: 1,
    IFRAME: 1,
    OBJECT: 1,
    EMBED: 1,
    OPTION: 1,
    OPTGROUP: 1,
    DATALIST: 1,
  };

  var INLINE_DISPLAY = {
    inline: 1,
    contents: 1,
    ruby: 1,
    "ruby-text": 1,
    "ruby-base": 1,
    "ruby-base-container": 1,
    "ruby-text-container": 1,
    "run-in": 1,
  };

  var FIELD_INPUT_RE = /^(text|search|url|tel|email|number|)$/i;
  var ESCAPE_RE = /[.*+?^${}()|[\]\\]/g;
  var SPACE_RE = /[ \t\r\n\f]/;

  var styledRoots = new WeakSet();
  var session = null; // { key, matches, activeIdx }
  var activeField = null; // { el, start, end, text } when active match is in a form field
  var preview = null; // C-INCSEARCH: { originX, originY, ancestors, session } while typing `/` or `:regex`

  function ensureStyle(root) {
    if (!root || styledRoots.has(root)) return;
    styledRoots.add(root);
    try {
      if (StyleSheetCtor && "adoptedStyleSheets" in root) {
        var sheet = new StyleSheetCtor();
        sheet.replaceSync(HIGHLIGHT_CSS);
        var cur = root.adoptedStyleSheets;
        var next = [];
        for (var i = 0; i < cur.length; i++) arrPush.call(next, cur[i]);
        arrPush.call(next, sheet);
        root.adoptedStyleSheets = next;
      }
    } catch (e) {}
  }

  function clearHighlights() {
    if (!cssHighlights) return;
    try {
      cssHighlights.delete(HIGHLIGHT_ALL);
      cssHighlights.delete(HIGHLIGHT_ACTIVE);
    } catch (e) {}
  }

  function paintHighlights(matches, activeIdx) {
    clearHighlights();
    if (!cssHighlights || !HighlightCtor || !matches.length) return;
    ensureStyle(doc);
    var others = [];
    var activeRange = null;
    for (var i = 0; i < matches.length; i++) {
      var m = matches[i];
      if (m.kind !== "dom") continue;
      if (m.root && m.root !== doc) ensureStyle(m.root);
      if (i === activeIdx) {
        activeRange = m.range;
      } else {
        arrPush.call(others, m.range);
      }
    }
    try {
      if (others.length) {
        var hAll = new HighlightCtor();
        for (var j = 0; j < others.length; j++) hAll.add(others[j]);
        cssHighlights.set(HIGHLIGHT_ALL, hAll);
      }
      if (activeRange) {
        var hAct = new HighlightCtor();
        hAct.priority = 1;
        hAct.add(activeRange);
        cssHighlights.set(HIGHLIGHT_ACTIVE, hAct);
      }
    } catch (e) {}
  }

  function isFieldElement(el) {
    var tag = el.nodeName;
    if (tag === "TEXTAREA") return true;
    if (tag === "INPUT") {
      return run(strTest, FIELD_INPUT_RE, el.type || "");
    }
    return false;
  }

  function isPreWhitespace(ws) {
    return ws === "pre" || ws === "pre-wrap" || ws === "break-spaces";
  }

  function isHiddenVisibility(vis) {
    return vis === "hidden" || vis === "collapse";
  }

  function isMatchAlive(m) {
    try {
      if (m.kind === "field") {
        if (!m.el || !m.el.isConnected) return false;
        var rs = m.el.getClientRects();
        return rs.length > 0;
      }
      if (!m.range || !m.range.startContainer.isConnected || !m.range.endContainer.isConnected) {
        return false;
      }
      var rects = m.range.getClientRects();
      for (var i = 0; i < rects.length; i++) {
        if (rects[i].width > 0 || rects[i].height > 0) return true;
      }
      return false;
    } catch (e) {
      return false;
    }
  }

  function getMatchRect(m) {
    try {
      var rects = m.kind === "field" ? m.el.getClientRects() : m.range.getClientRects();
      for (var i = 0; i < rects.length; i++) {
        if (rects[i].width > 0 || rects[i].height > 0) return rects[i];
      }
      return rects.length ? rects[0] : null;
    } catch (e) {
      return null;
    }
  }

  function parentElementAcrossShadow(node) {
    if (!node) return null;
    if (node.parentElement) return node.parentElement;
    var root = node.getRootNode ? node.getRootNode() : null;
    if (root && root.host) return root.host;
    return null;
  }

  function scrollMatchIntoView(m, recordAncestors) {
    var rect = getMatchRect(m);
    if (!rect) return;
    var startNode = m.kind === "field" ? m.el : m.range.startContainer;
    var el = startNode.nodeType === 1 ? startNode : parentElementAcrossShadow(startNode);
    var scrollingEl = doc.scrollingElement || doc.documentElement;
    // Scroll any scrollable ancestor box first (KEYS.md S4).
    var cur = el;
    while (cur && cur !== scrollingEl && cur !== doc.body) {
      try {
        var st = getComputedStyle(cur);
        var ovY = st.overflowY;
        var ovX = st.overflowX;
        var canY = (ovY === "auto" || ovY === "scroll" || ovY === "overlay") && cur.scrollHeight > cur.clientHeight + 1;
        var canX = (ovX === "auto" || ovX === "scroll" || ovX === "overlay") && cur.scrollWidth > cur.clientWidth + 1;
        if (canY || canX) {
          var ar = cur.getBoundingClientRect();
          var moveY = canY && (rect.top < ar.top || rect.bottom > ar.bottom);
          var moveX = canX && (rect.left < ar.left || rect.right > ar.right);
          if ((moveY || moveX) && recordAncestors && !run(mapHas, recordAncestors, cur)) {
            run(mapSet, recordAncestors, cur, { top: cur.scrollTop, left: cur.scrollLeft });
          }
          if (moveY) {
            cur.scrollTop += rect.top - ar.top - (ar.height - rect.height) / 2;
            rect = getMatchRect(m) || rect;
          }
          if (moveX) {
            cur.scrollLeft += rect.left - ar.left - (ar.width - rect.width) / 2;
            rect = getMatchRect(m) || rect;
          }
        }
      } catch (e) {}
      cur = parentElementAcrossShadow(cur);
    }
    // Then scroll the viewport only if the match is not fully visible.
    var vw = win.innerWidth || doc.documentElement.clientWidth || 0;
    var vh = win.innerHeight || doc.documentElement.clientHeight || 0;
    var needY = rect.top < 0 || rect.bottom > vh;
    var needX = rect.left < 0 || rect.right > vw;
    if (needY || needX) {
      var targetY = needY ? mathMax(0, win.scrollY + rect.top - (vh - rect.height) / 2) : win.scrollY;
      var targetX = needX ? mathMax(0, win.scrollX + rect.left - (vw - rect.width) / 2) : win.scrollX;
      try {
        scrollTo.call(win, { top: targetY, left: targetX, behavior: "instant" });
      } catch (e) {
        scrollTo.call(win, targetX, targetY);
      }
    }
  }

  function restoreOriginScroll() {
    if (!preview) return;
    try {
      run(mapForEach, preview.ancestors, function (saved, el) {
        try {
          if (el && el.isConnected) {
            el.scrollTop = saved.top;
            el.scrollLeft = saved.left;
          }
        } catch (e) {}
      });
    } catch (e) {}
    try {
      scrollTo.call(win, { top: preview.originY, left: preview.originX, behavior: "instant" });
    } catch (e) {
      try {
        scrollTo.call(win, preview.originX, preview.originY);
      } catch (e2) {}
    }
  }

  function selectMatch(m) {
    activeField = null;
    if (m.kind === "field") {
      try {
        var sel = getSelection.call(win);
        if (sel) sel.removeAllRanges();
      } catch (e) {}
      activeField = m;
      try {
        m.el.setSelectionRange(m.start, m.end);
      } catch (e) {}
      return;
    }
    try {
      var s = getSelection.call(win);
      if (s) {
        s.removeAllRanges();
        s.addRange(m.range);
      }
    } catch (e) {}
  }

  function isFocusableElement(el) {
    if (!el || el.nodeType !== 1) return false;
    var tag = el.nodeName;
    if (tag === "A" || tag === "AREA") return el.hasAttribute("href");
    if (tag === "BUTTON" || tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA") {
      return !el.disabled;
    }
    if (tag === "SUMMARY") return true;
    var ce = el.getAttribute("contenteditable");
    if (ce === "" || ce === "true" || ce === "plaintext-only") return true;
    if (el.hasAttribute("tabindex")) {
      var ti = parseInt(el.getAttribute("tabindex"), 10);
      return !isNaN(ti) && ti >= 0;
    }
    return false;
  }

  function focusActiveMatch(m) {
    if (!m) return;
    if (m.kind === "field") {
      try {
        m.el.focus({ preventScroll: true });
        m.el.setSelectionRange(m.start, m.end);
      } catch (e) {}
      return;
    }
    var node = m.range.startContainer;
    var el = node.nodeType === 1 ? node : parentElementAcrossShadow(node);
    while (el) {
      if (isFocusableElement(el)) {
        try {
          el.focus({ preventScroll: true });
        } catch (e) {}
        // Re-assert the match selection in case focus() collapsed or moved it.
        try {
          var s = getSelection.call(win);
          if (s && s.rangeCount === 0) {
            s.addRange(m.range);
          }
        } catch (e) {}
        return;
      }
      el = parentElementAcrossShadow(el);
    }
  }

  // Binary search for the segment containing normalized index `pos`.
  function findSegment(segments, pos) {
    var lo = 0;
    var hi = segments.length - 1;
    while (lo <= hi) {
      var mid = (lo + hi) >> 1;
      var seg = segments[mid];
      if (pos < seg.normStart) {
        hi = mid - 1;
      } else if (pos >= seg.normStart + seg.normLen) {
        lo = mid + 1;
      } else {
        return seg;
      }
    }
    return null;
  }

  function advanceZeroLength(text, index, unicodeAware) {
    if (index >= text.length) return text.length + 1;
    if (unicodeAware) {
      var cp = text.codePointAt(index);
      if (cp > 0xffff) return index + 2;
    }
    return index + 1;
  }

  function collectMatches(re) {
    var root = doc.body || doc.documentElement;
    if (!root) return [];
    var matches = [];
    var unicodeAware = !!(re.unicode || re.unicodeSets);

    // Current block text buffer and offset segments.
    var buf = "";
    var segments = [];
    var pendingSpace = null; // { node, domStart, domEnd }
    var currentRoot = doc;

    function flushBlock() {
      pendingSpace = null;
      if (!buf.length || matches.length >= MAX_MATCHES) {
        buf = "";
        segments = [];
        return;
      }
      var text = buf;
      var segs = segments;
      var blockRoot = currentRoot;
      buf = "";
      segments = [];

      re.lastIndex = 0;
      var m;
      while ((m = run(regexExec, re, text)) !== null) {
        if (m[0].length === 0) {
          re.lastIndex = advanceZeroLength(text, m.index, unicodeAware);
          if (re.lastIndex > text.length) break;
          continue;
        }
        var mStart = m.index;
        var mEnd = mStart + m[0].length;
        var sSeg = findSegment(segs, mStart);
        var eSeg = findSegment(segs, mEnd - 1);
        if (sSeg && eSeg) {
          var sOff =
            sSeg.normLen === sSeg.domEnd - sSeg.domStart && !sSeg.isBreak
              ? sSeg.domStart + (mStart - sSeg.normStart)
              : sSeg.domStart;
          var eOff =
            eSeg.normLen === eSeg.domEnd - eSeg.domStart && !eSeg.isBreak
              ? eSeg.domStart + (mEnd - eSeg.normStart)
              : eSeg.domEnd;
          try {
            var r = run(createRange, doc);
            r.setStart(sSeg.node, sOff);
            r.setEnd(eSeg.node, eOff);
            var rects = r.getClientRects();
            var visible = false;
            for (var k = 0; k < rects.length; k++) {
              if (rects[k].width > 0 || rects[k].height > 0) {
                visible = true;
                break;
              }
            }
            if (visible) {
              arrPush.call(matches, { kind: "dom", range: r, root: blockRoot });
              if (matches.length >= MAX_MATCHES) break;
            }
          } catch (e) {}
        }
      }
    }

    function appendTextNode(node, pre) {
      var val = node.nodeValue;
      if (!val || !val.length) return;
      if (pre) {
        if (pendingSpace) {
          arrPush.call(segments, {
            node: pendingSpace.node,
            normStart: buf.length,
            normLen: 1,
            domStart: pendingSpace.domStart,
            domEnd: pendingSpace.domEnd,
            isBreak: false,
          });
          buf += " ";
          pendingSpace = null;
        }
        arrPush.call(segments, {
          node: node,
          normStart: buf.length,
          normLen: val.length,
          domStart: 0,
          domEnd: val.length,
          isBreak: false,
        });
        buf += val;
        return;
      }
      var i = 0;
      var len = val.length;
      while (i < len) {
        if (run(strTest, SPACE_RE, val[i])) {
          var wsStart = i;
          i++;
          while (i < len && run(strTest, SPACE_RE, val[i])) i++;
          if (buf.length > 0 && !pendingSpace) {
            pendingSpace = { node: node, domStart: wsStart, domEnd: i };
          }
        } else {
          var runStart = i;
          i++;
          while (i < len && !run(strTest, SPACE_RE, val[i])) i++;
          if (pendingSpace) {
            arrPush.call(segments, {
              node: pendingSpace.node,
              normStart: buf.length,
              normLen: 1,
              domStart: pendingSpace.domStart,
              domEnd: pendingSpace.domEnd,
              isBreak: false,
            });
            buf += " ";
            pendingSpace = null;
          }
          arrPush.call(segments, {
            node: node,
            normStart: buf.length,
            normLen: i - runStart,
            domStart: runStart,
            domEnd: i,
            isBreak: false,
          });
          buf += run(strSlice, val, runStart, i);
        }
      }
    }

    function matchField(el) {
      var val = el.value;
      if (!val || !val.length) return;
      var rs = el.getClientRects();
      if (!rs.length) return;
      re.lastIndex = 0;
      var m;
      while ((m = run(regexExec, re, val)) !== null) {
        if (m[0].length === 0) {
          re.lastIndex = advanceZeroLength(val, m.index, unicodeAware);
          if (re.lastIndex > val.length) break;
          continue;
        }
        arrPush.call(matches, {
          kind: "field",
          el: el,
          start: m.index,
          end: m.index + m[0].length,
          text: m[0],
        });
        if (matches.length >= MAX_MATCHES) break;
      }
    }

    function walk(node, inheritedPre, inheritedHidden, domRoot) {
      if (matches.length >= MAX_MATCHES) return;
      if (node.nodeType === 3) {
        if (!inheritedHidden) {
          currentRoot = domRoot;
          appendTextNode(node, inheritedPre);
        }
        return;
      }
      if (node.nodeType !== 1) {
        // DocumentFragment / ShadowRoot: walk children.
        var c = node.firstChild;
        while (c && matches.length < MAX_MATCHES) {
          walk(c, inheritedPre, inheritedHidden, domRoot);
          c = c.nextSibling;
        }
        return;
      }
      var tag = node.nodeName;
      if (SKIP_TAGS[tag]) return;

      var style;
      try {
        style = getComputedStyle(node);
      } catch (e) {
        return;
      }
      if (!style || style.display === "none") return;

      var hidden = isHiddenVisibility(style.visibility);
      var pre = isPreWhitespace(style.whiteSpace);

      if (tag === "BR") {
        if (!hidden && buf.length > 0 && node.parentNode) {
          pendingSpace = null;
          var idx = 0;
          for (var p = node.previousSibling; p; p = p.previousSibling) idx++;
          arrPush.call(segments, {
            node: node.parentNode,
            normStart: buf.length,
            normLen: 1,
            domStart: idx,
            domEnd: idx + 1,
            isBreak: true,
          });
          buf += "\n";
        }
        return;
      }

      if (isFieldElement(node)) {
        flushBlock();
        if (!hidden) matchField(node);
        return;
      }

      var isBlock = !INLINE_DISPLAY[style.display];
      if (isBlock) flushBlock();

      // Open shadow DOM (if present).
      if (node.shadowRoot) {
        flushBlock();
        walk(node.shadowRoot, pre, hidden, node.shadowRoot);
        flushBlock();
      } else {
        var child = node.firstChild;
        while (child && matches.length < MAX_MATCHES) {
          walk(child, pre, hidden, domRoot);
          child = child.nextSibling;
        }
      }

      if (isBlock) flushBlock();
    }

    walk(root, false, false, doc);
    flushBlock();
    return matches;
  }

  function compileRegex(query, matchCase, regex, flags) {
    if (regex) {
      var cleanFlags = run(strReplace, flags || "", /g/g, "") + "g";
      try {
        return { re: new RegExpCtor(query, cleanFlags) };
      } catch (e) {
        return { error: "regex: " + (e && e.message ? e.message : String(e)) };
      }
    }
    var escaped = run(strReplace, query, ESCAPE_RE, "\\$&");
    return { re: new RegExpCtor(escaped, matchCase ? "g" : "gi") };
  }

  function pickActiveIndex(matches, dir, screenTop) {
    var activeIdx = 0;
    var wrapped = false;
    if (screenTop) {
      var foundAtOrBelow = -1;
      var sawAbove = false;
      for (var i = 0; i < matches.length; i++) {
        var r = getMatchRect(matches[i]);
        if (!r) continue;
        if (r.top >= 0) {
          foundAtOrBelow = i;
          break;
        }
        sawAbove = true;
      }
      if (foundAtOrBelow >= 0) {
        activeIdx = foundAtOrBelow;
      } else {
        activeIdx = 0;
        wrapped = sawAbove;
      }
    } else if (dir === "prev") {
      activeIdx = matches.length - 1;
    }
    return { activeIdx: activeIdx, wrapped: wrapped };
  }

  function doFind(query, dir, matchCase, screenTop, regex, flags, again, previewMode) {
    if (doc.contentType === "application/pdf") {
      return jsonStringify({ pdf: true });
    }
    var key = jsonStringify([query, !!matchCase, !!regex, flags || ""]);

    // C-INCSEARCH: live preview while typing `/` or `:regex`. Snapshots the starting scroll once,
    // anchors every keystroke to that origin viewport, paints highlights and scrolls to the active
    // match, and never mutates the committed session or DOM selection.
    if (previewMode) {
      if (!preview) {
        preview = {
          originX: win.scrollX || 0,
          originY: win.scrollY || 0,
          ancestors: new MapCtor(),
          session: null,
        };
      } else {
        restoreOriginScroll();
      }
      var pCompiled = compileRegex(query, matchCase, regex, flags);
      if (pCompiled.error) {
        clearHighlights();
        preview.session = null;
        return jsonStringify({ error: pCompiled.error });
      }
      var pMatches = collectMatches(pCompiled.re);
      if (pMatches.length === 0) {
        clearHighlights();
        preview.session = { key: key, matches: [], activeIdx: -1, wrapped: false };
        return jsonStringify({ index: 0, count: 0, wrapped: false });
      }
      var pPick = pickActiveIndex(pMatches, dir, screenTop);
      preview.session = {
        key: key,
        matches: pMatches,
        activeIdx: pPick.activeIdx,
        wrapped: pPick.wrapped,
      };
      var pAct = pMatches[pPick.activeIdx];
      paintHighlights(pMatches, pPick.activeIdx);
      scrollMatchIntoView(pAct, preview.ancestors);
      return jsonStringify({
        index: pPick.activeIdx + 1,
        count: pMatches.length,
        wrapped: pPick.wrapped,
      });
    }

    // Committing an active preview (`Enter`): promote the already-computed preview directly when
    // the key matches and the active match is still live, otherwise restore origin scroll and
    // run a fresh search below.
    if (preview) {
      var ps = preview.session;
      if (screenTop && ps && ps.key === key) {
        preview = null;
        if (ps.matches.length === 0) {
          clearHighlights();
          session = { key: key, matches: [], activeIdx: -1 };
          activeField = null;
          return jsonStringify({ index: 0, count: 0, wrapped: false });
        }
        var promoted = ps.matches[ps.activeIdx];
        if (promoted && isMatchAlive(promoted)) {
          session = { key: key, matches: ps.matches, activeIdx: ps.activeIdx };
          paintHighlights(ps.matches, ps.activeIdx);
          scrollMatchIntoView(promoted, null);
          selectMatch(promoted);
          return jsonStringify({
            index: ps.activeIdx + 1,
            count: ps.matches.length,
            wrapped: !!ps.wrapped,
          });
        }
      } else {
        restoreOriginScroll();
        preview = null;
      }
    }

    // Stepping within an open session (`n` / `N`).
    if (again && !screenTop && session && session.key === key && session.matches.length > 0) {
      var len = session.matches.length;
      var delta = dir === "prev" ? -1 : 1;
      var nextIdx = -1;
      for (var tries = 0; tries < len; tries++) {
        var cand = (session.activeIdx + delta * (tries + 1) + len * (tries + 2)) % len;
        if (isMatchAlive(session.matches[cand])) {
          nextIdx = cand;
          break;
        }
      }
      if (nextIdx >= 0) {
        session.activeIdx = nextIdx;
        var chosen = session.matches[nextIdx];
        paintHighlights(session.matches, nextIdx);
        scrollMatchIntoView(chosen, null);
        selectMatch(chosen);
        return jsonStringify({ index: nextIdx + 1, count: len, wrapped: false });
      }
      // Every previously found range went stale (e.g. SPA rerender): fall through to re-search.
    }

    var compiled = compileRegex(query, matchCase, regex, flags);
    if (compiled.error) {
      clearHighlights();
      session = null;
      activeField = null;
      return jsonStringify({ error: compiled.error });
    }

    var matches = collectMatches(compiled.re);
    if (matches.length === 0) {
      clearHighlights();
      session = { key: key, matches: [], activeIdx: -1 };
      activeField = null;
      return jsonStringify({ index: 0, count: 0, wrapped: false });
    }

    var pick = pickActiveIndex(matches, dir, screenTop);
    session = { key: key, matches: matches, activeIdx: pick.activeIdx };
    var act = matches[pick.activeIdx];
    paintHighlights(matches, pick.activeIdx);
    scrollMatchIntoView(act, null);
    selectMatch(act);
    return jsonStringify({ index: pick.activeIdx + 1, count: matches.length, wrapped: pick.wrapped });
  }

  function doCancelPreview() {
    if (!preview) return "";
    restoreOriginScroll();
    preview = null;
    if (session && session.matches.length > 0 && session.activeIdx >= 0) {
      paintHighlights(session.matches, session.activeIdx);
    } else {
      clearHighlights();
    }
    return "";
  }

  function doClear() {
    preview = null;
    clearHighlights();
    var act = session && session.activeIdx >= 0 ? session.matches[session.activeIdx] : null;
    session = null;
    activeField = null;
    if (act && isMatchAlive(act)) {
      focusActiveMatch(act);
    }
    return "";
  }

  function doActiveField() {
    if (activeField && activeField.el && activeField.el.isConnected) {
      return activeField.text || "";
    }
    return "";
  }

  return function (op, a, b, c, d, e, f, g, h) {
    try {
      if (op === "find") return doFind(a, b, c, d, e, f, g, h);
      if (op === "clear") return doClear();
      if (op === "cancel") return doCancelPreview();
      if (op === "field") return doActiveField();
    } catch (err) {
      return jsonStringify({ error: "find: " + (err && err.message ? err.message : String(err)) });
    }
    return "";
  };
})
