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
  from this view, or start it by adding a track in the web player when the
  web player is ready and playback is paused. Tracks added during a
  run join its queue. Between tracks, the app waits for five consecutive
  seconds without playback before starting the next capture.
  Each queued track shows its length after the title, for example
  "Club Bizarre (5:00)", once it is known from the page analysis or from
  playback; the lengths are kept in `task-durations.json`.
  When an automatic recording stops before the track ends, the task row
  shows the reason on its right side and retains the latest diagnosis
  across restarts.
  While a recording runs, the row of the currently playing track fills
  green with its playback percentage as reported by the web player; the
  recording view shows a bar with position and duration. The recording row
  shows the current playback time and the track length after the title,
  for example "God Is a DJ (2:00 von 7:55)". Rows then show
  "Aufgenommen" (output exists, unverified), "Fehler" with the reason on
  hover, the abort reason such as "Vom Benutzer abgebrochen", or
  "Vorgemerkt". "Zurücksetzen" returns a single
  task to "Vorgemerkt" without deleting its files and without starting a
  recording.
  Tasks can be removed individually, by checkbox selection, or all at once;
  removal is locked while an automatic run is active. If a task already has
  output files, a dialog asks whether to remove only the task or the audio
  files as well. The audio option is disabled when the files no longer exist.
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
  output folder and converts selected files to MP3 (320 kbit/s), AAC/M4A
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
- **History:** Searchable list of completed recordings. Entries can be
  removed individually or all at once, with the same dialog as for tasks
  for optionally deleting the audio files.
- **Log:** A separate, resizable window displays filterable, copyable messages from all
  areas with time, level (INFO/DEBUG), and area. Media events show the track
  name without its ID. Long messages wrap at the window width.

## Limitations

- Recording starts only after an explicit user action. The automatic run
  records two seconds before requesting playback and uses web player events
  to stop; these events do not prove exact audio boundaries. Its outputs are
  marked unverified and are not added to history. Their status and output
  paths persist separately from pending tasks. They can be queued again
  explicitly without removing the existing files.
- The app does not read credentials or streams and does not circumvent
  protection measures. It records only audio played through the audio output.
- The recorded audio's exact boundaries and identity are not independently
  verified against the web player events.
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
from this folder normally, increments the patch version in `app/Cargo.toml`,
and places the executable at `app\builds\openAudioLibrary-v<Version>.exe`.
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

- `WebView2`, `WebView2-Recording`: web player browser profiles. These
  contain sign-in data and must not be shared.
- `tasks.json`: queued tracks
- `history`: recording history
- `output-folder.txt`, `output-format.txt`: output settings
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
