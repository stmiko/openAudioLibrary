# openAudioLibrary

A desktop app for Windows and macOS that records music from the Amazon Music
web player. You browse and play music in the app, put tracks on a list, and the
app records them one after another as WAV or FLAC files, with title, artist,
album and cover. A few features differ or are missing on macOS; see "macOS"
below.

## Features

- **Web player:** The Amazon Music web player runs inside the app. You sign
  in there as usual.
- **Finding tracks:** The app recognises the tracks on the page you are
  viewing. Add them one by one, or select several at once, for example a whole
  album or playlist.
- **Task list:** Added tracks wait in the task list. "Work through list"
  records them one after another in real time. You can pause, reset or remove
  tracks, even while a run is going. Tracks are grouped by album or playlist,
  and a single group can be recorded on its own.
- **Recording view:** A card above the list shows the track being recorded
  (or the last one) with its cover, a waveform, a level meter and the result.
- **Clean recordings:** Only the sound of the web player is recorded, never
  other programs. Your speakers are muted while recording; a speaker button
  lets you listen anyway. Silence at the start of a track is removed.
- **Gaps:** If a recording has a gap, the app records the track once more. If
  possible it repairs the gap from the first recording; otherwise the track
  stays in the list so you can check it. Details are in the log.
- **Safe files:** A file only gets its final name after it has been checked.
  Existing files are never overwritten.
- **Tags:** Recordings get title, artist, album, year and cover. Missing
  information is looked up on the track's page.
- **Folders:** Recordings can be sorted into subfolders per day and/or per
  album or playlist.
- **Conversion:** Convert recordings to MP3, AAC (M4A), Opus, Ogg Vorbis,
  FLAC or WAV. Tags and covers are carried over, and every result is checked.
  Afterwards you decide whether to keep the originals.
- **Tag editor:** Edit title, artist, album, year, track number, genre,
  comment and cover of your music files. It can rename files to
  "Title - Artist" and look up missing details online (MusicBrainz, with iTunes
  as a fallback). Only what you change is written; if anything goes wrong, the
  original file stays untouched.
- **History:** All finished recordings, grouped by day and searchable. Play a
  file, put a track back on the task list, or remove entries.
- **Log:** A separate window shows what the app is doing. Every start also
  writes a log file.
- **More:** Keep the computer awake during long runs, shut it down when the
  list is done, and a safety question if you close the app while it is working.
- **Language:** German or English, chosen automatically from your system and
  changeable in the settings.

## Limitations

- Recording only starts when you start it.
- The start and end of a track are taken from what the web player reports;
  they are not checked independently.
- The app does not read passwords or streams and does not bypass any
  protection. It only records what the web player plays.
- Track recognition depends on how Amazon builds its pages and may break when
  they change.
- The tag editor cannot edit a few rare file variants (for example ID3v2.2 or
  fragmented MP4).
- Log files and recording reports are always in English.

Whether and for what you may record depends on the service's terms of use and
the law where you live. Please check this yourself.

## Requirements

To use the app:

- Windows 10 or 11 with the Microsoft Edge WebView2 Runtime, or macOS

To build it:

- Rust (the right version is picked automatically), CMake, Node.js,
  `cargo-audit` and `cargo-deny`
- On Windows also the MSVC C compiler; for macOS see below

### macOS

The Mac version is built from the same code and has been tested on Apple
Silicon. Its data is stored in `~/Library/Application Support/AudioLibrary`.
On the first recording macOS asks for permission to record audio; because the
app is not signed by a registered developer, it asks again after every new
build. Your audio output must run at 48 kHz.

Differences from Windows:

- No second view for browsing while a run is recording.
- The tag editor cannot play files yet.
- Links that would open a new window open in the web player itself (not
  during a recording).
- After a run, the Mac can be shut down but not hibernated.
- The buttons use similar, but not identical, symbols.

Building on the Mac needs the Xcode command line tools
(`xcode-select --install`), rustup, CMake, PowerShell 7 (`pwsh`), Node.js,
`cargo-audit` and `cargo-deny`. Tools installed in `~/.local/bin` are found
automatically.

```sh
pwsh -NoProfile -File app/check.ps1   # run all checks
app/build-macos-remote.sh              # build the app and pack it as a zip
./git_deploy.sh                        # commit and push
```

The zip ends up in `app/builds/macos`. From Windows, `app\build-macos.ps1`
can build the Mac version on a Mac over SSH. The Windows version is not built
on the Mac; GitHub builds it.

## Build and run

```cmd
app\build.cmd
```

This runs all checks and then builds `app\builds\openAudioLibrary-v<Version>.exe`.
Every build gets the next version number; Windows and Mac builds share the
same numbering. `app\build.cmd -SkipChecks` builds faster without the checks;
use it only for quick tests, not for a version you pass on.

`git_deploy.cmd` (on the Mac `./git_deploy.sh`) writes the version of the
last build into `app/Cargo.toml`, runs the checks, commits and pushes, and
offers to create a release tag.

## Releases

A tag `v<Version>` that matches the version in `app/Cargo.toml` makes GitHub
build the Windows executable and publish it as a release. The Mac app is built
too, but is only available as a download of that run, not in the release.
Starting the workflow by hand only builds, without publishing anything.

## Tests and checks

```powershell
powershell -NoProfile -File app\check.ps1
```

On the Mac: `pwsh -NoProfile -File app/check.ps1`. This checks formatting,
lints, runs the Rust and JavaScript tests, and checks the dependencies for
security issues and licences.

## Data

Everything stays on your computer, in `%LOCALAPPDATA%\AudioLibrary` on
Windows. The most important parts:

- `WebView2`, `WebView2-Recording`: the web player's browser data, including
  your sign-in. Do not share these folders.
- `tasks.json` and the files starting with `task-`: the task list
- `history`: the recording history
- the `.txt` files: your settings

Log files are written to the folder chosen in the settings (by default `log`
in the output folder). Only the five newest are kept.

## Project structure

- `app/src/main.rs`: start of the app and the main window
- `app/src/app/`: one file per page (music, tasks, history, settings, …)
- `app/src/tracks.rs`, `app/src/webplayer_tracks.js`: connection to the web
  player and track recognition
- `app/src/process_capture/`: recording
- `app/src/convert.rs`: conversion
- `app/src/tag_editor/`: tag editor
- `app/src/macos/`: macOS-specific parts
- `app/src/ui_tests/`, `app/tests/`: tests
- `app/docs/adr/`: decisions about the design

## License

Available under the [Apache License 2.0](LICENSE-APACHE). No warranty is
provided.

### Licences

The macOS build contains LAME for the MP3 conversion, which is under the GNU
Lesser General Public License. The notice and licence texts are in
[app/licenses](app/licenses). The Windows build does not contain LAME.
