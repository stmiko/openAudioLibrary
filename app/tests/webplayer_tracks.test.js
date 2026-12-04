const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const script = fs.readFileSync(path.join(__dirname, "..", "src", "webplayer_tracks.js"), "utf8");

function setup(hostname = "music.amazon.de", isTop = true, reducedMotion = false) {
  const elements = [];
  const messages = [];
  const media = [];
  const intervals = [];
  const anchors = [];
  const currentTracks = [];
  const documentEvents = {};
  let now = 0;
  class Element {}
  class HTMLAnchorElement extends Element {}
  const document = {
    readyState: "complete",
    body: { appendChild: element => elements.push(element) },
    createElement: () => ({
      style: {},
      events: {},
      setAttribute(name, value) { this[name] = value; },
      addEventListener(name, callback) { this.events[name] = callback; },
      contains() { return false; },
      animations: [],
      animate(frames, options) {
        const animation = { frames, options, playbackRate: 1 };
        this.animations.push(animation);
        return animation;
      }
    }),
    addEventListener(name, callback) { documentEvents[name] = callback; },
    querySelectorAll(selector) {
      if (selector === "audio,video") return media;
      if (selector === "a[href*='/tracks/']") return anchors;
      if (selector === 'a[data-testid="MiniPlayer_Title"]') return currentTracks;
      return [];
    }
  };
  const window = { ipc: { postMessage: value => messages.push(JSON.parse(value)) } };
  window.top = isTop ? window : {};
  const context = {
    window, document,
    location: { protocol: "https:", hostname, origin: `https://${hostname}`, href: `https://${hostname}/` },
    navigator: {}, URL, Element, HTMLAnchorElement, innerWidth: 1200,
    performance: { now: () => now },
    MutationObserver: class { observe() {} },
    setTimeout() { return 1; },
    clearTimeout() {},
    setInterval(callback) { intervals.push(callback); },
    matchMedia: query => ({ matches: reducedMotion && query === "(prefers-reduced-motion: reduce)" })
  };
  vm.runInNewContext(script, context);
  return { elements, messages, window, media, intervals, anchors, currentTracks, documentEvents, Element, HTMLAnchorElement,
    advance: milliseconds => { now += milliseconds; } };
}

for (const state of [false, true]) {
  const { elements, messages, window } = setup();
  assert.equal(elements.length, 2);
  const analysis = elements.find(element => element["aria-label"] === "Seite analysieren und Titel auswählen");
  assert.ok(analysis);
  assert.equal(analysis.style.position, "fixed");
  assert.match(analysis.style.backgroundImage, /radial-gradient/);
  const [drift, breathe, ...more] = analysis.animations;
  assert.equal(more.length, 0);
  assert.equal(drift.options.iterations, Infinity);
  assert.equal(breathe.options.iterations, Infinity);
  assert.ok(breathe.frames.some(frame => frame.outlineOffset === "16px"));
  analysis.events.mouseenter();
  assert.ok(drift.playbackRate > 1);
  assert.equal(breathe.playbackRate, 1);
  assert.ok(breathe.options.duration >= 6000);
  analysis.events.mouseleave();
  assert.equal(drift.playbackRate, 1);
  window.__audioLibrarySetRecognition(state);
  messages.length = 0;
  let prevented = false;
  let stopped = false;
  analysis.events.click({
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; }
  });
  assert.ok(prevented && stopped);
  assert.deepEqual(messages, [{ type: "open_analysis" }]);
  window.__audioLibraryAnalyze(37);
  assert.deepEqual(messages[1], { type: "analysis_result", id: 37, tracks: [] });
}

