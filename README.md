# openAudioLibrary

Windows desktop app (Rust, egui) with an embedded Amazon Music web player,
a task list for queued tracks, and manually started recording of web player
audio as WAV or FLAC.

## Features

- **Music:** The official Amazon Music web player runs in a WebView2 view with
  home, back, forward, and reload controls. Sign-in takes place in the player.
  Playback and recording use the same persistent, exclusively opened profile.
- **Track recognition:** The app detects track links on the current page by
  default; recognition can be disabled. Tracks can be queued individually or
  selected together using page analysis. The selection list shows artist,
  album, duration, and a small cover image for each track when the page
  provides them.
- **Tasks:** Queued tracks appear in the tasks view, along with the observed
  playback state of the web player. The user can start sequential recording
  from this view with "Liste abarbeiten", or start it by adding a track in the web player when the
  web player is ready and playback is paused. If the web player is still
  playing when a run is started, the app pauses it itself and starts as soon
  as the player reports paused, or gives up with a message after 5 s
  (measured: 0.92 s from the pause command to "Paused"). The queue is recorded one
  track after another at normal speed; tracks added during a run are
  recorded after the current one. Between tracks, the app waits for five
  consecutive seconds without playback before starting the next capture.
  Each queued track shows its length after the title, for example
  "Club Bizarre (5:00)", once it is known from the page analysis or from
  playback; the lengths are kept in `task-durations.json`. "+ Hinzufügen"
  also takes the length the player just reported for that track, or
  the length shown in the track's row; if the reported length is more than
  2 s shorter than the shown one, the shown one is used.
  If the web player reports a length more than 2 s shorter than the known
  one when playback starts, the automatic recording is aborted with the
  hint that the web player may not be signed in (measured: a web player
  that was not signed in reported 30 s and stopped there); the shorter
  length is not stored.
  After a completely recorded track, the silence before the first signal
  is removed (first sample outside ±1; the silent lead-in was measured to
  contain only values between −1 and +1). Manual recordings and aborted
  runs are not trimmed. Each web player recording gets a text report in
  `%LOCALAPPDATA%\AudioLibrary\Aufnahmeprotokolle` with track, reported
  start and end, received frames, the media clock origin, capture gaps,
  the first signal and the trimmed frames.
  Without a default audio output device (for example in a virtual machine
  without audio), the app cannot mute the output and does not record: the
  tasks and recording pages show "Kein Audio-Ausgabegerät vorhanden –
  Aufnahme nicht möglich.", and all recording buttons are disabled. The app
  checks again every 3 s while nothing is recorded and enables recording as
  soon as a device appears. The checkbox "Diagnose: ohne Ausgabegerät
  aufnehmen" below the hint allows recording anyway, without muting, until
  the app is closed. Whether Windows delivers the web player's sound without
  an output device is not measured; a capture with only silence is reported
  in the log. If a device appears during such a run, the automatic recording
  stops, because playback would be audible.
  The checkbox "PC und Bildschirm wach halten" next to "Danach:" keeps the
  PC and the display on while a recording or an automatic run is active
  (`SetThreadExecutionState` with `ES_SYSTEM_REQUIRED` and
  `ES_DISPLAY_REQUIRED`); the choice is stored in `keep-awake.txt` and is
  off by default. The display is included because a measured run on
  07-12-2026 stopped when Windows turned the display off after its idle
  timeout: the monitor's audio output disappeared and playback stalled.
  When an automatic recording stops before the track ends, the task row
  shows the reason on its right side and retains the latest diagnosis
  across restarts.
  The task list is a plain table: title on the left, length in its own
  column, status on the right. The row of the track being recorded has
  the same background as the others, a thin green outline and a small red
  dot before the title; it does not fill with progress. A card above the
  table always shows a level display. While a recording runs, the card has
  a pulsing red "AUFNAHME" lamp, the title, its album or playlist, position
  and length, and the percentage (in red with "· Lücke" after a gap).
  Otherwise it is labelled "ZULETZT AUFGENOMMEN" and keeps showing the last
  recorded track with its length and result: "gespeichert", "gespeichert ·
  Lücke", "abgebrochen", or "Fehler" with the reason on hover. The card also
  stays when the task list is empty. After a restart the app reads the most
  recent saved file that still exists (history or task output) in the
  background and shows that; aborted recordings leave no file and are not
  shown again then. The card shows the album cover of that track on the
  left, or a note symbol while no cover is known; during a recording it
  appears once the web player reports it. Next to it is the
  waveform of the track as far as it has been recorded (top: left channel,
  bottom: right channel; outer tone: highest peak per pixel column, inner
  tone: RMS over all blocks of the column), with a time
  grid, during a recording a white line at the playback position reported by
  the web player, and a red line at every fault: each gap in the music as
  soon as it is filled with silence, abrupt silence found when the file is
  checked, and the position where a recording broke off. The hover text
  lists the places. If the gaps are filled from the first file, the lines
  disappear. "Diagnose anzeigen" lists the gaps of every recording of this
  session: time and frame in the file, length, how the gap was found, and
  whether it was fixed (filled from the first recording, or repeated without
  a gap) or not, with the reason. Below, it says in plain words what the web
  player reports: its state, the track, its length, and whether its start
  and end were recognized; exact values are in the hover text. On the right is a stereo peak meter in dBFS
  (IEC 60268-18 scale between the two bars with marks at −48, −24, −12, −6
  and 0; the color runs smoothly from green through amber at −6 to red at 0;
  a thin line marks the held peak; release
  20 dB/s, peak hold 1.5 s, readout of the held peak); after the recording
  it shows the highest peak of the track. The levels come
  from the blocks of 50 ms actually written to the WAV, including the
  silence written for gaps. Until the track start is received, the
  waveform stays empty and the meter already shows the level. The recording row
  shows the current playback time and the track length after the title,
  for example "God Is a DJ (2:00 von 7:55)". As soon as the running
  capture fills a gap that lies between the received start and end of the
  track, the row shows "Aufnahme N % · Lücke" in orange; the hover text
  gives the number of gaps, their total length and roughly where the last
  one is in the track. Gaps in the lead-in before the received start are
  only logged at debug level. Rows then show
  "Lücke – prüfen" (output exists, but the capture has a gap in the music
  that was filled with silence; the hover text names the number of gaps,
  their total length and where the last one ends in the track, the note is
  kept in `task-output-notes.json`, and a line above the list explains why
  such tracks stay; an automatic run records such a track once more right
  away under a new file name and keeps the first file. If the repeat has a
  gap too, the app fills it from the first file before saving, but only
  where both recordings match on both sides of the gap with the same
  offset; otherwise the row stays at "Lücke – prüfen" with the reason and
  the path of the first file in the note). Before saving, the app also
  checks the content for abrupt silence that Windows did not report as a
  gap: at least 24 frames (0.5 ms) within ±1 next to loud music. On 100
  recordings (7.37 hours) this rule matched exactly the three known gaps.
  Such a place is treated like a gap. If the repeat has the same silence at
  the same place, it belongs to the track and is accepted. Other states are
  "Aufgenommen" (output exists but was not moved to the
  history for another reason, given in the log), "Fehler" with the reason on hover, the abort reason such as
  "Vom Benutzer abgebrochen", "Pausiert", or "Vorgemerkt". A track recorded
  without capture problems leaves the task list and appears in the history.
  The row buttons ("Aufnehmen", "Vorgemerkt"/"Pausiert", "Zurücksetzen",
  "Entfernen") and "Gruppe aufnehmen" show symbols from the Windows icon
  font (Segoe Fluent Icons or Segoe MDL2 Assets) with name and explanation
  as tooltip; without that font they show their names. They are tinted:
  record calm blue, reset grey, remove a subdued red. The pause button
  shows the state of the track, not the action: a green play symbol for a
  queued or running track that will be recorded (a click pauses it), an
  orange pause symbol for a paused track that is skipped (a click resumes
  it); the tooltip says what a click does.
  "Auswahl pausieren (n)" and "Auswahl fortsetzen (n)" next to "Alle
  auswählen" pause or resume all checked tracks at once; n counts the tracks
  that will change. The running track and tracks already recorded cannot be
  paused.
  "Zurücksetzen" returns a single task to "Vorgemerkt" without deleting its
  files and without starting a recording. It also works while an automatic
  run is recording, for every track except the one being recorded; a track
  reset during "Liste abarbeiten" is open again and is taken up like any
  other pending track.
  Tasks can be removed individually, by checkbox selection, or all at once;
  during an automatic run every task except the running one. If a task already has
  output files, a dialog asks whether to remove only the task or the audio
  files as well. The audio option is disabled when the files no longer exist.
  The remove button of the running track cancels it after a confirmation
  ("Aufnahme abbrechen"): the partial recording is deleted, the task is
  removed, and the run continues with the next open track. While the
  recording is already being saved, the button is disabled.
  In the row of the running track the reset button becomes "Von vorne
  aufnehmen": the partial recording is deleted without a confirmation and
  the same track is recorded again from the beginning, before any other open
  track. This also works for a paused track that
  was started directly. During the repeat after a gap the first file is kept. It is
  disabled while the recording is being saved.
