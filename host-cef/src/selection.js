// Hardened DOM selection clearer: run by the renderer in every frame's main world before any page
// script (renderer.rs step 6, selection.rs). It keeps its own references to `window.getSelection`
// and `Selection.prototype.removeAllRanges`, so page scripts cannot tamper with it, and returns
// the function only the renderer holds.
(function () {
  var getSelection = window.getSelection;
  var call = Function.prototype.call;
  var desc = Object.getOwnPropertyDescriptor(Selection.prototype, "removeAllRanges");
  var removeAllRanges = desc && desc.value;
  var win = window;
  return function () {
    try {
      var sel = call.call(getSelection, win);
      if (sel && removeAllRanges) {
        call.call(removeAllRanges, sel);
      }
    } catch (e) {}
  };
})
