# Testdateien für den Tag-Editor

Erzeugt am 11-12-2026 mit ffmpeg 9.1 (Build von gyan.dev) aus 0,5 s Sinus
(440 Hz, 48 kHz, Stereo) und einem 64×64-Testbild als Cover. Die Tests in
`src/tag_editor/mod.rs` lesen sie, bearbeiten Kopien und prüfen das Ergebnis.

```sh
M=(-metadata "title=Testtitel" -metadata "artist=Künstler" -metadata "album=Album"
   -metadata "date=2001" -metadata "track=3/12" -metadata "genre=Pop"
   -metadata "comment=Ein Kommentar")
ffmpeg -f lavfi -i "sine=frequency=440:duration=0.5" -ac 2 -ar 48000 s.wav
ffmpeg -f lavfi -i "testsrc=size=64x64:duration=1" -frames:v 1 c.jpg
ffmpeg -i s.wav "${M[@]}" sine.wav
ffmpeg -i s.wav -i c.jpg -map 0 -map 1 -c:a flac -c:v copy -disposition:v attached_pic "${M[@]}" sine.flac
ffmpeg -i s.wav -c:a libmp3lame "${M[@]}" sine.mp3
ffmpeg -i s.wav -i c.jpg -map 0 -map 1 -c:a libmp3lame -c:v copy -id3v2_version 3 -disposition:v attached_pic "${M[@]}" cover.mp3
ffmpeg -i s.wav -i c.jpg -map 0 -map 1 -c:a aac -c:v copy -disposition:v attached_pic "${M[@]}" sine.m4a
ffmpeg -i s.wav -c:a aac -movflags +faststart "${M[@]}" faststart.m4a
ffmpeg -i s.wav -c:a libopus "${M[@]}" sine.opus
ffmpeg -i s.wav -c:a libvorbis "${M[@]}" sine.ogg
```

Gemessene Eigenheiten:

- `sine.mp3` hat ID3v2.4 mit UTF-8, `cover.mp3` ID3v2.3 mit `APIC` vom
  Bildtyp 0.
- `sine.wav` hat nur `LIST/INFO`; die Tracknummer steht dort unter `IPRT`.
- `sine.m4a` hat `moov` hinter `mdat`, `faststart.m4a` davor.
- FLAC, Opus und Vorbis tragen den Kommentar als `DESCRIPTION`.

## MusicBrainz-Antworten

Abgerufen am 11-12-2026 mit dem User-Agent der App; die Daten stehen unter
CC0. Die Tests in `src/tag_editor/online.rs` lesen sie ohne Netzzugriff.

- `musicbrainz-search.json`:
  `https://musicbrainz.org/ws/2/recording?query=recording:"Empty Shell" AND artist:"Minuit Machine"&fmt=json&limit=5`
- `musicbrainz-release-group-genres.json`:
  `https://musicbrainz.org/ws/2/release-group/758995c8-3d76-4c05-9633-e8da7e97d5fd?inc=genres&fmt=json`

Gemessen: Die Suche liefert Genres weder an der Aufnahme noch am Release;
die Abfrage der Aufnahme mit `inc=genres` gab eine leere Liste, Release,
Release-Gruppe und Künstler gaben Genres mit Stimmenzahl (`count`). Die
Trackposition steht als `track-offset` (nullbasiert) und `track-count` am
Medium; `number` ist der aufgedruckte Text. Bei Überlast antwortet der
Server mit 503, `Retry-After: 1` und `X-RateLimit-Zone: global`, auch bei
fünf Sekunden Abstand zwischen Anfragen.

## iTunes-Antwort

- `itunes-search.json`: abgerufen am 12-12-2026,
  `https://itunes.apple.com/search?term=Empty Shell Minuit Machine&media=music&entity=song&limit=3`.
  Leerzeichen am Zeilenende und Leerzeilen am Dateiende sind entfernt; der
  JSON-Inhalt ist unverändert.
  Zwei Treffer mit `trackName`, `artistName`, `collectionName`,
  `releaseDate`, `trackNumber`, `trackCount`, `primaryGenreName` und
  `artworkUrl100`. Gemessen: Dieselbe Bildadresse mit `500x500bb.jpg` statt
  `100x100bb.jpg` liefert ein JPEG mit 500 × 500 Pixeln.
