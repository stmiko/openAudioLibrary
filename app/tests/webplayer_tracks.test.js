const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const script = fs.readFileSync(path.join(__dirname, "..", "src", "webplayer_tracks.js"), "utf8");

function setup(hostname = "music.amazon.de", isTop = true, reducedMotion = false, globals = {}, windowValues = {}, pathname = "/") {
  const elements = [];
  const messages = [];
  const media = [];
  const intervals = [];
  const anchors = [];
  const currentTracks = [];
  const rowMenus = [];
  const headings = [];
  const pageElements = [];
  const albumRows = [];
  const releaseDate = { element: null };
  const selected = {};
  const ldScripts = [];
  const documentEvents = {};
  const windowEvents = {};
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
      if (selector === "button[data-testid*='PlaylistTrack_ContextMenu']") return rowMenus;
      if (selector === "h1") return headings;
      if (selector === "*") return pageElements;
      if (selector === 'script[type="application/ld+json"]') return ldScripts;
      if (selector === "[data-testid='ListItem,album-descriptive-row-item']") return albumRows;
      return [];
    },
    querySelector(selector) {
      if (selector === "[data-testid='PageHeaderMetadata_TertiaryBox_ReleaseDate']") return releaseDate.element;
      return selected[selector] || null;
    }
  };
  const window = {
    ipc: { postMessage: value => messages.push(JSON.parse(value)) },
    addEventListener(name, callback) { (windowEvents[name] ||= []).push(callback); }
  };
  window.top = isTop ? window : {};
  Object.assign(window, { __audioLibraryLanguage: "en" }, windowValues);
  const location = { protocol: "https:", hostname, origin: `https://${hostname}`, href: `https://${hostname}${pathname}`, pathname };
  const context = {
    window, document,
    location,
    navigator: {}, URL, Element, HTMLAnchorElement, innerWidth: 1200, innerHeight: 800,
    performance: { now: () => now },
    MutationObserver: class { observe() {} },
    setTimeout() { return 1; },
    clearTimeout() {},
    setInterval(callback) { intervals.push(callback); },
    matchMedia: query => ({ matches: reducedMotion && query === "(prefers-reduced-motion: reduce)" })
  };
  vm.runInNewContext(script, Object.assign(context, globals));
  return { elements, messages, window, location, media, intervals, anchors, currentTracks, rowMenus, headings, pageElements, albumRows, releaseDate, selected, ldScripts, documentEvents, windowEvents, Element, HTMLAnchorElement,
    advance: milliseconds => { now += milliseconds; } };
}

// View to browse: nothing plays, play buttons are locked, the rest of the page remains
// operable.
{
  let paused = 0;
  class HTMLMediaElement { pause() { paused += 1; } play() { return Promise.resolve(); } }
  class DOMException extends Error { constructor(text, name) { super(text); this.name = name; } }
  const { elements, windowEvents } = setup("music.amazon.de", true, false, { DOMException },
    { HTMLMediaElement, __audioLibraryBrowseOnly: true });
  new HTMLMediaElement().play().then(
    () => assert.fail("Wiedergabe gestartet"),
    error => assert.equal(error.name, "NotAllowedError")
  );
  assert.equal(paused, 1);
  for (const callback of windowEvents.playing) callback({ type: "playing", target: new HTMLMediaElement() });
  assert.equal(paused, 2);

  const analysis = elements.find(element => element["aria-label"] === "Analyse page and choose tracks");
  assert.equal(analysis.style.display, "");
  const node = (tagName, attributes = {}, values = {}) => ({
    tagName, getAttribute: name => attributes[name] || null, ...values
  });
  const blocked = (type, path) => {
    let result = false;
    const event = {
      type, isTrusted: true, composedPath: () => path, target: null, clientX: 10, clientY: 10,
      preventDefault() { result = true; }, stopImmediatePropagation() {}
    };
    for (const callback of windowEvents[type] || []) callback(event);
    return result;
  };
  for (const control of [
    node("BUTTON", { "aria-label": "Spielen" }),
    node("BUTTON", { "aria-label": "Nico Moreno spielen" }),
    node("BUTTON", { "aria-label": "Vorschau", "data-testid": "IconButton,Toolbar_Play_Button" }),
    node("BUTTON", { "aria-label": "Zufallswiedergabe" }),
    node("BUTTON", { "aria-label": "Im Shufflemodus wiedergeben" }),
    node("A", {}, { href: "https://music.amazon.de/tracks/B0A?do=play" })
  ]) assert.equal(blocked("click", [node("SPAN"), control]), true);
  const banner = elements.find(element => /Playing is not possible in this view/.test(element.textContent || ""));
  assert.equal(banner.style.display, "block");
  for (const control of [
    node("BUTTON", { "aria-label": "Weitere Optionen für Track", "data-testid": "PlaylistTrack_ContextMenu" }),
    node("BUTTON", { "aria-label": "Bibliothek", "data-testid": "TopNavBar_LibraryTab" }),
    node("A", { "data-testid": "MiniPlayer_Title" }, { href: "https://music.amazon.de/albums/B0A" })
  ]) assert.equal(blocked("click", [node("SPAN"), control]), false);
  assert.equal(blocked("dblclick", [node("DIV")]), true);
  assert.equal(blocked("keydown", [node("INPUT")]), false);
}

// Without the identifier, the playback remains untouched.
{
  class HTMLMediaElement { play() { return "playing"; } }
  const { windowEvents } = setup("music.amazon.de", true, false, {}, { HTMLMediaElement });
  assert.equal(new HTMLMediaElement().play(), "playing");
  const event = { type: "click", isTrusted: true, composedPath: () => [{ tagName: "BUTTON", getAttribute: () => "Spielen" }],
    preventDefault() { assert.fail("click blocked"); }, stopImmediatePropagation() {} };
  for (const callback of windowEvents.click) callback(event);
}

for (const state of [false, true]) {
  const { elements, messages, window } = setup();
  assert.equal(elements.length, 3);
  const analysis = elements.find(element => element["aria-label"] === "Analyse page and choose tracks");
  assert.ok(analysis);
  assert.equal(analysis.style.position, "fixed");
  assert.match(analysis.style.backgroundImage, /radial-gradient/);
  const [drift, breathe, ...more] = analysis.animations;
  assert.equal(more.length, 0);
  assert.equal(drift.options.iterations, Infinity);
  assert.equal(breathe.options.iterations, Infinity);
  assert.ok(breathe.frames.some(frame => frame.outlineOffset === "12px"));
  assert.ok(breathe.frames.some(frame => frame.scale === "1.2"));
  assert.ok(breathe.frames.every(frame => "scale" in frame && "outline" in frame && "outlineOffset" in frame));
  analysis.events.mouseenter();
  assert.ok(drift.playbackRate > 1);
  assert.equal(breathe.playbackRate, 1);
  assert.ok(breathe.options.duration >= 6000);
  analysis.events.mouseleave();
  assert.equal(drift.playbackRate, 1);
  assert.equal(analysis.style.display, "none", "no “+” without recognition");
  window.__audioLibrarySetRecognition(state);
  assert.equal(analysis.style.display, state ? "" : "none");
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
  assert.deepEqual(messages[1], {
    type: "analysis_result", id: 37, tracks: [],
    structure: { header: [], skipped: [], path: "/", track_links: 0, row_menus: 0, id_elements: [], testids: [], years: [], rows: [], menu_paths: [], menu_context: null }
  });
}

// The own controls follow the app's language, also when it changes later.
{
  const { elements, window } = setup("music.amazon.de", true, false, {}, { __audioLibraryLanguage: "en" });
  const add = elements.find(element => element.textContent === "+ Add");
  assert.ok(add);
  assert.equal(add["aria-label"], "Add track to the task list");
  const analysis = elements.find(element => element["aria-label"] === "Analyse page and choose tracks");
  assert.ok(analysis);
  assert.equal(analysis.title, "Analyse page and choose tracks");
  window.__audioLibrarySetLanguage("de");
  assert.equal(analysis["aria-label"], "Seite analysieren und Titel auswählen");
  assert.equal(analysis.title, "Seite analysieren und Titel auswählen");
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
  currentTracks.push(link("B2", "Other track"));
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
  for (const invalidation of ["pause", "seeking", "source change", "multiple media", "waiting", "ratechange", "jump", "duration change"]) {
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
    ...Array.from({ length: 8 }, () => [["start", "A1"], ["interrupted", "A1"]]).flat()
  ]);
  assert.deepEqual(
    messages.filter(message => message.boundary === "interrupted").map(message => message.reason),
    ["paused", "seeking", "end_unconfirmed", "multiple_media", "waiting",
      "playback_rate", "forward_progress", "duration_changed"]
  );
}

{
  // "stalled" alone does not end the track; "waiting" afterwards does.
  for (const afterStall of ["playing on", "waiting"]) {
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
      advance(1000);
      element.currentTime = second;
      element.ended = second === 10;
      if (second === 4) fire("stalled");
      if (second === 6 && afterStall === "waiting") fire("waiting");
      fire(element.ended ? "ended" : "timeupdate");
    }
    const boundaries = messages.filter(message => message.type === "track_boundary");
    if (afterStall === "waiting") {
      assert.deepEqual(boundaries.map(message => message.boundary), ["start", "interrupted"]);
      assert.equal(boundaries[1].reason, "waiting");
    } else {
      assert.deepEqual(boundaries.map(message => message.boundary), ["start", "end"]);
    }
  }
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
  // The web player reported 262.01 s at position 258.28 s after initial reporting 262.10 s.
  advance(258280);
  element.currentTime = 258.28;
  element.duration = 262.01;
  fire("timeupdate");
  advance(3730);
  element.currentTime = 262.01;
  element.ended = true;
  fire("ended");
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary")
      .map(message => [message.boundary, message.duration]),
    [["start", 262.1], ["end", 262.01]]
  );
}