{
  const { messages, currentTracks, intervals } = setup();
  const link = (id, title) => ({
    href: `https://music.amazon.de/tracks/${id}`,
    innerText: title,
    textContent: title,
    getAttribute: () => null,
    getClientRects: () => [1]
  });
  const update = () => intervals.forEach(callback => callback());
  const current = () => messages.filter(message => message.type === "current_track");
  assert.deepEqual(current(), [{ type: "current_track", track: null }]);
  currentTracks.push(link("A1", "Testtitel"));
  update();
  assert.deepEqual(current().at(-1), {
    type: "current_track", track: { id: "A1", title: "Testtitel" }
  });
  currentTracks.push(link("B2", "Anderer Titel"));
  update();
  assert.equal(current().at(-1).track, null);
  currentTracks.length = 0;
  update();
  assert.equal(current().at(-1).track, null);
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  const title = id => ({
    href: `https://music.amazon.de/tracks/${id}`,
    innerText: id,
    textContent: id,
    getAttribute: () => null,
    getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  currentTracks.push(title("A1"));
  const fire = type => documentEvents[type]({ type, target: element });
  const boundaries = () => messages.filter(message => message.type === "track_boundary")
    .map(message => [message.boundary, message.track.id]);
  fire("play");
  fire("playing");
  advance(10000);
  element.currentTime = 10;
  element.ended = true;
  currentTracks[0] = title("B2");
  fire("timeupdate");
  fire("pause");
  fire("ended");
  fire("ended");
  assert.deepEqual(boundaries(), [["start", "A1"], ["end", "A1"]]);
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary")
      .map(message => [message.position, message.duration]),
    [[0, 10], [10, 10]]
  );

  element.currentTime = 3;
  element.ended = false;
  fire("play");
  fire("playing");
  assert.equal(boundaries().length, 2);
  for (const invalidation of ["pause", "seeking", "source change", "multiple media", "waiting", "stalled", "ratechange", "jump", "duration change"]) {
    currentTracks[0] = title("A1");
    element.currentTime = 0;
    element.ended = false;
    element.playbackRate = 1;
    element.currentSrc = "https://example.test/a";
    fire("play");
    fire("playing");
    if (invalidation === "source change") element.currentSrc = "https://example.test/b";
    else if (invalidation === "multiple media") media.push({});
    else {
      element.currentTime = 5;
      if (invalidation !== "jump") advance(5000);
      if (invalidation === "ratechange") element.playbackRate = 1.5;
      if (invalidation === "duration change") element.duration = 11;
      fire(invalidation === "jump" || invalidation === "duration change" ? "timeupdate" : invalidation);
    }
    element.currentTime = 10;
    element.ended = true;
    fire("ended");
    element.duration = 10;
    if (media.length > 1) media.pop();
  }
  assert.deepEqual(boundaries(), [
    ["start", "A1"], ["end", "A1"],
    ...Array.from({ length: 9 }, () => [["start", "A1"], ["interrupted", "A1"]]).flat()
  ]);
  assert.deepEqual(
    messages.filter(message => message.boundary === "interrupted").map(message => message.reason),
    ["paused", "seeking", "end_unconfirmed", "multiple_media", "waiting", "stalled",
      "playback_rate", "forward_progress", "duration_changed"]
  );
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  const title = id => ({
    href: `https://music.amazon.de/tracks/${id}`, innerText: id, textContent: id,
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 262.1, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  currentTracks.push(title("A1"));
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  advance(262000);
  element.currentTime = 262;
  fire("timeupdate");
  element.duration = 300.33;
  fire("timeupdate");
  element.currentTime = 0;
  element.currentSrc = "https://example.test/b";
  fire("play");
  fire("playing");
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary")
      .map(message => [message.boundary, message.track.id, message.reason]),
    [["start", "A1", undefined], ["interrupted", "A1", "duration_changed"]]
  );
  assert.deepEqual(
    messages.find(message => message.boundary === "interrupted").trigger,
    { event: "timeupdate", position: 262, duration: 300.33 }
  );
  currentTracks[0] = title("B2");
  fire("play");
  fire("playing");
  assert.equal(messages.filter(message => message.type === "track_boundary").at(-1).track.id, "B2");
}

// Im Webplayer gemessene durationchange-Werte vom 04.12.2026.
for (const [initial, corrected, changeAt] of [[262.1, 262.007, 258.223], [300.327, 300.213, 296.442]]) {
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: initial, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  advance(changeAt * 1000);
  element.currentTime = changeAt;
  element.duration = corrected;
  fire("durationchange");
  advance((corrected - changeAt) * 1000);
  element.currentTime = corrected;
  element.ended = true;
  fire("ended");
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary").map(message => [message.boundary, message.duration]),
    [["start", initial], ["end", corrected]]
  );
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  const title = id => ({
    href: `https://music.amazon.de/tracks/${id}`, innerText: id, textContent: id,
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 262.1, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  currentTracks.push(title("A1"));
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  advance(43);
  element.currentTime = 0.043;
  fire("timeupdate");
  assert.deepEqual(messages.filter(message => message.type === "media_position"), [
    { type: "media_position", track: { id: "A1", title: "A1" }, position: 0.043 }
  ]);
  currentTracks[0] = title("B2");
  advance(261);
  element.currentTime = 0.304;
  fire("timeupdate");
  assert.equal(messages.filter(message => message.type === "media_position").length, 1);
  currentTracks[0] = title("A1");
  element.currentTime = 0;
  fire("play");
  fire("playing");
  fire("seeking");
  advance(100);
  element.currentTime = 0.1;
  fire("timeupdate");
  assert.equal(messages.filter(message => message.type === "media_position").length, 1);
}

for (const invalidation of ["source", "track", "paused", "past_end", "increase"]) {
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  const title = id => ({
    href: `https://music.amazon.de/tracks/${id}`, innerText: id, textContent: id,
    getAttribute: () => null, getClientRects: () => [1]
  });
  currentTracks.push(title("A1"));
  const element = { currentTime: 0, duration: 262.1, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  advance(258223);
  element.currentTime = 258.223;
  element.duration = 262.007;
  if (invalidation === "source") element.currentSrc = "https://example.test/b";
  if (invalidation === "track") currentTracks[0] = title("B2");
  if (invalidation === "paused") element.paused = true;
  if (invalidation === "past_end") element.duration = 250;
  if (invalidation === "increase") element.duration = 300.327;
  fire("durationchange");
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary").map(message => message.boundary),
    ["start", "interrupted"]
  );
}

{
  const { messages, media, currentTracks, documentEvents } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  element.currentTime = NaN;
  element.duration = NaN;
  fire("emptied");
  assert.deepEqual(
    messages.find(message => message.boundary === "interrupted").trigger,
    { event: "emptied", position: null, duration: null }
  );
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0.051, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  const boundaries = () => messages.filter(message => message.type === "track_boundary");
  fire("play");
  fire("playing");
  assert.equal(boundaries().length, 0);
  element.currentTime = 0;
  fire("play");
  fire("waiting");
  fire("playing");
  advance(9900);
  element.currentTime = 9.9;
  element.ended = true;
  fire("ended");
  assert.deepEqual(boundaries().map(message => message.boundary), ["start", "interrupted"]);
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  for (let second = 1; second <= 10; second++) {
    advance(1020);
    element.currentTime = second;
    element.ended = second === 10;
    fire(second === 10 ? "ended" : "timeupdate");
  }
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary").map(message => message.boundary),
    ["start", "interrupted"]
  );
  assert.equal(messages.find(message => message.boundary === "interrupted").reason, "clock_mismatch");
}

{
  const { messages, media, intervals } = setup();
  const playbackMessages = () => messages.filter(message => message.type === "playback");
  const update = () => intervals.forEach(callback => callback());
  assert.deepEqual(playbackMessages(), [{ type: "playback", state: "no_media" }]);
  const element = { ended: false, seeking: false, duration: NaN, readyState: 0, paused: true };
  media.push(element);
  update();
  assert.equal(playbackMessages().at(-1).state, "loading");
  element.readyState = 4;
  update();
  assert.equal(playbackMessages().at(-1).state, "duration_unavailable");
  element.duration = 262;
  update();
  assert.equal(playbackMessages().at(-1).state, "paused");
  element.paused = false;
  update();
  assert.equal(playbackMessages().at(-1).state, "playing");
  const count = playbackMessages().length;
  update();
  assert.equal(playbackMessages().length, count);
  element.seeking = true;
  update();
  assert.equal(playbackMessages().at(-1).state, "seeking");
  element.seeking = false;
  element.ended = true;
  update();
  assert.equal(playbackMessages().at(-1).state, "ended");
  media.push({});
  update();
  assert.equal(playbackMessages().at(-1).state, "multiple_media");
  media.length = 0;
  update();
  assert.equal(playbackMessages().at(-1).state, "no_media");
}

{
  const { elements, messages, window, anchors, documentEvents, HTMLAnchorElement } = setup();
  function link(id, text, label) {
    return Object.assign(new HTMLAnchorElement(), {
      href: `https://music.amazon.de/tracks/${id}`,
      innerText: text,
      textContent: text,
      getAttribute(name) { return name === "aria-label" ? label : null; },
      getClientRects() { return [1]; },
      getBoundingClientRect() { return { left: 10, top: 20 }; }
    });
  }
  anchors.push(
    link("A1", "", "Zu Testtitel navigieren"),
    link("A1", "Testtitel", "Testtitel"),
    link("B2", "", "Zu Unbekannt navigieren"),
    link("C3", "Erste Fassung", ""),
    link("C3", "Andere Fassung", "")
  );
  messages.length = 0;
  window.__audioLibraryAnalyze(42);
  assert.deepEqual(messages, [{
    type: "analysis_result", id: 42, tracks: [{ id: "A1", title: "Testtitel" }]
  }]);
  window.__audioLibrarySetRecognition(true);
  const addButton = elements.find(element => element["aria-label"] === "Titel zur Aufgabenliste hinzufügen");
  documentEvents.pointerover({ composedPath: () => [anchors[0]] });
  assert.equal(addButton.style.display, "block");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, [{ type: "add", track: { id: "A1", title: "Testtitel" } }]);
  documentEvents.pointerover({ composedPath: () => [anchors[1]] });
  documentEvents.pointerover({ composedPath: () => [anchors[2]] });
  assert.equal(addButton.style.display, "none");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, []);
  documentEvents.pointerover({ composedPath: () => [anchors[3]] });
  assert.equal(addButton.style.display, "none");
}

