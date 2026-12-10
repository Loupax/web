// C-AUDIBLE: run by the renderer in every frame's main world before any page script (renderer.rs,
// audio.rs). Tracks active audible HTMLMediaElement (<audio>, <video>) and Web Audio (AudioContext)
// playback in this frame and calls `report(bool)` whenever the frame's audible state changes.
// `report` is a native V8 function passed in a closure, so pages can neither call nor replace it.
(function (report) {
  var last = false;
  var activeMedia = new Set();    // currently playing HTMLMediaElements (even if muted, so unmute works)
  var watched = new WeakSet();    // elements with direct listeners attached
  var waitTimers = new WeakMap(); // element -> pending timeout for waiting debounce
  var contexts = new Set();       // AudioContexts that have/had a connection to ctx.destination
  var ctxMap = new WeakMap();     // AudioContext -> state
  var WAIT_DEBOUNCE_MS = 500;
  var SILENCE_HOLDOFF_MS = 1500;
  var POLL_MS = 300;
  var SILENCE_EPS = 1e-4;

  function emit(audible) {
    audible = !!audible;
    if (audible === last) return;
    last = audible;
    try { report(audible); } catch (e) {}
  }

  function tagNameUpper(el) {
    return el && typeof el.tagName === "string" ? el.tagName.toUpperCase() : "";
  }

  function isMediaStream(s) {
    return !!s && typeof s.getAudioTracks === "function";
  }

  function hasLiveStreamAudio(s) {
    try {
      var tracks = s.getAudioTracks();
      for (var i = 0; i < tracks.length; i++) {
        if (tracks[i].enabled && tracks[i].readyState === "live") return true;
      }
    } catch (e) {}
    return false;
  }

  function mediaHasAudio(el) {
    if (tagNameUpper(el) === "AUDIO") return true;
    // srcObject may be a MediaStream (WebRTC / captureStream) or a MediaSourceHandle
    // (MSE-in-Workers) / MediaSource / Blob; only MediaStream exposes getAudioTracks().
    if (isMediaStream(el.srcObject)) return hasLiveStreamAudio(el.srcObject);
    if (typeof el.webkitAudioDecodedByteCount === "number") {
      return el.webkitAudioDecodedByteCount > 0;
    }
    return true;
  }

  function isMediaAudible(el) {
    try {
      if (el.paused || el.ended || el.muted || el.volume <= 0) return false;
      if (el.readyState < 2) return false;
      return mediaHasAudio(el);
    } catch (e) {
      return false;
    }
  }

  function recompute() {
    var audible = false;
    activeMedia.forEach(function (el) {
      if (!audible && isMediaAudible(el)) audible = true;
    });
    if (!audible) {
      contexts.forEach(function (st) {
        if (st.audible) audible = true;
      });
    }
    emit(audible);
  }

  function isMedia(el) {
    if (!el || typeof el !== "object") return false;
    if (typeof HTMLMediaElement === "function" && (el instanceof HTMLMediaElement)) return true;
    var tag = tagNameUpper(el);
    return (
      (tag === "AUDIO" || tag === "VIDEO") &&
      typeof el.play === "function" &&
      typeof el.paused === "boolean" &&
      typeof el.addEventListener === "function"
    );
  }

  function clearWaitTimer(el) {
    var t = waitTimers.get(el);
    if (t !== undefined) {
      clearTimeout(t);
      waitTimers.delete(el);
    }
  }

  function onPlaying(e) {
    var el = e.target;
    if (!isMedia(el)) return;
    watchElement(el);
    clearWaitTimer(el);
    activeMedia.add(el);
    recompute();
  }

  function onStop(e) {
    var el = e.target;
    if (!isMedia(el)) return;
    clearWaitTimer(el);
    activeMedia.delete(el);
    recompute();
  }

  // Loop seeks and micro-buffers fire `waiting` briefly before playback resumes: debounce so
  // looping/adaptive media does not flicker `audible` to false, and re-check playback state when
  // the timer fires so we never evict an element that is already playing again. (`stalled` is a
  // network fetch event, not a playback stop, so we do not treat it as silent.)
  function onWaiting(e) {
    var el = e.target;
    if (!isMedia(el) || !activeMedia.has(el)) return;
    if (waitTimers.has(el)) return;
    var t = setTimeout(function () {
      waitTimers.delete(el);
      try {
        if (!el.paused && !el.ended && el.readyState >= 3) return;
      } catch (err) {}
      activeMedia.delete(el);
      recompute();
    }, WAIT_DEBOUNCE_MS);
    waitTimers.set(el, t);
  }

  function onVolume(e) {
    var el = e.target;
    if (!isMedia(el)) return;
    watchElement(el);
    if (!el.paused && !el.ended && el.readyState >= 2) {
      activeMedia.add(el);
    }
    recompute();
  }

  // Self-heal & decode-byte pickup: `timeupdate` fires ~4/s while playing and stops when paused
  // or starved. It catches (1) <video> whose webkitAudioDecodedByteCount was 0 at `playing` (MSE
  // startup / unmute), (2) recovery after a `waiting` eviction or missed `playing`, and (3) live
  // MediaStream audio track additions/removals.
  function onTimeUpdate(e) {
    var el = e.target;
    if (!isMedia(el)) return;
    if (el.paused || el.ended) return;
    watchElement(el);
    if (el.readyState >= 3) {
      var hadTimer = waitTimers.has(el);
      if (hadTimer) clearWaitTimer(el);
      var added = !activeMedia.has(el);
      if (added) activeMedia.add(el);
      if (added || hadTimer) {
        recompute();
        return;
      }
    }
    if (!activeMedia.has(el)) return;
    if (!last) {
      if (isMediaAudible(el)) recompute();
    } else if (isMediaStream(el.srcObject) && !isMediaAudible(el)) {
      recompute();
    }
  }

  function watchElement(el) {
    if (!isMedia(el) || watched.has(el)) return;
    watched.add(el);
    try {
      el.addEventListener("playing", onPlaying);
      el.addEventListener("pause", onStop);
      el.addEventListener("ended", onStop);
      el.addEventListener("waiting", onWaiting);
      el.addEventListener("emptied", onStop);
      el.addEventListener("abort", onStop);
      el.addEventListener("volumechange", onVolume);
      el.addEventListener("timeupdate", onTimeUpdate);
    } catch (e) {}
  }

  function listenRoot(root) {
    try {
      root.addEventListener("playing", onPlaying, true);
      root.addEventListener("pause", onStop, true);
      root.addEventListener("ended", onStop, true);
      root.addEventListener("waiting", onWaiting, true);
      root.addEventListener("emptied", onStop, true);
      root.addEventListener("abort", onStop, true);
      root.addEventListener("volumechange", onVolume, true);
      root.addEventListener("timeupdate", onTimeUpdate, true);
    } catch (e) {}
  }

  listenRoot(window);

  // Detached elements (new Audio(url).play()) and shadow DOM media.
  try {
    if (typeof HTMLMediaElement === "function" && HTMLMediaElement.prototype && typeof HTMLMediaElement.prototype.play === "function") {
      var origPlay = HTMLMediaElement.prototype.play;
      HTMLMediaElement.prototype.play = function () {
        try { watchElement(this); } catch (e) {}
        return origPlay.apply(this, arguments);
      };
    }
  } catch (e) {}

  try {
    if (typeof Audio === "function") {
      var OrigAudio = Audio;
      var WrappedAudio = function () {
        if (!new.target) return OrigAudio.apply(this, arguments);
        var el = Reflect.construct(OrigAudio, arguments, new.target);
        try { watchElement(el); } catch (e) {}
        return el;
      };
      WrappedAudio.prototype = OrigAudio.prototype;
      Object.setPrototypeOf(WrappedAudio, OrigAudio);
      Audio = WrappedAudio;
    }
  } catch (e) {}

  try {
    if (typeof Element === "function" && Element.prototype && typeof Element.prototype.attachShadow === "function") {
      var origAttachShadow = Element.prototype.attachShadow;
      Element.prototype.attachShadow = function () {
        var sr = origAttachShadow.apply(this, arguments);
        try { if (sr) listenRoot(sr); } catch (e) {}
        return sr;
      };
    }
  } catch (e) {}

  // Web Audio API: passively tap nodes connected to an AudioContext's destination into an
  // AnalyserNode -> zero-gain sink so Chromium always renders it without altering playback.
  try {
    if (typeof AudioNode === "function" && AudioNode.prototype && typeof AudioNode.prototype.connect === "function") {
      var origConnect = AudioNode.prototype.connect;
      var origDisconnect = AudioNode.prototype.disconnect;

      function pollCtx(st) {
        if (st.ctx.state !== "running") {
          stopCtx(st);
          return;
        }
        try {
          st.analyser.getFloatTimeDomainData(st.buf);
          var loud = false;
          for (var i = 0; i < st.buf.length; i++) {
            var v = st.buf[i];
            if (v > SILENCE_EPS || v < -SILENCE_EPS) { loud = true; break; }
          }
          var now = performance.now();
          if (loud) {
            st.lastSound = now;
            if (!st.audible) { st.audible = true; recompute(); }
          } else if (st.audible && now - st.lastSound >= SILENCE_HOLDOFF_MS) {
            st.audible = false;
            recompute();
          }
        } catch (e) {
          stopCtx(st);
        }
      }

      function startCtx(st) {
        if (st.timer !== null) return;
        if (st.ctx.state !== "running") return;
        st.timer = setInterval(function () { pollCtx(st); }, POLL_MS);
        pollCtx(st);
      }

      function stopCtx(st) {
        if (st.timer !== null) {
          clearInterval(st.timer);
          st.timer = null;
        }
        if (st.audible) {
          st.audible = false;
          recompute();
        }
      }

      function getCtxState(ctx) {
        var st = ctxMap.get(ctx);
        if (st) return st;
        var analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        var sink = ctx.createGain();
        sink.gain.value = 0;
        origConnect.call(analyser, sink);
        origConnect.call(sink, ctx.destination);
        st = {
          ctx: ctx,
          analyser: analyser,
          sink: sink,
          buf: new Float32Array(analyser.fftSize),
          tapped: new WeakSet(),
          audible: false,
          lastSound: 0,
          timer: null,
        };
        ctxMap.set(ctx, st);
        contexts.add(st);
        ctx.addEventListener("statechange", function () {
          if (ctx.state === "running") {
            startCtx(st);
          } else {
            stopCtx(st);
            if (ctx.state === "closed") {
              contexts.delete(st);
            }
          }
        });
        return st;
      }

      AudioNode.prototype.connect = function (dest) {
        var res = origConnect.apply(this, arguments);
        try {
          if (dest && dest.context && dest === dest.context.destination) {
            var ctx = dest.context;
            var isOffline = typeof OfflineAudioContext === "function" && ctx instanceof OfflineAudioContext;
            if (!isOffline && typeof ctx.createAnalyser === "function") {
              var st = getCtxState(ctx);
              if (this !== st.sink && this !== st.analyser && !st.tapped.has(this)) {
                var outIdx = arguments.length >= 2 && typeof arguments[1] === "number" ? arguments[1] : 0;
                origConnect.call(this, st.analyser, outIdx);
                st.tapped.add(this);
                if (ctx.state === "running") startCtx(st);
              }
            }
          }
        } catch (e) {}
        return res;
      };

      if (typeof origDisconnect === "function") {
        AudioNode.prototype.disconnect = function (dest) {
          var res = origDisconnect.apply(this, arguments);
          try {
            var ctx = this && this.context;
            var st = ctx && ctxMap.get(ctx);
            if (st && st.tapped.has(this)) {
              if (arguments.length === 0 || typeof dest === "number") {
                st.tapped.delete(this);
              } else if (dest === ctx.destination) {
                try { origDisconnect.call(this, st.analyser); } catch (e) {}
                st.tapped.delete(this);
              }
            }
          } catch (e) {}
          return res;
        };
      }
    }
  } catch (e) {}

  addEventListener("pagehide", function () {
    activeMedia.forEach(function (el) { clearWaitTimer(el); });
    activeMedia.clear();
    contexts.forEach(function (st) {
      if (st.timer !== null) { clearInterval(st.timer); st.timer = null; }
      st.audible = false;
    });
    emit(false);
  }, true);

  addEventListener("pageshow", function () {
    recompute();
  }, true);
})
