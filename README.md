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
  web player is ready and playback is paused. The queue is recorded one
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
  When an automatic recording stops before the track ends, the task row
  shows the reason on its right side and retains the latest diagnosis
  across restarts.
  While a recording runs, the row of the currently playing track fills
  green with its playback percentage as reported by the web player; the
  recording view shows a bar with position and duration. The recording row
  shows the current playback time and the track length after the title,
  for example "God Is a DJ (2:00 von 7:55)". Rows then show
  "Aufgenommen" (output exists but the capture reported gaps, kept for
  checking), "Fehler" with the reason on hover, the abort reason such as
  "Vom Benutzer abgebrochen", "Pausiert", or "Vorgemerkt". A track recorded
  without capture problems leaves the task list and appears in the history.
  "Zurücksetzen" returns a single task to "Vorgemerkt" without deleting its
  files and without starting a recording.
  Tasks can be removed individually, by checkbox selection, or all at once;
  during an automatic run every task except the running one. If a task already has
  output files, a dialog asks whether to remove only the task or the audio
  files as well. The audio option is disabled when the files no longer exist.
- **One recording player:** The app uses one web player for browsing,
  adding, and recording; the service does not allow several simultaneous
  streams. An abort ends the automatic run; the aborted task is not retried
  in the same run. While a dialog covers the music view, the web player is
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
- **Player lock:** During an automatic recording, clicks and keys inside
  the webplayer page are blocked so no other track can start; scrolling and
  "+ Add" still work. A red band at the top of the page shows the lock.
  Hardware media keys are not blocked.
- **Recording warnings:** If a recording fails or is aborted while the
  webplayer page is open, the top bar shows the reason in red with a red
  warning sign, and the page stays on the player. Click it to dismiss; the
  next recording clears it.
- **Silent recording:** While a recording runs, the app mutes the default
  output device and restores its previous state afterwards. The previous
  state is stored in `output-mute.txt` first, so it is restored on the next
  start after a crash. If muting fails or the default device changes during
  a run, the automatic run is aborted. A manually started recording keeps
  running and is audible if muting failed. During an automatic run, the
  speaker button in the tasks view (grey and crossed out while muted, green
  while listening) lifts muting for the current track only; the next track
  is muted again. The process capture is taken before the device mute, so
  listening does not change the recording.
- **Tags:** Automatically recorded tracks are saved with the track title
  and, when the track was queued from the page analysis of a playlist, the
  artist, album, and the cover image shown there (64 × 64 pixels). WAV gets
  a `LIST/INFO` chunk and an ID3v2.3 `id3 ` chunk at the end of the file;
  FLAC gets a `VORBIS_COMMENT` and a `PICTURE` block. The audio data is not
  changed. The release year is not read from the page (not measured), so
  it is not written. The conversion page carries these tags over from the
  source file: ID3v2.3 at the start of MP3 (the frames the Windows encoder
  writes itself, such as gapless information, are kept), iTunes items in
  `moov/udta/meta/ilst` for M4A, comments for Ogg Opus and Ogg Vorbis
  (cover as `METADATA_BLOCK_PICTURE`), and the same blocks and chunks as
  above for FLAC and WAV. Tags are written before the check that reads the
  output back.
- **Subfolders:** Settings → "Unterordner" offers "pro Tag" (one folder per
  recording day, e.g. `06-12-2026`, local time, DD-MM-YYYY) and "pro Playlist" (one
  folder per playlist the track was queued from); both together give
  `<day>\<playlist>`. Tracks queued outside a playlist get no playlist
  folder. The playlist is taken when tracks are queued from the page
  analysis of an opened playlist (`/user-playlists/<ID>`) or with
  "+ Hinzufügen" on a row of that playlist. Its name comes from the only
  visible top-level heading on the page, otherwise from the playlist tile
  that was used to open it, otherwise the playlist ID is used; the log
  states which source was used. Where the service's page shows the
  playlist name is not measured. The conversion page lists only files
  directly in the output folder, not in subfolders.
