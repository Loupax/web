// C-BUFSEARCH (PROTOCOL.md "Searching page text"): run by the renderer in every main frame's main
// world before any page script (renderer.rs step 8, bufsearch.rs). It keeps its own references to
// the getters it calls, so a page that replaces `document.body` or `innerText` later changes
// nothing, and returns the function the host calls; only the renderer holds that function, so pages
// can neither call it nor see what is searched. The matching itself is done by the renderer's Rust
// code (bufsearch.rs): only the matching snippets leave the renderer.
//
// f(cap) -> the body's visible text (`innerText`), at most `cap` UTF-16 units; "" without a body.
(function () {
  var call = Function.prototype.call;
  var toString = String;
  var slice = String.prototype.slice;
  function getter(proto, name) {
    var d = Object.getOwnPropertyDescriptor(proto, name);
    return d && d.get;
  }
  var body = getter(Document.prototype, "body");
  var innerText = getter(HTMLElement.prototype, "innerText");
  var doc = document;
  // `f.call(self, a, b)` through the saved Function.prototype.call.
  function run(f, self, a, b) {
    return call.call(f, self, a, b);
  }
  return function (cap) {
    try {
      var b = run(body, doc);
      if (!b) return "";
      var t = toString(run(innerText, b));
      return t.length > cap ? run(slice, t, 0, cap) : t;
    } catch (e) {}
    return "";
  };
})
