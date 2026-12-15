// C-HINTS (`query-targets`, PROTOCOL.md "Target queries"): run by the renderer in every main
// frame's V8 context before any page script (renderer.rs, targets.rs). Keeps its own references to
// DOM built-ins so page scripts cannot tamper with it, and exposes nothing on `window`.
//
// Returns a function:
//   f(kind, selector, minSize) -> JSON string:
//     {"viewport":{"width":W,"height":H},"targets":[{"x":..,"y":..,"width":..,"height":..,"cx":..,"cy":..,"tag":"img"},...]}
//   or on invalid selector:
//     {"viewport":{"width":W,"height":H},"targets":[],"error":"..."}
(function () {
  var call = Function.prototype.call;
  var arrPush = Array.prototype.push;
  var arrSort = Array.prototype.sort;
  var strLower = String.prototype.toLowerCase;
  var jsonStringify = JSON.stringify;
  var mathRound = Math.round;
  var mathMax = Math.max;
  var mathMin = Math.min;
  var parseFloatFn = parseFloat;
  var SetCtor = Set;
  var setHas = Set.prototype.has;
  var setAdd = Set.prototype.add;
  var getComputedStyle = window.getComputedStyle;
  var doc = document;
  var win = window;

  function getter(proto, name) {
    var d = proto && Object.getOwnPropertyDescriptor(proto, name);
    return d && d.get;
  }
  function method(proto, name) {
    var d = proto && Object.getOwnPropertyDescriptor(proto, name);
    return d && d.value;
  }

  var docQsa = method(Document.prototype, "querySelectorAll");
  var shadowQsa = method(ShadowRoot.prototype, "querySelectorAll");
  var docElementFromPoint = method(Document.prototype, "elementFromPoint");
  var shadowElementFromPoint = method(ShadowRoot.prototype, "elementFromPoint");
  var elBoundingRect = method(Element.prototype, "getBoundingClientRect");
  var elShadowRoot = getter(Element.prototype, "shadowRoot");
  var nodeTagName = getter(Element.prototype, "tagName");
  var nodeContains = method(Node.prototype, "contains");
  var imgComplete = getter(HTMLImageElement.prototype, "complete");
  var imgNaturalWidth = getter(HTMLImageElement.prototype, "naturalWidth");
  var imgCurrentSrc = getter(HTMLImageElement.prototype, "currentSrc");
  var iframeContentDoc = getter(HTMLIFrameElement.prototype, "contentDocument");
  var iframeContentWin = getter(HTMLIFrameElement.prototype, "contentWindow");

  function run(fn, self, a, b) {
    return call.call(fn, self, a, b);
  }

  var MAX_TARGETS = 500;
  var MAX_DEPTH = 8;

  var SELECTORS = {
    images: "img, canvas",
    links: 'a[href], button, [role="link"], [role="button"], summary, input[type="submit"], input[type="button"]',
    inputs:
      'input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled]), [contenteditable=""], [contenteditable="true"]',
    all: 'img, canvas, a[href], button, [role="link"], [role="button"], summary, input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled]), [contenteditable=""], [contenteditable="true"]',
  };

  function isHidden(el, ownerWin) {
    try {
      var st = call.call(getComputedStyle, ownerWin, el);
      if (!st) return true;
      if (st.display === "none") return true;
      if (st.visibility === "hidden" || st.visibility === "collapse") return true;
      var op = parseFloatFn(st.opacity);
      if (!(op > 0.01)) return true;
    } catch (e) {}
    return false;
  }

  function isUsableImage(el, tag) {
    if (tag !== "img") return true;
    try {
      var complete = run(imgComplete, el);
      var nw = run(imgNaturalWidth, el);
      var src = run(imgCurrentSrc, el);
      if (!complete) return false;
      if (nw === 0 && !src) return false;
    } catch (e) {}
    return true;
  }

  // Pick a point inside the element's visible rect [vx0..vx1, vy0..vy1] (frame-local CSS px)
  // that directly hit-tests `el` (or a descendant of `el`), falling back to the visible center.
  function pickPoint(root, isShadow, el, vx0, vy0, vx1, vy1) {
    var cx = (vx0 + vx1) / 2;
    var cy = (vy0 + vy1) / 2;
    var efp = isShadow ? shadowElementFromPoint : docElementFromPoint;
    if (!efp) return [cx, cy];
    var w = vx1 - vx0;
    var h = vy1 - vy0;
    var pts = [
      [cx, cy],
      [vx0 + w * 0.25, vy0 + h * 0.25],
      [vx0 + w * 0.75, vy0 + h * 0.25],
      [vx0 + w * 0.25, vy0 + h * 0.75],
      [vx0 + w * 0.75, vy0 + h * 0.75],
    ];
    var fallbackHit = null;
    for (var i = 0; i < pts.length; i++) {
      var px = pts[i][0];
      var py = pts[i][1];
      try {
        var hit = run(efp, root, px, py);
        if (hit === el) return [px, py];
        if (!fallbackHit && hit && run(nodeContains, el, hit)) {
          fallbackHit = [px, py];
        }
      } catch (e) {}
    }
    return fallbackHit || [cx, cy];
  }

  return function (kind, selector, minSize) {
    var vw = mathRound(win.innerWidth || 0);
    var vh = mathRound(win.innerHeight || 0);
    var viewport = { width: vw, height: vh };
    if (vw <= 0 || vh <= 0) {
      return jsonStringify({ viewport: viewport, targets: [] });
    }

    var useSelector = selector && selector.length > 0 ? selector : SELECTORS[kind] || SELECTORS.images;
    var minPx = typeof minSize === "number" && minSize >= 0 ? minSize : kind === "images" ? 16 : 1;
    var checkImage = kind === "images" && (!selector || selector.length === 0);

    var out = [];
    var seen = new SetCtor();

    function collectRoot(root, isShadow, ownerWin, ox, oy, clipX0, clipY0, clipX1, clipY1, depth) {
      if (!root || depth > MAX_DEPTH || out.length >= MAX_TARGETS) return null;
      var qsa = isShadow ? shadowQsa : docQsa;
      if (!qsa) return null;
      var nodes;
      try {
        nodes = run(qsa, root, useSelector);
      } catch (e) {
        return String(e && e.message ? e.message : e);
      }
      for (var i = 0; i < nodes.length && out.length < MAX_TARGETS; i++) {
        var el = nodes[i];
        if (run(setHas, seen, el)) continue;
        run(setAdd, seen, el);
        var tag = "";
        try {
          tag = run(strLower, run(nodeTagName, el) || "");
        } catch (e) {}
        if (checkImage && !isUsableImage(el, tag)) continue;
        if (isHidden(el, ownerWin)) continue;
        var r;
        try {
          r = run(elBoundingRect, el);
        } catch (e) {
          continue;
        }
        if (!r || !(r.width > 0) || !(r.height > 0)) continue;
        var gx0 = r.left + ox;
        var gy0 = r.top + oy;
        var gx1 = r.right + ox;
        var gy1 = r.bottom + oy;
        var ix0 = mathMax(gx0, clipX0);
        var iy0 = mathMax(gy0, clipY0);
        var ix1 = mathMin(gx1, clipX1);
        var iy1 = mathMin(gy1, clipY1);
        var iw = ix1 - ix0;
        var ih = iy1 - iy0;
        if (iw < minPx || ih < minPx) continue;
        var pt = pickPoint(root, isShadow, el, ix0 - ox, iy0 - oy, ix1 - ox, iy1 - oy);
        var cx = mathMax(0, mathMin(vw - 1, mathRound(pt[0] + ox)));
        var cy = mathMax(0, mathMin(vh - 1, mathRound(pt[1] + oy)));
        arrPush.call(out, {
          x: mathRound(ix0),
          y: mathRound(iy0),
          width: mathRound(iw),
          height: mathRound(ih),
          cx: cx,
          cy: cy,
          tag: tag,
        });
      }

      if (out.length >= MAX_TARGETS || depth >= MAX_DEPTH) return null;

      // Recurse into open shadow roots and same-origin iframes.
      var allEls;
      try {
        allEls = run(qsa, root, "*");
      } catch (e) {
        return null;
      }
      for (var j = 0; j < allEls.length && out.length < MAX_TARGETS; j++) {
        var child = allEls[j];
        var sr = null;
        try {
          sr = run(elShadowRoot, child);
        } catch (e) {}
        if (sr) {
          var err = collectRoot(sr, true, ownerWin, ox, oy, clipX0, clipY0, clipX1, clipY1, depth + 1);
          if (err) return err;
        }
        var ctag = "";
        try {
          ctag = run(nodeTagName, child);
        } catch (e) {}
        if (ctag === "IFRAME") {
          try {
            var idoc = run(iframeContentDoc, child);
            var iwin = run(iframeContentWin, child);
            if (idoc && iwin) {
              var fr = run(elBoundingRect, child);
              var fx0 = mathMax(fr.left + ox, clipX0);
              var fy0 = mathMax(fr.top + oy, clipY0);
              var fx1 = mathMin(fr.right + ox, clipX1);
              var fy1 = mathMin(fr.bottom + oy, clipY1);
              if (fx1 > fx0 && fy1 > fy0) {
                var ierr = collectRoot(idoc, false, iwin, fr.left + ox, fr.top + oy, fx0, fy0, fx1, fy1, depth + 1);
                if (ierr) return ierr;
              }
            }
          } catch (e) {}
        }
      }
      return null;
    }

    var err = collectRoot(doc, false, win, 0, 0, 0, 0, vw, vh, 0);
    if (err) {
      return jsonStringify({ viewport: viewport, targets: [], error: err });
    }

    // Sort in reading order: row bands of 16px top-to-bottom, then left-to-right.
    arrSort.call(out, function (a, b) {
      var ay = (a.y / 16) | 0;
      var by = (b.y / 16) | 0;
      if (ay !== by) return ay - by;
      if (a.x !== b.x) return a.x - b.x;
      return a.y - b.y;
    });

    return jsonStringify({ viewport: viewport, targets: out });
  };
})