- **One recording player:** The app uses one web player for browsing,
  adding, and recording; the service does not allow several simultaneous
  streams. After an abort the error is shown and the automatic run
  continues with the next open track; the aborted task is not retried in
  the same run. When no open track is left, the run ends as usual,
  including the chosen action after the run. Recording errors appear in
  the top bar of the music view and of the task list, and both pages stay
  open; on other pages the app switches to the settings as before. While a dialog covers the music view, the web player is
  parked outside the window's client area at full size instead of being
  hidden, so its page keeps playing after navigation.
- **Add feedback:** After adding tracks, the top bar shows a short notice
  for five seconds: green when added, orange when already queued, red with
  the reason when the task list could not be loaded or saved.
- **Navigation lock:** While recording, the Start, Back, Forward, and Reload
  buttons above the webplayer are disabled. If the page still loads a new
  document while an automatic run plays its track, the run is aborted at
  once instead of recording silence.
- **Editing during a run:** While an automatic run records, every task
  except the running one can be removed or paused. Paused tasks are skipped
  until resumed and are kept in `task-paused.json`.
- **Browsing while recording:** During an automatic run the music page shows
  a second view of the service, starting at the page shown before the run. It
  shares the sign-in, keeps its page when the recorded track changes, and can
  search, open albums and playlists, and add tracks. It is muted and cannot
  play anything; play buttons show a short red hint. After the run
  "Zum Webplayer" returns to the player.
