# 0010 macOS: capture through a Core Audio process tap

Status: Accepted

## Context

On macOS the web player runs in a `WKWebView`. Its sound does not come from the app
process: `WebKit` plays it in a `com.apple.WebKit.GPU` helper process that launchd starts
(parent PID 1). Core Audio does not list the app itself as an audio process. ADR 0001
still applies: only the app's own web player may be recorded, never other programs, and
without a clear assignment nothing is recorded.

Measurements on 13-12-2026 (macOS 27.2.1, arm64), with the app playing music and Safari
playing a 3150 Hz test tone at the same time:

- ScreenCaptureKit with a filter that includes only the app
  (`SCContentFilter(display:including:exceptingWindows:)`, `capturesAudio`) recorded the
  Safari tone clearly (48 to 104 dB above the neighbouring frequencies). The filter was
  checked: right PID, `including`, only the audio stream written. Not usable.
- `responsibility_get_pid_responsible_for_pid()` (undocumented, exported by
  `/usr/lib/system/libquarantine.dylib`, found with `dlsym`) returned the app for its GPU
  and content processes, Safari for Safari's, Mail for Mail's, and so on. It works without
  administrator rights, but only for processes of the same user; for others it fails with
  `EPERM`.
- A process tap on exactly the app's GPU process object recorded the music and no trace of
  the Safari tone (the 3150 Hz bin stayed within the range the music caused before the tone
  started). The test was repeated after quitting both apps; all PIDs were new, the
  assignment was again unambiguous, and the result was the same.

## Decision

The macOS build records through a Core Audio process tap (`process_capture/coreaudio.rs`):

1. List the audio process objects (`kAudioHardwarePropertyProcessObjectList`, PID through
   `kAudioProcessPropertyPID`).
2. Ask macOS for the responsible process of each PID. Objects whose responsible process is
   the app are tapped; objects that cannot be assigned are left out. They can never reach
   the recording, because the tap contains only the objects given to it.
3. Without at least one assigned object, or without the lookup function, nothing is
   recorded and the reason is shown.
4. `CATapDescription(stereoMixdownOfProcesses:)` with those objects, private and unmuted;
   `AudioHardwareCreateProcessTap`; a private aggregate device on the default output device
   with the tap in its tap list (`AudioHardwareCreateAggregateDevice`); an IOProc delivers
   the samples, which go through the same timeline and WAV writer as on Windows. The
   aggregate device is created without `tapautostart`: with it, `AudioDeviceStart` waits
   until a tapped process plays sound (`AudioHardware.h`), but the automatic recording
   starts playback only once the capture runs. Measured on 21-12-2026: with
   `tapautostart` the device did not run and no packet arrived while nothing played;
   without it the first packet came at once and silence is delivered until playback
   starts, as with the Windows loopback.
5. The format must be 48 kHz stereo float; another device format stops the recording with
   the reason.
6. The app bundle declares `NSAudioCaptureUsageDescription`; macOS asks the user once for
   permission to record system audio.

Silent recording (ADR 0006) mutes the default output device through
`kAudioDevicePropertyMute` on the output scope.

## Consequences

- The assignment depends on an undocumented function. If a later macOS removes or changes
  it, the app stops recording; playback and everything else keep working.
- All `WKWebView`s of the app share the same `WebKit` processes, so the tap cannot tell them
  apart. The details view is therefore not opened on macOS.
- The browsing view is opened on macOS since 25-12-2026, silenced before its first page
  loads: `_setPageMuted:` (undocumented) and `setAllMediaPlaybackSuspended`. If the mute is
  missing or not confirmed by `_mediaMutedState`, the view stays closed. Measured on
  25-12-2026 with a test program: two views, a process tap on the program's own audio
  processes, quiet test tones. Without the locks the second view's tones were in the
  capture. With `setAllMediaPlaybackSuspended` alone its media element was silent, but Web
  Audio still reached the capture. With both, media element, Web Audio and Web Audio in a
  frame stayed at the level measured without the second view, also after a reload, a
  change of origin and `history.back()`; the first view's tone kept its level in every
  50 ms window.
- A GPU process that ends during a recording ends it like a target exit on Windows. A new
  GPU process is only picked up by the next recording.
- Muting the output device leaves the tap complete: on 21-12-2026 an automatic recording
  of a whole track (299.5 s) with the output device muted was saved without gaps or
  interruptions.
