# openAudioLibrary

Windows desktop app (Rust, egui) with an embedded Amazon Music web player,
a task list for queued tracks, and manually started recording of web player
audio as WAV or FLAC.

## Features

- **Music:** The official Amazon Music web player runs in a WebView2 view with
  home, back, forward, and reload controls. Sign-in takes place in the player.
- **Track recognition:** The app detects track links on the current page by
  default; recognition can be disabled. Tracks can be queued individually or
  selected together using page analysis.
- **Tasks:** Queued tracks appear in the tasks view, along with the observed
  playback state of the web player.
- **Recording:** The user starts and stops recording in the music view or
  settings. The app records audio from the WebView2 process tree, not the
  system mix. Gaps, interruptions, and silence-only recordings are reported
  as errors with measurements.
- **Output:** WAV or FLAC in a selectable folder. FLAC is compared with the
  WAV after encoding.
- **History:** Searchable list of completed recordings.
- **Log:** A separate window displays filterable, copyable messages from all
  areas with time, level (INFO/DEBUG), and area. Media events show the track
  name without its ID.

## Limitations

- Recording starts only when explicitly requested by the user. Queued tracks
  are not recorded automatically.
- The app does not read credentials or streams and does not circumvent
  protection measures. It records only audio played through the audio output.
- The start, end, and identity of a recorded track are not checked
  automatically.
- Track recognition depends on the structure of the web player pages and has
  not been tested on every view.

Whether and for what purposes recording is permitted depends on the service's
terms of use and applicable law. Users are responsible for checking this.

## Requirements

- Windows 10 or 11 with Microsoft Edge WebView2 Runtime
- Rust 1.99.1 (selected automatically via `app/rust-toolchain.toml`) with
  `rustfmt` and `clippy`
- Node.js for the JavaScript tests
- `cargo-audit` and `cargo-deny` for dependency checks

## Build and run

```cmd
app\build.cmd
```

The script first runs all checks (`app\check.ps1`), closes running instances
from this folder normally, increments the patch version in `app/Cargo.toml`,
and places the executable at `app\builds\openAudioLibrary-v<Version>.exe`.
The executable statically links the C runtime and contains no local paths
from the build machine.

Only one instance can run at a time; a second instance reports this and exits.

## Tests and checks

```powershell
powershell -NoProfile -File app\check.ps1
```

The checks cover PowerShell and JavaScript syntax, `cargo fmt --check`,
`cargo clippy` with `-D warnings`, Rust tests, JavaScript tests in
`app/tests/`, `cargo audit`, and `cargo deny check`. Some recording tests use
the actual Windows audio system.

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
- `app/src/task_store.rs`, `app/src/history_store.rs`: storage
- `app/src/app_log.rs`: logging
- `app/src/single_instance.rs`: single-instance lock
- `app/tests/`: JavaScript tests for the web player script

## License

Available under either the [MIT License](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE). No warranty is provided.