{
  // WebKit on macOS lengthened a track by 0.067 s just before its end (21-12-2026); a larger
  // lengthening and a second correction still end the track.
  for (const [lengthened, second, expected] of [
    [287.973, null, [["start", 287.906], ["end", 287.973]]],
    [288.106, null, [["start", 287.906], ["interrupted", 287.906]]],
    [287.973, 288.05, [["start", 287.906], ["interrupted", 287.973]]]
  ]) {
    const { messages, media, currentTracks, documentEvents, advance } = setup();
    currentTracks.push({
      href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
      getAttribute: () => null, getClientRects: () => [1]
    });
    const element = { currentTime: 0, duration: 287.906, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
    media.push(element);
    const fire = type => documentEvents[type]({ type, target: element });
    fire("play");
    fire("playing");
    advance(287803);
    element.currentTime = 287.803;
    element.duration = lengthened;
    fire("timeupdate");
    if (second !== null) {
      advance(100);
      element.currentTime = 287.903;
      element.duration = second;
      fire("timeupdate");
    }
    advance(Math.round((element.duration - element.currentTime) * 1000));
    element.currentTime = element.duration;
    element.ended = true;
    element.paused = true;
    fire("pause");
    fire("ended");
    const boundaries = messages.filter(message => message.type === "track_boundary");
    assert.deepEqual(boundaries.map(message => [message.boundary, message.duration]), expected);
    if (expected[1][0] === "interrupted") assert.equal(boundaries[1].reason, "duration_changed");
  }
}

{
  // Buffered ranges go to the log only as times and only when they change.
  const { messages, media, currentTracks, documentEvents } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const ranges = [[0, 12.3456]];
  const element = {
    currentTime: 2.1, duration: 240, paused: false, ended: false, playbackRate: 1,
    currentSrc: "https://example.test/a",
    buffered: { get length() { return ranges.length; }, start: i => ranges[i][0], end: i => ranges[i][1] }
  };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("progress");
  fire("timeupdate");
  ranges[0][1] = 20;
  ranges.push([30, 40]);
  fire("progress");
  assert.deepEqual(messages.filter(message => message.type === "media_buffered"), [
    { type: "media_buffered", ranges: [[0, 12.346]], position: 2.1 },
    { type: "media_buffered", ranges: [[0, 20], [30, 40]], position: 2.1 }
  ]);
}

{
  // WebKit sends the last "timeupdate" already paused, with the position at the lengthened
  // end (21-12-2026: 240.447 to 240.526 s; 25-12-2026: 242.900 to 243.013 s). Paused before
  // the end, more than 0.2 s, or more than 0.1 s while playing still ends the track.
  for (const [initial, lengthened, position, paused, expected] of [
    [240.447, 240.526, 240.526, true, "end"],
    [240.447, 240.526, 240.4, true, "interrupted"],
    [242.9, 243.013, 243.013, true, "end"],
    [242.9, 243.013, 242.95, true, "interrupted"],
    [242.9, 243.013, 242.95, false, "interrupted"],
    [242.9, 243.11, 243.11, true, "interrupted"]
  ]) {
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
    advance(Math.round((initial - 0.1) * 1000));
    element.currentTime = initial - 0.1;
    fire("timeupdate");
    advance(Math.round((position - initial + 0.1) * 1000));
    element.currentTime = position;
    element.duration = lengthened;
    element.paused = paused;
    element.ended = position === element.duration;
    fire("timeupdate");
    fire("pause");
    fire("ended");
    const boundaries = messages.filter(message => message.type === "track_boundary");
    assert.deepEqual(boundaries.map(message => [message.boundary, message.duration]),
      [["start", initial], [expected, expected === "end" ? lengthened : initial]]);
    if (expected === "interrupted") assert.equal(boundaries[1].reason, "duration_changed");
  }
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
  advance(258280);
  element.currentTime = 258.28;
  element.duration = 261.99;
  fire("timeupdate");
  assert.equal(messages.filter(message => message.type === "track_boundary").at(-1).reason, "duration_changed");
}

{
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const element = { currentTime: 0, duration: 262.1, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/a" };
  media.push(element);
  const fire = type => documentEvents[type]({ type, target: element });
  fire("play");
  fire("playing");
  advance(258280);
  element.currentTime = 258.28;
  element.duration = 262.01;
  fire("timeupdate");
  advance(100);
  element.currentTime = 258.38;
  element.duration = 261.92;
  fire("timeupdate");
  assert.equal(messages.filter(message => message.type === "track_boundary").at(-1).reason, "duration_changed");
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
    { event: "timeupdate", position: 262, duration: 300.33, paused: false, same_track: true }
  );
  currentTracks[0] = title("B2");
  fire("play");
  fire("playing");
  assert.equal(messages.filter(message => message.type === "track_boundary").at(-1).track.id, "B2");
}

// Durationchange values measured in the web player from 04.12.2026.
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
    { event: "emptied", position: null, duration: null, paused: false, same_track: true }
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
  // As measured with WebKit on macOS: "playing" comes 0.17 s before the position moves.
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
  advance(245);
  element.currentTime = 0.077;
  fire("timeupdate");
  for (let quarter = 1; quarter <= 40; quarter++) {
    advance(250);
    element.currentTime = Math.min(10, 0.077 + quarter * 0.25);
    element.ended = element.currentTime === 10;
    fire(element.ended ? "ended" : "timeupdate");
    if (element.ended) break;
  }
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary").map(message => message.boundary),
    ["start", "end"]
  );
}

function settleRun(steps) {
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
  for (const [wall, position] of steps) {
    advance(wall);
    element.currentTime = Math.min(10, position);
    element.ended = element.currentTime === 10;
    fire(element.ended ? "ended" : "timeupdate");
    if (element.ended) break;
  }
  const boundaries = messages.filter(message => message.type === "track_boundary");
  return {
    boundaries: boundaries.map(message => message.boundary),
    reason: (boundaries.find(message => message.boundary === "interrupted") || {}).reason
  };
}

function inStep(from, count) {
  const steps = [];
  for (let quarter = 1; quarter <= count; quarter++) steps.push([250, from + quarter * 0.25]);
  return steps;
}

{
  // Midnight Man in the video element, measured 23-12-2026: 0.194 s after 0.23 s, 0.275 s
  // after another 0.252 s, then in step with the clock.
  const result = settleRun([[230, 0.194], [252, 0.275], ...inStep(0.275, 40)]);
  assert.deepEqual(result.boundaries, ["start", "end"]);
}

{
  // The same lag one second after the position moved still interrupts.
  const result = settleRun([[230, 0.194], ...inStep(0.194, 4), [252, 1.275], ...inStep(1.275, 40)]);
  assert.deepEqual(result.boundaries, ["start", "interrupted"]);
  assert.equal(result.reason, "clock_mismatch");
}

{
  // A position ahead of the clock in the first second is still a jump.
  const result = settleRun([[230, 0.194], [100, 0.4], [100, 0.6], ...inStep(0.6, 40)]);
  assert.deepEqual(result.boundaries, ["start", "interrupted"]);
  assert.equal(result.reason, "clock_mismatch");
}

