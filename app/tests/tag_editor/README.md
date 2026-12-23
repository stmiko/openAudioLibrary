# Test files for the tag editor

Created on 13-12-2026 with ffmpeg 9.1 (gyan.dev build) from 0.5 s of sine
(440 Hz, 48 kHz, stereo) and a 64×64 test picture as cover. The tests in
`src/tag_editor/mod.rs` read them, edit copies and check the result. The
artist contains a non-ASCII letter so that every format has to carry UTF-8
or UTF-16 text.

```sh
M=(-metadata "title=Test track" -metadata "artist=Zoë Artist" -metadata "album=Album"
   -metadata "date=2001" -metadata "track=3/12" -metadata "genre=Pop"
   -metadata "comment=A comment")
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

Measured properties:

- `sine.mp3` has ID3v2.4 with UTF-8, `cover.mp3` ID3v2.3 with `APIC` of
  picture type 0.
- `sine.wav` only has `LIST/INFO`; the track number is stored there under `IPRT`.
- `sine.m4a` has `moov` after `mdat`, `faststart.m4a` before it.
- FLAC, Opus and Vorbis carry the comment as `DESCRIPTION`.

## MusicBrainz responses

Fetched on 11-12-2026 with the user agent of the app; the data is under
CC0. The tests in `src/tag_editor/online.rs` read them without network access.

- `musicbrainz-search.json`:
  `https://musicbrainz.org/ws/2/recording?query=recording:"Empty Shell" AND artist:"Minuit Machine"&fmt=json&limit=5`
- `musicbrainz-release-group-genres.json`:
  `https://musicbrainz.org/ws/2/release-group/758995c8-3d76-4c05-9633-e8da7e97d5fd?inc=genres&fmt=json`

Measured: the search returns genres neither on the recording nor on the
release; querying the recording with `inc=genres` gave an empty list, while
release, release group and artist gave genres with a vote count (`count`).
The track position is given as `track-offset` (zero-based) and `track-count`
on the medium; `number` is the printed text. When overloaded, the server
answers with 503, `Retry-After: 1` and `X-RateLimit-Zone: global`, even with
five seconds between requests.

## iTunes response

- `itunes-search.json`: fetched on 12-12-2026,
  `https://itunes.apple.com/search?term=Empty Shell Minuit Machine&media=music&entity=song&limit=3`.
  Trailing spaces and empty lines at the end of the file are removed; the
  JSON content is unchanged.
  Two hits with `trackName`, `artistName`, `collectionName`,
  `releaseDate`, `trackNumber`, `trackCount`, `primaryGenreName` and
  `artworkUrl100`. Measured: the same picture address with `500x500bb.jpg`
  instead of `100x100bb.jpg` returns a JPEG with 500 × 500 pixels.
