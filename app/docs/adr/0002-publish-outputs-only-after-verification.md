# 0002 Publish outputs only after verification, never overwrite

Status: Accepted

## Context

Recordings and conversions can fail or be cancelled at any point, and the app
can be closed or crash while writing. A file under its final name must never
be incomplete or replace something the user already has.

## Decision

- Every output is first written as a temporary file in the target folder,
  completely written, flushed and checked, and only then published under its
  final name without replacing anything.
- An existing file is never overwritten or changed; if the name is taken, a
  free name such as `Title (2)` is chosen or the output is refused with a
  message. The only exception is the tag editor (see 0003).
- On cancel or error the temporary file is removed; what remains after a crash
  is recognisable as a part file.
- Sources of a conversion are only read.

## Consequences

- FLAC is compared with the WAV sample by sample and by its MD5 checksum before
  the WAV is removed; if the FLAC fails, the WAV is kept.
- Converted files are decoded again and checked for length and signal before
  they get their name.
- After a crash a `.part` file may remain and has to be removed by hand.

Source: `coding_guideline.md` §15, README "Recording", "Output", "Conversion".