{
  // Measured 23-12-2026: the video element plays the track while the audio element
  // "montana-audio-element" stays paused and sends its own events in between ("seeking",
  // "durationchange", "stalled", "timeupdate"). They do not touch the track.
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const video = { tagName: "VIDEO", currentTime: 0, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/v" };
  const audio = { tagName: "AUDIO", currentTime: 77.745, duration: 187386.788, paused: true, ended: false, seeking: false, playbackRate: 1, currentSrc: "https://example.test/a", networkState: 1, readyState: 4 };
  media.push(video, audio);
  const fire = (type, target = video) => documentEvents[type]({ type, target });
  fire("loadstart", audio);
  audio.seeking = true;
  fire("seeking", audio);
  audio.seeking = false;
  fire("play");
  fire("durationchange", audio);
  fire("playing");
  advance(245);
  video.currentTime = 0.077;
  fire("timeupdate");
  for (let quarter = 1; quarter <= 40; quarter++) {
    advance(250);
    video.currentTime = Math.min(10, 0.077 + quarter * 0.25);
    video.ended = video.currentTime === 10;
    if (quarter === 10) fire("stalled", audio);
    if (quarter === 20) fire("timeupdate", audio);
    fire(video.ended ? "ended" : "timeupdate");
    if (video.ended) break;
  }
  assert.deepEqual(
    messages.filter(message => message.type === "track_boundary").map(message => message.boundary),
    ["start", "end"]
  );
}

{
  // If the paused audio element starts to play during the track, two players make sound:
  // the recording is interrupted.
  const { messages, media, currentTracks, documentEvents, advance } = setup();
  currentTracks.push({
    href: "https://music.amazon.de/tracks/A1", innerText: "A1", textContent: "A1",
    getAttribute: () => null, getClientRects: () => [1]
  });
  const video = { tagName: "VIDEO", currentTime: 0, duration: 10, paused: false, ended: false, playbackRate: 1, currentSrc: "https://example.test/v" };
  const audio = { tagName: "AUDIO", currentTime: 77.745, duration: 187386.788, paused: true, ended: false, seeking: false, playbackRate: 1, currentSrc: "https://example.test/a", networkState: 1, readyState: 4 };
  media.push(video, audio);
  const fire = (type, target = video) => documentEvents[type]({ type, target });
  fire("play");
  fire("playing");
  advance(250);
  video.currentTime = 0.25;
  fire("timeupdate");
  audio.paused = false;
  fire("play", audio);
  const boundaries = messages.filter(message => message.type === "track_boundary");
  assert.deepEqual(boundaries.map(message => message.boundary), ["start", "interrupted"]);
  assert.equal(boundaries.at(-1).reason, "multiple_media");
}

{
  const { messages, media, intervals } = setup();
  const playbackMessages = () => messages.filter(message => message.type === "playback");
  const update = () => intervals.forEach(callback => callback());
  assert.deepEqual(playbackMessages(), [{ type: "playback", state: "no_media" }]);
  const element = { ended: false, seeking: false, duration: NaN, readyState: 0, paused: true };
  media.push(element);
  update();
  assert.equal(playbackMessages().at(-1).state, "paused");
  element.paused = false;
  update();
  assert.equal(playbackMessages().at(-1).state, "loading");
  element.readyState = 4;
  update();
  assert.equal(playbackMessages().at(-1).state, "duration_unavailable");
  element.duration = 262;
  element.paused = true;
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
  // Two players that both make sound leave the assignment unclear.
  element.ended = false;
  media.push({ paused: false, ended: false });
  update();
  assert.equal(playbackMessages().at(-1).state, "multiple_media");
  media.length = 0;
  update();
  assert.equal(playbackMessages().at(-1).state, "no_media");
}

{
  // Measured 23-12-2026: the page holds a video element, empty until a track starts and then
  // playing it, and the audio element "montana-audio-element", which stays paused with a
  // stream of about 52 hours. Only the player that makes sound counts; two at once are
  // unclear.
  const { messages, media, intervals } = setup();
  const playbackMessages = () => messages.filter(message => message.type === "playback");
  const update = () => intervals.forEach(callback => callback());
  const video = {
    tagName: "VIDEO", src: "", currentSrc: "", srcObject: null, networkState: 0, readyState: 0,
    paused: true, ended: false, seeking: false, duration: NaN,
    getAttribute() { return null; }, querySelector() { return null; }
  };
  const audio = {
    tagName: "AUDIO", id: "montana-audio-element", src: "https://cdn.example/a", networkState: 1,
    readyState: 4, paused: true, ended: false, seeking: false, duration: 187386.788
  };
  media.push(video, audio);
  update();
  assert.equal(playbackMessages().at(-1).state, "paused");
  Object.assign(video, { currentSrc: "https://cdn.example/v", networkState: 2, readyState: 1 });
  audio.seeking = true;
  update();
  assert.equal(playbackMessages().at(-1).state, "paused");
  Object.assign(video, { paused: false, readyState: 4, duration: 184.165 });
  update();
  assert.equal(playbackMessages().at(-1).state, "playing");
  audio.paused = false;
  update();
  assert.equal(playbackMessages().at(-1).state, "multiple_media");
}

{
  // With more than one media element the log gets a description of each, without the path of
  // the stream address; an unchanged set is not sent again.
  const { messages, media, intervals } = setup();
  const elementMessages = () => messages.filter(message => message.type === "media_elements");
  const update = () => intervals.forEach(callback => callback());
  media.push({
    tagName: "AUDIO", src: "https://cdn.example/stream/secret.mp4?token=1", paused: false,
    readyState: 4, duration: 262, muted: false, volume: 1, isConnected: true,
    closest() { return { getAttribute() { return "PlayerBar"; } }; }
  });
  update();
  assert.equal(elementMessages().length, 0);
  media.push({
    tagName: "VIDEO", currentSrc: "blob:https://music.example/1234-5678", paused: true,
    readyState: 0, duration: NaN, muted: true, volume: 0, isConnected: true
  });
  update();
  update();
  assert.equal(elementMessages().length, 1);
  const [first, second] = elementMessages()[0].elements;
  assert.match(first, /^audio, src https:\/\/cdn\.example, playing, ready 4, dur 262\.000, unmuted, vol 1\.000, in page, in PlayerBar$/);
  assert.ok(!first.includes("secret") && !first.includes("token"), first);
  assert.match(second, /^video, src blob:https:\/\/music\.example, paused, ready 0, dur NaN, muted, vol 0\.000, in page, in -$/);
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
  assert.equal(messages.length, 1);
  assert.equal(messages[0].structure.track_links, anchors.length);
  delete messages[0].structure;
  assert.deepEqual(messages, [{
    type: "analysis_result", id: 42, tracks: [{ id: "A1", title: "Testtitel" }]
  }]);
  window.__audioLibrarySetRecognition(true);
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  documentEvents.pointerover({ composedPath: () => [anchors[0]] });
  assert.equal(addButton.style.display, "block");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, [{ type: "add", track: { id: "A1", title: "Testtitel" }, duration: null, playlist: null, details: null }]);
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
    getAttribute: () => null, getClientRects: () => [1], children: [],
    getBoundingClientRect: () => ({ left: 20, top: 220, width: 120, height: 20 })
  });
  // Length as in a track line: a leaf element with “m:ss”.
  const lengthCell = { children: [], textContent: " 5:00 " };
  const coverLink = link("A1", "");
  const titleLink = link("A1", "Testtitel");
  const otherLink = link("B2", "Other track");
  anchors.push(coverLink, titleLink, otherLink);
  const region = links => Object.assign(new Element(), {
    getBoundingClientRect: () => ({ left: 10, top: 20, width: 180, height: 260 }),
    querySelectorAll: selector => selector === "*" ? [...links, lengthCell] : links
  });
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  window.__audioLibrarySetRecognition(true);
  documentEvents.pointerover({ composedPath: () => [region([coverLink, titleLink])] });
  assert.equal(addButton.style.display, "block");
  // No space above the area: The button remains at its top edge.
  assert.equal(addButton.style.top, "20px");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, [{ type: "add", track: { id: "A1", title: "Testtitel" }, duration: "5:00", playlist: null, details: null }]);
  documentEvents.pointerover({ composedPath: () => [region([titleLink, otherLink])] });
  assert.equal(addButton.style.display, "none");
  window.__audioLibrarySetRecognition(false);
  documentEvents.pointerover({ composedPath: () => [titleLink] });
  assert.equal(addButton.style.display, "none");
}

{
  const { elements } = setup("music.amazon.de", true, true);
  const analysis = elements.find(element => element["aria-label"] === "Analyse page and choose tracks");
  assert.equal(analysis.animations.length, 1);
  assert.equal(analysis.events.mouseenter, undefined);
}

// Playlist tile: button appears, click opens the playlist via its link, the selection does
// not follow until the tracks are loaded and stable. Address forms as measured: in the page
// with hyphens, when sharing without (/user-playlists/<ID>?ref=...).
{
  const { elements, messages, window, location, anchors, rowMenus, intervals, documentEvents, Element, HTMLAnchorElement } = setup();
  let opened = 0;
  const playlistLink = id => Object.assign(new HTMLAnchorElement(), {
    href: `https://music.amazon.de/user-playlists/${id}?ref=dm_sh_test`, innerText: "Meine Liste", textContent: "Meine Liste",
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 30, top: 40, width: 180, height: 220 }),
    click() { opened += 1; }
  });
  const trackLink = (id, title) => Object.assign(new HTMLAnchorElement(), {
    href: `https://music.amazon.de/tracks/${id}`, innerText: title, textContent: title,
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 20, top: 300, width: 160, height: 20 })
  });
  const tile = links => Object.assign(new Element(), {
    getBoundingClientRect: () => ({ left: 30, top: 40, width: 180, height: 260 }),
    querySelectorAll: () => links
  });
  const rowMenu = (id, label) => ({ id, getAttribute: name => (name === "aria-label" ? label : null) });
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  const check = intervals.at(-1);
  window.__audioLibrarySetRecognition(true);

  // During the lock no playlist button, otherwise the page changed.
  window.__audioLibrarySetLocked(true);
  documentEvents.pointerover({ composedPath: () => [tile([playlistLink("340a73f0-6e69-4e35-9b46-a214242451ac"), playlistLink("340a73f0-6e69-4e35-9b46-a214242451ac")])] });
  assert.equal(addButton.style.display, "none");
  window.__audioLibrarySetLocked(false);

  documentEvents.pointerover({ composedPath: () => [tile([playlistLink("340a73f0-6e69-4e35-9b46-a214242451ac"), playlistLink("340a73f0-6e69-4e35-9b46-a214242451ac")])] });
  assert.equal(addButton.style.display, "block");
  assert.equal(addButton.textContent, "+ Playlist");
  assert.equal(addButton["aria-label"], "Choose tracks from this playlist");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.equal(opened, 1);
  assert.equal(addButton.style.display, "none");
  assert.deepEqual(messages, []);

  // Still on the old side: no choice.
  check();
  assert.deepEqual(messages.filter(message => message.type === "open_analysis"), []);
  // Playlist open. As measured, first only the track of the mini-player is on the side; it
  // alone does not open a selection.
  location.pathname = "/user-playlists/340a73f0-6e69-4e35-9b46-a214242451ac";
  anchors.push(trackLink("A1", "Eins"));
  check();
  check();
  assert.deepEqual(messages.filter(message => message.type === "open_analysis"), []);
  // The lines reload: only with the same number of lines in two checks the selection opens,
  // and only once.
  rowMenus.push(rowMenu("B0AAAAAAA1", "Weitere Optionen für First row"));
  check();
  rowMenus.push(rowMenu("B0AAAAAAA2", "Weitere Optionen für Second row"));
  check();
  assert.deepEqual(messages.filter(message => message.type === "open_analysis"), []);
  check();
  check();
  assert.deepEqual(messages.filter(message => message.type === "open_analysis"), [{ type: "open_analysis" }]);

  // Tiles with links to different playlists are inconclusive.
  documentEvents.pointerover({ composedPath: () => [tile([playlistLink("1dc6630de308400d9618bfd0a9f1930eengb"), playlistLink("a7d3703aa532416b9710d943049e028edede")])] });
  assert.equal(addButton.style.display, "none");
  // A track has priority and resets the button.
  documentEvents.pointerover({ composedPath: () => [anchors[0]] });
  assert.equal(addButton.textContent, "+ Add");
  messages.length = 0;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages, [{ type: "add", track: { id: "A1", title: "Eins" }, duration: null, playlist: null, details: null }]);
  assert.equal(opened, 1);
}