- **Player lock:** The recording webplayer itself stays out of sight and
  locked during an automatic run so no other track can start. It is shown,
  with a red band, only if the second view cannot be opened. Hardware media
  keys are not blocked.
- **Recording warnings:** If a recording fails or is aborted while the
  webplayer page is open, the top bar shows the reason in red with a red
  warning sign, and the page stays on the player. Click it to dismiss; the
  next recording clears it.
- **Silent recording:** While a recording runs, the app mutes the default
  output device and restores its previous state afterwards. After a
  recording ends or is aborted, the device stays muted until the web player
  reports "paused" (at most 5 s), so a track the player starts on its own
  is not heard briefly. The previous
  state is stored in `output-mute.txt` first, so it is restored on the next
  start after a crash. If muting fails or the default device changes during
  a run, the automatic run is aborted. A manually started recording keeps
  running and is audible if muting failed. The
  speaker button in the tasks view (grey and crossed out while muted, green
  while listening) lifts muting while a queued track is playing and stays on
  until it is switched off. It is always visible; without a running
  recording the choice applies from the next one. Between tracks the output
  is muted, because the web player starts another track on its own. The process capture is taken before the device mute, so
  listening does not change the recording.
- **Tags:** Automatically recorded tracks are saved with the track title
  and, when the track was queued from the page analysis of a playlist, the
  artist, album, and the cover image shown there (64 × 64 pixels). While a
  track is recorded, the cover of the web player replaces a smaller one; it
  is requested with at most 1000 pixels per side. If artist, album, year or
  a cover of at least 500 pixels is still missing for a queued track, however
  it was added, the app reads them from the track page (`/tracks/<ID>`) in a
  hidden, muted view that cannot play anything. It loads one track at a
  time, at most twice per track until the next start; values already known
  are kept. A track whose page lacks a value stays without it. Tracks
  queued from an album page get the album name and artist from the page
  header (`PageHeaderMetadata_Headline`, `PageHeaderMetadata_Primary`) and
  the cover: the page background (`DetailPage_BackgroundImage`) carries the
  same image ID as the mini player shows for the album, requested in
  256 × 256. On a track page (`/tracks/<ID>`) the album track list below
  the header gets the album from `PageHeaderMetadata_Album`, the artist from
  `PageHeaderMetadata_Primary` and the cover from the page background, but
  only if the track named in the header is exactly one row of that list;
  the list then counts as album for subfolder and grouping. In album track
  lists the first text of a row (after number and duration) is the title
  and a second text is the artist of that row, for example "Bebe Rexha &
  David Guetta"; without one, the album artist from the header is used.
  The track ID is decisive: when playback of a recorded track starts, the
  title the web player reports for that ID replaces the list title for the
  task, the file name, the tags and the history, and the log notes the
  change. WAV gets
  a `LIST/INFO` chunk and an ID3v2.3 `id3 ` chunk at the end of the file;
  FLAC gets a `VORBIS_COMMENT` and a `PICTURE` block. The audio data is not
  changed. The release year is shown in the task list and the
  history; it is written as `DATE` (FLAC, Ogg), `ICRD` (WAV), `TYER`
  (ID3v2.3) and `©day` (M4A). Finished files are not changed afterwards. The conversion page
  carries title, artist, album, year, track, genre, comment and the cover
  (JPEG or PNG) over from the source file: ID3v2.3 at the start of MP3 (the frames the Windows encoder
  writes itself, such as gapless information, are kept), iTunes items in
  `moov/udta/meta/ilst` for M4A, comments for Ogg Opus and Ogg Vorbis
  (cover as `METADATA_BLOCK_PICTURE`), and the same blocks and chunks as
  above for FLAC and WAV (WAV keeps the track only in the `id3 ` chunk).
  After writing, the fields are read back from the output and compared;
  only then does the file get its final name. A file whose tags cannot be
  read, or whose values the target cannot hold without loss (a year other
  than four digits for MP3 and WAV, a track other than "n" or "n/total"
  for MP3, WAV and M4A), is not converted and shows the reason. Other
  fields of the source, such as ISRC or further pictures, are not carried
  over.