- `WebKit` reports `playing` about 0.17 s before the position moves, and sends `stalled`
  while the buffered sound keeps playing. The page script therefore anchors its clock
  check where the position starts to advance and does not treat `stalled` as an
  interruption; `waiting` and a position that falls behind the clock still are.
- `WebKit` lengthened tracks slightly just before their end (0.005 s, 0.049 s and 0.067 s
  on 21-12-2026), reported only in `timeupdate`. The single correction of up to 0.1 s
  that the page script accepted for shorter tracks now applies to longer ones as well.
  The last `timeupdate` of a track arrives already paused with the position at the new
  end (240.447 to 240.526 s, 21-12-2026); a correction is accepted while paused only there.
  On 25-12-2026 a complete recording was cancelled because its track grew by 0.113 s
  (242.900 to 243.013 s). A lengthening of up to 0.2 s is therefore accepted when the track
  is paused exactly at its new end; the limit is a chosen margin above the measured value.
- Two takes of the same track are not equal sample by sample, so the gap repair, which
  fills a gap only from an earlier take that matches within 3 PCM levels, never applies
  on macOS. Measured on 21-12-2026 with "Innocent Love": the takes are offset by a
  fraction of a frame that wanders over the track (+0.8 to -1.25 frames), with 0.2 to
  4 % of the level left over after the best alignment. Turning off drift compensation
  of the tap changed nothing measurable, so it stays on. Some takes carry 5 to 6 ms of
  digital silence (at about 2.1 s, 20 s and 30 s) that the capture does not report;
  across such a place the offset jumps by about 1.2 frames. Where both come from is
  still open. Laid on a common time line, the silences of six takes sit at only three
  places (about 2.1 s, 20.17 s and 30.15 s); two takes had one at 30.153 and 30.154 s.
  Each is 5.8 to 6.0 ms long, about 256 samples at 44.1 kHz. The rule that a silence at
  the same place in two takes belongs to the track therefore saved a take with a dropout,
  so on macOS a silence never belongs to the track, and a track with a gap is recorded up
  to three times. For the cause, the page script logs the buffered time ranges of the
  media element (times only). First result (21-12-2026): the silence at 2.12 s came about
  0.2 s after the player loaded the range up to 170 s, and the one at 20.17 s lies just
  after the end of the first loaded range (20.016 s); a second load at 3.9 s left no
  silence, so this is not proven. Six takes of Midnight Man the same afternoon refuted it:
  silences at 30.138 s (three takes, to the millisecond), 50.154 s and 70.123 s came with
  no load nearby. Apart from about 2.1 s, every silence lies 0.12 to 0.15 s after a
  multiple of 10 s, and the loaded ranges end near multiples of 10 s as well (10.008,
  20.016, 50.040 s). The web player's position updates fall at different places in each
  take, the silences do not. The likely cause is a lost block where WebKit joins two
  parts of the stream; it is not proven, because the stream itself is not read. Each of
  the six takes had one, so repeating does not help: on macOS a silence of 256 to 304
  frames counts as part of the track and is logged (decision 21-12-2026).
- On 21-12-2026 WebKit reported the end of a track (257.167 s) while still playing, 0.17 s
  ahead of the wall clock, and only then lengthened the track to 257.252 s; the clock check
  broke the recording off. Until this case is settled, a recording that breaks off within
  the last second of the track is kept on macOS as "<name> (cancelled).wav", without tags
  and without a history entry, so it can be checked for missing music. Afterwards every
  aborted recording is discarded again.
- The build is signed ad hoc, so macOS asks for the audio permission again after every
  new build.
- Isolation inside the app, measured on 21-12-2026: while the app recorded a track, Safari
  played a 3150 Hz test tone for 60 s and reported sound output. In the saved file the
  3150 Hz bin stayed at most 11.6 dB above its neighbours during the tone, within what the
  music alone caused (up to 14.1 dB in another recording); the tone itself would stand out
  by far more.
- eframe runs no `ui` pass while the window is covered; on macOS a covered window is
  reported as such. The app logic (page messages, capture, automatic recording) therefore
  runs in `App::logic`, which eframe also calls for a hidden window. Before that, a track
  end was handled 23.6 s late while Safari covered the app.

Source: `coding_guideline.md` §16, ADR 0001, ADR 0006.