- **Recording:** The user starts and stops recording in the music view or
  settings. The app records audio from the WebView2 process tree, not the
  system mix. Recordings with gaps or discontinuities can be converted, but
  are marked unverified with a warning and are not added to history.
  If the writing queue fills, audio packets are retained in a bounded
  backlog. Sustained overload beyond that limit stops capture; a readable partial
  recording containing audio can then be converted and is marked incomplete.
  The partial WAV is retained and the FLAC filename includes `.part`.
  Silence-only recordings and other capture failures remain errors.
- **Output:** WAV or FLAC in a selectable folder. FLAC is compared with the
  WAV after encoding.
- **Conversion:** The conversion page lists the WAV and FLAC files in the
  output folder and its subfolders (up to eight levels, links are not
  followed; each result is written next to its source) and converts selected files to MP3 (320 kbit/s), AAC/M4A
  (192 kbit/s), Opus (160 kbit/s), Ogg Vorbis (quality 6), FLAC, or WAV.
  Each result is written to a temporary file, decoded again, and checked for
  length and signal (WAV and FLAC sample by sample) before it receives its
  final name. Existing files are never overwritten; a free name such as
  `Title (2).mp3` is chosen instead. Progress is shown overall, for the
  current file, and per file in percent, and a running conversion can be
  cancelled. Afterwards the app asks whether to keep or delete the
  originals. MP3 output starts with about 14 ms of encoder silence, AAC
  may be slightly longer than the source, and Opus requires 48 kHz sources.
  FLAC is created from 16-bit WAV only. Converting is disabled while a
  recording is running.
- **History:** Searchable list of completed recordings, newest first,
  grouped by day ("Samstag, 06-12-2026", today as "Heute"). Each entry
  shows the start time of the job (HH:MM:SS; older entries only know the
  end, marked "Ende"), title, artist and album when the page analysis
  provided them, path, and format. A task recorded by an automatic run
  without capture problems moves from the task list into the history.
  Recordings with gaps stay in the task list as "Aufgenommen".
  "Zurücksetzen" puts an entry's track back into the task list with its
  artist and album and removes the entry; the audio file is kept. Entries
  can be removed individually or all at once, with the same dialog as for
  tasks for optionally deleting the audio files. The release year is not
  available (not read from the page). Dates are written DD-MM-YYYY.
- **Log:** A separate, resizable window displays filterable, copyable messages from all
  areas with time (HH:MM:SS.mmm), level (INFO/DEBUG), and area. Media events show the track
  name without its ID. Long messages wrap at the window width. While
  following is on, scrolling turns it off; it turns back on after 10 s
  without using the window.
- **Closing during work:** Closing the app while a recording or conversion
  is running asks first: keep running, quit once finished (recordings are
  stopped and saved, conversions run to the end), or quit immediately
  (incomplete files remain).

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
  `IsVisible` on) did, also with the window minimized
  (`investigation.cany/investigation/handoff-archiv-bis-07-12-2026.md`). Whether the service's
  player behaves the same when parked is not verified.
- Muting the web player (WebView2 `IsMuted`) or setting its audio session to
  volume 0 also silenced the process recording. Muting the whole output
  device did not affect it, so the computer is silent for everything while
  recordings run. Measured on one device; devices that mute in hardware were
  not tested, and silence was not measured acoustically.
- Track recognition depends on the structure of the web player pages and has
  not been tested on every view.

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
(currently 0.2.0) is not increased by the build; a new build replaces the
executable of the same version.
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
`app/tests/`, `cargo audit`, and `cargo deny check`. `cargo audit` and
`cargo deny` run only when `Cargo.lock`, `deny.toml` or `check.ps1` changed
since the last successful run; `-Full` always runs them (`git_deploy.sh` uses
it). Some recording tests use the actual Windows audio system.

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
- `task-tags.json`, `task-covers`: artist, album, and cover image per queued
  track
- `output-mute.txt`: present only while the app has muted the output device
  (previous mute state and device ID); removed when the state is restored.
- `instance.lock`: lock preventing a second instance

The log is kept in memory only.

## Project structure

- `app/src/main.rs`, `app/src/app.rs`: window, views, and controls
- `app/src/tracks.rs`, `app/src/webplayer_tracks.js`: web player integration
  and track recognition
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
- `app/src/task_store.rs`, `app/src/history_store.rs`: storage
- `app/src/app_log.rs`: logging
- `app/src/single_instance.rs`: single-instance lock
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