- **Subfolders:** Settings → "Unterordner" offers "pro Tag" (one folder per
  recording day, e.g. `06-12-2026`, local time, DD-MM-YYYY) and "pro Playlist/Album" (one
  folder per playlist or album the track was queued from); both together give
  `<day>\<playlist>`. On an album page (`/albums/<ID>`) the album name from
  the page header is used; without that name the tracks get no album
  folder. The task list groups queued tracks under the same name, with
  collapsible headings, numbers the tracks per group, and offers "Gruppe
  aufnehmen" to record only the open tracks of one group. The history can
  be collapsed per day and shows the cover stored in each file, or a note
  symbol if there is none. Task rows, the recording card and history entries
  show the artist, album and year known for a track in muted text after
  the title, for example "Faithless · Forever Faithless (2005)"; the
  history search also matches them. They are taken from the page analysis,
  from the row of a track added with "+ Hinzufügen" (with its cover), and
  while a track is recorded from the media metadata the web player sets
  for the Windows media keys (artist, album and image). Metadata is only
  used when the player bar shows the ID and the metadata the title of the
  running task; values already known are kept. Whatever is missing after
  that comes from the track page (see Tags). Task rows also show the
  cover. A history entry whose file is still on
  disk has a play button that opens the file in the program Windows uses
  for its file type; whether the file exists is checked at most every 2 s. Tracks queued outside a playlist get no playlist
  folder. The playlist is taken when tracks are queued from the page
  analysis of an opened playlist (`/user-playlists/<ID>`) or with
  "+ Hinzufügen" on a row of that playlist. Its name comes from the only
  visible top-level heading on the page, otherwise from the playlist tile
  that was used to open it, otherwise the playlist ID is used; the log
  states which source was used. Where the service's page shows the
  playlist name is not measured. The conversion page also finds files in
  these subfolders (see "Conversion").
- **Recording:** The user starts and stops recording in the music view or
  settings. The app records audio only from the WebView2 process tree; there
  is no fallback to the system mix. The recording is written to a temporary
  `.part` file next to the target. Trimming and tags are applied to that
  file, and it receives its final name only after it has been checked, without
  replacing an existing file. Recordings with gaps or discontinuities are
  saved, but marked unverified with a warning and not added to history.
  The capture thread registers with the Windows Multimedia Class Scheduler
  as "Pro Audio" for the duration of the recording. The app log notes for
  every recording the buffer size Windows actually granted and whether
  that registration succeeded ("Aufnahmebedingungen"); a gap warning also
  lists the first eight gaps with position and length and the event wait
  before the affected packet reads.
  If the writing queue fills, audio packets are retained in a bounded
  backlog; sustained overload beyond that limit stops capture. Cancelled,
  incomplete, empty or silence-only recordings and other capture failures
  are errors, and the temporary file is removed. When the app is closed
  during a recording, it waits up to 3 s for the capture thread so that
  this file is removed as well. Only after a crash can a `.part` file
  remain. A diagnostic recording started by the user is saved
  as WAV for inspection.
- **Output:** WAV or FLAC in a selectable folder. FLAC files carry the MD5
  checksum of their audio in the stream header. FLAC is compared with the
  WAV sample by sample and by that checksum after encoding; if it passes, only the FLAC is kept
  and the intermediate WAV is removed. If the FLAC fails, the recording is
  saved as WAV instead.
