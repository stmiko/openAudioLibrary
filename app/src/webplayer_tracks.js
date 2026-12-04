(() => {
  if (location.protocol !== "https:" || location.hostname !== "music.amazon.de" || window !== window.top) return;

  // Glanzlicht oben, drei Farbflecken und ein dunklerer Grund.
  const ANALYSIS_LAYERS = [
    "radial-gradient(circle at 34% 22%, rgba(255,255,255,.62), rgba(255,255,255,0) 30%)",
    "radial-gradient(circle, rgba(255,92,207,.95), rgba(255,92,207,0) 58%)",
    "radial-gradient(circle, rgba(64,196,255,.95), rgba(64,196,255,0) 58%)",
    "radial-gradient(circle, rgba(255,201,143,.9), rgba(255,201,143,0) 55%)",
    "linear-gradient(140deg, #7f6cf2, #c25ad9)"
  ].join(", ");

  // Mittelpunkte der Farbflecken auf einer Kreisbahn, je um ein Drittel
  // versetzt. Glanzlicht und Grund bleiben stehen.
  function orbit(step) {
    const spots = [0, 1, 2].map(spot => {
      const angle = 2 * Math.PI * (step / 8 + spot / 3);
      return `${(50 + 42 * Math.cos(angle)).toFixed(1)}% ${(50 + 42 * Math.sin(angle)).toFixed(1)}%`;
    });
    return ["0% 0%", ...spots, "0% 0%"].join(", ");
  }

  // Wandernde Farbflecken, ruhiges Atmen und ein Lichtring, der sich am
  // Höhepunkt löst und ausläuft. Ohne Web Animations API bleibt der Button
  // statisch; bei reduzierter Bewegung wandern nur die Farben.
  function styleAnalysisButton(target) {
    Object.assign(target.style, {
      border: "1.5px solid rgba(255,255,255,.75)",
      color: "white",
      font: "300 42px/1 sans-serif",
      textShadow: "0 1px 6px rgba(40,20,90,.45)",
      backgroundImage: ANALYSIS_LAYERS,
      backgroundSize: "100% 100%, 170% 170%, 170% 170%, 170% 170%, 100% 100%",
      backgroundPosition: orbit(0),
      backgroundRepeat: "no-repeat",
      boxShadow: "0 6px 22px rgba(0,0,0,.45), 0 0 18px rgba(180,110,255,.45)",
      transition: "filter .2s"
    });
    if (typeof target.animate !== "function") return;

    const drift = target.animate(
      Array.from({ length: 9 }, (_, step) => ({ backgroundPosition: orbit(step) })),
      { duration: 16000, iterations: Infinity }
    );
    const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (still) return;

    // Ein sanfter Puls alle sieben Sekunden; dazwischen ruht der Button.
    const rest = { scale: "1", boxShadow: "0 6px 22px rgba(0,0,0,.45), 0 0 14px rgba(180,110,255,.35)" };
    const hidden = { outline: "1.5px solid rgba(255,255,255,0)", outlineOffset: "0px" };
    const breathe = target.animate(
      [
        { ...rest, ...hidden, easing: "ease-in-out" },
        { ...rest, ...hidden, easing: "ease-in-out", offset: 0.55 },
        { scale: "1.04", boxShadow: "0 8px 26px rgba(0,0,0,.45), 0 0 26px rgba(240,120,230,.55)",
          outline: "1.5px solid rgba(255,255,255,.7)", outlineOffset: "2px", easing: "ease-out", offset: 0.7 },
        { ...rest, outline: "1.5px solid rgba(255,255,255,.25)", outlineOffset: "10px", easing: "ease-out", offset: 0.85 },
        { ...rest, outline: "1.5px solid rgba(255,255,255,0)", outlineOffset: "16px" }
      ],
      { duration: 7000, iterations: Infinity }
    );

    const hovered = "brightness(1.12) saturate(1.15)";
    target.addEventListener("mouseenter", () => {
      drift.playbackRate = 1.5;
      target.style.filter = hovered;
    });
    target.addEventListener("mouseleave", () => {
      drift.playbackRate = 1;
      target.style.filter = "";
    });
    target.addEventListener("pointerdown", () => {
      target.animate([{ translate: "0 0" }, { translate: "0 1px" }, { translate: "0 0" }], 180);
      target.style.filter = "brightness(.95) saturate(1.2)";
    });
    target.addEventListener("pointerup", () => { target.style.filter = hovered; });
  }

  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "+ Hinzufügen";
  button.setAttribute("aria-label", "Titel zur Aufgabenliste hinzufügen");
  Object.assign(button.style, {
    position: "fixed", zIndex: "2147483647", display: "none", padding: "5px 12px",
    border: "2px solid rgba(255,255,255,.85)", borderRadius: "20px",
    color: "white", font: "bold 13px sans-serif", cursor: "pointer",
    background: "linear-gradient(110deg, #159ad6, #6954e7, #e83db6)",
    boxShadow: "0 2px 12px rgba(0,0,0,.5)"
  });
  const analysisButton = document.createElement("button");
  analysisButton.type = "button";
  analysisButton.textContent = "+";
  analysisButton.setAttribute("aria-label", "Seite analysieren und Titel auswählen");
  analysisButton.title = "Seite analysieren und Titel auswählen";
  Object.assign(analysisButton.style, {
    position: "fixed", zIndex: "2147483646", right: "34px", bottom: "108px",
    width: "64px", height: "64px", borderRadius: "50%", cursor: "pointer", padding: "0"
  });
  styleAnalysisButton(analysisButton);
  analysisButton.addEventListener("click", event => {
    event.preventDefault();
    event.stopPropagation();
    window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
  });
  let active;
  let activeRegion;
  let recognitionEnabled = false;

  function trackId(anchor) {
    const url = new URL(anchor.href, location.href);
    const match = url.origin === location.origin && url.pathname.match(/^\/tracks\/([a-z0-9]+)\/?$/i);
    return match ? match[1] : null;
  }
  function trackFrom(anchor) {
    const id = trackId(anchor);
    if (!id) return null;
    const instruction = /^(?:zu|zum|zur)\s+.+\s+navigieren[.!]?$/iu;
    for (const candidate of [anchor.innerText, anchor.textContent, anchor.getAttribute("aria-label")]) {
      const title = (candidate || "").replace(/\s+/g, " ").trim();
      if (title && title.length <= 1024 && !instruction.test(title)) return { id, title };
    }
    return null;
  }
  function allAnchors(root, result) {
    root.querySelectorAll("a[href*='/tracks/']").forEach(anchor => result.push(anchor));
    root.querySelectorAll("*").forEach(element => {
      if (element.shadowRoot) allAnchors(element.shadowRoot, result);
    });
  }
  function collectTracks() {
    const anchors = [];
    allAnchors(document, anchors);
    const tracks = new Map();
    anchors.forEach(anchor => {
      if (!anchor.getClientRects().length) return;
      const track = trackFrom(anchor);
      if (!track) return;
      const existing = tracks.get(track.id);
      if (existing === undefined) tracks.set(track.id, track);
      else if (existing && existing.title !== track.title) tracks.set(track.id, null);
    });
    return Array.from(tracks.values()).filter(Boolean);
  }
  function detect() {
    if (!recognitionEnabled) return;
    window.ipc.postMessage(JSON.stringify({ type: "detected", tracks: collectTracks() }));
  }
  let timer;
  function scheduleDetect() {
    clearTimeout(timer);
    timer = setTimeout(detect, 500);
  }
  window.__audioLibrarySetRecognition = enabled => {
    recognitionEnabled = enabled === true;
    if (recognitionEnabled) {
      scheduleDetect();
    } else {
      button.style.display = "none";
      window.ipc.postMessage(JSON.stringify({ type: "detected", tracks: [] }));
    }
  };
  window.__audioLibraryAnalyze = id => {
    window.ipc.postMessage(JSON.stringify({ type: "analysis_result", id, tracks: collectTracks() }));
  };
  let lastTitle;
  function reportNowPlaying() {
    const metadata = navigator.mediaSession && navigator.mediaSession.metadata;
    const title = metadata && typeof metadata.title === "string"
      ? metadata.title.replace(/\s+/g, " ").trim().slice(0, 1024) || null
      : null;
    if (title !== lastTitle) {
      lastTitle = title;
      window.ipc.postMessage(JSON.stringify({ type: "now_playing", title }));
    }
  }
  let lastCurrentTrack;
  function currentTrack() {
    const candidates = Array.from(document.querySelectorAll('a[data-testid="MiniPlayer_Title"]'))
      .filter(anchor => anchor.getClientRects().length)
      .map(trackFrom);
    const first = candidates[0];
    return first && candidates.every(candidate =>
      candidate && candidate.id === first.id && candidate.title === first.title
    ) ? first : null;
  }
  function reportCurrentTrack() {
    const track = currentTrack();
    const serialized = JSON.stringify(track);
    if (serialized !== lastCurrentTrack) {
      lastCurrentTrack = serialized;
      window.ipc.postMessage(JSON.stringify({ type: "current_track", track }));
    }
  }
  let pendingStart;
  let activePlayback;
  let lastPlayback;
  function reportBoundary(boundary, track, element, reason, trigger) {
    window.ipc.postMessage(JSON.stringify({
      type: "track_boundary", boundary, track,
      position: element.currentTime, duration: element.duration, reason, trigger
    }));
  }
  function interruptPlayback(reason, event) {
    if (activePlayback) {
      lastPlayback = { track: activePlayback.track, duration: activePlayback.duration };
      reportBoundary("interrupted", activePlayback.track, {
        currentTime: activePlayback.lastPosition,
        duration: activePlayback.duration
      }, reason, {
        event: event.type,
        position: Number.isFinite(event.target.currentTime) ? event.target.currentTime : null,
        duration: Number.isFinite(event.target.duration) ? event.target.duration : null
      });
    }
    activePlayback = undefined;
    pendingStart = undefined;
  }
  // Ereignisse des Medienelements für das Protokoll der App, ohne Adresse
  // oder Quelle. Den Fortschritt meldet erst eine neue 10-s-Marke, damit
  // nicht jedes timeupdate ankommt; Sprünge und Neuladen setzen die Marke
  // zurück.
  let lastProgressMark;
  function reportMediaEvent(event) {
    const element = event.target;
    if (!element) return;
    const position = Number.isFinite(element.currentTime) && element.currentTime >= 0
      ? element.currentTime : null;
    if (event.type === "timeupdate") {
      const mark = position === null ? null : Math.floor(position / 10);
      if (mark === lastProgressMark) return;
      lastProgressMark = mark;
    } else if (["seeking", "emptied", "loadstart"].includes(event.type)) {
      lastProgressMark = undefined;
    }
    window.ipc.postMessage(JSON.stringify({
      type: "media_event", event: event.type, position,
      duration: Number.isFinite(element.duration) && element.duration >= 0 ? element.duration : null,
      paused: element.paused === true, track: currentTrack()
    }));
  }
  function observeBoundary(event) {
    reportMediaEvent(event);
    const element = event.target;
    const media = document.querySelectorAll("audio,video");
    if (!Array.from(media).includes(element)) {
      if (activePlayback && activePlayback.element === element) interruptPlayback("element_removed", event);
      return;
    }
    const track = currentTrack();
    const matches = observation => track && observation && observation.element === element
      && observation.track.id === track.id && observation.track.title === track.title;
    if (media.length !== 1 || element.seeking || element.loop
        || element.playbackRate !== 1
        || !Number.isFinite(element.currentTime) || !Number.isFinite(element.duration)
        || element.currentTime < 0 || element.duration <= 0
        || ["seeking", "emptied", "error", "loadstart"].includes(event.type)) {
      const reason = media.length !== 1 ? "multiple_media"
        : element.seeking || event.type === "seeking" ? "seeking"
        : element.loop ? "loop"
        : element.playbackRate !== 1 ? "playback_rate"
        : !Number.isFinite(element.currentTime) || !Number.isFinite(element.duration)
          || element.currentTime < 0 || element.duration <= 0 ? "invalid_times"
        : event.type;
      interruptPlayback(reason, event);
      return;
    }
    if (["waiting", "stalled"].includes(event.type)) {
      if (activePlayback) interruptPlayback(event.type, event);
      return;
    }
    const now = performance.now();
    const sameMedia = activePlayback && activePlayback.element === element
      && activePlayback.source === element.currentSrc;
    if (activePlayback && sameMedia) {
      const elapsed = (now - activePlayback.lastWall) / 1000;
      const progress = element.currentTime - activePlayback.lastPosition;
      const totalElapsed = (now - activePlayback.startWall) / 1000;
      const totalProgress = element.currentTime - activePlayback.startPosition;
      const durationUpdate = event.type === "durationchange" && matches(activePlayback)
        && !element.paused && element.currentTime <= element.duration
        && element.duration <= activePlayback.duration;
      if (elapsed < 0 || progress < -0.05 || progress > elapsed + 0.15
          || Math.abs(totalProgress - totalElapsed) > 0.15
          || (Math.abs(element.duration - activePlayback.duration) > 0.05 && !durationUpdate)) {
        const reason = elapsed < 0 ? "clock_regression"
          : progress < -0.05 ? "backward_progress"
          : progress > elapsed + 0.15 ? "forward_progress"
          : Math.abs(totalProgress - totalElapsed) > 0.15 ? "clock_mismatch"
          : "duration_changed";
        interruptPlayback(reason, event);
        return;
      }
      if (durationUpdate) activePlayback.duration = element.duration;
    }
    const sameMediaAtEnd = sameMedia && activePlayback.source
      && Math.abs(element.duration - activePlayback.duration) <= 0.05
      && Math.abs(element.duration - element.currentTime) <= 0.05;
    if (event.type === "ended") {
      if (sameMediaAtEnd && element.ended) {
        reportBoundary("end", activePlayback.track, element);
        lastPlayback = { track: activePlayback.track, duration: activePlayback.duration };
        activePlayback = undefined;
        pendingStart = undefined;
      } else {
        interruptPlayback("end_unconfirmed", event);
      }
      return;
    }
    if (activePlayback && (!sameMedia || (!matches(activePlayback) && !(sameMediaAtEnd && ["pause", "timeupdate"].includes(event.type))))) {
      interruptPlayback(sameMedia ? "track_changed" : "source_changed", event);
    } else if (activePlayback) {
      activePlayback.lastPosition = element.currentTime;
      activePlayback.lastWall = now;
      if (event.type === "timeupdate" && matches(activePlayback) && !element.ended) {
        window.ipc.postMessage(JSON.stringify({
          type: "media_position", track: activePlayback.track, position: element.currentTime
        }));
      }
    }
    if (!matches(pendingStart)) pendingStart = undefined;
    if (event.type === "play") {
      pendingStart = track && !activePlayback && element.currentTime <= 0.05
        ? { element, track } : undefined;
    } else if (event.type === "playing") {
      const conflictingDuration = lastPlayback && track && track.id === lastPlayback.track.id
        && Math.abs(element.duration - lastPlayback.duration) > 0.05;
      if (matches(pendingStart) && !conflictingDuration && element.currentTime <= 0.05 && !element.paused && element.currentSrc) {
        activePlayback = {
          element, track, duration: element.duration, source: element.currentSrc,
          startPosition: element.currentTime, startWall: now,
          lastPosition: element.currentTime, lastWall: now
        };
        reportBoundary("start", track, element);
      }
      pendingStart = undefined;
    } else if (event.type === "pause") {
      pendingStart = undefined;
      if (!element.ended) interruptPlayback("paused", event);
    }
  }
  for (const event of ["play", "playing", "pause", "ended", "seeking", "emptied", "error", "loadstart", "timeupdate", "durationchange", "waiting", "stalled", "ratechange"]) {
    document.addEventListener(event, observeBoundary, true);
  }
  let lastPlaybackState;
  function reportPlayback() {
    const media = document.querySelectorAll("audio,video");
    let state;
    if (media.length === 0) state = "no_media";
    else if (media.length !== 1) state = "multiple_media";
    else {
      const element = media[0];
      if (element.ended) state = "ended";
      else if (element.seeking) state = "seeking";
      else if (element.readyState === 0) state = "loading";
      else if (!Number.isFinite(element.duration) || element.duration <= 0) state = "duration_unavailable";
      else state = element.paused ? "paused" : "playing";
    }
    if (state !== lastPlaybackState) {
      lastPlaybackState = state;
      window.ipc.postMessage(JSON.stringify({ type: "playback", state }));
    }
  }
  document.addEventListener("pointerover", event => {
    if (!recognitionEnabled) return;
    const path = event.composedPath();
    if (path.includes(button)) return;
    let anchor = path.find(node => node instanceof HTMLAnchorElement && node.href.includes("/tracks/"));
    let region = anchor;
    if (!anchor) {
      for (const node of path) {
        if (!(node instanceof Element) || node === button) continue;
        const rect = node.getBoundingClientRect();
        if (rect.width > 600 || rect.height > 400) continue;
        const links = Array.from(node.querySelectorAll("a[href*='/tracks/']"))
          .filter(link => trackId(link));
        if (links.length && links.every(link => trackId(link) === trackId(links[0]))) {
          anchor = links[0];
          region = node;
          break;
        }
      }
    }
    if (!anchor) {
      active = undefined;
      activeRegion = undefined;
      button.style.display = "none";
      return;
    }
    const track = collectTracks().find(track => track.id === trackId(anchor));
    if (!track) {
      active = undefined;
      activeRegion = undefined;
      button.style.display = "none";
      return;
    }
    active = track;
    activeRegion = region;
    const rect = region.getBoundingClientRect();
    button.style.left = `${Math.max(0, Math.min(rect.left, innerWidth - 120))}px`;
    button.style.top = `${Math.max(0, rect.top)}px`;
    button.style.display = "block";
  }, true);
  document.addEventListener("pointerout", event => {
    if (event.relatedTarget === button || button.contains(event.relatedTarget)) return;
    if (activeRegion && event.relatedTarget && activeRegion.contains(event.relatedTarget)) return;
    const path = event.composedPath();
    if (path.includes(button) || path.includes(activeRegion)) {
      button.style.display = "none";
    }
  }, true);
  document.addEventListener("scroll", () => { button.style.display = "none"; }, true);
  button.addEventListener("click", event => {
    event.preventDefault();
    event.stopPropagation();
    if (active) window.ipc.postMessage(JSON.stringify({ type: "add", track: active }));
    button.style.display = "none";
  });
  function start() {
    document.body.appendChild(button);
    document.body.appendChild(analysisButton);
    new MutationObserver(scheduleDetect).observe(document.body, { childList: true, subtree: true });
    window.ipc.postMessage(JSON.stringify({ type: "recognition_ready" }));
    reportNowPlaying();
    reportCurrentTrack();
    reportPlayback();
    setInterval(reportNowPlaying, 1000);
    setInterval(reportCurrentTrack, 1000);
    setInterval(reportPlayback, 1000);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
})();
