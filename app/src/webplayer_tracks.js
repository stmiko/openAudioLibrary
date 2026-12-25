(() => {
  if (location.protocol !== "https:" || location.hostname !== "music.amazon.de" || window !== window.top) return;

  // The browsing view shares the recording player's login and browser process, so it must
  // block playback. The app sets the flag before this script runs.
  const browseOnly = window.__audioLibraryBrowseOnly === true;
  // Texts of the own controls follow the app's language, which the app sets before this
  // script runs and again through `__audioLibrarySetLanguage`.
  const say = (german, english) => (window.__audioLibraryLanguage === "en" ? english : german);
  if (browseOnly) blockPlayback();
  // Buttons that trigger a playback. Measured on 11-12-2026 without registration: "Play",
  // "Play <Name>", "Replay in Shuffle Mode" and "Preview" with `Toolbar_Play_Button`. A
  // click on it loads the track before `play()`. „Playlist“ and „Player“ in an identifier
  // are not part of it.
  const PLAY_LABEL = /(^|\s)(ab)?spielen$|wiedergeben$|shuffle|^(vorschau|wiedergabe|zufallswiedergabe|play)/i;
  const PLAY_TESTID = /play(?!list|er)|shuffle/i;
  function isPlayControl(path) {
    const control = path.find(node => node && (node.tagName === "BUTTON" || node.tagName === "MUSIC-BUTTON"
      || (typeof node.getAttribute === "function" && node.getAttribute("role") === "button")));
    if (control && typeof control.getAttribute === "function"
      && (PLAY_LABEL.test((control.getAttribute("aria-label") || control.innerText || "").trim())
        || PLAY_TESTID.test(control.getAttribute("data-testid") || ""))) return true;
    return path.some(node => node && node.tagName === "A" && /[?&]do=play\b/.test(node.href || ""));
  }
  function blockPlayback() {
    const media = window.HTMLMediaElement && window.HTMLMediaElement.prototype;
    if (media) {
      media.play = function () {
        this.pause();
        return Promise.reject(new DOMException("Playing is blocked in this view", "NotAllowedError"));
      };
    }
    // For elements that start without `play()`, for example, above `autoplay`.
    for (const type of ["play", "playing"]) {
      window.addEventListener(type, event => {
        if (event.target && typeof event.target.pause === "function") event.target.pause();
      }, true);
    }
  }

  // Light shining light, three color spots and a bright background.
  const ANALYSIS_LAYERS = [
    "radial-gradient(circle at 32% 24%, rgba(255,255,255,.35), rgba(255,255,255,0) 32%)",
    "radial-gradient(circle, rgba(255,105,200,.95), rgba(255,105,200,0) 60%)",
    "radial-gradient(circle, rgba(60,170,250,.95), rgba(60,170,250,0) 60%)",
    "radial-gradient(circle, rgba(255,214,150,.95), rgba(255,214,150,0) 58%)",
    "linear-gradient(140deg, #f08ad8, #8ec5f5)"
  ].join(", ");

  // midpoints of the color spots on a circular path, offset by one third each. The shining
  // light and the reason remain.
  function orbit(step) {
    const spots = [0, 1, 2].map(spot => {
      const angle = 2 * Math.PI * (step / 8 + spot / 3);
      return `${(50 + 42 * Math.cos(angle)).toFixed(1)}% ${(50 + 42 * Math.sin(angle)).toFixed(1)}%`;
    });
    return ["0% 0%", ...spots, "0% 0%"].join(", ");
  }

  // A cycle lasts 7.2 s: ring runs out (0–0.7 s), rest, swelling to 120 % (5.3–6.0 s),
  // holding to 6.6 s, going back to 7.1 s.
  const PULSE_MS = 7200;
  function pulseFrame(offset, scale, ringAlpha, ringOffset, easing) {
    return {
      offset, easing, scale: String(scale),
      outline: `2px solid rgba(255,236,250,${ringAlpha})`,
      outlineOffset: `${ringOffset}px`
    };
  }

  function styleAnalysisButton(target) {
    Object.assign(target.style, {
      border: "1.5px solid rgba(255,255,255,.8)",
      color: "white",
      font: "300 42px/1 sans-serif",
      textShadow: "0 1px 4px rgba(90,40,120,.35)",
      backgroundImage: ANALYSIS_LAYERS,
      backgroundSize: "100% 100%, 170% 170%, 170% 170%, 170% 170%, 100% 100%",
      backgroundPosition: orbit(0),
      backgroundRepeat: "no-repeat",
      boxShadow: "0 4px 16px rgba(0,0,0,.35)",
      transition: "filter .2s"
    });
    if (typeof target.animate !== "function") return;

    const drift = target.animate(
      Array.from({ length: 9 }, (_, step) => ({ backgroundPosition: orbit(step) })),
      { duration: 6000, iterations: Infinity }
    );
    const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (still) return;

    target.animate(
      [
        pulseFrame(0, 1, 0.85, 0, "ease-out"),
        pulseFrame(0.1, 1, 0, 12, "linear"),
        pulseFrame(0.736, 1, 0, 0, "ease-in-out"),
        pulseFrame(0.833, 1.2, 0, 0, "linear"),
        pulseFrame(0.917, 1.2, 0, 0, "ease-in-out"),
        pulseFrame(0.986, 1, 0, 0, "linear"),
        pulseFrame(1, 1, 0.85, 0)
      ],
      { duration: PULSE_MS, iterations: Infinity }
    );

    const hovered = "brightness(1.08) saturate(1.1)";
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

  // The button is above the track and only overlaps it with BUTTON_OVERLAP pixels to keep
  // the name legible. The overlap must remain: If the pointer leaves the area on something
  // other than the button, it disappears.
  const BUTTON_HEIGHT = 30;
  const BUTTON_OVERLAP = 4;
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = say("+ Hinzufügen", "+ Add");
  button.setAttribute("aria-label", say("Titel zur Aufgabenliste hinzufügen", "Add track to the task list"));
  Object.assign(button.style, {
    position: "fixed", zIndex: "2147483647", display: "none", padding: "0 12px",
    height: `${BUTTON_HEIGHT}px`, lineHeight: "16px", boxSizing: "border-box",
    border: "2px solid rgba(255,255,255,.85)", borderRadius: "20px",
    color: "white", font: "bold 13px sans-serif", cursor: "pointer",
    background: "linear-gradient(110deg, #159ad6, #6954e7, #e83db6)",
    boxShadow: "0 2px 12px rgba(0,0,0,.5)"
  });
  const analysisButton = document.createElement("button");
  analysisButton.type = "button";
  analysisButton.textContent = "+";
  function labelAnalysisButton() {
    const label = say("Seite analysieren und Titel auswählen", "Analyse page and choose tracks");
    analysisButton.setAttribute("aria-label", label);
    analysisButton.title = label;
  }
  labelAnalysisButton();
  Object.assign(analysisButton.style, {
    position: "fixed", zIndex: "2147483646", right: "34px", bottom: "108px",
    width: "64px", height: "64px", borderRadius: "50%", cursor: "pointer", padding: "0"
  });
  styleAnalysisButton(analysisButton);
  // Visible only when detection (`__audioLibrarySetRecognition`) is switched on.
  analysisButton.style.display = "none";
  analysisButton.addEventListener("click", event => {
    event.preventDefault();
    event.stopPropagation();
    window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
  });
  let active;
  let activePlaylist;
  let activeRegion;
  let recognitionEnabled = false;

  // Own playlists have addresses of the form /user-playlists/<ID>. Other playlist addresses
  // are not occupied and are therefore not recognized.
  const PLAYLIST_PATH = /^\/user-playlists\/([a-z0-9-]+)\/?$/i;
  function playlistId(anchor) {
    const url = new URL(anchor.href, location.href);
    const match = url.origin === location.origin && url.pathname.match(/^\/user-playlists\/([a-z0-9-]+)\/?$/i);
    return match ? match[1] : null;
  }
  // After clicking on a playlist: Page analysis as soon as their track is loaded and does
  // not change for two checks. The specification survives a reload of the page via
  // sessionStorage.
  const PLAYLIST_WAIT_MS = 20000;
  const PENDING_KEY = "audioLibraryPendingPlaylist";
  let pendingPlaylist;
  let pendingCount = -1;
  function storePending(value) {
    pendingPlaylist = value;
    pendingCount = -1;
    try {
      if (value) sessionStorage.setItem(PENDING_KEY, JSON.stringify(value));
      else sessionStorage.removeItem(PENDING_KEY);
    } catch (error) {
      // Without sessionStorage, the specification only applies until the next reload.
    }
  }
  function restorePending() {
    try {
      const value = JSON.parse(sessionStorage.getItem(PENDING_KEY) || "null");
      if (value && typeof value.id === "string" && Number.isFinite(value.until)) pendingPlaylist = value;
    } catch (error) {
      pendingPlaylist = undefined;
    }
  }
  function checkPendingPlaylist() {
    if (!pendingPlaylist) return;
    const match = (location.pathname || "").match(PLAYLIST_PATH);
    const onPlaylist = Boolean(match) && match[1] === pendingPlaylist.id;
    if (Date.now() > pendingPlaylist.until) {
      // After expiration, show what is loaded until then; who has opened another page in the
      // meantime, does not get a selection window.
      storePending(undefined);
      if (onPlaylist) window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
      return;
    }
    if (!onPlaylist) return;
    // Only playlist lines are counted: When loading, only the track of the mini-player is on
    // the page, the lines follow afterwards.
    const count = playlistRowTracks().length;
    if (count > 0 && count === pendingCount) {
      storePending(undefined);
      window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
    } else {
      pendingCount = count;
    }
  }

  // Name of a playlist for the subfolder. Where the page shows it is not measured: the only
  // visible heading of first order is taken, otherwise the text of the tile over which the
  // playlist was opened. The source goes along so that the log shows it.
  const NAMES_KEY = "audioLibraryPlaylistNames";
  function cleanName(text) {
    const name = (text || "").replace(/\s+/g, " ").trim();
    return name && name.length <= 200 ? name : null;
  }
  function rememberedNames() {
    try {
      const names = JSON.parse(sessionStorage.getItem(NAMES_KEY) || "{}");
      return names && typeof names === "object" ? names : {};
    } catch (error) {
      return {};
    }
  }
  function rememberName(id, name) {
    if (!id || !name) return;
    try {
      const names = rememberedNames();
      names[id] = name;
      sessionStorage.setItem(NAMES_KEY, JSON.stringify(names));
    } catch (error) {
      // Without sessionStorage, only the title of the page remains.
    }
  }
  function allHeadings(root, result) {
    root.querySelectorAll("h1").forEach(heading => result.push(heading));
    root.querySelectorAll("*").forEach(element => {
      if (element.shadowRoot) allHeadings(element.shadowRoot, result);
    });
  }
  function playlistName(id) {
    const headings = [];
    allHeadings(document, headings);
    const shown = headings
      .filter(heading => heading.getClientRects().length)
      .map(heading => cleanName(heading.textContent))
      .filter(Boolean);
    if (shown.length === 1) return { name: shown[0], source: "heading" };
    const remembered = cleanName(rememberedNames()[id]);
    return remembered ? { name: remembered, source: "tile" } : null;
  }
  // The open playlist with the track IDs of their lines, otherwise zero.
  function currentPlaylist() {
    const album = currentAlbum();
    if (album) return album;
    const match = (location.pathname || "").match(PLAYLIST_PATH);
    if (!match) return null;
    const tracks = playlistRowTracks().map(track => track.id);
    if (!tracks.length) return null;
    const found = playlistName(match[1]);
    return { id: match[1], name: found ? found.name : null, source: found ? found.source : null, tracks };
  }
  // Playlist of a track if it is a line of the open playlist.
  function playlistOf(id) {
    const playlist = currentPlaylist();
    if (!playlist || !playlist.tracks.includes(id)) return null;
    return { id: playlist.id, name: playlist.name, source: playlist.source };
  }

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
  // Lines of a playlist link to the album, not to the track. They carry the track on the
  // button for the line menu: `id` is the track ID; on the German site, `aria-label` is
  // "Weitere Optionen für <track>".
  const ROW_MENU = "button[data-testid*='PlaylistTrack_ContextMenu']";
  const ROW_MENU_LABEL = "Weitere Optionen für ";
  function allRowMenus(root, result) {
    root.querySelectorAll(ROW_MENU).forEach(button => result.push(button));
    root.querySelectorAll("*").forEach(element => {
      if (element.shadowRoot) allRowMenus(element.shadowRoot, result);
    });
  }
  function trackFromRowMenu(button) {
    const id = button.id || "";
    const label = button.getAttribute("aria-label") || "";
    if (!/^[A-Z0-9]{10}$/.test(id) || !label.startsWith(ROW_MENU_LABEL)) return null;
    const title = label.slice(ROW_MENU_LABEL.length).replace(/\s+/g, " ").trim();
    return title && title.length <= 1024 ? { id, title } : null;
  }
  // The line is the next ancestor of the menu button with exactly one album link. Measured,
  // it contains exactly one artist link, one cover image and the duration as a separate
  // piece of text (MM:SS).
  const ALBUM_LINK = "a[href*='/albums/']";
  const COVER_HOST = "m.media-amazon.com";
  function rowOf(button) {
    let node = button;
    for (let depth = 0; node && depth < 12; depth++) {
      if (node.querySelectorAll && node.querySelectorAll(ALBUM_LINK).length === 1) return node;
      const parent = node.parentNode;
      node = parent && parent.host && !parent.parentNode ? parent.host : node.parentElement;
    }
    return null;
  }
  function textOf(element) {
    const text = element ? (element.textContent || "").replace(/\s+/g, " ").trim() : "";
    return text && text.length <= 512 ? text : null;
  }
  function durationOf(row) {
    if (!row || typeof row.querySelectorAll !== "function") return null;
    for (const element of row.querySelectorAll("*")) {
      if (element.children.length) continue;
      const text = (element.textContent || "").trim();
      if (/^\d{1,2}:\d{2}(:\d{2})?$/.test(text)) return text;
    }
    return null;
  }
  function coverOf(row) {
    const image = row.querySelector("img");
    if (!image) return null;
    try {
      const url = new URL(image.currentSrc || image.src, location.href);
      return url.protocol === "https:" && url.hostname === COVER_HOST ? url.href : null;
    } catch (error) {
      return null;
    }
  }
  function playlistRows() {
    const buttons = [];
    allRowMenus(document, buttons);
    const rows = [];
    buttons.forEach(button => {
      const track = trackFromRowMenu(button);
      if (!track) return;
      const row = rowOf(button);
      rows.push({
        track,
        details: row ? {
          id: track.id,
          artist: textOf(row.querySelector("a[href*='/artists/']")),
          album: textOf(row.querySelector(ALBUM_LINK)),
          duration: durationOf(row)
        } : null,
        cover: row ? coverOf(row) : null
      });
    });
    return rows;
  }
  function playlistRowTracks() {
    return playlistRows().map(row => row.track);
  }
  // Song lists of an album, measured on 07-12-2026 on the album page (line "ListItem,
  // album-descriptive-row-item") and on a track page (line
  // "ListItem,track-detail-album-tracklist-track-<n>"). Directly to the line belong number,
  // track and duration; plates such as "HD" are in their own "box". The track ID is only on
  // the “AlbumTrackEdge_ContextMenu” menu button; it is not in the line. A track is only
  // taken over if the first ancestor of the button containing a line includes exactly one
  // line and exactly one button and the line has track text.
  //
  // Location measured on 07-12-2026 on the album page: Six levels above the button is an
  // element with exactly one line and exactly one button; the line is directly there, the
  // button under a “ListItemStack”.
  const EDGE_MENU = "AlbumTrackEdge_ContextMenu";
  const EDGE_ROW = /^ListItem,(album-descriptive-row-item|track-detail-album-tracklist-track-\d+)$/;
  const RELEASE_DATE = "[data-testid='PageHeaderMetadata_TertiaryBox_ReleaseDate']";
  const TRACKLIST_ALBUM_INFO = "[data-testid='Box,track-detail-album-tracklist-album-info']";
  const DURATION_TEXT = /^\d{1,2}:\d{2}(:\d{2})?$/;
  const testidOfElement = element => (element && element.getAttribute && element.getAttribute("data-testid")) || "";
  function parentAcrossShadow(node) {
    const parent = node.parentNode;
    return parent && parent.host && !parent.parentNode ? parent.host : node.parentElement;
  }
  function ownerTestid(element, row) {
    let owner = element;
    while (owner && owner !== row && !testidOfElement(owner)) {
      owner = owner.parentElement;
    }
    return owner || null;
  }
  function yearIn(text) {
    const match = (text || "").match(/\b(19|20)\d{2}\b/);
    return match ? match[0] : null;
  }
  // Album page: Date in the page header (“04”). MAI 2012’.
  function headerYear() {
    const element = document.querySelector(RELEASE_DATE);
    return element ? yearIn(element.textContent) : null;
  }
  // The track page header shows the track date. The song list belongs to an album with its
  // own date (“31 October 1986”) in the info box next to the ℗/© line.
  function tracklistYear() {
    const box = document.querySelector(TRACKLIST_ALBUM_INFO);
    if (!box) return null;
    const dates = Array.from(box.querySelectorAll("*"))
      .filter(element => element.children && !element.children.length)
      .map(element => (element.textContent || "").replace(/\s+/g, " ").trim())
      .filter(text => /^\d{1,2}\. \S+ (19|20)\d{2}$/.test(text));
    return dates.length === 1 ? yearIn(dates[0]) : null;
  }
  function stackOf(menu) {
    let node = menu;
    for (let depth = 0; node && depth < 12; depth++) {
      node = parentAcrossShadow(node);
      if (testidOfElement(node) === "ListItemStack") return node;
    }
    return null;
  }
  // First ancestor of the button containing a line; only valid with exactly one line and
  // exactly one button in it.
  function entryOf(menu) {
    let node = menu;
    for (let depth = 0; node && depth < 12; depth++) {
      node = parentAcrossShadow(node);
      if (!node || !node.querySelectorAll) return null;
      const inside = [];
      allElements(node, inside);
      const rows = inside.filter(element => EDGE_ROW.test(testidOfElement(element)));
      if (!rows.length) continue;
      const menus = inside.filter(element => testidOfElement(element).includes(EDGE_MENU));
      return rows.length === 1 && menus.length === 1 ? { row: rows[0] } : null;
    }
    return null;
  }
  // Sidehead of an album page, measured on 07-12-2026: album name in
  // "PageHeaderMetadata_Headline", artist in "PageHeaderMetadata_Primary". An indication
  // shall be valid only if its identifier is present exactly once.
  const ALBUM_PATH = /^\/albums\/([a-z0-9]+)\/?$/i;
  const ALBUM_ROW = "ListItem,album-descriptive-row-item";
  function headerText(testid) {
    const elements = [];
    allElements(document, elements);
    const found = elements.filter(element => testidOfElement(element) === testid);
    if (found.length !== 1) return null;
    const text = (found[0].textContent || "").replace(/\s+/g, " ").trim();
    return text && text.length <= 200 ? text : null;
  }
  // Album cover: The background image of the album page (“DetailPage_BackgroundImage”), e.g.
  // “...._UR1280,688_.jpg” according to the measurement from 07-12-2026 bears the same image
  // ID as the miniplayer image (“...._UR64,64_.jpg”) when a track of the album is running.
  // The same ID is requested with the also measured size specification “_UR256,256_”. The
  // media metadata bear “_SS512_” (measured on 11-12-2026); this image ID is also available
  // in the size “_UR256,256_”.
  const COVER_SIZE = /\._(?:UR\d+,\d+|S[SL]\d+)_\.jpg$/;
  // According to the measurement, the identifier does not sit on the image, but on an
  // element above it ("about: DetailPage_BackgroundImage < ImageDimensionWrapper ...").
  // Therefore, the image is sought whose next identifier about it is this.
  function nearestTestid(element) {
    let node = element;
    for (let depth = 0; node && depth < 20; depth++) {
      node = parentAcrossShadow(node);
      const value = testidOfElement(node);
      if (value) return value;
    }
    return "";
  }
  function albumCover() {
    const elements = [];
    allElements(document, elements);
    const found = elements.filter(element => String(element.tagName || "").toLowerCase() === "img" &&
      nearestTestid(element) === "DetailPage_BackgroundImage");
    if (found.length !== 1) return null;
    try {
      const url = new URL(found[0].currentSrc || found[0].src, location.href);
      if (url.protocol !== "https:" || url.hostname !== COVER_HOST || url.search || !COVER_SIZE.test(url.pathname)) return null;
      url.pathname = url.pathname.replace(COVER_SIZE, "._UR256,256_.jpg");
      return url.href;
    } catch (error) {
      return null;
    }
  }
  function albumHeader() {
    if (!ALBUM_PATH.test(location.pathname || "")) return null;
    return {
      name: headerText("PageHeaderMetadata_Headline"),
      artist: headerText("PageHeaderMetadata_Primary"),
      cover: albumCover()
    };
  }
  // Track page, measured on 07-12-2026 ("/tracks/<id>", "Ecuador" by Sash!): track in
  // "PageHeaderMetadata_Headline", his album in "PageHeaderMetadata_Album", artist in
  // "PageHeaderMetadata_Primary". Below is the song list of the album
  // (“ListItem,track-detail-album-tracklist-track-<n>”), whose first line was the track from
  // the heading. The background picture showed the cover of this album. The information only
  // applies to the list if the track of the heading is exactly one of its lines; this proves
  // that the list belongs to this album.
  const TRACK_PATH = /^\/tracks\/([a-z0-9]+)\/?$/i;
  function trackPageAlbum(listTitles) {
    if (!TRACK_PATH.test(location.pathname || "")) return null;
    const headline = headerText("PageHeaderMetadata_Headline");
    const name = headerText("PageHeaderMetadata_Album");
    if (!headline || !name || listTitles.filter(title => title === headline).length !== 1) return null;
    return { name, artist: headerText("PageHeaderMetadata_Primary"), cover: albumCover() };
  }
  // The open album like a playlist: ID from the address, name from the page header, track
  // from the lines of the song list. With no name zero. On a track page, the ID is that of
  // the track in the address.
  function currentAlbum() {
    const path = location.pathname || "";
    const match = path.match(ALBUM_PATH);
    if (match) {
      const header = albumHeader();
      if (!header || !header.name) return null;
      const tracks = edgeRows().filter(row => row.album).map(row => row.track.id);
      return tracks.length ? { id: match[1], name: header.name, source: "album header", tracks } : null;
    }
    const track = path.match(TRACK_PATH);
    if (!track) return null;
    const rows = edgeRows().filter(row => row.tracklist);
    if (!rows.length) return null;
    return { id: track[1], name: rows[0].details.album, source: "track page", tracks: rows.map(row => row.track.id) };
  }
  // `skipped` collects on request, which button why does not give a track.
  function edgeRows(skipped) {
    const elements = [];
    allElements(document, elements);
    const allMenus = elements.filter(element => testidOfElement(element).includes(EDGE_MENU));
    const menus = allMenus.filter(element => /^[A-Z0-9]{10}$/.test(element.id || ""));
    if (skipped) {
      allMenus.filter(element => !menus.includes(element))
        .forEach(element => skipped.push(`${(element.id || "-").slice(0, 20)} | ID not in track ID form`));
    }
    if (!menus.length) return [];
    const years = { album: headerYear(), tracklist: tracklistYear() };
    const album = albumHeader();
    const result = [];
    menus.forEach(menu => {
      const entry = entryOf(menu);
      if (!entry) {
        if (skipped) skipped.push(`${menu.id} | no unique row for the button`);
        return;
      }
      const row = entry.row;
      const rowInner = [];
      allElements(row, rowInner);
      const own = rowInner
        .filter(element => element.children && !element.children.length && ownerTestid(element, row) === row)
        .map(element => (element.textContent || "").replace(/\s+/g, " ").trim())
        .filter(text => text);
      const albumRow = testidOfElement(row) === ALBUM_ROW;
      // After number and duration, the first text is the track. A second is the artist of
      // the line, measured on 07-12-2026 about “Faithless [feat]. Dido]" on an album page
      // and "Bebe Rexha & David Guetta" on the album list of a track page. When recording
      // the audio, the track that the web player reports to the ID applies anyway.
      const texts = own.filter(text => !/^\d+$/.test(text) && !DURATION_TEXT.test(text));
      if (!texts.length || texts[0].length > 1024) {
        if (skipped) skipped.push(`${menu.id} | no title text | ${own.join(" / ").slice(0, 200)}`);
        return;
      }
      if (texts.length > 2 && skipped) {
        skipped.push(`${menu.id} | only the first text as title, without artist | ${own.join(" / ").slice(0, 200)}`);
      }
      const rowArtist = texts.length === 2 && texts[1].length <= 512 ? texts[1] : null;
      const id = menu.id;
      const year = albumRow ? years.album : years.tracklist;
      const details = { id, duration: own.find(text => DURATION_TEXT.test(text)) || null, year };
      if (albumRow && album && album.name) details.album = album.name;
      const artist = rowArtist || (albumRow && album ? album.artist : null);
      if (artist) details.artist = artist;
      const cover = albumRow && album ? album.cover : null;
      result.push({ track: { id, title: texts[0] }, details, cover, album: albumRow, tracklist: false });
    });
    const listAlbum = trackPageAlbum(result.filter(entry => !entry.album).map(entry => entry.track.title));
    if (listAlbum) {
      result.filter(entry => !entry.album).forEach(entry => {
        entry.details.album = listAlbum.name;
        if (listAlbum.artist && !entry.details.artist) entry.details.artist = listAlbum.artist;
        entry.cover = listAlbum.cover;
        entry.tracklist = true;
      });
    }
    return result;
  }
  function listRows() {
    return [...playlistRows(), ...edgeRows()];
  }
  // Artist, album and year from the line of the track, as in the page analysis; without line
  // or without any indication `null`.
  function detailsFor(id) {
    const row = listRows().find(entry => entry.track.id === id);
    if (!row || !row.details) return null;
    const { artist = null, album = null, year = null } = row.details;
    return artist || album || year ? { id, artist, album, year } : null;
  }
  function collectTracks() {
    const anchors = [];
    allAnchors(document, anchors);
    const rows = listRows().map(row => row.track);
    const found = [];
    anchors.forEach(anchor => {
      if (!anchor.getClientRects().length) return;
      // On a playlist, only the list counts. If the running track belongs to it, it comes
      // over his line.
      if (rows.length && anchor.getAttribute("data-testid") === "MiniPlayer_Title") return;
      found.push(trackFrom(anchor));
    });
    found.push(...rows);
    const tracks = new Map();
    found.forEach(track => {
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
    analysisButton.style.display = recognitionEnabled ? "" : "none";
    if (recognitionEnabled) {
      scheduleDetect();
    } else {
      button.style.display = "none";
      window.ipc.postMessage(JSON.stringify({ type: "detected", tracks: [] }));
    }
  };
  // During an automatic recording, the app blocks the operation of the page: Real clicks and
  // buttons do not reach the web player, so that no other track starts. Scrolling remains
  // possible, as well as the own buttons to add. Triggered clicks of the app itself
  // (isTrusted false), such as the playback start, continue to run through.
  let pageLocked = false;
  const lockBanner = document.createElement("div");
  const LOCKED_TEXT = () => say("Aufnahme läuft – der Webplayer ist gesperrt. Hinzufügen bleibt möglich.",
    "Recording – the web player is locked. Adding is still possible.");
  lockBanner.textContent = LOCKED_TEXT();
  const BANNER_AT_TOP = { top: "0", left: "50%", borderRadius: "0 0 8px 8px" };
  Object.assign(lockBanner.style, BANNER_AT_TOP, {
    position: "fixed", zIndex: "2147483647", transform: "translateX(-50%)",
    display: "none", padding: "6px 14px",
    background: "rgba(196,43,28,.92)", color: "white", font: "bold 13px sans-serif",
    pointerEvents: "none"
  });
  // Distance of the note to the clicked element and to the window edge.
  const BANNER_GAP = 8;
  // Sets the note after an intercepted click under the clicked control element; does not fit
  // there in the window, above it. Without element, the click position serves.
  function placeBanner(event) {
    const target = event.target;
    const control = target && typeof target.closest === "function"
      ? target.closest("button,a,[role='button'],input,select") || target
      : target;
    const rect = control && typeof control.getBoundingClientRect === "function"
      ? control.getBoundingClientRect()
      : null;
    let area = rect;
    if (!area) {
      if (typeof event.clientX !== "number" || typeof event.clientY !== "number") return;
      area = { left: event.clientX, top: event.clientY, bottom: event.clientY, width: 0 };
    }
    const width = lockBanner.offsetWidth || 0;
    const height = lockBanner.offsetHeight || 0;
    let top = area.bottom + BANNER_GAP;
    if (top + height > innerHeight - BANNER_GAP) top = area.top - height - BANNER_GAP;
    const center = area.left + area.width / 2;
    const left = Math.max(width / 2 + BANNER_GAP, Math.min(center, innerWidth - width / 2 - BANNER_GAP));
    Object.assign(lockBanner.style, {
      top: `${Math.max(BANNER_GAP, top)}px`, left: `${left}px`, borderRadius: "8px"
    });
  }
  // In the view for browsing, only play buttons and double clicks on track lines are locked.
  let bannerTimer;
  function blockPlayClicks(event) {
    if (ownControl(event)) return;
    if (event.type !== "dblclick" && !isPlayControl(event.composedPath())) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    lockBanner.textContent = say("Abspielen ist in dieser Ansicht nicht möglich. Hinzufügen geht.",
      "Playing is not possible in this view. Adding works.");
    lockBanner.style.display = "block";
    placeBanner(event);
    clearTimeout(bannerTimer);
    bannerTimer = setTimeout(() => { lockBanner.style.display = "none"; }, 3000);
  }
  if (browseOnly) {
    for (const type of ["click", "dblclick"]) window.addEventListener(type, blockPlayClicks, true);
  }
  function ownControl(event) {
    const path = event.composedPath();
    return path.includes(button) || path.includes(analysisButton);
  }
  function blockWhileLocked(event) {
    if (!pageLocked || !event.isTrusted || ownControl(event)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.type === "pointerdown") placeBanner(event);
  }
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick",
    "auxclick", "contextmenu", "touchstart", "touchend", "keydown", "keypress", "keyup"]) {
    window.addEventListener(type, blockWhileLocked, true);
  }
  // After the end of an automatic recording, the web player should not continue playing by
  // itself. If the lock is unlocked, the page will stop any restarting playback until the
  // user clicks or presses a button; then he plays as usual.
  let holdPlayback = false;
  function releaseHold(event) {
    if (holdPlayback && !pageLocked && event.isTrusted && !ownControl(event)) holdPlayback = false;
  }
  function pauseWhileHeld(event) {
    const element = event.target;
    if (!holdPlayback || !element || typeof element.pause !== "function") return;
    if (element.tagName !== "AUDIO" && element.tagName !== "VIDEO") return;
    element.pause();
  }
  for (const type of ["pointerdown", "keydown"]) {
    window.addEventListener(type, releaseHold, true);
  }
  for (const type of ["play", "playing"]) {
    window.addEventListener(type, pauseWhileHeld, true);
  }
  window.__audioLibrarySetLanguage = code => {
    window.__audioLibraryLanguage = code;
    labelAnalysisButton();
  };
  window.__audioLibrarySetLocked = locked => {
    const wasLocked = pageLocked;
    pageLocked = locked === true;
    if (pageLocked) holdPlayback = false;
    else if (wasLocked) holdPlayback = true;
    if (pageLocked && !wasLocked) {
      Object.assign(lockBanner.style, BANNER_AT_TOP);
      lockBanner.textContent = LOCKED_TEXT();
    }
    lockBanner.style.display = pageLocked ? "block" : "none";
  };
  // Cover images are read and reported individually after the result; a missing image leaves
  // the line without the cover.
  const COVER_MAX_BYTES = 64 * 1024;
  // The image of the running track comes into the audio file and is requested for it in a
  // maximum of 1000 pixels. Measured on 11-12-2026: “_SL1000_” leaves smaller originals
  // (500×500) as they are; “_SS1000_” fills them up with a white border.
  const ARTWORK_MAX_BYTES = 1024 * 1024;
  // Loads a cover image; only JPEG to `limit`, otherwise `null`.
  async function loadCover(url, limit = COVER_MAX_BYTES) {
    const response = await fetch(url, { mode: "cors", credentials: "omit" });
    const blob = await response.blob();
    if (!response.ok || blob.type !== "image/jpeg" || blob.size > limit) return null;
    return Array.from(new Uint8Array(await blob.arrayBuffer()));
  }
  // Cover of a track that came over “+ Add” from its line.
  async function sendTrackCover(id) {
    if (typeof fetch !== "function") return;
    const row = listRows().find(entry => entry.track.id === id);
    if (!row || !row.cover) return;
    try {
      const bytes = await loadCover(row.cover);
      if (bytes) window.ipc.postMessage(JSON.stringify({ type: "track_cover", track: id, bytes }));
    } catch (error) {
      // Without an image, the file remains without a cover.
    }
  }
  async function sendCovers(id, rows) {
    if (typeof fetch !== "function") return;
    // All lines of an album share a picture; each address is loaded only once.
    const loaded = new Map();
    const load = loadCover;
    for (const row of rows.slice(0, 500)) {
      if (!row.cover) continue;
      try {
        if (!loaded.has(row.cover)) loaded.set(row.cover, load(row.cover));
        const bytes = await loaded.get(row.cover);
        if (!bytes) continue;
        window.ipc.postMessage(JSON.stringify({ type: "cover", analysis: id, track: row.track.id, bytes }));
      } catch (error) {
        // Without a picture, the space in the list remains empty.
      }
    }
  }
  // If the analysis finds at most one track, the list of the page is in a form that has not
  // yet been measured. For the log, the setup is then counted: elements whose `id` is in the
  // form of a track ID, grouped by day, `data-testid` and beginning of the `aria-label`.
  function allElements(root, result) {
    root.querySelectorAll("*").forEach(element => {
      result.push(element);
      if (element.shadowRoot) allElements(element.shadowRoot, result);
    });
  }
  function pageStructure() {
    const elements = [];
    allElements(document, elements);
    const groups = new Map();
    const testids = new Map();
    elements.forEach(element => {
      if (!element.getAttribute) return;
      const testid = element.getAttribute("data-testid");
      if (testid && /track|row|song|item/i.test(testid)) testids.set(testid, (testids.get(testid) || 0) + 1);
      if (!/^[A-Z0-9]{10}$/.test(element.id || "")) return;
      const label = (element.getAttribute("aria-label") || "").replace(/\s+/g, " ").trim().slice(0, 40);
      const key = [String(element.tagName || "").toLowerCase(), testid || "-", label || "-"].join(" | ");
      groups.set(key, (groups.get(key) || 0) + 1);
    });
    // Text pieces with a year, with the next `data-testid` about it: From this it should be
    // possible to read whether and where the page shows a publication year.
    const years = [];
    elements.forEach(element => {
      if (years.length >= 15 || element.children === undefined || element.children.length) return;
      const text = (element.textContent || "").replace(/\s+/g, " ").trim();
      if (!text || text.length > 80 || !/\b(19|20)\d{2}\b/.test(text)) return;
      let owner = element;
      let depth = 0;
      while (owner && depth < 8 && !(owner.getAttribute && owner.getAttribute("data-testid"))) {
        owner = owner.parentElement;
        depth += 1;
      }
      const testid = owner && owner.getAttribute ? owner.getAttribute("data-testid") : null;
      years.push(`${text} | ${testid || "-"}`);
    });
    // Contents of the first three list lines (`data-testid` begins with “ListItem”): Text
    // pieces with the next `data-testid`, identifiers in track ID form and links. This
    // should indicate where a line carries its track.
    const testidOf = (element, row) => {
      let owner = element;
      while (owner && owner !== row && !(owner.getAttribute && owner.getAttribute("data-testid"))) {
        owner = owner.parentElement;
      }
      return owner && owner.getAttribute ? owner.getAttribute("data-testid") || "-" : "-";
    };
    const rows = elements
      .filter(element => element.getAttribute && /^ListItem,/.test(element.getAttribute("data-testid") || ""))
      .slice(0, 3)
      .map(row => {
        const inner = [];
        allElements(row, inner);
        return {
          row: row.getAttribute("data-testid"),
          texts: inner
            .filter(element => element.children && !element.children.length)
            .map(element => [(element.textContent || "").replace(/\s+/g, " ").trim(), element])
            .filter(([text]) => text && text.length <= 120)
            .slice(0, 12)
            .map(([text, element]) => `${text} | ${testidOf(element, row)}`),
          ids: inner
            .filter(element => /^[A-Z0-9]{10}$/.test(element.id || ""))
            .map(element => `${String(element.tagName || "").toLowerCase()} | ${element.id} | ${element.getAttribute("data-testid") || "-"}`),
          links: inner
            .filter(element => element.getAttribute && element.getAttribute("href"))
            .slice(0, 8)
            .map(element => `${element.getAttribute("href").split("?")[0]} | ${testidOf(element, row)}`)
        };
      });
    // Ancestors of the first two album menu buttons up to the tenth level, across Shadow
    // roots: shows where the button is to the line.
    const menuPaths = elements
      .filter(element => testidOfElement(element).includes(EDGE_MENU))
      .slice(0, 2)
      .map(menu => {
        const path = [];
        let node = menu;
        for (let depth = 0; node && depth < 10; depth++) {
          const parent = node.parentNode;
          node = parent && parent.host && !parent.parentNode ? parent.host : node.parentElement;
          if (node && node.getAttribute) {
            path.push(`${String(node.tagName || "").toLowerCase()}:${node.getAttribute("data-testid") || "-"}${parent && parent.host && !parent.parentNode ? " (shadow host)" : ""}`);
          }
        }
        const stack = stackOf(menu);
        const inside = [];
        if (stack) allElements(stack, inside);
        const rows = inside.filter(element => /^ListItem,/.test(testidOfElement(element))).map(testidOfElement);
        return `${path.join(" < ")} | rows in ListItemStack: ${stack ? rows.join(", ") || "none" : "no stack"}`;
      });
    // Environment of the first album menu button: from the button up to the first ancestor,
    // which also contains a line “ListItem,...”. It reports its level, the number of lines
    // and buttons below it, their order in the document (Z<n> = line n, M = button, the
    // first 16) and the paths from the ancestor down to the first line and to the first
    // button.
    const isRow = element => /^ListItem,/.test(testidOfElement(element));
    const isMenu = element => testidOfElement(element).includes(EDGE_MENU);
    const describe = node => `${String(node.tagName || "").toLowerCase()}:${testidOfElement(node) || "-"}`;
    const pathDown = (ancestor, target) => {
      const steps = [];
      let node = target;
      while (node && node !== ancestor && steps.length < 40) {
        steps.unshift(describe(node));
        node = parentAcrossShadow(node);
      }
      return node === ancestor ? steps.join(" > ") : "not reachable";
    };
    let menuContext = null;
    const firstMenu = elements.find(isMenu);
    if (firstMenu) {
      let node = firstMenu;
      for (let depth = 1; depth <= 40; depth++) {
        node = parentAcrossShadow(node);
        if (!node || !node.querySelectorAll) break;
        const inside = [];
        allElements(node, inside);
        const rowsInside = inside.filter(isRow);
        if (!rowsInside.length) continue;
        const menusInside = inside.filter(isMenu);
        menuContext = {
          depth,
          ancestor: describe(node),
          rows: rowsInside.length,
          menus: menusInside.length,
          order: inside
            .filter(element => isRow(element) || isMenu(element))
            .slice(0, 16)
            .map(element => (isRow(element) ? `Z${(testidOfElement(element).match(/(\d+)$/) || ["", ""])[1]}` : "M"))
            .join(" "),
          to_row: pathDown(node, rowsInside[0]),
          to_menu: pathDown(node, firstMenu)
        };
        break;
      }
    }
    // Page header: visible headings, short pieces of text under header identifiers and
    // images from the cover server, each with the next `data-testid`. This should be visible
    // where an album page shows its name, the artist and the cover.
    const header = [];
    elements.forEach(element => {
      if (header.length >= 30 || !element.getAttribute) return;
      const owner = ownerTestid(element, null);
      const testid = testidOfElement(owner) || "-";
      const tag = String(element.tagName || "").toLowerCase();
      if (tag === "img") {
        let host = "-";
        try {
          host = new URL(element.currentSrc || element.src, location.href).hostname;
        } catch (error) {
          // Invalid address: only the placeholder.
        }
        if (host === COVER_HOST) {
          const chain = [];
          let node = element;
          for (let depth = 0; node && depth < 20 && chain.length < 5; depth++) {
            node = parentAcrossShadow(node);
            const value = testidOfElement(node);
            if (value) chain.push(value);
          }
          const alt = (element.getAttribute("alt") || "").replace(/\s+/g, " ").trim().slice(0, 80);
          header.push(`img ${element.naturalWidth}x${element.naturalHeight} | ${testid} | ${(element.currentSrc || element.src).split("/").pop()}` +
            ` | alt=${alt || "-"} | above: ${chain.join(" < ") || "-"}`);
        }
        return;
      }
      if (!element.children || element.children.length) return;
      const text = (element.textContent || "").replace(/\s+/g, " ").trim();
      if (!text || text.length > 120) return;
      const heading = /^h[1-3]$/.test(tag) || (element.closest && element.closest("h1, h2, h3"));
      if (heading || /PageHeader|ItemMetadata/.test(testid)) header.push(`${tag} | ${text} | ${testid}`);
    });
    // Buttons of the album song list that do not result in a track, with reason; Track IDs
    // that occur with different tracks and therefore disappear.
    const skipped = [];
    const listed = [...playlistRows(), ...edgeRows(skipped)].map(row => row.track);
    const anchors = [];
    allAnchors(document, anchors);
    const seen = new Map();
    [...anchors.filter(anchor => anchor.getClientRects().length).map(trackFrom), ...listed].forEach(track => {
      if (!track) return;
      const titles = seen.get(track.id) || new Set();
      titles.add(track.title);
      seen.set(track.id, titles);
    });
    seen.forEach((titles, id) => {
      if (titles.size > 1) skipped.push(`${id} | different titles: ${Array.from(titles).join(" / ").slice(0, 200)}`);
    });
    const top = map => Array.from(map, ([key, count]) => `${key} ×${count}`).slice(0, 20);
    const links = [];
    allAnchors(document, links);
    return {
      header,
      skipped: skipped.slice(0, 20),
      menu_context: menuContext,
      path: location.pathname.replace(/\/[^/]{8,}(?=\/|$)/g, "/<id>"),
      track_links: links.length,
      row_menus: playlistRows().length,
      id_elements: top(groups),
      testids: top(testids),
      years,
      rows,
      menu_paths: menuPaths
    };
  }
  window.__audioLibraryAnalyze = id => {
    const rows = listRows();
    const result = { type: "analysis_result", id, tracks: collectTracks() };
    // On album and track pages, the setup is always sent along until the page header is
    // measured.
    if (result.tracks.length <= 1 || /^\/(albums|tracks)\//.test(location.pathname)) {
      result.structure = pageStructure();
    }
    const details = rows.map(row => row.details).filter(Boolean);
    if (details.length) result.details = details;
    const playlist = currentPlaylist();
    if (playlist) result.playlist = playlist;
    window.ipc.postMessage(JSON.stringify(result));
    sendCovers(id, rows);
  };
  let lastNowPlaying;
  // Image from the media metadata: only from the cover server via https; if the address has
  // a size, a maximum of 1000 pixels are requested.
  function artworkOf(metadata) {
    const list = metadata && Array.isArray(metadata.artwork) ? metadata.artwork.slice(0, 8) : [];
    for (const entry of list) {
      try {
        const url = new URL(entry && entry.src, location.href);
        if (url.protocol !== "https:" || url.hostname !== COVER_HOST || url.search) continue;
        url.pathname = url.pathname.replace(COVER_SIZE, "._SL1000_.jpg");
        return url.href;
      } catch (error) {
        // Skip the unusable address.
      }
    }
    return null;
  }
  // Track, artist, album and image as the web player enters them for the media buttons of
  // Windows. Every change is reported; a new image is loaded and sent to the track text.
  function reportNowPlaying() {
    const metadata = navigator.mediaSession && navigator.mediaSession.metadata;
    const field = name => metadata && typeof metadata[name] === "string"
      ? metadata[name].replace(/\s+/g, " ").trim().slice(0, 1024) || null
      : null;
    const now = {
      type: "now_playing", title: field("title"), artist: field("artist"), album: field("album"),
      artwork: artworkOf(metadata)
    };
    const key = JSON.stringify(now);
    if (key === lastNowPlaying) return;
    lastNowPlaying = key;
    window.ipc.postMessage(key);
    if (now.artwork && now.title && typeof fetch === "function") {
      const small = now.artwork.replace(COVER_SIZE, "._UR256,256_.jpg");
      loadCover(now.artwork, ARTWORK_MAX_BYTES).then(bytes => bytes || loadCover(small)).then(bytes => {
        if (bytes && lastNowPlaying === key) {
          window.ipc.postMessage(JSON.stringify({ type: "now_playing_cover", title: now.title, bytes }));
        }
      }).catch(() => {});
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
      const shown = currentTrack();
      reportBoundary("interrupted", activePlayback.track, {
        currentTime: activePlayback.lastPosition,
        duration: activePlayback.duration
      }, reason, {
        event: event.type,
        position: Number.isFinite(event.target.currentTime) ? event.target.currentTime : null,
        duration: Number.isFinite(event.target.duration) ? event.target.duration : null,
        // For the log: why a correction of the length was not accepted.
        paused: event.target.paused === true,
        same_track: Boolean(shown) && shown.id === activePlayback.track.id
          && shown.title === activePlayback.track.title
      });
    }
    activePlayback = undefined;
    pendingStart = undefined;
  }
  // Events of the media element for the log of the app, without address or source. The
  // progress is only reported by a new 10-s mark, so that not every timeupdate arrives;
  // jumps and reloads reset the mark.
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
  // Buffered time ranges of the media element for the log, to compare short silences in a
  // recording with the moments the player loads more of the track. Only the times are
  // sent, nothing of the address or the data; a message goes out when the ranges change.
  let lastBuffered;
  function reportBuffered(event) {
    const element = event.target;
    if (!element || !element.buffered) return;
    const ranges = [];
    for (let index = 0; index < element.buffered.length && index < 16; index++) {
      const start = element.buffered.start(index);
      const end = element.buffered.end(index);
      if (Number.isFinite(start) && Number.isFinite(end)) {
        ranges.push([Math.round(start * 1000) / 1000, Math.round(end * 1000) / 1000]);
      }
    }
    const key = JSON.stringify(ranges);
    if (key === lastBuffered) return;
    lastBuffered = key;
    window.ipc.postMessage(JSON.stringify({
      type: "media_buffered", ranges,
      position: Number.isFinite(element.currentTime) && element.currentTime >= 0
        ? element.currentTime : null
    }));
  }
  // Media elements that can play something: an element without any source cannot.
  function playable(elements) {
    return Array.from(elements).filter(element => element.networkState !== 0
      || element.readyState > 0 || element.srcObject || element.currentSrc
      || (typeof element.getAttribute === "function" && element.getAttribute("src"))
      || (typeof element.querySelector === "function" && element.querySelector("source")));
  }
  // Elements that make sound now: neither paused nor ended.
  function sounding(media) {
    return media.filter(element => !element.paused && !element.ended);
  }
  function observeBoundary(event) {
    reportMediaEvent(event);
    if (event.type === "timeupdate" || event.type === "loadstart") reportBuffered(event);
    const element = event.target;
    const media = playable(document.querySelectorAll("audio,video"));
    if (!media.includes(element)) {
      if (activePlayback && activePlayback.element === element) interruptPlayback("element_removed", event);
      return;
    }
    // Since 23-12-2026 the web player page holds two players: a video element that plays the
    // track and the audio element "montana-audio-element", which stays paused next to it
    // (measured with "Midnight Man" and "The Phantom Of The Opera (Live)"). A paused player
    // that is neither the running nor the starting one makes no sound; its events are left
    // out, because they would otherwise drop the start of the playing one. With a single
    // player nothing changes.
    const otherSounding = sounding(media).filter(other => other !== element);
    if (media.length > 1 && (element.paused || element.ended)
        && !(activePlayback && activePlayback.element === element)
        && !(pendingStart && pendingStart.element === element)) {
      return;
    }
    const track = currentTrack();
    const matches = observation => track && observation && observation.element === element
      && observation.track.id === track.id && observation.track.title === track.title;
    if (otherSounding.length > 0 || element.seeking || element.loop
        || element.playbackRate !== 1
        || !Number.isFinite(element.currentTime) || !Number.isFinite(element.duration)
        || element.currentTime < 0 || element.duration <= 0
        || ["seeking", "emptied", "error", "loadstart"].includes(event.type)) {
      const reason = otherSounding.length > 0 ? "multiple_media"
        : element.seeking || event.type === "seeking" ? "seeking"
        : element.loop ? "loop"
        : element.playbackRate !== 1 ? "playback_rate"
        : !Number.isFinite(element.currentTime) || !Number.isFinite(element.duration)
          || element.currentTime < 0 || element.duration <= 0 ? "invalid_times"
        : event.type;
      interruptPlayback(reason, event);
      return;
    }
    if (event.type === "waiting") {
      if (activePlayback) interruptPlayback(event.type, event);
      return;
    }
    // "stalled" only says that no new data came from the network for a while; WebKit sends it
    // while the buffered sound keeps playing. If the playback really stops, "waiting" follows
    // or the clock check below notices that the position stands still.
    if (event.type === "stalled") return;
    const now = performance.now();
    const sameMedia = activePlayback && activePlayback.element === element
      && activePlayback.source === element.currentSrc;
    if (activePlayback && sameMedia) {
      const elapsed = (now - activePlayback.lastWall) / 1000;
      const progress = element.currentTime - activePlayback.lastPosition;
      // WebKit on macOS reports "playing" before the sound starts: the first position update
      // lags the wall clock by about 0.17 s. A delay before the position first moves loses no
      // part of the track, so the clock is anchored where the position starts to advance.
      // The video element that plays the tracks since 23-12-2026 also starts slower than
      // the clock: in the first second after the position moved it lagged by up to 0.2 s
      // more (0.194 s after 0.23 s, then 0.275 s after 0.48 s) and then ran in step with
      // the clock. So during that second the clock is anchored again whenever the position
      // lags it; a position ahead of the clock is still a jump.
      if (!activePlayback.advanced && element.currentTime > activePlayback.startPosition) {
        activePlayback.advanced = true;
        activePlayback.settleEnd = element.currentTime + 1;
      }
      if (activePlayback.advanced && element.currentTime < activePlayback.settleEnd
          && element.currentTime - activePlayback.startPosition <= (now - activePlayback.startWall) / 1000) {
        activePlayback.startWall = now;
        activePlayback.startPosition = element.currentTime;
      }
      const totalElapsed = (now - activePlayback.startWall) / 1000;
      const totalProgress = element.currentTime - activePlayback.startPosition;
      const durationDecrease = activePlayback.duration - element.duration;
      // One correction of up to 0.1 s without "durationchange" is accepted in both
      // directions: WebView2 shortened tracks this way, WebKit on macOS lengthened one by
      // 0.067 s just before its end (21-12-2026). WebKit reports such a lengthening with
      // the last "timeupdate" of the track, which it sends already paused and with the
      // position at the new end (240.447 to 240.526 s), so paused is accepted there only.
      // There the track is over and nothing can be missing, so up to 0.2 s are accepted
      // (242.900 to 243.013 s on 25-12-2026); the clock check below still applies.
      const durationCorrection = Math.abs(durationDecrease);
      const lengthenedAtEnd = durationDecrease < 0 && element.paused
        && element.currentTime === element.duration;
      const correctionLimit = lengthenedAtEnd ? 0.2 : 0.1;
      const durationUpdate = matches(activePlayback)
        && (!element.paused || element.currentTime === element.duration)
        && element.currentTime <= element.duration
        && ((event.type === "durationchange" && durationDecrease >= 0)
          || (event.type === "timeupdate" && durationCorrection > 0.05
            && durationCorrection <= correctionLimit && !activePlayback.inferredDurationUpdate));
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
      if (durationUpdate) {
        activePlayback.duration = element.duration;
        activePlayback.inferredDurationUpdate = event.type === "timeupdate";
      }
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
          lastPosition: element.currentTime, lastWall: now, inferredDurationUpdate: false,
          advanced: false, settleEnd: 0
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
  document.addEventListener("progress", reportBuffered, true);
  let lastPlaybackState;
  function reportPlayback() {
    const all = document.querySelectorAll("audio,video");
    const media = playable(all);
    const playing = sounding(media);
    // The player that counts: the one that makes sound, otherwise the only one there is.
    const element = playing.length === 1 ? playing[0]
      : playing.length === 0 && media.length === 1 ? media[0] : undefined;
    let state;
    if (media.length === 0) state = "no_media";
    else if (playing.length > 1) state = "multiple_media";
    // Several players, none of them making sound.
    else if (!element) state = "paused";
    else {
      if (element.ended) state = "ended";
      else if (element.seeking) state = "seeking";
      else if (element.paused) state = "paused";
      else if (element.readyState === 0) state = "loading";
      else if (!Number.isFinite(element.duration) || element.duration <= 0) state = "duration_unavailable";
      else state = "playing";
    }
    if (state !== lastPlaybackState) {
      lastPlaybackState = state;
      window.ipc.postMessage(JSON.stringify({ type: "playback", state }));
    }
    // Diagnostics must never stop the state report.
    try { reportMediaElements(all); } catch (error) { /* only for the log */ }
  }
  // Only for the log: which elements make the state "multiple_media". The address is reduced
  // to scheme and host, so no stream address reaches the log.
  let lastMediaElements = "";
  function reportMediaElements(media) {
    if (media.length <= 1) {
      lastMediaElements = "";
      return;
    }
    const elements = Array.from(media).slice(0, 8).map(element => {
      let source = "-";
      try {
        const address = element.currentSrc || element.src;
        if (address) {
          const url = new URL(address);
          source = url.protocol === "blob:" ? "blob:" + new URL(url.pathname).origin : url.origin;
        }
      } catch (error) { source = "?"; }
      const holder = typeof element.closest === "function" ? element.closest("[data-testid]") : null;
      const time = value => Number.isFinite(value) ? value.toFixed(3) : String(value);
      return [
        String(element.tagName || "?").toLowerCase() + (element.id ? "#" + element.id : ""),
        "src " + source,
        element.paused ? "paused" : "playing",
        "ready " + element.readyState,
        "dur " + time(element.duration),
        element.muted ? "muted" : "unmuted",
        "vol " + time(element.volume),
        element.isConnected ? "in page" : "detached",
        "in " + (holder ? holder.getAttribute("data-testid") : "-")
      ].join(", ");
    });
    const text = JSON.stringify(elements);
    if (text === lastMediaElements) return;
    lastMediaElements = text;
    window.ipc.postMessage(JSON.stringify({ type: "media_elements", elements }));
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
      // Locked, the button does not open a playlist: that would be a change of sides in the
      // middle of the recording.
      const playlist = pageLocked ? null : findPlaylist(path);
      activePlaylist = playlist && playlist.anchor;
      activeRegion = playlist && playlist.region;
      if (!playlist) {
        button.style.display = "none";
        return;
      }
      showButton(playlist.region, "+ Playlist", say("Titel aus dieser Playlist auswählen", "Choose tracks from this playlist"));
      return;
    }
    activePlaylist = undefined;
    const track = collectTracks().find(track => track.id === trackId(anchor));
    if (!track) {
      active = undefined;
      activeRegion = undefined;
      button.style.display = "none";
      return;
    }
    active = track;
    activeRegion = region;
    showButton(region, say("+ Hinzufügen", "+ Add"), say("Titel zur Aufgabenliste hinzufügen", "Add track to the task list"));
  }, true);
  function showButton(region, text, label) {
    button.textContent = text;
    button.setAttribute("aria-label", label);
    const rect = region.getBoundingClientRect();
    button.style.left = `${Math.max(0, Math.min(rect.left, innerWidth - 120))}px`;
    const above = rect.top - BUTTON_HEIGHT + BUTTON_OVERLAP;
    // Without space above it, for example in the top line, it remains in the area.
    button.style.top = `${Math.max(0, above >= 0 ? above : rect.top)}px`;
    button.style.display = "block";
  }
  // A playlist tile: the link itself or a small area whose links all point to the same
  // playlist.
  function findPlaylist(path) {
    const direct = path.find(node => node instanceof HTMLAnchorElement && playlistId(node));
    if (direct) return { anchor: direct, region: direct };
    for (const node of path) {
      if (!(node instanceof Element) || node === button) continue;
      const rect = node.getBoundingClientRect();
      if (rect.width > 600 || rect.height > 400) continue;
      const links = Array.from(node.querySelectorAll("a[href*='/user-playlists/']"))
        .filter(link => playlistId(link));
      if (links.length && links.every(link => playlistId(link) === playlistId(links[0]))) {
        return { anchor: links[0], region: node };
      }
    }
    return null;
  }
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
    if (active) {
      window.ipc.postMessage(JSON.stringify({
        type: "add", track: active, duration: durationOf(activeRegion), playlist: playlistOf(active.id),
        details: detailsFor(active.id)
      }));
      sendTrackCover(active.id);
    } else if (activePlaylist) {
      // Opens the playlist via its own link so that the web player himself navigates; the
      // selection follows as soon as the tracks are loaded.
      const id = playlistId(activePlaylist);
      rememberName(id, cleanName(activePlaylist.innerText) || cleanName(activePlaylist.getAttribute("aria-label")));
      storePending({ id, until: Date.now() + PLAYLIST_WAIT_MS });
      activePlaylist.click();
    }
    button.style.display = "none";
  });
  // View that reads only the specifications of a track page. Measured on 11-12-2026: The
  // service provides two surfaces. Both describe the track as JSON-LD "MusicRecording" with
  // artist, album and date, the one there with entities ("&quot;") and only with the first
  // artist. Their sidehead names everyone, so he has priority.
  function plainText(value) {
    if (typeof value !== "string") return null;
    const text = value
      .replace(/&quot;/g, '"').replace(/&(?:#0?39|apos);/g, "'")
      .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&")
      .replace(/\s+/g, " ").trim();
    return text && text.length <= 200 ? text : null;
  }
  function recordingOf(id) {
    for (const script of document.querySelectorAll('script[type="application/ld+json"]')) {
      try {
        const data = JSON.parse(script.textContent);
        if (data["@type"] !== "MusicRecording" || new URL(data.url).pathname !== `/tracks/${id}`) continue;
        return {
          artist: plainText(data.byArtist && data.byArtist.name),
          album: plainText(data.inAlbum && data.inAlbum.name),
          year: yearIn((/^\d{4}/.exec(data.datePublished) || [])[0])
        };
      } catch (error) {
        // Other descriptions of the page do not belong to the track.
      }
    }
    return {};
  }
  // Several artists are individually in the header: “Bebe Rexha”, “&”, “Faithless”.
  function headerArtists() {
    const single = headerText("PageHeaderMetadata_Primary");
    if (single) return single;
    const elements = [];
    allElements(document, elements);
    const parts = elements
      .filter(element => testidOfElement(element) === "PageHeaderMetadata_Primary")
      .map(element => (element.textContent || "").trim());
    return parts.includes("&") ? plainText(parts.join(" ").replace(/ ,/g, ",")) : null;
  }
  // The other surface names the image without size in the page header.
  function recordingCover() {
    const cover = albumCover();
    if (cover) return cover;
    const header = document.querySelector("music-detail-header[image-src]");
    try {
      const url = new URL(header.getAttribute("image-src"));
      if (url.protocol !== "https:" || url.hostname !== COVER_HOST || url.search) return null;
      const image = /^(\/images\/I\/[^./]+)(?:\._[^/]*)?\.jpg$/.exec(url.pathname);
      return image ? `${url.origin}${image[1]}._UR256,256_.jpg` : null;
    } catch (error) {
      return null;
    }
  }
  async function sendTrackDetails(details, cover) {
    let bytes = null;
    try {
      if (cover) {
        bytes = await loadCover(cover.replace(COVER_SIZE, "._SL1000_.jpg"), ARTWORK_MAX_BYTES) || await loadCover(cover);
      }
    } catch (error) {
      // Without a picture, the other information remains usable.
    }
    if (bytes) window.ipc.postMessage(JSON.stringify({ type: "track_cover", track: details.id, bytes }));
    window.ipc.postMessage(JSON.stringify({ type: "track_details", details }));
  }
  function readTrackPage() {
    const page = TRACK_PATH.exec(location.pathname || "");
    if (!page) return;
    const id = page[1];
    let checks = 0;
    let done = false;
    setInterval(() => {
      if (done) return;
      checks += 1;
      // Head and song list come later than the JSON-LD; after 5 s it is enough.
      const late = checks > 10 || Boolean(document.querySelector("music-detail-header[image-src]"));
      const recording = recordingOf(id);
      const details = {
        id,
        artist: headerArtists() || (late ? recording.artist : null) || null,
        album: headerText("PageHeaderMetadata_Album") || recording.album || null,
        // The album may have a different year than the track; it takes precedence.
        year: tracklistYear() || (late ? recording.year || headerYear() : null) || null
      };
      const cover = recordingCover();
      const complete = details.artist && details.album && details.year && cover;
      if (!complete && checks < 40) return;
      done = true;
      sendTrackDetails(details, cover);
    }, 500);
  }
  function start() {
    if (window.__audioLibraryLookup === true) {
      readTrackPage();
      return;
    }
    document.body.appendChild(button);
    document.body.appendChild(analysisButton);
    document.body.appendChild(lockBanner);
    new MutationObserver(scheduleDetect).observe(document.body, { childList: true, subtree: true });
    window.ipc.postMessage(JSON.stringify({ type: "recognition_ready" }));
    reportNowPlaying();
    reportCurrentTrack();
    reportPlayback();
    setInterval(reportNowPlaying, 1000);
    setInterval(reportCurrentTrack, 1000);
    setInterval(reportPlayback, 1000);
    restorePending();
    setInterval(checkPendingPlaylist, 500);
    // Automatic recordings presuppose recognition; here it is always on.
    if (browseOnly) window.__audioLibrarySetRecognition(true);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
})();
