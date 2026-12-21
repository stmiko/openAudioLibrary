# 0001 Record only the web view's process tree

Status: Accepted

## Context

The app records music played by the embedded web player. Windows can capture
either the whole system mix or the audio of one process tree.

## Decision

Only the process tree of the app's own `WebView2` is captured, and only after
that assignment is established. There is no fallback to the system mix and
no capture of other programs. If the assignment cannot be established,
recording is blocked and the reason is shown. A recording starts only after an
explicit user action. Credentials, streams and browser profiles are not read
and protection measures are not circumvented.

## Consequences

- Sounds of other programs, including the tag editor's player, never end up
  in a recording.
- Other media playing in the same web player profile can be recorded too; the
  settings page says so.
- Muting the web view itself also silences the capture, so silence during
  recording needs another way (see 0006).

Source: `coding_guideline.md` §16, README "Recording".
