# 0003 Tag editor replaces the original after verification

Status: Accepted

Decided: 11-12-2026 (replace), 12-12-2026 (rename)

## Context

Editing tags is only useful if the existing file changes. This conflicts with
the rule that existing files are never changed (0002).

## Decision

The tag editor is the only part of the app that changes an existing file,
and only after an explicit user action:

- The new version is written as `<name>.tags.part` in the same folder, flushed
  and checked: copied ranges byte for byte, the new fields read back. Only then
  does it replace the original.
- In Ogg files page number and CRC of the audio pages may be rewritten when the
  number of header pages changes (RFC 3533); all audio packets must still match
  byte for byte.
- With "Rename when saving" the file is renamed to "Title - Artist" in the same
  folder after saving; forbidden characters become `_`, a name in use gets
  " (2)", and the rename never replaces an existing file.
- On any error the original stays unchanged and the part file is removed.
- Supported formats: WAV, FLAC, MP3, M4A, Opus and Ogg Vorbis. History entries
  of the file take over the new values and path.

## Consequences

The exception covers tag data only, never audio data and no other part of the
app. A file that changed since it was opened is not saved.

Source: `coding_guideline.md` §15, README "Tag editor".
