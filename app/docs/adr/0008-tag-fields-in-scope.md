# 0008 Tag fields in scope: no rating, no ID3v1

Status: Accepted

Decided: 11-12-2026 (rating), 13-12-2026 (ID3v1)

## Context

The tag editor and the conversion carry title, artist, album, year, track,
genre, comment and cover. Further fields were considered.

## Decision

- A star rating is not offered, because there is no common standard for it
  across the formats (`POPM` in ID3, `RATING` in Vorbis comments).
- ID3v1 at the end of MP3 files is not supported. The block is neither read nor
  changed; an existing one stays in the file as it is.

## Consequences

Still open: the track number ffmpeg stores as `IPRT` in WAV `LIST/INFO`, and
whether the conversion carries further fields such as ISRC, ReplayGain or more
pictures.

Source: README "Tag editor", "Limitations".