// Measured structure of a playlist tile: The pointer stands on elements within a 197×197
// large link with the ID in hyphen notation.
{
  const { elements, window, documentEvents, Element, HTMLAnchorElement } = setup();
  const inner = Object.assign(new Element(), {
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 197, height: 197 }),
    querySelectorAll: () => []
  });
  const tile = Object.assign(new HTMLAnchorElement(), {
    href: "https://music.amazon.de/user-playlists/340a73f0-6e69-4e35-9b46-a214242451ac",
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 50, top: 60, width: 197, height: 197 }),
    querySelectorAll: () => [],
    click() {}
  });
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  window.__audioLibrarySetRecognition(true);
  documentEvents.pointerover({ composedPath: () => [inner, inner, inner, tile] });
  assert.equal(addButton.style.display, "block");
  assert.equal(addButton.textContent, "+ Playlist");
  // Above the area, 4 px overlap at 30 px button height.
  assert.equal(addButton.style.top, "34px");
}

// Media events for log: any event except timeupdate, this one only at new 10-s marks; a jump
// resets the mark.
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
  // The media time report for the ongoing track observation remains in place.
  assert.ok(messages.some(message => message.type === "media_position"));
}

// Measured structure of a playlist line: It only links to the album; the track ID stands as
// `id` on the button for the line menu, the track in its `aria-label`. Lines without this
// form are not adopted. As soon as lines are there, the track of the mini-player remains
// outside.
{
  const { messages, window, anchors, rowMenus, HTMLAnchorElement } = setup();
  const rowMenu = (id, label) => ({ id, getAttribute: name => (name === "aria-label" ? label : null) });
  // Mini-player with a track that is not part of the playlist.
  anchors.push(Object.assign(new HTMLAnchorElement(), {
    href: "https://music.amazon.de/tracks/B0MINI0001", innerText: "Now playing", textContent: "Now playing",
    getAttribute: name => (name === "data-testid" ? "MiniPlayer_Title" : null), getClientRects: () => [1]
  }));
  messages.length = 0;
  window.__audioLibraryAnalyze(6);
  assert.deepEqual(messages[0].tracks, [{ id: "B0MINI0001", title: "Now playing" }]);
  rowMenus.push(
    rowMenu("B0CJVJ297W", "Weitere Optionen für Empty Shell"),
    rowMenu("B0AAAAAAA1", "Weitere Optionen für  The Sound of Silence  (CYRIL Remix)"),
    rowMenu("B0AAAAAAA2", "Menü wird aufgerufen"),
    rowMenu("", "Weitere Optionen für Without ID"),
    rowMenu("B0AAAAAAA3", "Weitere Optionen für ")
  );
  messages.length = 0;
  window.__audioLibraryAnalyze(7);
  assert.deepEqual(messages, [{ type: "analysis_result", id: 7, tracks: [
    { id: "B0CJVJ297W", title: "Empty Shell" },
    { id: "B0AAAAAAA1", title: "The Sound of Silence (CYRIL Remix)" }
  ] }]);
}

// Media metadata: Track, artist and album are reported at each change, empty fields as zero.
{
  const mediaSession = { metadata: null };
  const { messages, intervals } = setup("music.amazon.de", true, false, { navigator: { mediaSession } });
  const nowPlaying = () => messages.filter(message => message.type === "now_playing");
  assert.deepEqual(nowPlaying(), [{ type: "now_playing", title: null, artist: null, album: null, artwork: null }]);
  mediaSession.metadata = { title: " God  Is a DJ ", artist: "Faithless", album: "" };
  intervals.forEach(callback => callback());
  intervals.forEach(callback => callback());
  assert.deepEqual(nowPlaying().slice(1), [
    { type: "now_playing", title: "God Is a DJ", artist: "Faithless", album: null, artwork: null }
  ]);
  mediaSession.metadata.album = "Sunday 8PM";
  // Foreign image source is passed over, the size of the cover server is set to 1000.
  mediaSession.metadata.artwork = [
    { src: "https://example.com/x.jpg" },
    { src: "https://m.media-amazon.com/images/I/41jG5Sk5jfL._UR64,64_.jpg" }
  ];
  intervals.forEach(callback => callback());
  assert.deepEqual(nowPlaying().slice(2), [{
    type: "now_playing", title: "God Is a DJ", artist: "Faithless", album: "Sunday 8PM",
    artwork: "https://m.media-amazon.com/images/I/41jG5Sk5jfL._SL1000_.jpg"
  }]);
  // This is how the web player provides the address.
  mediaSession.metadata.artwork = [{ src: "https://m.media-amazon.com/images/I/91us7magJcL._SS512_.jpg" }];
  intervals.forEach(callback => callback());
  assert.equal(nowPlaying().at(-1).artwork, "https://m.media-amazon.com/images/I/91us7magJcL._SL1000_.jpg");
}

// The image from the media metadata is loaded and reported to the track text.
(async () => {
  const fetch = async url => ({
    ok: true,
    blob: async () => ({ type: "image/jpeg", size: 4, arrayBuffer: async () => new Uint8Array([255, 216, 255, 217]).buffer, url })
  });
  const mediaSession = { metadata: { title: "Eins", artwork: [{ src: "https://m.media-amazon.com/images/I/a._UR64,64_.jpg" }] } };
  const { messages } = setup("music.amazon.de", true, false, { fetch, navigator: { mediaSession } });
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(messages.filter(message => message.type === "now_playing_cover"),
    [{ type: "now_playing_cover", title: "Eins", bytes: [255, 216, 255, 217] }]);

  // If the big picture does not exist, the small one comes.
  const asked = [];
  const onlySmall = async url => {
    asked.push(url);
    return { ok: url.includes("_UR256,256_"), blob: (await fetch(url)).blob };
  };
  const second = setup("music.amazon.de", true, false, { fetch: onlySmall, navigator: { mediaSession } });
  await new Promise(resolve => setImmediate(resolve));
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(asked, [
    "https://m.media-amazon.com/images/I/a._SL1000_.jpg",
    "https://m.media-amazon.com/images/I/a._UR256,256_.jpg"
  ]);
  assert.equal(second.messages.filter(message => message.type === "now_playing_cover").length, 1);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});

