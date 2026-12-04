// C-FIELDEDIT (KEYS.md `:fieldEdit`; PROTOCOL.md "Field edit"): run by the renderer in every frame's
// main world before any page script (renderer.rs step 7, field_edit.rs). It keeps its own references
// to every getter, setter and constructor it calls, so a page that replaces them later changes
// nothing, and returns the function the host calls; only the renderer holds that function, so pages
// can neither call it nor forge its answers. It keeps the fields being edited (`id -> element`) in a
// Map of its own; a new document gets a new script, so a navigation drops every handle.
//
// f("read", id, maxLength) -> [true, "input"|"textarea", value] or [false, reason]
// f("write", id, text)     -> [true, ""] or [false, reason]   (the handle is dropped either way)
// f("cancel", id)          -> [true, ""]                       (drops the handle)
//
// Fields: <textarea>, <input> of type text/search/url/email/tel/number; never password, disabled or
// read-only ones, never contenteditable.
(function () {
  var call = Function.prototype.call;
  var toString = String;
  var toLower = String.prototype.toLowerCase;
  function desc(proto, name) {
    return Object.getOwnPropertyDescriptor(proto, name) || {};
  }
  var activeElement = desc(Document.prototype, "activeElement").get;
  var shadowRoot = desc(Element.prototype, "shadowRoot").get;
  var shadowActive = desc(ShadowRoot.prototype, "activeElement").get;
  var nodeName = desc(Node.prototype, "nodeName").get;
  var isConnected = desc(Node.prototype, "isConnected").get;
  var editable = desc(HTMLElement.prototype, "isContentEditable").get;
  var inputType = desc(HTMLInputElement.prototype, "type").get;
  var inputValue = desc(HTMLInputElement.prototype, "value");
  var inputDisabled = desc(HTMLInputElement.prototype, "disabled").get;
  var inputReadOnly = desc(HTMLInputElement.prototype, "readOnly").get;
  var areaValue = desc(HTMLTextAreaElement.prototype, "value");
  var areaDisabled = desc(HTMLTextAreaElement.prototype, "disabled").get;
  var areaReadOnly = desc(HTMLTextAreaElement.prototype, "readOnly").get;
  var dispatch = EventTarget.prototype.dispatchEvent;
  var EventC = Event;
  var InputEventC = InputEvent;
  var mapGet = Map.prototype.get;
  var mapSet = Map.prototype.set;
  var mapDelete = Map.prototype["delete"];
  var handles = new Map();
  var doc = document;
  var types = Object.create(null);
  types.text = types.search = types.url = types.email = types.tel = types.number = true;
  // `f.call(self, a, b)` through the saved Function.prototype.call.
  function run(f, self, a, b) {
    return call.call(f, self, a, b);
  }
  // The focused element, through open shadow roots.
  function active() {
    var a = run(activeElement, doc);
    for (;;) {
      var root = a && run(shadowRoot, a);
      var inner = root && run(shadowActive, root);
      if (!inner) return a;
      a = inner;
    }
  }
  // Why `el` (an INPUT or TEXTAREA) cannot be edited now; "" when it can.
  function refused(el, name) {
    if (name === "INPUT") {
      var t = run(toLower, toString(run(inputType, el)));
      if (t === "password") return "password";
      if (types[t] !== true) return "type";
      if (run(inputDisabled, el)) return "disabled";
      if (run(inputReadOnly, el)) return "read-only";
      return "";
    }
    if (run(areaDisabled, el)) return "disabled";
    if (run(areaReadOnly, el)) return "read-only";
    return "";
  }
  return function (op, id, arg) {
    try {
      if (op === "read") {
        var a = active();
        var name = a ? run(nodeName, a) : "";
        if (name !== "INPUT" && name !== "TEXTAREA") {
          var ce = false;
          try {
            ce = !!a && run(editable, a) === true;
          } catch (x) {}
          return [false, ce ? "type" : "no-field"];
        }
        var why = refused(a, name);
        if (why) return [false, why];
        var v = toString(run(name === "INPUT" ? inputValue.get : areaValue.get, a));
        // A UTF-16 length over the cap is certainly over it in UTF-8 bytes too (the renderer
        // checks the exact byte count).
        if (v.length > arg) return [false, "too-large"];
        run(mapSet, handles, id, a);
        return [true, name === "INPUT" ? "input" : "textarea", v];
      }
      if (op === "cancel") {
        run(mapDelete, handles, id);
        return [true, ""];
      }
      if (op === "write") {
        var el = run(mapGet, handles, id);
        run(mapDelete, handles, id);
        if (!el) return [false, "gone"];
        if (!run(isConnected, el)) return [false, "disconnected"];
        var n = run(nodeName, el);
        var no = refused(el, n);
        if (no) return [false, no];
        // The native setter: a framework's own `value` property on the element (React, Vue) is
        // bypassed, so its change tracking sees the new value when the events arrive.
        run(n === "INPUT" ? inputValue.set : areaValue.set, el, toString(arg));
        run(dispatch, el, new InputEventC("input", { bubbles: true, composed: true, inputType: "insertReplacementText" }));
        run(dispatch, el, new EventC("change", { bubbles: true }));
        return [true, ""];
      }
    } catch (e) {}
    return [false, "error"];
  };
})