{
  const { elements, messages, window, anchors, documentEvents, Element, HTMLAnchorElement } = setup();
  const link = (id, title) => Object.assign(new HTMLAnchorElement(), {
    href: `https://music.amazon.de/tracks/${id}`, innerText: title, textContent: title,
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 20, top: 220, width: 120, height: 20 })
  });
  const coverLink = link("A1", "");
  const titleLink = link("A1", "Testtitel");
  const otherLink = link("B2", "Anderer Titel");
  anchors.push(coverLink, titleLink, otherLink);
  const region = links => Object.assign(new Element(), {
    getBoundingClientRect: () => ({ left: 10, top: 20, width: 180, height: 260 }),
    querySelectorAll: () => links
  });
  const addButton = elements.find(element => element["aria-label"] === "Titel zur Aufgabenliste hinzufügen");
  window.__audioLibrarySetRecognition(true);
  documentEvents.pointerover({ composedPath: () => [region([coverLink, titleLink])] });
  assert.equal(addButton.style.display, "block");
  assert.equal(addButton.style.top, "20px");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, [{ type: "add", track: { id: "A1", title: "Testtitel" } }]);
  documentEvents.pointerover({ composedPath: () => [region([titleLink, otherLink])] });
  assert.equal(addButton.style.display, "none");
  window.__audioLibrarySetRecognition(false);
  documentEvents.pointerover({ composedPath: () => [titleLink] });
  assert.equal(addButton.style.display, "none");
}