// Measured content of a playlist line: artist and album link, the duration as a separate
// piece of text and a cover image from m.media-amazon.com. The cover is read according to
// the result; foreign image sources, other image types and images too large are not
// reported.
(async () => {
  const fetched = [];
  const responses = {
    "https://m.media-amazon.com/images/I/eins._UR64,64_.jpg": { ok: true, type: "image/jpeg", bytes: [255, 216, 255, 217] },
    "https://m.media-amazon.com/images/I/zwei._UR64,64_.jpg": { ok: true, type: "image/png", bytes: [137, 80] },
    "https://m.media-amazon.com/images/I/three._UR64,64_.jpg": { ok: true, type: "image/jpeg", size: 64 * 1024 + 1, bytes: [] }
  };
  const fetch = async (url, options) => {
    fetched.push([url, options.credentials]);
    const answer = responses[url];
    if (!answer) throw new Error("not reachable");
    return {
      ok: answer.ok,
      blob: async () => ({
        type: answer.type,
        size: answer.size ?? answer.bytes.length,
        arrayBuffer: async () => new Uint8Array(answer.bytes).buffer
      })
    };
  };
  const { messages, window, rowMenus, elements, anchors, documentEvents, HTMLAnchorElement } =
    setup("music.amazon.de", true, false, { fetch });
  const leaf = text => ({ children: [], textContent: text });
  const row = ({ artist, album, duration, cover }) => {
    const links = {
      "a[href*='/albums/']": album === undefined ? [] : [leaf(album)],
      "a[href*='/artists/']": artist === undefined ? [] : [leaf(artist)]
    };
    const texts = [leaf("1"), leaf("ULTRA HD"), ...(duration === undefined ? [] : [leaf(duration)])];
    return {
      querySelectorAll: selector => (selector === "*" ? texts : links[selector] || []),
      querySelector: selector => (selector === "img"
        ? (cover === undefined ? null : { currentSrc: cover })
        : (links[selector] || [])[0] || null)
    };
  };
  const rowMenu = (id, title, content) => {
    const container = row(content);
    // As measured, the button lies a few levels below the line.
    const inner = { querySelectorAll: () => [], parentNode: {}, parentElement: container };
    return { id, getAttribute: name => (name === "aria-label" ? `Weitere Optionen für ${title}` : null),
      querySelectorAll: () => [], parentNode: inner, parentElement: inner };
  };
  rowMenus.push(
    rowMenu("B0AAAAAAA1", "Empty Shell", {
      artist: "Minuit  Machine", album: "Infrarouge", duration: "04:22",
      cover: "https://m.media-amazon.com/images/I/eins._UR64,64_.jpg"
    }),
    rowMenu("B0AAAAAAA2", "Flames", {
      artist: "David Guetta & Sia", album: "Flames", duration: "1:02:03",
      cover: "https://m.media-amazon.com/images/I/zwei._UR64,64_.jpg"
    }),
    rowMenu("B0AAAAAAA3", "Ohne Bild", { album: "Nur Album", duration: "4:2x" }),
    rowMenu("B0AAAAAAA4", "Fremdes Bild", { album: "A", cover: "https://example.com/bild.jpg" }),
    rowMenu("B0AAAAAAA5", "Unencrypted", { album: "A", cover: "http://m.media-amazon.com/images/I/x.jpg" }),
    rowMenu("B0AAAAAAA6", "Too large", { album: "A", cover: "https://m.media-amazon.com/images/I/three._UR64,64_.jpg" }),
    rowMenu("B0AAAAAAA7", "Not reachable", { album: "A", cover: "https://m.media-amazon.com/images/I/missing.jpg" })
  );
  messages.length = 0;
  window.__audioLibraryAnalyze(9);
  const [result] = messages;
  assert.equal(result.type, "analysis_result");
  assert.equal(result.tracks.length, 7);
  assert.deepEqual(result.details.slice(0, 3), [
    { id: "B0AAAAAAA1", artist: "Minuit Machine", album: "Infrarouge", duration: "04:22" },
    { id: "B0AAAAAAA2", artist: "David Guetta & Sia", album: "Flames", duration: "1:02:03" },
    { id: "B0AAAAAAA3", artist: null, album: "Nur Album", duration: null }
  ]);
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(fetched.map(([url]) => url), [
    "https://m.media-amazon.com/images/I/eins._UR64,64_.jpg",
    "https://m.media-amazon.com/images/I/zwei._UR64,64_.jpg",
    "https://m.media-amazon.com/images/I/three._UR64,64_.jpg",
    "https://m.media-amazon.com/images/I/missing.jpg"
  ]);
  assert.ok(fetched.every(([, credentials]) => credentials === "omit"));
  assert.deepEqual(messages.slice(1), [{ type: "cover", analysis: 9, track: "B0AAAAAAA1", bytes: [255, 216, 255, 217] }]);
  // “+ Add” on a track with line sends artist and album along, like the page analysis.
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  window.__audioLibrarySetRecognition(true);
  const link = Object.assign(new HTMLAnchorElement(), {
    href: "https://music.amazon.de/tracks/B0AAAAAAA1", innerText: "Empty Shell", textContent: "Empty Shell",
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 20, top: 300, width: 160, height: 20 })
  });
  anchors.push(link);
  documentEvents.pointerover({ composedPath: () => [link] });
  const added = messages.length;
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(messages[added].details,
    { id: "B0AAAAAAA1", artist: "Minuit Machine", album: "Infrarouge", year: null });
  // The cover of the line follows as its own message.
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(messages.filter(message => message.type === "track_cover"),
    [{ type: "track_cover", track: "B0AAAAAAA1", bytes: [255, 216, 255, 217] }]);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});

// Playlist for subfolders: The page analysis of an open playlist reports the ID, name and
// track IDs of its lines. The name comes from the only visible heading, otherwise from the
// opened tile.
{
  const store = new Map();
  const sessionStorage = {
    getItem: key => (store.has(key) ? store.get(key) : null),
    setItem: (key, value) => store.set(key, String(value)),
    removeItem: key => store.delete(key)
  };
  const { elements, messages, window, location, rowMenus, headings, documentEvents, HTMLAnchorElement } =
    setup("music.amazon.de", true, false, { sessionStorage });
  const rowMenu = (id, label) => ({ id, getAttribute: name => (name === "aria-label" ? label : null) });
  const id = "340a73f0-6e69-4e35-9b46-a214242451ac";
  // Outside of a playlist: no indication.
  rowMenus.push(rowMenu("B0AAAAAAA1", "Weitere Optionen für One"));
  messages.length = 0;
  window.__audioLibraryAnalyze(1);
  assert.equal(messages[0].playlist, undefined);
  // Playlist without heading and without tile: only the ID.
  location.pathname = `/user-playlists/${id}`;
  messages.length = 0;
  window.__audioLibraryAnalyze(2);
  assert.deepEqual(messages[0].playlist, { id, name: null, source: null, tracks: ["B0AAAAAAA1"] });
  // Opened over the tile: their text.
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  window.__audioLibrarySetRecognition(true);
  const tile = Object.assign(new HTMLAnchorElement(), {
    href: `https://music.amazon.de/user-playlists/${id}`, innerText: " Sommer\n Mix ",
    getAttribute: () => null, getClientRects: () => [1],
    getBoundingClientRect: () => ({ left: 50, top: 60, width: 197, height: 197 }),
    querySelectorAll: () => [],
    click() {}
  });
  documentEvents.pointerover({ composedPath: () => [tile] });
  addButton.events.click({ preventDefault() {}, stopPropagation() {} });
  messages.length = 0;
  window.__audioLibraryAnalyze(3);
  assert.deepEqual(messages[0].playlist, { id, name: "Sommer Mix", source: "tile", tracks: ["B0AAAAAAA1"] });
  // A visible heading takes precedence; two are ambiguous.
  headings.push({ textContent: "  Meine  Liste ", getClientRects: () => [1] });
  headings.push({ textContent: "Verborgen", getClientRects: () => [] });
  messages.length = 0;
  window.__audioLibraryAnalyze(4);
  assert.equal(messages[0].playlist.name, "Meine Liste");
  assert.equal(messages[0].playlist.source, "heading");
  headings.push({ textContent: "Zweite", getClientRects: () => [1] });
  messages.length = 0;
  window.__audioLibraryAnalyze(5);
  assert.equal(messages[0].playlist.source, "tile");
}

assert.equal(setup("example.com").elements.length, 0);
assert.equal(setup("music.amazon.de", false).elements.length, 0);
console.log("Web player analysis button: tests passed.");

// Lock during a recording: real clicks and buttons are intercepted, not own buttons and
// clicks of the app itself; the tape shows the state.
{
  const { elements, window, windowEvents } = setup();
  const banner = elements.find(element => /locked/.test(element.textContent || ""));
  assert.ok(banner);
  assert.equal(banner.style.display, "none");
  assert.equal(banner.style.pointerEvents, "none");
  const addButton = elements.find(element => element["aria-label"] === "Add track to the task list");
  const fire = (type, { trusted = true, path = [], target = null } = {}) => {
    let blocked = false;
    const event = {
      type, isTrusted: trusted, composedPath: () => path, target,
      preventDefault() { blocked = true; }, stopImmediatePropagation() {}
    };
    for (const callback of windowEvents[type] || []) callback(event);
    return blocked;
  };
  for (const type of ["click", "pointerdown", "keydown", "dblclick"]) {
    assert.ok(windowEvents[type], type);
  }
  assert.equal(windowEvents.wheel, undefined);
  assert.equal(fire("click"), false);
  window.__audioLibrarySetLocked(true);
  assert.equal(banner.style.display, "block");
  assert.equal(fire("click"), true);
  assert.equal(fire("keydown"), true);
  assert.equal(fire("click", { trusted: false }), false);
  assert.equal(fire("click", { path: [addButton] }), false);
  // An intercepted click fetches the note under the clicked element, within the window; at
  // the bottom with no space above it.
  assert.equal(banner.style.top, "0");
  banner.offsetWidth = 400;
  banner.offsetHeight = 30;
  const control = (left, top, width, height) => ({
    getBoundingClientRect: () => ({ left, top, width, height, bottom: top + height })
  });
  const icon = { closest: () => control(500, 100, 40, 20) };
  assert.equal(fire("pointerdown", { target: icon }), true);
  assert.equal(banner.style.top, "128px");
  assert.equal(banner.style.left, "520px");
  assert.equal(banner.style.borderRadius, "8px");
  fire("pointerdown", { target: { closest: () => null, ...control(10, 770, 40, 20) } });
  assert.equal(banner.style.top, "732px");
  assert.equal(banner.style.left, "208px");
  fire("pointerdown", { target: control(1180, 10, 20, 20) });
  assert.equal(banner.style.left, "992px");
  window.__audioLibrarySetLocked(false);
  assert.equal(banner.style.display, "none");
  assert.equal(fire("click"), false);
  window.__audioLibrarySetLocked(true);
  assert.equal(banner.style.top, "0");
  assert.equal(banner.style.left, "50%");
  window.__audioLibrarySetLocked(false);
}

