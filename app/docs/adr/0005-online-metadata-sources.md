# 0005 Online metadata: MusicBrainz, iTunes as fallback

Status: Accepted

Decided: 12-12-2026

## Context

The tag editor can look up title, artist, album, year, track, genre and cover
online. Services differ in terms of use, rate limits and availability.

## Decision

- The search runs only on the "Search online …" button and sends only title and
  artist.
- MusicBrainz is the main source, the Cover Art Archive gives the cover
  (release, otherwise release group). The genre is taken from the first of
  recording, release, release group and artist that has genres: the one with
  the most votes, ties alphabetically.
- Requests to MusicBrainz are at least one second apart; on HTTP 503 the app
  asks again after one second, three attempts in all. Longer pauses of up to
  10 seconds were measured and did not help, so they were dropped.
- If MusicBrainz still fails, the iTunes Search API is used, with requests at
  least three seconds apart. Its 500-pixel cover is taken over as well,
  although Apple's terms describe the artwork as promotional content; this was
  decided explicitly.
- Deezer is not used: its terms (III.4) forbid local copies of content
  including metadata. AcoustID is not used.
- "Apply" puts all values of the selected match into the form; nothing is
  written until "Save".

## Consequences

Title and artist leave the computer when the user searches. Requests go
through WinHTTP, so the system proxy applies.

Source: README "Tag editor".
