# 0004 Saving tags while a recording runs

Status: Accepted

Decided: 12-12-2026

## Context

Saving in the tag editor reads and writes whole audio files. It was open
whether this disturbs a capture running at the same time.

## Decision

Saving is allowed during a recording. The decision is based on a measurement
with the app's own process capture (`app/src/tag_editor/recording_tests.rs`):
a 20-second tone was recorded alone and while the editor saved a 37 MB FLAC
file 471 times. Both showed no gap, no dropout and the same length, longest
read 14.6 ms in both cases.

## Consequences

- Renaming avoids the names the running recording will be saved under (`.wav`
  and `.flac`).
- The editor's player stays disabled during a recording, because the output
  device is muted then (see 0006).

Source: README "Tag editor".