// If the analysis finds at most one track, it reports the page structure: elements grouped
// with Track ID-shaped `id`, and matching `data-testid`.
{
  const { messages, window, location, pageElements } = setup();
  location.pathname = "/albums/B0ALBUM001";
  const element = (id, testid, label) => ({
    id, tagName: "BUTTON",
    getAttribute: name => (name === "data-testid" ? testid : name === "aria-label" ? label : null)
  });
  pageElements.push(
    element("B0AAAAAAA1", "IconButton,AlbumTrack_Menu", "Weitere Optionen für One"),
    element("B0AAAAAAA2", "IconButton,AlbumTrack_Menu", "Weitere Optionen für One"),
    element("no-title", "TrackRow", null),
    { children: [], textContent: " 23. März 2018 ", getAttribute: () => null,
      parentElement: { getAttribute: name => (name === "data-testid" ? "AlbumHeader_Date" : null) } },
    { children: [], textContent: "Track 7 von 12", getAttribute: () => null, parentElement: null }
  );
  const row = { getAttribute: name => (name === "data-testid" ? "ListItem,tracklist-track-0" : null) };
  const titleText = { children: [], textContent: " One ", getAttribute: () => null, parentElement: row };
  const link = { children: [], textContent: "", parentElement: row,
    getAttribute: name => (name === "href" ? "/albums/B0ALBUM001?trackAsin=B0AAAAAAA1" : null) };
  const menu = element("B0AAAAAAA1", "IconButton,AlbumTrackEdge_ContextMenu", "Menü wird aufgerufen");
  menu.children = [];
  menu.parentElement = row;
  row.querySelectorAll = () => [titleText, link, menu];
  pageElements.push(row);
  messages.length = 0;
  window.__audioLibraryAnalyze(5);
  assert.deepEqual(messages[0].structure, {
    header: [],
    skipped: [],
    path: "/albums/<id>",
    track_links: 0,
    row_menus: 0,
    id_elements: ["button | IconButton,AlbumTrack_Menu | Weitere Optionen für One ×2"],
    testids: ["IconButton,AlbumTrack_Menu ×2", "TrackRow ×1", "ListItem,tracklist-track-0 ×1"],
    years: ["23. März 2018 | AlbumHeader_Date"],
    rows: [{
      row: "ListItem,tracklist-track-0",
      texts: ["One | ListItem,tracklist-track-0"],
      ids: ["button | B0AAAAAAA1 | IconButton,AlbumTrackEdge_ContextMenu"],
      links: ["/albums/B0ALBUM001 | ListItem,tracklist-track-0"]
    }],
    menu_paths: [],
    menu_context: null
  });
}

// Song lists of an album, structure as measured: An entry contains the line directly and the
// menu button under "ListItemStack". Track and duration come from the line, the track ID
// from the button. On the album page, the year applies from the page header, on a track page
// the date in the info box of the song list. Entries without exactly one line remain away.
// The first text is the track, a second of the artists of the line; a line without text
// remains.
{
  const { messages, window, pageElements, releaseDate, selected } = setup();
  const testid = value => name => (name === "data-testid" ? value : null);
  const leaf = (text, parent) => ({ children: [], textContent: text, getAttribute: () => null, parentElement: parent });
  const node = (value, parent) => ({ children: [{}], getAttribute: testid(value), parentElement: parent, querySelectorAll: () => [] });
  const entry = (id, rowTestid, texts, extraRow = false) => {
    const outer = node(null, null);
    const row = node(rowTestid, outer);
    const box = node("Box", row);
    const own = texts.map(text => leaf(text, row));
    row.querySelectorAll = () => [...own, box, leaf("HD", box)];
    const stack = node("ListItemStack", outer);
    const inner = node(null, stack);
    const overflow = node("OverflowMenu_Menu", inner);
    const wrap = node(null, node(null, overflow));
    const menu = { id, children: [], textContent: "", getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: wrap };
    stack.querySelectorAll = () => [inner, overflow, wrap, menu];
    const rows = extraRow ? [row, { ...row }] : [row];
    outer.querySelectorAll = () => [...rows, ...own, box, stack, inner, overflow, wrap, menu];
    pageElements.push(menu);
  };
  entry("B0AAAAAAA1", "ListItem,album-descriptive-row-item", ["1", "Drei Kreuze (Dass wir hier sind)", "01:27"]);
  entry("B0AAAAAAA2", "ListItem,album-descriptive-row-item", ["2", "Ballast der Republik", "02:39"]);
  entry("B0AAAAAAA3", "ListItem,album-descriptive-row-item", ["3", "Track", "Artist", "04:28"]);
  entry("B0AAAAAAA6", "ListItem,album-descriptive-row-item", ["6", "05:00"]);
  entry("B0AAAAAAA4", "ListItem,album-descriptive-row-item", ["4", "Double", "03:04"], true);
  entry("B0AAAAAAA5", "ListItem,track-detail-album-tracklist-track-0", ["1", "Fast As A Shark (Remixed)", "03:54"]);
  releaseDate.element = { textContent: "04. MAI 2012" };
  const infoBox = { querySelectorAll: () => [
    leaf("31. Oktober 1986", null),
    leaf("℗ This Compilation 1986 Universal Music GmbH © 2018 Universal Music GmbH", null)
  ] };
  selected["[data-testid='Box,track-detail-album-tracklist-album-info']"] = infoBox;
  messages.length = 0;
  window.__audioLibraryAnalyze(8);
  assert.deepEqual(messages[0].tracks, [
    { id: "B0AAAAAAA1", title: "Drei Kreuze (Dass wir hier sind)" },
    { id: "B0AAAAAAA2", title: "Ballast der Republik" },
    { id: "B0AAAAAAA3", title: "Track" },
    { id: "B0AAAAAAA5", title: "Fast As A Shark (Remixed)" }
  ]);
  assert.deepEqual(messages[0].details, [
    { id: "B0AAAAAAA1", duration: "01:27", year: "2012" },
    { id: "B0AAAAAAA2", duration: "02:39", year: "2012" },
    { id: "B0AAAAAAA3", duration: "04:28", year: "2012", artist: "Artist" },
    { id: "B0AAAAAAA5", duration: "03:54", year: "1986" }
  ]);
  assert.equal(messages[0].structure, undefined);
}

// Environment of the first album menu button: first ancestor with one line, the number of
// lines and buttons underneath, their order and both ways.
{
  const { messages, window, pageElements } = setup();
  const testid = value => name => (name === "data-testid" ? value : null);
  const list = { tagName: "DIV", getAttribute: testid("Box"), children: [{}] };
  const stack = { tagName: "DIV", getAttribute: testid("ListItemStack"), children: [{}], parentElement: list,
    querySelectorAll: () => [] };
  const menu = { tagName: "BUTTON", id: "B0AAAAAAA1", children: [], getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: stack };
  stack.querySelectorAll = () => [menu];
  const row = { tagName: "DIV", getAttribute: testid("ListItem,track-detail-album-tracklist-track-0"), children: [{}], parentElement: list,
    querySelectorAll: () => [] };
  list.querySelectorAll = () => [row, stack, menu];
  pageElements.push(menu);
  messages.length = 0;
  window.__audioLibraryAnalyze(9);
  assert.deepEqual(messages[0].structure.menu_context, {
    depth: 2,
    ancestor: "div:Box",
    rows: 1,
    menus: 1,
    order: "Z0 M",
    to_row: "div:ListItem,track-detail-album-tracklist-track-0",
    to_menu: "div:ListItemStack > button:IconButton,AlbumTrackEdge_ContextMenu"
  });
}

// After the end of a recording, the page will stop restarting playbacks until the user
// clicks or presses a button. Without a previous block (for example, when loading), nothing
// is stopped.
{
  const { window, windowEvents } = setup();
  const media = () => ({ tagName: "AUDIO", paused: false, pause() { this.paused = true; } });
  const fire = (type, init) => {
    const event = { type, isTrusted: true, composedPath: () => [], preventDefault() {}, stopImmediatePropagation() {}, ...init };
    for (const callback of windowEvents[type] || []) callback(event);
  };
  window.__audioLibrarySetLocked(false);
  let element = media();
  fire("play", { target: element });
  assert.equal(element.paused, false);
  window.__audioLibrarySetLocked(true);
  element = media();
  fire("play", { target: element });
  assert.equal(element.paused, false, "during the recording the app plays itself");
  window.__audioLibrarySetLocked(false);
  element = media();
  fire("play", { target: element });
  assert.equal(element.paused, true, "after the recording it is paused");
  fire("pointerdown", { isTrusted: false });
  element = media();
  fire("playing", { target: element });
  assert.equal(element.paused, true, "clicks of the app do not lift the hold");
  fire("pointerdown");
  element = media();
  fire("play", { target: element });
  assert.equal(element.paused, false, "nach einem echten Klick spielt der Webplayer");
}

// On album pages, the analysis reports the page header with: headings, text pieces under
// header identifiers and pictures from the cover server.
{
  const { messages, window, location, pageElements } = setup();
  location.pathname = "/albums/B0ALBUM001";
  const owner = value => ({ getAttribute: name => (name === "data-testid" ? value : null), parentElement: null });
  const leaf = (tagName, text, parent, inHeading = false) => ({
    tagName, children: [], textContent: text, getAttribute: () => null, parentElement: parent,
    closest: () => (inHeading ? {} : null)
  });
  pageElements.push(
    leaf("SPAN", "Ballast der Republik", owner("PageHeader"), true),
    leaf("SPAN", "Die Toten Hosen", owner("PageHeaderMetadata_PrimaryBox")),
    leaf("SPAN", "Werbung", owner("Banner")),
    { tagName: "IMG", currentSrc: "https://m.media-amazon.com/images/I/abc._SX240_.jpg", naturalWidth: 240, naturalHeight: 240,
      children: [], getAttribute: () => null, parentElement: owner("PageHeaderImage") },
    { tagName: "IMG", currentSrc: "https://example.com/x.jpg", naturalWidth: 10, naturalHeight: 10,
      children: [], getAttribute: () => null, parentElement: owner("Other") }
  );
  window.__audioLibraryAnalyze(9);
  assert.deepEqual(messages.at(-1).structure.header, [
    "span | Ballast der Republik | PageHeader",
    "span | Die Toten Hosen | PageHeaderMetadata_PrimaryBox",
    "img 240x240 | PageHeaderImage | abc._SX240_.jpg | alt=- | above: PageHeaderImage"
  ]);
}

