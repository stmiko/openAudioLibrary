# 0006 Silent recording by muting the output device

Status: Accepted

## Context

Recordings run at normal playback speed and should not be heard. Measured:
muting the web player (`WebView2` `IsMuted`) or setting its audio session to
volume 0 also silenced the process capture. Muting the whole output device
did not affect it.

## Decision

While a recording runs, the app mutes the default output device and restores
its previous state afterwards. The previous state is stored in
`output-mute.txt` first, so it is restored on the next start after a crash.
After a recording, the device stays muted until the web player reports
"paused" (at most 5 s). If muting fails or the default device changes during
an automatic run, the run is aborted.

## Consequences

- The whole computer is silent while recordings run.
- The speaker button lifts muting on purpose while a queued track plays; the
  capture is taken before the device mute, so this does not change the
  recording.
- Measured on one device; devices that mute in hardware were not tested.

Source: README "Silent recording", "Limitations".