{
  const { elements } = setup("music.amazon.de", true, true);
  const analysis = elements.find(element => element["aria-label"] === "Seite analysieren und Titel auswählen");
  assert.equal(analysis.animations.length, 1);
  assert.equal(analysis.events.mouseenter, undefined);
}

// Medienereignisse fürs Protokoll: jedes Ereignis außer timeupdate, dieses
// nur an neuen 10-s-Marken; ein Sprung setzt die Marke zurück.
{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: Infinity, paused: true, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("loadstart");
  element.duration = 262.1;
  fire("play");
  element.paused = false;
  fire("playing");
  for (const time of [0.25, 5, 9.99, 10.01, 15, 20.2]) {
    advance((time - element.currentTime) * 1000);
    element.currentTime = time;
    fire("timeupdate");
  }
  element.currentTime = 3;
  fire("seeking");
  fire("timeupdate");
  element.paused = true;
  fire("pause");
  const events = messages.filter(message => message.type === "media_event");
  assert.deepEqual(events.map(message => [message.event, message.position]), [
    ["loadstart", 0], ["play", 0], ["playing", 0], ["timeupdate", 0.25],
    ["timeupdate", 10.01], ["timeupdate", 20.2], ["seeking", 3], ["timeupdate", 3], ["pause", 3]
  ]);
  assert.deepEqual(events[0], {
    type: "media_event", event: "loadstart", position: 0, duration: null, paused: true,
    track: { id: "A1", title: "A1" }
  });
  assert.equal(events[2].duration, 262.1);
  assert.ok(events.every(message => !JSON.stringify(message).includes("example.test")));
  // Die Medienzeitmeldung für die laufende Titelbeobachtung bleibt bestehen.
  assert.ok(messages.some(message => message.type === "media_position"));
}

assert.equal(setup("example.com").elements.length, 0);
assert.equal(setup("music.amazon.de", false).elements.length, 0);
console.log("Webplayer-Analyse-Button: Tests bestanden.");