// Album Page: Album names and artists from the page header end up in the specifications of
// each line, and the album is reported as a playlist. If a header identifier is duplicated,
// the information is missing.
{
  const { messages, window, location, pageElements } = setup();
  location.pathname = "/albums/B0ALBUM001";
  const testid = value => name => (name === "data-testid" ? value : null);
  const leaf = (text, parent) => ({ children: [], textContent: text, getAttribute: () => null, parentElement: parent });
  const node = (value, parent) => ({ children: [{}], getAttribute: testid(value), parentElement: parent, querySelectorAll: () => [] });
  const entry = (id, texts) => {
    const outer = node(null, null);
    const row = node("ListItem,album-descriptive-row-item", outer);
    const own = texts.map(text => leaf(text, row));
    row.querySelectorAll = () => own;
    const stack = node("ListItemStack", outer);
    const menu = { id, children: [], textContent: "", getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: stack };
    stack.querySelectorAll = () => [menu];
    outer.querySelectorAll = () => [row, ...own, stack, menu];
    pageElements.push(menu);
  };
  const header = (value, text) => ({ children: [], textContent: text, getAttribute: testid(value), parentElement: null });
  pageElements.push(
    header("PageHeaderMetadata_Headline", " Forever Faithless -  The Greatest Hits "),
    header("PageHeaderMetadata_Primary", "Faithless")
  );
  entry("B0AAAAAAA1", ["1", "Insomnia (Monster Mix)", "08:42"]);
  entry("B0AAAAAAA2", ["2", "God Is a DJ", "03:29"]);
  // Measured: Guest contribution with second text; he is the artist of the line.
  entry("B0AAAAAAA4", ["9", "One Step Too Far (Radio Edit)", "Faithless [feat. Dido]", "03:26"]);
  // More than two texts: the first is the track, an artist is missing.
  entry("B0AAAAAAA5", ["10", "Track", "A", "B", "03:00"]);
  // Without text, the line is left out.
  entry("B0AAAAAAA6", ["11", "03:00"]);
  window.__audioLibraryAnalyze(11);
  const result = messages.at(-1);
  assert.deepEqual(result.structure.skipped, [
    "B0AAAAAAA5 | only the first text as title, without artist | 10 / Track / A / B / 03:00",
    "B0AAAAAAA6 | no title text | 11 / 03:00"
  ]);
  assert.deepEqual(result.tracks.find(track => track.id === "B0AAAAAAA4"),
    { id: "B0AAAAAAA4", title: "One Step Too Far (Radio Edit)" });
  assert.deepEqual(result.details.map(details => [details.id, details.album, details.artist]), [
    ["B0AAAAAAA1", "Forever Faithless - The Greatest Hits", "Faithless"],
    ["B0AAAAAAA2", "Forever Faithless - The Greatest Hits", "Faithless"],
    ["B0AAAAAAA4", "Forever Faithless - The Greatest Hits", "Faithless [feat. Dido]"],
    ["B0AAAAAAA5", "Forever Faithless - The Greatest Hits", "Faithless"]
  ]);
  assert.deepEqual(result.playlist, {
    id: "B0ALBUM001", name: "Forever Faithless - The Greatest Hits", source: "album header",
    tracks: ["B0AAAAAAA1", "B0AAAAAAA2", "B0AAAAAAA4", "B0AAAAAAA5"]
  });
  pageElements.push(header("PageHeaderMetadata_Primary", "Andere"));
  window.__audioLibraryAnalyze(12);
  assert.equal(messages.at(-1).details[0].artist, undefined);
  assert.equal(messages.at(-1).playlist.name, "Forever Faithless - The Greatest Hits");
  location.pathname = "/tracks/B0AAAAAAA1";
  window.__audioLibraryAnalyze(13);
  assert.equal(messages.at(-1).playlist, undefined);
}

// Album page: The cover comes from the background image with the same image ID in 256 × 256.
// It is loaded once and reported for each line.
(async () => {
  const fetched = [];
  const fetch = async url => {
    fetched.push(url);
    return { ok: true, blob: async () => ({ type: "image/jpeg", size: 4, arrayBuffer: async () => new Uint8Array([255, 216, 255, 217]).buffer }) };
  };
  const { messages, window, location, pageElements } = setup("music.amazon.de", true, false, { fetch });
  location.pathname = "/albums/B0ALBUM001";
  const testid = value => name => (name === "data-testid" ? value : null);
  const leaf = (text, parent) => ({ children: [], textContent: text, getAttribute: () => null, parentElement: parent });
  const node = (value, parent) => ({ children: [{}], getAttribute: testid(value), parentElement: parent, querySelectorAll: () => [] });
  const entry = (id, texts) => {
    const outer = node(null, null);
    const row = node("ListItem,album-descriptive-row-item", outer);
    const own = texts.map(text => leaf(text, row));
    row.querySelectorAll = () => own;
    const stack = node("ListItemStack", outer);
    const menu = { id, children: [], textContent: "", getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: stack };
    stack.querySelectorAll = () => [menu];
    outer.querySelectorAll = () => [row, ...own, stack, menu];
    pageElements.push(menu);
  };
  // Measured: The identifier sits above the image, not on the image.
  const wrapper = { children: [{}], getAttribute: testid("DetailPage_BackgroundImage"), parentElement: null };
  const background = {
    tagName: "IMG", children: [], getAttribute: () => null, parentElement: wrapper,
    currentSrc: "https://m.media-amazon.com/images/I/518h8edQLNL._UR1280,688_.jpg"
  };
  // Another image from the same server under a different identifier does not count.
  const tile = {
    tagName: "IMG", children: [], getAttribute: () => null,
    parentElement: { children: [{}], getAttribute: testid("Tile_ImageBackground"), parentElement: null },
    currentSrc: "https://m.media-amazon.com/images/I/61NZ6WuP3oL._UR256,256_.jpg"
  };
  pageElements.push(
    { children: [], textContent: "Ballast der Republik", getAttribute: testid("PageHeaderMetadata_Headline"), parentElement: null },
    wrapper,
    background,
    tile
  );
  entry("B0AAAAAAA1", ["1", "Drei Kreuze (Dass wir hier sind)", "01:27"]);
  entry("B0AAAAAAA2", ["2", "Ballast der Republik", "02:39"]);
  window.__audioLibraryAnalyze(21);
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(fetched, ["https://m.media-amazon.com/images/I/518h8edQLNL._UR256,256_.jpg"]);
  assert.deepEqual(messages.filter(message => message.type === "cover").map(message => message.track),
    ["B0AAAAAAA1", "B0AAAAAAA2"]);
  // Foreign image source: no cover.
  background.currentSrc = "https://example.com/images/I/518h8edQLNL._UR1280,688_.jpg";
  fetched.length = 0;
  window.__audioLibraryAnalyze(22);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(fetched, []);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});

