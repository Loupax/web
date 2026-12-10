// C-CTXMENU (`:contextMenu`): run by the renderer in every frame's main world before any page
// script (renderer.rs, ctxmenu.rs). Keeps its own references (as selection.js does), so a page
// cannot tamper with the answer. Returns:
//   - "key" when an editable control is focused or there is no non-collapsed text selection
//     (Chromium's native keyboard context-menu key then targets the caret or focused element);
//   - "point:<x>:<y>" (top-level CSS viewport px, rounded) when a non-collapsed DOM selection
//     has a visible client rect, so a synthetic right-click targets the selected text directly
//     even if focus sits elsewhere.
(function () {
  var getSelection = window.getSelection;
  var call = Function.prototype.call;
  var round = Math.round;
  var min = Math.min;
  var max = Math.max;
  function getter(proto, name) {
    var d = Object.getOwnPropertyDescriptor(proto, name);
    return d && d.get;
  }
  function method(proto, name) {
    var d = Object.getOwnPropertyDescriptor(proto, name);
    return d && d.value;
  }
  var activeElement = getter(Document.prototype, "activeElement");
  var shadowRoot = getter(Element.prototype, "shadowRoot");
  var shadowActive = getter(ShadowRoot.prototype, "activeElement");
  var nodeName = getter(Node.prototype, "nodeName");
  var isContentEditable = getter(HTMLElement.prototype, "isContentEditable");
  var selIsCollapsed = getter(Selection.prototype, "isCollapsed");
  var selRangeCount = getter(Selection.prototype, "rangeCount");
  var selGetRangeAt = method(Selection.prototype, "getRangeAt");
  var rangeClientRects = method(Range.prototype, "getClientRects");
  var rangeBoundingRect = method(Range.prototype, "getBoundingClientRect");
  var elBoundingRect = method(Element.prototype, "getBoundingClientRect");
  var doc = document;
  var win = window;
  function run(f, self, a) {
    return call.call(f, self, a);
  }
  function active() {
    var a = run(activeElement, doc);
    for (;;) {
      var root = a && run(shadowRoot, a);
      var inner = root && run(shadowActive, root);
      if (!inner) return a;
      a = inner;
    }
  }
  function isEditable(el) {
    if (!el) return false;
    var name = run(nodeName, el);
    if (name === "INPUT" || name === "TEXTAREA") return true;
    try {
      return !!run(isContentEditable, el);
    } catch (e) {
      return false;
    }
  }
  return function () {
    try {
      var a = active();
      if (isEditable(a)) return "key";
      var sel = run(getSelection, win);
      if (!sel || run(selIsCollapsed, sel) || run(selRangeCount, sel) < 1) return "key";
      var range = run(selGetRangeAt, sel, 0);
      if (!range) return "key";
      var rect = null;
      var rects = run(rangeClientRects, range);
      if (rects && rects.length > 0) {
        for (var i = 0; i < rects.length; i++) {
          var r = rects[i];
          if (r.width > 0 && r.height > 0) {
            rect = r;
            break;
          }
        }
      }
      if (!rect) rect = run(rangeBoundingRect, range);
      if (!rect || (rect.width === 0 && rect.height === 0)) return "key";
      var x = rect.left + rect.width / 2;
      var y = rect.top + rect.height / 2;
      // Translate from a same-origin iframe to top-level viewport coordinates.
      var cur = win;
      while (cur !== cur.parent) {
        var fe = cur.frameElement;
        if (!fe) return "key";
        var fr = run(elBoundingRect, fe);
        x += fr.left;
        y += fr.top;
        cur = cur.parent;
      }
      var vw = cur.innerWidth || 0;
      var vh = cur.innerHeight || 0;
      if (vw <= 0 || vh <= 0) return "key";
      if (x < 0 || y < 0 || x >= vw || y >= vh) {
        x = max(1, min(vw - 2, x));
        y = max(1, min(vh - 2, y));
      }
      return "point:" + round(x) + ":" + round(y);
    } catch (e) {
      return "key";
    }
  };
})