- **Conversion:** The conversion page lists the WAV and FLAC files in the
  output folder and its subfolders (up to eight levels, links are not
  followed; each result is written next to its source) and converts selected files to MP3 (320 kbit/s), AAC/M4A
  (192 kbit/s), Opus (160 kbit/s), Ogg Vorbis (quality 6), FLAC, or WAV.
  Each result is written to a temporary file, decoded again, and checked for
  length and signal (WAV and FLAC sample by sample) before it receives its
  final name. Existing files are never overwritten; a free name such as
  `Title (2).mp3` is chosen instead. Paths longer than 260 characters work for
  recordings and for Opus, Vorbis, FLAC and WAV. Windows Media Foundation,
  which writes MP3 and M4A, opens at most 259 characters; longer paths are
  rejected before converting, with a message. Progress is shown overall, for the
  current file, and per file in percent, and a running conversion can be
  cancelled. Afterwards the app asks whether to keep or delete the
  originals. MP3 output starts with about 14 ms of encoder silence, AAC
  may be slightly longer than the source, and Opus requires 48 kHz sources.
  FLAC is created from 16-bit WAV only. Converting is disabled while a
  recording is running.
- **Tag editor:** The "Tag-Editor" page lists, on the left, every WAV,
  FLAC, MP3, M4A, Opus and Ogg Vorbis file in the output folder and its
  subfolders (up to eight levels, links are not followed, temporary files
  are left out), with a search field; the list is read again each time the
  page is opened and with "Aktualisieren". Clicking a file opens it on the
  right. "Datei öffnen …" shows the file dialog in the output folder set in
  the settings; drag and drop works as well. The editor changes title,
  artist, album, year (four digits), track ("n" or "n/total"), genre,
  comment and the cover (JPEG or PNG). Only changed fields are written;
  other tags, other embedded pictures and the audio data stay as they are.
  Fields are stored as `LIST/INFO` and `id3 ` in WAV, Vorbis comments and
  `PICTURE` in FLAC, ID3v2.3/2.4 in MP3 (the version already in the file),
  `moov/udta/meta/ilst` in M4A, and Vorbis comments with
  `METADATA_BLOCK_PICTURE` in Ogg. Saving is the only place where the app
  changes an existing file: the new version is written as
  `<name>.tags.part` in the same folder, flushed, and checked (every copied
  range byte for byte, Ogg audio pages apart from page number and CRC,
  M4A data offsets, and the fields read back) before it replaces the
  original. On any error the original is left unchanged and the part file
  is removed. A file that changed since it was opened is not saved. History
  entries for the same file take over title, artist, album, year and
  cover. Saving also works while a recording runs. Measured on 12-12-2026
  with the app's own process capture (`app/src/tag_editor/recording_tests.rs`):
  a 20-second tone recorded alone and while the editor saved a 37 MB FLAC
  file 471 times showed no gap, no dropout and the same length in both
  cases, longest read 14.6 ms in both.
  The open file can be played in the editor: play/pause, a position
  slider and volume. Playback runs on the default output device through
  WASAPI (shared mode, 32-bit float, the audio engine converts rate and
  channels); WAV, FLAC, Vorbis and Opus are decoded by the same libraries
  as for conversion, MP3 and M4A by Media Foundation. Only mono and stereo
  files are played. Playback stops when another file is opened, before
  saving (the player keeps the file open) and when another page is shown,
  and it is disabled during a recording, because the output device is muted
  then. The recording captures only the web view's process tree, so the
  editor's playback never ends up in a recording.
  With "Beim Speichern umbenennen" the file is renamed after saving to
  "Titel - Künstler" with its extension, in the same folder; the line above
  the buttons shows the new name. The characters `\ / : * ? " < > |` and
  control characters become `_`. A name in use gets " (2)", " (3)" and so
  on; the rename never replaces an existing file. While a recording is
  captured or converted, the names it will be saved under (`.wav` and
  `.flac`) count as taken. Saving is possible for the
  rename alone. History entries of the file point to the new name
  afterwards.
  "Online suchen …" searches [MusicBrainz](https://musicbrainz.org) by the
  title and artist in the form (both can be changed before searching) and
  lists each match with title, artist, album, year, track and score. The
  search only runs on that button; it sends title and artist to
  musicbrainz.org with the user agent `openAudioLibrary/<version>
  ( contributors@github.com )`. Clicking a match loads its genre and cover
  and shows them next to the list, so the cover can be checked before it is
  taken over. "Übernehmen" puts every value of the selected match
  into the form: title, artist, album, year, track ("n/total" on the
  release), the genre with the most votes (taken from the recording,
  release, release group or artist, whichever has genres first; ties go
  alphabetically), and the 500-pixel front cover from the
  [Cover Art Archive](https://coverartarchive.org) (release, otherwise
  release group). The comment is kept. Nothing is written until "Speichern";
  "Änderungen verwerfen" restores the file's values. Requests to MusicBrainz
  are at least one second apart, as the service requires; when it answers
  "busy" (HTTP 503, measured even with five seconds between requests) the
  app asks again after one second, three attempts in all; if the server
  asks for a longer pause (`Retry-After`), it does not ask again. Measured
  in the app log on 12-12-2026: with pauses of up to 10 seconds MusicBrainz
  still refused four of five searches after 34 seconds. Below the hits the
  dialog lists every step of the latest search or download ("Ablauf":
  request, busy server, switch to iTunes, genre, cover, result or error).
  If genre and cover could not be loaded, or the match has no cover,
  "Erneut versuchen" / "Cover erneut laden" in the preview asks again
  without a new search. If the search still fails, the app searches the
  [iTunes Search API](https://performance-partners.apple.com/search-api)
  instead and says so above the list; title and artist then go to
  itunes.apple.com. iTunes matches bring title, artist, album, year, track,
  genre and a 500-pixel cover from Apple's image server (`*.mzstatic.com`).
  Requests to iTunes are at least three seconds apart (Apple names about
  20 per minute). Requests go through Windows (WinHTTP), so the
  system proxy settings apply.
- **History:** Searchable list of completed recordings, newest first,
  grouped by day ("Samstag, 06-12-2026", today as "Heute"). Each entry
  shows the start time of the job (HH:MM:SS; older entries only know the
  end, marked "Ende"), title, artist and album when the page analysis
  provided them, path, and format. A task recorded by an automatic run
  without capture problems moves from the task list into the history.
  Recordings with gaps in the music are recorded once more automatically;
  a gap in the repeat is filled from the first recording when both match
  around it, otherwise the track stays in the task list as
  "Lücke – prüfen". If playback stalls briefly and the app aborts the
  recording for that reason (`ClockMismatch` in the log), the track is
  started once more in the same run.
  "Zurücksetzen" puts an entry's track back into the task list with its
  artist and album and removes the entry; the audio file is kept. Entries
  can be removed individually or all at once, with the same dialog as for
  tasks for optionally deleting the audio files. Dates are written DD-MM-YYYY.
- **Log:** A separate, resizable window displays filterable, copyable messages from all
  areas with time (HH:MM:SS.mmm), level (INFO/WARN/DEBUG), and area. WARN lines, such
  as a gap found during a running capture, appear in orange and are shown
  together with INFO by the INFO filter. Media events show the track
  name without its ID. Long messages wrap at the window width. While
  following is on, scrolling turns it off; it turns back on after 10 s
  without using the window.
- **Closing during work:** Closing the app while a recording or conversion
  is running asks first: keep running, quit once finished (recordings are
  stopped and saved, conversions run to the end), or quit immediately
  (incomplete files remain).
- **Language:** The interface is available in German and English. Settings →
  "Sprache/Language" switches it immediately; the choice is stored in
  `language.txt`. Without a stored choice, the app starts in German when the
  Windows display language is German (`GetUserDefaultUILanguage`, primary
  language `LANG_GERMAN`) and in English otherwise. The language covers all
  labels, buttons, status and error messages, the buttons and notes the app
  shows inside the web player, and the names of new files: log files are
  called `Log DD-MM-YYYY HH-MM-SS.log` in English, and manual recordings
  `Web-player-recording-….wav`. Recordings of queued tracks are named after the
  track in both languages.

## Limitations

- Recording starts only after an explicit user action. The automatic run
  records two seconds before requesting playback and uses web player events
  to stop; these events do not prove exact audio boundaries. Finished
  tracks can be queued again from the history without removing the
  existing files.
- The app does not read credentials or streams and does not circumvent
  protection measures. It records only audio played through the audio output.
- The recorded audio's exact boundaries and identity are not independently
  verified against the web player events.
- In a measurement with test pages, a media element in a hidden WebView2
  (`IsVisible = false`) did not begin playing after navigating to a new
  document, while a parked WebView2 (child window outside the client area,
  `IsVisible` on) did, also with the window minimized. Whether the service's
  player behaves the same when parked is not verified.
- Muting the web player (WebView2 `IsMuted`) or setting its audio session to
  volume 0 also silenced the process recording. Muting the whole output
  device did not affect it, so the computer is silent for everything while
  recordings run. Measured on one device; devices that mute in hardware were
  not tested, and silence was not measured acoustically.
- Track recognition depends on the structure of the web player pages and has
  not been tested on every view.
- The tag editor does not edit ID3 tags with unsynchronisation, an
  extended header or a footer, ID3v2.2, fragmented MP4 files, MP4 files
  whose offset tables would no longer fit, or Ogg files with more than one
  stream. It neither reads nor changes an ID3v1 block at the end of an MP3
  or the `IPRT` entry in which ffmpeg stores the track number in WAV
  `LIST/INFO`. A numeric M4A genre (`gnre`) is not shown; a new genre
  replaces it.
- Log entries and the labels of the recording reports are written in German;
  messages that are also shown on screen are logged in the language they were
  shown in. Texts that were stored before a language switch, such as abort
  reasons in the task list, keep the language they were written in. The
  browsing view and the hidden details view take the language they were
  opened with; a switch applies to them when they open the next time.

Whether and for what purposes recording is permitted depends on the service's
terms of use and applicable law. Users are responsible for checking this.

## Requirements

- Windows 10 or 11 with Microsoft Edge WebView2 Runtime
- Rust 1.99.1 (selected automatically via `app/rust-toolchain.toml`) with
  `rustfmt` and `clippy`
- CMake and the MSVC C compiler (libopus and libvorbis are compiled during
  the build)
- Node.js for the JavaScript tests
- `cargo-audit` and `cargo-deny` for dependency checks

## Build and run

```cmd
app\build.cmd
```

The script first runs all checks (`app\check.ps1`), closes running instances
from this folder normally, and places the executable at
`app\builds\openAudioLibrary-v<Version>.exe`. The version in `app/Cargo.toml`
is the release version and is not changed by a build. Each build gets the
next patch number after the highest executable of that version line in
`app\builds`; without one, the version from `Cargo.toml` is used as it is.
The number reaches only the release build, through the environment variable
`OPEN_AUDIO_LIBRARY_VERSION` (window title, start log, vendor string in the
tags, file and product version of the executable). Checks and tests
therefore no longer rebuild the app after every build. Measured on
07-12-2026: before, a changed version in `Cargo.toml` cost 13 s for Clippy,
12.9 s for the tests and 17.5 s for the release build; now a whole build
after a small code change took 19 s. The patch number stops at 199 (0.2.199); from then on a build
replaces the executable of that version until the next release.
`git_deploy.cmd` first runs `app\set-release-version.ps1`, which writes the
version of the highest built executable into `app/Cargo.toml` and
`app/Cargo.lock`; commit, release tag and the GitHub build therefore carry
the version of the executable built last. The next build continues with the
following number.
`app\build.cmd -OhnePruefung` skips the checks and only builds the release
executable; use it for quick trial runs, not for an executable you hand out.
Locally only the app crate is rebuilt incrementally, so a release build after
small changes takes a few seconds. The executable statically links the C
runtime. Source paths of Rust and C code (`__FILE__` in libopus) are rewritten
to neutral names, so the executable contains no user name or local paths.

`app\package.ps1` builds the release executable without changing the version
(default output `app\dist\openAudioLibrary-v<Version>.exe`).

## Releases

Pushing a tag `v<Version>` that matches the version in `app/Cargo.toml` starts
`.github/workflows/release.yml`: GitHub builds the executable on Windows with
`app\package.ps1` and publishes it as the release of that tag. A manual run of
the workflow only builds and keeps the executable as a run artifact.
`git_deploy.sh` offers to create and push this tag after the upload.

Only one instance can run at a time; a second instance reports this and exits.
The window opens at a fixed position (201, 68) on the primary screen with a
1400 × 908 client area.

## Tests and checks

```powershell
powershell -NoProfile -File app\check.ps1
```

The checks cover PowerShell and JavaScript syntax, `cargo fmt --check`,
`cargo clippy` with `-D warnings`, Rust tests, JavaScript tests in
`app/tests/`, `cargo audit`, and `cargo deny check`, all on every run. The
switch `-Full` is still accepted but no longer changes anything. Some
recording tests use the actual Windows audio system.

`openAudioLibrary.exe --screenshot <file.png>` saves an image of the first
window content and exits; with `--screenshot <file.png> einstellungen` the
image shows the settings page.

## Data

All data is stored locally under `%LOCALAPPDATA%\AudioLibrary`:

- `WebView2`, `WebView2-Recording`: web player browser profiles. These contain sign-in data and must not be
  shared.
- `tasks.json`: queued tracks
- `history`: recording history
- `output-folder.txt`, `output-format.txt`, `output-subfolders.txt`:
  output settings; without `output-format.txt` the format is FLAC
- `task-playlists.json`: playlist name per queued track
- `task-paused.json`: paused tasks
- `task-tags.json`, `task-covers`: artist, album, year, and cover image per queued
  track
- `log-folder.txt`: log folder chosen in Settings; without it, `log` in the
  output folder is used
- `output-mute.txt`: present only while the app has muted the output device
  (previous mute state and device ID); removed when the state is restored.
- `instance.lock`: lock preventing a second instance
- `language.txt`: interface language (`de` or `en`)

The log window keeps up to 5000 messages in memory. In addition, every app
start writes a new file `Protokoll DD-MM-YYYY HH-MM-SS.log`, or
`Log DD-MM-YYYY HH-MM-SS.log` in English (local time,
INFO, WARN and DEBUG) to the log folder; messages from before the file was opened
are written first. The log folder is set in Settings → "Protokoll"; by
default it is `log` in the output folder (marked "Vorgabe"), and
"Zurücksetzen" returns to that default. Changing the log folder, or the output folder while the default
applies, closes the current file and starts a new one in the new folder
immediately. Only the five newest log files per folder are kept, counting both
names together; older ones
are removed, other files in the folder are never touched. The chosen folder
is stored in `log-folder.txt`.

## Project structure

- `app/src/main.rs`: window, views, and controls
- `app/src/tracks.rs`, `app/src/webplayer_tracks.js`: web player integration
  and track recognition
- `app/src/browse_view.rs`: second, silent view for browsing while recording
- `app/src/details_view.rs`: hidden, silent view that reads missing artist,
  album, year and cover from track pages
- `app/src/exclusive_webview.rs`, `app/src/recording_profile.rs`: WebView2
  environment and recording profile
- `app/src/process_capture/`, `app/src/process_loopback.rs`,
  `app/src/loopback.rs`: recording via Windows audio loopback
- `app/src/flac.rs`, `app/src/output_folder.rs`: formats and output
- `app/src/convert.rs`: conversion page and encoders (Media Foundation for
  MP3/AAC, libopus and libvorbis for Ogg)
- `app/src/automatic_recording.rs`: sequence of the automatic task run
- `app/src/wav_trim.rs`, `app/src/recording_report.rs`: removing the
  leading silence and the per-recording report
- `app/src/output_mute.rs`: muting the output device during recordings
- `app/src/audio_tags.rs`: tags in recorded and converted audio files
- `app/src/tag_editor/`: tag editor page, reading and rewriting tags per
  format, checking the result, and the online search
  (`online.rs`, `online_view.rs`) and renaming (`rename.rs`);
  `app/src/playback/`: player of the tag editor (decoders, Media Foundation,
  WASAPI output); `app/src/file_dialog.rs`: file dialog;
  `app/src/https.rs`: HTTPS requests through WinHTTP
- `app/tests/tag_editor/`: test files written by ffmpeg and recorded
  MusicBrainz and iTunes answers (see the README there)
- `app/src/task_store.rs`, `app/src/history_store.rs`: storage
- `app/src/history_covers.rs`: covers in the history and the task list
- `app/src/app_log.rs`, `app/src/log_file.rs`: logging and log files
- `app/src/single_instance.rs`: single-instance lock
- `app/src/i18n.rs`: interface language, the `tr!`/`trf!` text macros and the
  stored setting
- `app/tests/`: JavaScript tests for the web player script
- `tools/wav-bounds/`: separate analysis tool (see below)

## Tools

### wav-bounds

A standalone window for checking where the audible signal in a WAV file
starts and ends. Drag one or more WAV files into the window; each file is read
once and measured in 10 ms windows (RMS and peak). Threshold, minimum duration,
lead-in and tail can be adjusted live; the level chart shows the threshold and
the bounds, with zoomed views around start and end. Files are only read, never
changed. The result is a measurement based on a level threshold, not a cut
instruction: quiet intros, fade-ins and fade-outs below the threshold count as
silence.

Supported: PCM 8/16/24/32 bit, float 32/64 bit, `WAVE_FORMAT_EXTENSIBLE`.

```powershell
powershell -NoProfile -File tools\wav-bounds\build.ps1
```

The script increments the patch version, places
`tools\wav-bounds-v<Version>.exe`, and deletes older versions there. Tests:
`cargo test --manifest-path tools\wav-bounds\Cargo.toml`.

## License

Available under the [Apache License 2.0](LICENSE-APACHE). No warranty is
provided.