// On the track page for “Ecuador” by Sash!, the album comes from “PageHeaderMetadata_Album”,
// the artist from “PageHeaderMetadata_Primary” and the cover from the background image.
// Apply these to the song list only if exactly one row matches the heading.
(async () => {
  const fetched = [];
  const fetch = async url => {
    fetched.push(url);
    return { ok: true, blob: async () => ({ type: "image/jpeg", size: 4, arrayBuffer: async () => new Uint8Array([255, 216, 255, 217]).buffer }) };
  };
  const { messages, window, location, pageElements } = setup("music.amazon.de", true, false, { fetch });
  location.pathname = "/tracks/B01MF4EVA0";
  const testid = value => name => (name === "data-testid" ? value : null);
  const leaf = (text, parent) => ({ children: [], textContent: text, getAttribute: () => null, parentElement: parent });
  const node = (value, parent) => ({ children: [{}], getAttribute: testid(value), parentElement: parent, querySelectorAll: () => [] });
  const entry = (id, row, texts) => {
    const outer = node(null, null);
    const rowNode = node(`ListItem,track-detail-album-tracklist-track-${row}`, outer);
    const own = texts.map(text => leaf(text, rowNode));
    rowNode.querySelectorAll = () => own;
    const stack = node("ListItemStack", outer);
    const menu = { id, children: [], textContent: "", getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: stack };
    stack.querySelectorAll = () => [menu];
    outer.querySelectorAll = () => [rowNode, ...own, stack, menu];
    pageElements.push(menu);
  };
  const header = (value, text) => ({ children: [], textContent: text, getAttribute: testid(value), parentElement: null });
  const headline = header("PageHeaderMetadata_Headline", "Ecuador (Original Radio Edit)");
  const wrapper = { children: [{}], getAttribute: testid("DetailPage_BackgroundImage"), parentElement: null };
  pageElements.push(
    headline,
    header("PageHeaderMetadata_Album", "Ecuador"),
    header("PageHeaderMetadata_Primary", "Sash!"),
    wrapper,
    { tagName: "IMG", children: [], getAttribute: () => null, parentElement: wrapper,
      currentSrc: "https://m.media-amazon.com/images/I/515tsnddCiL._UR1280,640_.jpg" }
  );
  // Measured: The line of the running track has no number.
  entry("B01MF4EVA0", 0, ["Ecuador (Original Radio Edit)", "03:32"]);
  entry("B01M21YM4E", 1, ["2", "Ecuador (Original 12\" Mix)", "05:25"]);
  const analyses = () => messages.filter(message => message.type === "analysis_result");
  window.__audioLibraryAnalyze(31);
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  const result = analyses().at(-1);
  assert.deepEqual(result.details.map(details => [details.id, details.album, details.artist]), [
    ["B01MF4EVA0", "Ecuador", "Sash!"],
    ["B01M21YM4E", "Ecuador", "Sash!"]
  ]);
  assert.deepEqual(result.playlist, {
    id: "B01MF4EVA0", name: "Ecuador", source: "track page", tracks: ["B01MF4EVA0", "B01M21YM4E"]
  });
  assert.deepEqual(fetched, ["https://m.media-amazon.com/images/I/515tsnddCiL._UR256,256_.jpg"]);
  assert.deepEqual(messages.filter(message => message.type === "cover").map(message => message.track),
    ["B01MF4EVA0", "B01M21YM4E"]);
  // Without a matching row, the list cannot be linked to this album. Omit metadata and
  // playlist.
  headline.textContent = "Another track";
  fetched.length = 0;
  window.__audioLibraryAnalyze(32);
  await new Promise(resolve => setImmediate(resolve));
  const other = analyses().at(-1);
  assert.deepEqual(other.details.map(details => [details.album, details.artist]), [[undefined, undefined], [undefined, undefined]]);
  assert.equal(other.playlist, undefined);
  assert.deepEqual(fetched, []);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});

// Track page with guest artists, measured on 07-12-2026 on "New Religion": The page header
// leads "Bebe Rexha", "&", "Faithless" individually; lines with guest bear behind the track
// "Bebe Rexha & ...". Such lines were missing, and with “New Religion” also the album of the
// whole list was missing.
(async () => {
  const fetch = async () => ({ ok: false });
  const { messages, window, location, pageElements } = setup("music.amazon.de", true, false, { fetch });
  location.pathname = "/tracks/B0GWPZKWCH";
  const testid = value => name => (name === "data-testid" ? value : null);
  const leaf = (text, parent) => ({ children: [], textContent: text, getAttribute: () => null, parentElement: parent });
  const node = (value, parent) => ({ children: [{}], getAttribute: testid(value), parentElement: parent, querySelectorAll: () => [] });
  const entry = (id, row, texts) => {
    const outer = node(null, null);
    const rowNode = node(`ListItem,track-detail-album-tracklist-track-${row}`, outer);
    const own = texts.map(text => leaf(text, rowNode));
    rowNode.querySelectorAll = () => own;
    const stack = node("ListItemStack", outer);
    const menu = { id, children: [], textContent: "", getAttribute: testid("IconButton,AlbumTrackEdge_ContextMenu"), parentElement: stack };
    stack.querySelectorAll = () => [menu];
    outer.querySelectorAll = () => [rowNode, ...own, stack, menu];
    pageElements.push(menu);
  };
  const header = (value, text) => ({ children: [], textContent: text, getAttribute: testid(value), parentElement: null });
  pageElements.push(
    header("PageHeaderMetadata_Headline", "New Religion"),
    header("PageHeaderMetadata_Album", "DIRTY BLONDE [Explicit]"),
    header("PageHeaderMetadata_Primary", "Bebe Rexha"),
    header("PageHeaderMetadata_Primary", "&"),
    header("PageHeaderMetadata_Primary", "Faithless")
  );
  entry("B0AAAAAAA1", 0, ["1", "Hysteria", "02:23"]);
  entry("B0GWPZKWCH", 2, ["New Religion", "Bebe Rexha & Faithless", "02:54"]);
  entry("B0GWPYNG5B", 12, ["13", "Sad Girls", "Bebe Rexha & David Guetta", "02:49"]);
  const analyses = () => messages.filter(message => message.type === "analysis_result");
  window.__audioLibraryAnalyze(41);
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise(resolve => setImmediate(resolve));
  const result = analyses().at(-1);
  assert.deepEqual(result.tracks.map(track => [track.id, track.title]), [
    ["B0AAAAAAA1", "Hysteria"],
    ["B0GWPZKWCH", "New Religion"],
    ["B0GWPYNG5B", "Sad Girls"]
  ]);
  // The header does not name a single artist; only lines with their own artist text get one.
  // The album applies because the heading is now exactly one line of the list.
  assert.deepEqual(result.details.map(details => [details.id, details.album, details.artist]), [
    ["B0AAAAAAA1", "DIRTY BLONDE [Explicit]", undefined],
    ["B0GWPZKWCH", "DIRTY BLONDE [Explicit]", "Bebe Rexha & Faithless"],
    ["B0GWPYNG5B", "DIRTY BLONDE [Explicit]", "Bebe Rexha & David Guetta"]
  ]);
  assert.deepEqual(result.playlist.tracks, ["B0AAAAAAA1", "B0GWPZKWCH", "B0GWPYNG5B"]);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});

// Look up a track page, measured on 11-12-2026 on "/tracks/...".
(async () => {
  const recording = (id, values) => [{ textContent: JSON.stringify({ "@type": "BreadcrumbList" }) }, { textContent: "no JSON" }, {
    textContent: JSON.stringify({ "@type": "MusicRecording", url: `https://music.amazon.de/tracks/${id}`, ...values })
  }];
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const lookup = async (id, scripts, prepare, rounds, fails) => {
    const requested = [];
    const fetch = async url => {
      requested.push(url);
      return { ok: !(fails && fails(url)), blob: async () => ({ type: "image/jpeg", size: 3, arrayBuffer: async () => new Uint8Array([255, 216, 255]).buffer }) };
    };
    const page = setup("music.amazon.de", true, false, { fetch, Uint8Array },
      { __audioLibraryBrowseOnly: true, __audioLibraryLookup: true }, `/tracks/${id}`);
    page.ldScripts.push(...scripts);
    prepare(page);
    for (let i = 0; i < rounds; i++) for (const callback of page.intervals) callback();
    await settle();
    await settle();
    return { messages: page.messages, requested, elements: page.elements };
  };
  const testid = value => name => (name === "data-testid" ? value : null);
  const header = (value, text) => ({ children: [], textContent: text, getAttribute: testid(value), parentElement: null });

  // Surface with "music-detail-header": information immediately, image without size.
  const image = { getAttribute: name => (name === "image-src" ? "https://m.media-amazon.com/images/I/61aeoFQXEYL.jpg" : null) };
  const first = await lookup("B0BTWRZPPH", recording("B0BTWRZPPH", {
    byArtist: { name: "Nightwish" }, inAlbum: { name: "&quot;Oceanborn&quot; &amp; mehr" }, datePublished: "1998-12-07T10:00Z"
  }), page => { page.selected["music-detail-header[image-src]"] = image; }, 2);
  assert.deepEqual(first.requested, ["https://m.media-amazon.com/images/I/61aeoFQXEYL._SL1000_.jpg"]);
  assert.deepEqual(first.messages, [
    { type: "track_cover", track: "B0BTWRZPPH", bytes: [255, 216, 255] },
    { type: "track_details", details: { id: "B0BTWRZPPH", artist: "Nightwish", album: '"Oceanborn" & mehr', year: "1998" } }
  ]);
  assert.equal(first.elements.length, 0);

  // The big picture is missing: the small one is taken.
  const small = await lookup("B0BTWRZPPH", [], page => { page.selected["music-detail-header[image-src]"] = image; }, 40,
    url => url.includes("_SL1000_"));
  assert.equal(small.requested.at(-1), "https://m.media-amazon.com/images/I/61aeoFQXEYL._UR256,256_.jpg");
  assert.equal(small.messages[0].type, "track_cover");

  // Other surface: the header lists all artists, the JSON-LD only one.
  const guest = recording("B0GWPZKWCH", {
    byArtist: { name: "Bebe Rexha" }, inAlbum: { name: "DIRTY BLONDE [Explicit]" }, datePublished: "2026-03-06T00:00:00.000Z"
  });
  const parts = page => page.pageElements.push(...["Bebe Rexha", "&", "Faithless"].map(text => header("PageHeaderMetadata_Primary", text)));
  const early = await lookup("B0GWPZKWCH", guest, parts, 39);
  assert.deepEqual(early.messages, [], "wartet auf das Bild");
  const late = await lookup("B0GWPZKWCH", guest, parts, 45);
  assert.deepEqual(late.messages, [{ type: "track_details", details: {
    id: "B0GWPZKWCH", artist: "Bebe Rexha & Faithless", album: "DIRTY BLONDE [Explicit]", year: "2026" } }]);

  // Description of another track: rather no indication than a false one.
  const other = await lookup("B0GWPZKWCH", recording("B0BTWRZPPH", { byArtist: { name: "Nightwish" } }), () => {}, 40);
  assert.deepEqual(other.messages, [{ type: "track_details", details: { id: "B0GWPZKWCH", artist: null, album: null, year: null } }]);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
