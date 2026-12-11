(() => {
  if (location.protocol !== "https:" || location.hostname !== "music.amazon.de" || window !== window.top) return;

  // Ansicht zum Stöbern während einer Aufnahme: Sie teilt Anmeldung und
  // Browserprozess mit dem aufnehmenden Webplayer und darf deshalb nichts
  // abspielen. Die App setzt die Kennung vor diesem Skript.
  const browseOnly = window.__audioLibraryBrowseOnly === true;
  if (browseOnly) blockPlayback();
  // Knöpfe, die eine Wiedergabe auslösen. Gemessen am 11-12-2026 ohne
  // Anmeldung: „Spielen“, „<Name> spielen“, „Im Shufflemodus
  // wiedergeben“ und „Vorschau“ mit `Toolbar_Play_Button`. Ein Klick darauf lädt den Titel schon vor `play()`.
  // „Playlist“ und „Player“ in einer Kennung gehören nicht dazu.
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
        return Promise.reject(new DOMException("Abspielen ist in dieser Ansicht gesperrt", "NotAllowedError"));
      };
    }
    // Für Elemente, die ohne `play()` starten, etwa über `autoplay`.
    for (const type of ["play", "playing"]) {
      window.addEventListener(type, event => {
        if (event.target && typeof event.target.pause === "function") event.target.pause();
      }, true);
    }
  }

  // Leichtes Glanzlicht, drei Farbflecken und ein heller Grund.
  const ANALYSIS_LAYERS = [
    "radial-gradient(circle at 32% 24%, rgba(255,255,255,.35), rgba(255,255,255,0) 32%)",
    "radial-gradient(circle, rgba(255,105,200,.95), rgba(255,105,200,0) 60%)",
    "radial-gradient(circle, rgba(60,170,250,.95), rgba(60,170,250,0) 60%)",
    "radial-gradient(circle, rgba(255,214,150,.95), rgba(255,214,150,0) 58%)",
    "linear-gradient(140deg, #f08ad8, #8ec5f5)"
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

  // Ein Zyklus dauert 7,2 s: Ring läuft aus (0–0,7 s), Ruhe, Anschwellen auf
  // 120 % (5,3–6,0 s), Halten bis 6,6 s, Zurückgehen bis 7,1 s.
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

  // Der Knopf steht über dem Titel und überlappt ihn nur mit
  // BUTTON_OVERLAP Pixeln, damit der Name lesbar bleibt. Die Überlappung
  // muss bleiben: Verlässt der Zeiger den Bereich auf etwas anderes als den
  // Knopf, verschwindet dieser.
  const BUTTON_HEIGHT = 30;
  const BUTTON_OVERLAP = 4;
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "+ Hinzufügen";
  button.setAttribute("aria-label", "Titel zur Aufgabenliste hinzufügen");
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
  analysisButton.setAttribute("aria-label", "Seite analysieren und Titel auswählen");
  analysisButton.title = "Seite analysieren und Titel auswählen";
  Object.assign(analysisButton.style, {
    position: "fixed", zIndex: "2147483646", right: "34px", bottom: "108px",
    width: "64px", height: "64px", borderRadius: "50%", cursor: "pointer", padding: "0"
  });
  styleAnalysisButton(analysisButton);
  // Sichtbar nur bei eingeschalteter Erkennung (`__audioLibrarySetRecognition`).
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

  // Eigene Playlists haben Adressen der Form /user-playlists/<ID>. Andere
  // Playlist-Adressen sind nicht belegt und werden deshalb nicht erkannt.
  const PLAYLIST_PATH = /^\/user-playlists\/([a-z0-9-]+)\/?$/i;
  function playlistId(anchor) {
    const url = new URL(anchor.href, location.href);
    const match = url.origin === location.origin && url.pathname.match(/^\/user-playlists\/([a-z0-9-]+)\/?$/i);
    return match ? match[1] : null;
  }
  // Nach dem Klick auf eine Playlist: Seitenanalyse, sobald deren Titel
  // geladen sind und sich zwei Prüfungen lang nicht mehr ändern. Die Angabe
  // überlebt ein Neuladen der Seite über sessionStorage.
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
      // Ohne sessionStorage gilt die Angabe nur bis zum nächsten Neuladen.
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
      // Zeigt nach Ablauf, was bis dahin geladen ist; wer inzwischen eine
      // andere Seite geöffnet hat, bekommt kein Auswahlfenster.
      storePending(undefined);
      if (onPlaylist) window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
      return;
    }
    if (!onPlaylist) return;
    // Gezählt werden nur Playlist-Zeilen: Beim Laden steht zuerst allein
    // der Titel des Mini-Players auf der Seite, die Zeilen folgen danach.
    const count = playlistRowTracks().length;
    if (count > 0 && count === pendingCount) {
      storePending(undefined);
      window.ipc.postMessage(JSON.stringify({ type: "open_analysis" }));
    } else {
      pendingCount = count;
    }
  }

  // Name einer Playlist für den Unterordner. Wo die Seite ihn zeigt, ist
  // nicht gemessen: Genommen wird die einzige sichtbare Überschrift erster
  // Ordnung, sonst der Text der Kachel, über die die Playlist geöffnet wurde.
  // Die Quelle geht mit, damit das Protokoll sie zeigt.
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
      // Ohne sessionStorage bleibt nur die Überschrift der Seite.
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
    if (shown.length === 1) return { name: shown[0], source: "Überschrift" };
    const remembered = cleanName(rememberedNames()[id]);
    return remembered ? { name: remembered, source: "Kachel" } : null;
  }
  // Die geöffnete Playlist mit den Titel-IDs ihrer Zeilen, sonst null.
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
  // Playlist eines Titels, wenn er eine Zeile der geöffneten Playlist ist.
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
  // Zeilen einer Playlist verlinken auf das Album, nicht auf den Titel. Den
  // Titel tragen sie am Knopf für das Zeilenmenü: `id` ist die Titel-ID,
  // `aria-label` lautet „Weitere Optionen für <Titel>“.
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
  // Die Zeile ist der nächste Vorfahre des Menüknopfs mit genau einem
  // Album-Link. Gemessen enthält sie genau einen Künstler-Link, ein
  // Coverbild und die Dauer als eigenes Textstück (MM:SS).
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
  // Songlisten eines Albums, gemessen am 07-12-2026 auf der Album-Seite
  // (Zeile „ListItem,album-descriptive-row-item“) und auf einer Titelseite
  // (Zeile „ListItem,track-detail-album-tracklist-track-<n>“). Direkt zur
  // Zeile gehören Nummer, Titel und Dauer; Kennzeichen wie „HD“ liegen in einer
  // eigenen „Box“. Die Titel-ID steht nur am Menüknopf
  // „AlbumTrackEdge_ContextMenu“; er liegt nicht in der Zeile. Übernommen wird
  // ein Titel nur, wenn der erste Vorfahr des Knopfs, der eine Zeile enthält,
  // genau eine Zeile und genau einen Knopf umfasst und die Zeile einen
  // Titeltext hat.
  //
  // Lage gemessen am 07-12-2026 auf der Album-Seite: Sechs Ebenen über dem
  // Knopf liegt ein Element mit genau einer Zeile und genau einem Knopf; die
  // Zeile steht dort direkt, der Knopf unter einem „ListItemStack“.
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
  // Album-Seite: Datum im Seitenkopf („04. MAI 2012“).
  function headerYear() {
    const element = document.querySelector(RELEASE_DATE);
    return element ? yearIn(element.textContent) : null;
  }
  // Titelseite: Der Seitenkopf nennt das Datum des Titels; die Songliste
  // gehört zu einem Album mit eigenem Datum („31. Oktober 1986“) in ihrem
  // Infokasten, neben einer Zeile mit ℗/©.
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
  // Erster Vorfahr des Knopfs, der eine Zeile enthält; nur gültig mit genau
  // einer Zeile und genau einem Knopf darin.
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
  // Seitenkopf einer Album-Seite, gemessen am 07-12-2026: Albumname in
  // „PageHeaderMetadata_Headline“, Künstler in „PageHeaderMetadata_Primary“.
  // Eine Angabe gilt nur, wenn ihre Kennung genau einmal vorkommt.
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
  // Albumcover: Das Hintergrundbild der Album-Seite
  // („DetailPage_BackgroundImage“, z. B. „…._UR1280,688_.jpg“) trägt laut
  // Messung vom 07-12-2026 dieselbe Bild-ID wie das Miniplayer-Bild
  // („…._UR64,64_.jpg“), wenn ein Titel des Albums läuft. Angefragt wird
  // dieselbe ID mit der ebenfalls gemessenen Größenangabe „_UR256,256_“.
  // Die Medien-Metadaten tragen „_SS512_“ (gemessen am 11-12-2026); auch
  // diese Bild-ID gibt es in der Größe „_UR256,256_“.
  const COVER_SIZE = /\._(?:UR\d+,\d+|S[SL]\d+)_\.jpg$/;
  // Die Kennung sitzt laut Messung nicht am Bild, sondern an einem Element
  // darüber („über: DetailPage_BackgroundImage < ImageDimensionWrapper …“).
  // Gesucht wird deshalb das Bild, dessen nächste Kennung darüber diese ist.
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
  // Titelseite, gemessen am 07-12-2026 („/tracks/<id>“, „Ecuador“ von
  // Sash!): Titel in „PageHeaderMetadata_Headline“, sein Album in
  // „PageHeaderMetadata_Album“, Künstler in „PageHeaderMetadata_Primary“.
  // Darunter steht die Songliste des Albums
  // („ListItem,track-detail-album-tracklist-track-<n>“), deren erste Zeile
  // der Titel aus der Überschrift war. Das Hintergrundbild zeigte das Cover
  // dieses Albums. Die Angaben gelten für die Liste nur, wenn der Titel der
  // Überschrift genau eine ihrer Zeilen ist; das belegt, dass die Liste zu
  // diesem Album gehört.
  const TRACK_PATH = /^\/tracks\/([a-z0-9]+)\/?$/i;
  function trackPageAlbum(listTitles) {
    if (!TRACK_PATH.test(location.pathname || "")) return null;
    const headline = headerText("PageHeaderMetadata_Headline");
    const name = headerText("PageHeaderMetadata_Album");
    if (!headline || !name || listTitles.filter(title => title === headline).length !== 1) return null;
    return { name, artist: headerText("PageHeaderMetadata_Primary"), cover: albumCover() };
  }
  // Das geöffnete Album wie eine Playlist: ID aus der Adresse, Name aus dem
  // Seitenkopf, Titel aus den Zeilen der Songliste. Ohne Namen null. Auf
  // einer Titelseite ist die ID die des Titels in der Adresse.
  function currentAlbum() {
    const path = location.pathname || "";
    const match = path.match(ALBUM_PATH);
    if (match) {
      const header = albumHeader();
      if (!header || !header.name) return null;
      const tracks = edgeRows().filter(row => row.album).map(row => row.track.id);
      return tracks.length ? { id: match[1], name: header.name, source: "Albumkopf", tracks } : null;
    }
    const track = path.match(TRACK_PATH);
    if (!track) return null;
    const rows = edgeRows().filter(row => row.tracklist);
    if (!rows.length) return null;
    return { id: track[1], name: rows[0].details.album, source: "Titelseite", tracks: rows.map(row => row.track.id) };
  }
  // `skipped` sammelt auf Wunsch, welcher Knopf warum keinen Titel ergibt.
  function edgeRows(skipped) {
    const elements = [];
    allElements(document, elements);
    const allMenus = elements.filter(element => testidOfElement(element).includes(EDGE_MENU));
    const menus = allMenus.filter(element => /^[A-Z0-9]{10}$/.test(element.id || ""));
    if (skipped) {
      allMenus.filter(element => !menus.includes(element))
        .forEach(element => skipped.push(`${(element.id || "-").slice(0, 20)} | ID nicht in Titel-ID-Form`));
    }
    if (!menus.length) return [];
    const years = { album: headerYear(), tracklist: tracklistYear() };
    const album = albumHeader();
    const result = [];
    menus.forEach(menu => {
      const entry = entryOf(menu);
      if (!entry) {
        if (skipped) skipped.push(`${menu.id} | keine eindeutige Zeile zum Knopf`);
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
      // Nach Nummer und Dauer ist der erste Text der Titel. Ein zweiter ist
      // der Künstler der Zeile, gemessen am 07-12-2026 etwa „Faithless [feat.
      // Dido]“ auf einer Album-Seite und „Bebe Rexha & David Guetta“ in der
      // Albumliste einer Titelseite. Bei der Aufnahme gilt ohnehin der Titel,
      // den der Webplayer zur ID meldet.
      const texts = own.filter(text => !/^\d+$/.test(text) && !DURATION_TEXT.test(text));
      if (!texts.length || texts[0].length > 1024) {
        if (skipped) skipped.push(`${menu.id} | kein Titeltext | ${own.join(" / ").slice(0, 200)}`);
        return;
      }
      if (texts.length > 2 && skipped) {
        skipped.push(`${menu.id} | nur der erste Text als Titel, ohne Künstler | ${own.join(" / ").slice(0, 200)}`);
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
  // Künstler, Album und Jahr aus der Zeile des Titels, wie bei der
  // Seitenanalyse; ohne Zeile oder ohne jede Angabe `null`.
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
      // Auf einer Playlist zählt nur die Liste. Gehört der laufende Titel
      // dazu, kommt er über seine Zeile.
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
  // Während einer automatischen Aufnahme sperrt die App die Bedienung der
  // Seite: Echte Klicks und Tasten erreichen den Webplayer nicht, damit kein
  // anderer Titel startet. Blättern bleibt möglich, ebenso die eigenen Knöpfe
  // zum Hinzufügen. Ausgelöste Klicks der App selbst (isTrusted false), etwa
  // der Wiedergabestart, laufen weiter durch.
  let pageLocked = false;
  const lockBanner = document.createElement("div");
  lockBanner.textContent = "Aufnahme läuft – der Webplayer ist gesperrt. Hinzufügen bleibt möglich.";
  const BANNER_AT_TOP = { top: "0", left: "50%", borderRadius: "0 0 8px 8px" };
  Object.assign(lockBanner.style, BANNER_AT_TOP, {
    position: "fixed", zIndex: "2147483647", transform: "translateX(-50%)",
    display: "none", padding: "6px 14px",
    background: "rgba(196,43,28,.92)", color: "white", font: "bold 13px sans-serif",
    pointerEvents: "none"
  });
  // Abstand des Hinweises zum angeklickten Element und zum Fensterrand.
  const BANNER_GAP = 8;
  // Setzt den Hinweis nach einem abgefangenen Klick unter das angeklickte
  // Bedienelement; passt er dort nicht ins Fenster, darüber. Ohne Element
  // dient die Klickposition.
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
  // In der Ansicht zum Stöbern sind nur Abspielknöpfe und Doppelklicks auf
  // Titelzeilen gesperrt.
  let bannerTimer;
  function blockPlayClicks(event) {
    if (ownControl(event)) return;
    if (event.type !== "dblclick" && !isPlayControl(event.composedPath())) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    lockBanner.textContent = "Abspielen ist in dieser Ansicht nicht möglich. Hinzufügen geht.";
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
  // Nach dem Ende einer automatischen Aufnahme soll der Webplayer nicht von
  // selbst weiterspielen. Wird die Sperre aufgehoben, hält die Seite jede neu
  // startende Wiedergabe an, bis der Benutzer selbst klickt oder eine Taste
  // drückt; danach spielt er wie gewohnt.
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
  window.__audioLibrarySetLocked = locked => {
    const wasLocked = pageLocked;
    pageLocked = locked === true;
    if (pageLocked) holdPlayback = false;
    else if (wasLocked) holdPlayback = true;
    if (pageLocked && !wasLocked) Object.assign(lockBanner.style, BANNER_AT_TOP);
    lockBanner.style.display = pageLocked ? "block" : "none";
  };
  // Coverbilder werden nach dem Ergebnis einzeln gelesen und gemeldet; ein
  // fehlendes Bild lässt die Zeile ohne Cover.
  const COVER_MAX_BYTES = 64 * 1024;
  // Das Bild des laufenden Titels kommt in die Audiodatei und wird dafür in
  // höchstens 1000 Pixeln angefragt. Gemessen am 11-12-2026: „_SL1000_“ lässt
  // kleinere Originale (500×500), wie sie sind; „_SS1000_“ füllt sie mit einem
  // weißen Rand auf.
  const ARTWORK_MAX_BYTES = 1024 * 1024;
  // Lädt ein Coverbild; nur JPEG bis `limit`, sonst `null`.
  async function loadCover(url, limit = COVER_MAX_BYTES) {
    const response = await fetch(url, { mode: "cors", credentials: "omit" });
    const blob = await response.blob();
    if (!response.ok || blob.type !== "image/jpeg" || blob.size > limit) return null;
    return Array.from(new Uint8Array(await blob.arrayBuffer()));
  }
  // Cover eines Titels, der über „+ Hinzufügen“ kam, aus seiner Zeile.
  async function sendTrackCover(id) {
    if (typeof fetch !== "function") return;
    const row = listRows().find(entry => entry.track.id === id);
    if (!row || !row.cover) return;
    try {
      const bytes = await loadCover(row.cover);
      if (bytes) window.ipc.postMessage(JSON.stringify({ type: "track_cover", track: id, bytes }));
    } catch (error) {
      // Ohne Bild bleibt die Datei ohne Cover.
    }
  }
  async function sendCovers(id, rows) {
    if (typeof fetch !== "function") return;
    // Alle Zeilen eines Albums teilen ein Bild; jede Adresse wird nur einmal
    // geladen.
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
        // Ohne Bild bleibt der Platz in der Liste leer.
      }
    }
  }
  // Findet die Analyse höchstens einen Titel, liegt die Liste der Seite in
  // einer Form vor, die noch nicht gemessen ist. Für das Protokoll wird dann
  // der Aufbau gezählt: Elemente, deren `id` die Form einer Titel-ID hat,
  // gruppiert nach Tag, `data-testid` und Anfang des `aria-label`.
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
    // Textstücke mit einer Jahreszahl, mit der nächsten `data-testid`
    // darüber: Daraus soll sich ablesen lassen, ob und wo die Seite ein
    // Erscheinungsjahr zeigt.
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
    // Inhalt der ersten drei Listenzeilen (`data-testid` beginnt mit
    // „ListItem,“): Textstücke mit der nächsten `data-testid`, Kennungen in
    // Titel-ID-Form und Links. Daran soll sich ablesen lassen, wo eine Zeile
    // ihren Titel trägt.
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
    // Vorfahren der ersten zwei Album-Menüknöpfe bis zur zehnten Stufe, über
    // Shadow-Roots hinweg: zeigt, wo der Knopf zur Zeile steht.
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
            path.push(`${String(node.tagName || "").toLowerCase()}:${node.getAttribute("data-testid") || "-"}${parent && parent.host && !parent.parentNode ? " (Shadow-Host)" : ""}`);
          }
        }
        const stack = stackOf(menu);
        const inside = [];
        if (stack) allElements(stack, inside);
        const rows = inside.filter(element => /^ListItem,/.test(testidOfElement(element))).map(testidOfElement);
        return `${path.join(" < ")} | Zeilen im ListItemStack: ${stack ? rows.join(", ") || "keine" : "kein Stapel"}`;
      });
    // Umgebung des ersten Album-Menüknopfs: vom Knopf aufwärts bis zum ersten
    // Vorfahren, der auch eine Zeile „ListItem,…“ enthält. Gemeldet werden
    // dessen Ebene, die Zahl der Zeilen und Knöpfe darunter, ihre Reihenfolge
    // im Dokument (Z<n> = Zeile n, M = Knopf, die ersten 16) und die Wege vom
    // Vorfahren hinab zur ersten Zeile und zum ersten Knopf.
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
      return node === ancestor ? steps.join(" > ") : "nicht erreichbar";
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
    // Seitenkopf: sichtbare Überschriften, kurze Textstücke unter Kennungen
    // des Kopfs und Bilder vom Cover-Server, jeweils mit der nächsten
    // `data-testid`. Daran soll sich ablesen lassen, wo eine Album-Seite
    // ihren Namen, den Künstler und das Cover zeigt.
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
          // Ungültige Adresse: nur der Platzhalter.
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
            ` | alt=${alt || "-"} | über: ${chain.join(" < ") || "-"}`);
        }
        return;
      }
      if (!element.children || element.children.length) return;
      const text = (element.textContent || "").replace(/\s+/g, " ").trim();
      if (!text || text.length > 120) return;
      const heading = /^h[1-3]$/.test(tag) || (element.closest && element.closest("h1, h2, h3"));
      if (heading || /PageHeader|ItemMetadata/.test(testid)) header.push(`${tag} | ${text} | ${testid}`);
    });
    // Knöpfe der Album-Songliste, die keinen Titel ergeben, mit Grund; dazu
    // Titel-IDs, die mit verschiedenen Titeln vorkommen und deshalb wegfallen.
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
      if (titles.size > 1) skipped.push(`${id} | verschiedene Titel: ${Array.from(titles).join(" / ").slice(0, 200)}`);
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
    // Auf Album- und Titelseiten wird der Aufbau immer mitgeschickt, bis der
    // Seitenkopf gemessen ist.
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
  // Bild aus den Medien-Metadaten: nur vom Cover-Server über https; trägt die
  // Adresse eine Größenangabe, werden höchstens 1000 Pixel angefragt.
  function artworkOf(metadata) {
    const list = metadata && Array.isArray(metadata.artwork) ? metadata.artwork.slice(0, 8) : [];
    for (const entry of list) {
      try {
        const url = new URL(entry && entry.src, location.href);
        if (url.protocol !== "https:" || url.hostname !== COVER_HOST || url.search) continue;
        url.pathname = url.pathname.replace(COVER_SIZE, "._SL1000_.jpg");
        return url.href;
      } catch (error) {
        // Unbrauchbare Adresse überspringen.
      }
    }
    return null;
  }
  // Titel, Künstler, Album und Bild, wie der Webplayer sie für die
  // Medientasten von Windows einträgt. Gemeldet wird jede Änderung; ein
  // neues Bild wird geladen und zum Titeltext geschickt.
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
      const durationDecrease = activePlayback.duration - element.duration;
      const durationUpdate = matches(activePlayback) && !element.paused
        && element.currentTime <= element.duration && durationDecrease >= 0
        && (event.type === "durationchange"
          || (event.type === "timeupdate" && durationDecrease > 0.05
            && durationDecrease <= 0.1 && !activePlayback.inferredDurationUpdate));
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
          lastPosition: element.currentTime, lastWall: now, inferredDurationUpdate: false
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
      else if (element.paused) state = "paused";
      else if (element.readyState === 0) state = "loading";
      else if (!Number.isFinite(element.duration) || element.duration <= 0) state = "duration_unavailable";
      else state = "playing";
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
      // Gesperrt öffnet der Knopf keine Playlist: Das wäre ein Seitenwechsel
      // mitten in der Aufnahme.
      const playlist = pageLocked ? null : findPlaylist(path);
      activePlaylist = playlist && playlist.anchor;
      activeRegion = playlist && playlist.region;
      if (!playlist) {
        button.style.display = "none";
        return;
      }
      showButton(playlist.region, "+ Playlist", "Titel aus dieser Playlist auswählen");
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
    showButton(region, "+ Hinzufügen", "Titel zur Aufgabenliste hinzufügen");
  }, true);
  function showButton(region, text, label) {
    button.textContent = text;
    button.setAttribute("aria-label", label);
    const rect = region.getBoundingClientRect();
    button.style.left = `${Math.max(0, Math.min(rect.left, innerWidth - 120))}px`;
    const above = rect.top - BUTTON_HEIGHT + BUTTON_OVERLAP;
    // Ohne Platz darüber, etwa in der obersten Zeile, bleibt er am Bereich.
    button.style.top = `${Math.max(0, above >= 0 ? above : rect.top)}px`;
    button.style.display = "block";
  }
  // Eine Playlist-Kachel: der Link selbst oder ein kleiner Bereich, dessen
  // Links alle auf dieselbe Playlist zeigen.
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
      // Öffnet die Playlist über ihren eigenen Link, damit der Webplayer
      // selbst navigiert; die Auswahl folgt, sobald die Titel geladen sind.
      const id = playlistId(activePlaylist);
      rememberName(id, cleanName(activePlaylist.innerText) || cleanName(activePlaylist.getAttribute("aria-label")));
      storePending({ id, until: Date.now() + PLAYLIST_WAIT_MS });
      activePlaylist.click();
    }
    button.style.display = "none";
  });
  // Ansicht, die nur die Angaben einer Titelseite liest. Gemessen am
  // 11-12-2026: Der Dienst liefert zwei Oberflächen. Beide beschreiben den
  // Titel als JSON-LD „MusicRecording“ mit Künstler, Album und Datum, die eine
  // dort mit Entitäten („&quot;“) und nur mit dem ersten Künstler. Deren
  // Seitenkopf nennt alle, deshalb hat er Vorrang.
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
        // Andere Beschreibungen der Seite gehören nicht zum Titel.
      }
    }
    return {};
  }
  // Mehrere Künstler stehen einzeln im Kopf: „Bebe Rexha“, „&“, „Faithless“.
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
  // Die andere Oberfläche nennt das Bild ohne Größenangabe im Seitenkopf.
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
      // Ohne Bild bleiben die übrigen Angaben brauchbar.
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
      // Kopf und Songliste kommen später als das JSON-LD; nach 5 s reicht es.
      const late = checks > 10 || Boolean(document.querySelector("music-detail-header[image-src]"));
      const recording = recordingOf(id);
      const details = {
        id,
        artist: headerArtists() || (late ? recording.artist : null) || null,
        album: headerText("PageHeaderMetadata_Album") || recording.album || null,
        // Das Album kann ein anderes Jahr haben als der Titel; es hat Vorrang.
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
    // Automatische Aufnahmen setzen die Erkennung voraus; hier ist sie immer an.
    if (browseOnly) window.__audioLibrarySetRecognition(true);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
})();
