//! Fills gaps from an unreleased recording with samples from an earlier recording of the
//! same track.
//!
//! Measured on 11-12-2026 on "God Is a DJ" and "Empty Shell" (one recording with and one
//! without gap): - In a gap, just as many frames are missing as zero frames were inserted;
//! the offset of both recordings is the same before and after. - The first [`LEFTOVER`]
//! frames behind the zero frames are the beginning of the lost piece and are therefore in
//! the wrong place. - Outside of this, the recordings differ at most [`MAX_DEVIATION`] PCM
//! levels from each other.
//!
//! Two recordings of the same track ID can still be different (according to “The Sound of
//! Silence (CYRIL Remix)”). It is therefore only replaced if both sides of the damaged area
//! clearly and with the same offset match the earlier recording.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::pcm_file::{self, invalid, Frame};
use crate::process_capture::{Gap, CHANNELS};
use crate::{tr, trf};

/// Frames behind a gap that still belong to the lost piece.
pub const LEFTOVER: u64 = 64;
/// Maximum deviation per sample between two identical recordings, PCM stages.
const MAX_DEVIATION: u16 = 3;
/// Compared frames on each side of the damage site (100 ms).
const WINDOW: u64 = 4800;
/// Largest verified offset of recordings in frames (100 ms). Both start at the first signal;
/// offsets of 0 and 942 frames were measured.
pub const MAX_SHIFT: u64 = 4800;

/// What is needed for filling. The gaps are in frames of the respective file and are missing
/// if they are not fully known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Previous, published recording (FLAC or WAV); is read only.
    pub donor: PathBuf,
    /// Gaps from previous recording.
    pub donor_gaps: Option<Vec<Gap>>,
    /// Gaps in the new recording that lie in the music.
    pub gaps: Option<Vec<Gap>>,
}

/// Result of [`Plan::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    /// All the gaps are filled and read back.
    Filled {
        /// Number of posts replaced.
        places: usize,
        /// Number of frames replaced.
        frames: u64,
    },
    /// Nothing replaces, the recording is unchanged; with reason.
    Refused(String),
    /// The recording is no longer reliable after a writing error.
    Damaged(String),
}

/// A piece of the new recording that will be replaced.
struct Patch {
    at: u64,
    frames: Vec<Frame>,
    before: Vec<Frame>,
}

impl Plan {
    /// Fill all gaps in the unreleased WAV `target` or none.
    pub fn apply(&self, target: &Path) -> Outcome {
        let patches = match self.patches(target) {
            Ok(patches) => patches,
            Err(reason) => return Outcome::Refused(reason),
        };
        let written = write(target, patches.iter().map(|p| (p.at, &p.frames)))
            .and_then(|()| verify(target, &patches));
        if let Err(error) = written {
            return match write(target, patches.iter().map(|p| (p.at, &p.before))) {
                Ok(()) => Outcome::Refused(trf!(
                    "Schreiben fehlgeschlagen: {error}",
                    "Writing failed: {error}"
                )),
                Err(undo) => Outcome::Damaged(trf!(
                    "Füllen der Lücken fehlgeschlagen: {error}; nicht zurückgenommen: {undo}",
                    "Filling the gaps failed: {error}; not undone: {undo}"
                )),
            };
        }
        Outcome::Filled {
            places: patches.len(),
            frames: patches.iter().map(|p| p.frames.len() as u64).sum(),
        }
    }

    fn patches(&self, target: &Path) -> Result<Vec<Patch>, String> {
        let gaps = self
            .gaps
            .as_deref()
            .filter(|gaps| !gaps.is_empty())
            .ok_or(tr!(
                "Die Stellen der Lücken sind nicht vollständig bekannt",
                "The positions of the gaps are not fully known"
            ))?;
        let donor_damage = damage(self.donor_gaps.as_deref().ok_or(tr!(
            "Die Lücken der ersten Aufnahme sind nicht vollständig bekannt",
            "The gaps of the first recording are not fully known"
        ))?);
        let damage = damage(gaps);
        let mut near = Vec::new();
        let mut wide = Vec::new();
        for place in &damage {
            let start = place.start.checked_sub(WINDOW).ok_or(tr!(
                "Eine Lücke liegt zu nah am Titelanfang",
                "A gap is too close to the start of the track"
            ))?;
            near.push(start..place.end + WINDOW);
            wide.push(start.saturating_sub(MAX_SHIFT)..place.end + WINDOW + MAX_SHIFT);
        }
        let own = read_ranges(target, &near)
            .map_err(|e| trf!("Aufnahme nicht lesbar: {e}", "Recording not readable: {e}"))?;
        let other = read_ranges(&self.donor, &wide).map_err(|e| {
            trf!(
                "Erste Aufnahme nicht lesbar: {e}",
                "First recording not readable: {e}"
            )
        })?;
        damage
            .iter()
            .zip(own.iter().zip(wide.iter().zip(&other)))
            .map(|(place, (own, (range, other)))| {
                let patch = patch(place, own, range.start, other)?;
                let source = patch.1..patch.1 + (place.end - place.start);
                if donor_damage
                    .iter()
                    .any(|bad| bad.start < source.end && source.start < bad.end)
                {
                    return Err(tr!(
                        "Die erste Aufnahme hat an derselben Stelle eine Lücke",
                        "The first recording has a gap at the same place"
                    )
                    .into());
                }
                Ok(patch.0)
            })
            .collect()
    }
}

/// Damage to the gaps, ascending. If two are so close together that no comparison window
/// fits in between, they become one.
fn damage(gaps: &[Gap]) -> Vec<Range<u64>> {
    let mut places: Vec<Range<u64>> = Vec::new();
    for gap in gaps {
        let end = gap.start + gap.frames + LEFTOVER;
        match places.last_mut() {
            Some(last) if gap.start < last.end + WINDOW => last.end = last.end.max(end),
            _ => places.push(gap.start..end),
        }
    }
    places
}

/// Replacement for `place` and its beginning in the earlier recording. `own` is the damaged
/// area with a window in front of and behind each, `other` is the section of the earlier
/// recording from Frame `other_start`.
fn patch(
    place: &Range<u64>,
    own: &[Frame],
    other_start: u64,
    other: &[Frame],
) -> Result<(Patch, u64), String> {
    let window = usize::try_from(WINDOW).map_err(|error| error.to_string())?;
    let length = usize::try_from(place.end - place.start).map_err(|error| error.to_string())?;
    let after_start = window + length;
    let (Some(before), Some(damaged), Some(after)) = (
        own.get(..window),
        own.get(window..after_start),
        own.get(after_start..after_start + window),
    ) else {
        return Err(tr!(
            "Eine Lücke liegt zu nah am Titelende",
            "A gap is too close to the end of the track"
        )
        .into());
    };
    let left = only_match(before, other)?;
    let right = only_match(after, other)?;
    if right != left + after_start {
        return Err(tr!(
            "Die Aufnahmen sind vor und nach der Lücke verschieden gegeneinander versetzt",
            "The recordings are offset differently before and after the gap"
        )
        .into());
    }
    let frames = other
        .get(left + window..right)
        .ok_or(tr!(
            "Das Ersatzstück fehlt in der ersten Aufnahme",
            "The replacement piece is missing in the first recording"
        ))?
        .to_vec();
    Ok((
        Patch {
            at: place.start,
            frames,
            before: damaged.to_vec(),
        },
        other_start + (left + window) as u64,
    ))
}

fn alike(a: &[Frame], b: &[Frame]) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(x, y)| x.abs_diff(*y) <= MAX_DEVIATION)
}

/// The only place in `other` where `part` occurs. Silent and uniform tones fit in several
/// places and occupy no offset.
fn only_match(part: &[Frame], other: &[Frame]) -> Result<usize, String> {
    let mut places = other
        .windows(part.len())
        .enumerate()
        .filter(|(_, candidate)| alike(part, candidate))
        .map(|(index, _)| index);
    match (places.next(), places.next()) {
        (Some(place), None) => Ok(place),
        (None, _) => Err(tr!(
            "Beide Aufnahmen stimmen neben der Lücke nicht überein",
            "Both recordings do not match next to the gap"
        )
        .into()),
        (Some(_), Some(_)) => Err(tr!(
            "Der Versatz beider Aufnahmen ist neben der Lücke nicht eindeutig",
            "The offset of both recordings next to the gap is not unique"
        )
        .into()),
    }
}

/// Read from a FLAC or WAV the frames of all `ranges`. Beyond the end of the file, the
/// sections remain shorter.
fn read_ranges(path: &Path, ranges: &[Range<u64>]) -> io::Result<Vec<Vec<Frame>>> {
    let mut parts = vec![Vec::new(); ranges.len()];
    let end = ranges.iter().map(|range| range.end).max().unwrap_or(0);
    let mut index = 0;
    pcm_file::visit(path, |frame| {
        if index >= end {
            return false;
        }
        for (part, range) in parts.iter_mut().zip(ranges) {
            if range.contains(&index) {
                part.push(frame);
            }
        }
        index += 1;
        true
    })?;
    Ok(parts)
}

fn write<'a>(target: &Path, pieces: impl Iterator<Item = (u64, &'a Vec<Frame>)>) -> io::Result<()> {
    let mut file = File::options().read(true).write(true).open(target)?;
    let data = crate::wav_trim::data_start(&mut file)?;
    for (at, frames) in pieces {
        let bytes: Vec<u8> = frames
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let start = data + at * u64::from(CHANNELS) * 2;
        file.seek(SeekFrom::Start(start))?;
        file.write_all(&bytes)?;
        file.seek(SeekFrom::Start(start))?;
        let mut stored = vec![0; bytes.len()];
        file.read_exact(&mut stored)?;
        if stored != bytes {
            return Err(invalid(tr!(
                "zurückgelesene Samples weichen ab",
                "samples read back differ"
            )));
        }
    }
    file.sync_all()
}

/// Read the replaced positions back via the WAV reader.
fn verify(target: &Path, patches: &[Patch]) -> io::Result<()> {
    let ranges: Vec<_> = patches
        .iter()
        .map(|p| p.at..p.at + p.frames.len() as u64)
        .collect();
    let stored = read_ranges(target, &ranges)?;
    if stored.iter().eq(patches.iter().map(|p| &p.frames)) {
        Ok(())
    } else {
        Err(invalid(tr!(
            "ersetzte Stelle liest sich anders zurück",
            "replaced section reads back differently"
        )))
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Test signals and measurements with value ranges fixed in the tests; helpers stay next to their use"
)]
mod tests {
    use super::*;

    /// noise with a fixed starting value so that each offset is unambiguous.
    fn music(frames: usize) -> Vec<Frame> {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        (0..frames)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                [(state >> 50) as i16 - 8192, (state >> 34) as i16 / 4]
            })
            .collect()
    }

    /// Damage as measured: zero frames, then the first 64 frames of the lost piece.
    fn with_gap(clean: &[Frame], gap: Gap) -> Vec<Frame> {
        let mut frames = clean.to_vec();
        let (start, length) = (gap.start as usize, gap.frames as usize);
        frames[start..start + length].fill([0, 0]);
        for index in 0..LEFTOVER as usize {
            frames[start + length + index] = clean[start + index];
        }
        frames
    }

    fn save(path: &Path, frames: &[Frame]) {
        let data: Vec<u8> = frames
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let mut bytes =
            crate::process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
        bytes.extend(data);
        std::fs::write(path, bytes).unwrap();
    }

    fn load(path: &Path) -> Vec<Frame> {
        let whole = 0..u64::MAX;
        read_ranges(path, std::slice::from_ref(&whole))
            .unwrap()
            .remove(0)
    }

    const fn gap(start: u64, frames: u64) -> Gap {
        Gap { start, frames }
    }

    /// Apply the plan and deliver results and samples afterwards. The previous recording
    /// must never change.
    fn run(
        target: &[Frame],
        donor: &[Frame],
        gaps: Option<Vec<Gap>>,
        donor_gaps: Option<Vec<Gap>>,
    ) -> (Outcome, Vec<Frame>) {
        let dir = tempfile::tempdir().unwrap();
        let (path, first) = (dir.path().join("new.part"), dir.path().join("first.wav"));
        save(&path, target);
        save(&first, donor);
        let outcome = Plan {
            donor: first.clone(),
            donor_gaps,
            gaps,
        }
        .apply(&path);
        assert_eq!(load(&first), donor);
        (outcome, load(&path))
    }

    #[test]
    fn gaps_are_filled_from_a_shifted_take_with_its_own_gap_elsewhere() {
        let clean = music(80_000);
        let gaps = vec![gap(20_000, 1440), gap(50_000, 960)];
        let target = gaps.iter().fold(clean.clone(), |f, g| with_gap(&f, *g));
        // The first recording begins 942 frames earlier and deviates by up to three levels
        // everywhere; its own gap lies elsewhere.
        let mut donor = vec![[0, 1]; 942];
        donor.extend(clean.iter().enumerate().map(|(i, [l, r])| {
            let noise = (i % 7) as i16 - 3;
            [l + noise, r - noise]
        }));
        let own = gap(35_000, 480);
        let donor = with_gap(&donor, own);
        let (outcome, result) = run(&target, &donor, Some(gaps), Some(vec![own]));
        assert_eq!(
            outcome,
            Outcome::Filled {
                places: 2,
                frames: 1440 + 960 + 2 * LEFTOVER
            }
        );
        assert_eq!(result.len(), clean.len());
        assert!(alike(&result, &clean), "the music is back everywhere");
        // Outside the damaged areas, each sample remains unchanged.
        assert_eq!(result[..20_000], target[..20_000]);
        assert_eq!(result[21_504..50_000], target[21_504..50_000]);
        assert_eq!(result[51_024..], target[51_024..]);
    }

    #[test]
    fn close_gaps_are_filled_as_one_place() {
        let clean = music(40_000);
        let gaps = vec![gap(15_000, 7680), gap(23_000, 336)];
        let target = gaps.iter().fold(clean.clone(), |f, g| with_gap(&f, *g));
        let (outcome, result) = run(&target, &clean, Some(gaps), Some(Vec::new()));
        assert!(matches!(outcome, Outcome::Filled { places: 1, .. }));
        assert_eq!(result, clean);
    }

    #[test]
    fn nothing_changes_without_proof_on_both_sides() {
        let clean = music(40_000);
        let g = gap(20_000, 480);
        let target = with_gap(&clean, g);
        let refused = |donor: &[Frame], gaps, donor_gaps, reason: &str| {
            let (outcome, result) = run(&target, donor, gaps, donor_gaps);
            assert!(
                matches!(&outcome, Outcome::Refused(text) if text.contains(reason)),
                "{reason}: {outcome:?}"
            );
            assert_eq!(result, target, "{reason}");
        };
        let known = || Some(vec![g]);
        // Other version: a single sample above the border is sufficient.
        let mut other = clean.clone();
        other[19_000][1] += 4;
        refused(
            &other,
            known(),
            Some(Vec::new()),
            "do not match next to the gap",
        );
        // After the gap differently offset: Time was inserted there.
        let mut shifted = clean.clone();
        shifted.drain(20_100..20_200);
        refused(&shifted, known(), Some(Vec::new()), "offset differently");
        // Both recordings are damaged in the same place.
        refused(&target, known(), known(), "at the same place");
        refused(&clean, None, Some(Vec::new()), "not fully known");
        refused(&clean, known(), None, "first recording are not");
        refused(
            &clean[..21_000],
            known(),
            Some(Vec::new()),
            "do not match next",
        );
    }

    #[test]
    fn silence_next_to_the_gap_proves_no_shift() {
        let quiet = vec![[0, 1]; 40_000];
        let (outcome, result) = run(
            &quiet,
            &quiet,
            Some(vec![gap(20_000, 480)]),
            Some(Vec::new()),
        );
        assert!(matches!(outcome, Outcome::Refused(text) if text.contains("not unique")));
        assert_eq!(result, quiet);
    }

    #[test]
    fn gaps_at_the_edges_and_unreadable_takes_are_refused() {
        let clean = music(30_000);
        for (g, reason) in [
            (gap(100, 480), "start of the track"),
            (gap(29_000, 480), "end of the track"),
        ] {
            let (outcome, _) = run(&clean, &clean, Some(vec![g]), Some(Vec::new()));
            assert!(matches!(outcome, Outcome::Refused(text) if text.contains(reason)));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.part");
        save(&path, &clean);
        let outcome = Plan {
            donor: dir.path().join("deleted.flac"),
            donor_gaps: Some(Vec::new()),
            gaps: Some(vec![gap(20_000, 480)]),
        }
        .apply(&path);
        assert!(matches!(outcome, Outcome::Refused(text) if text.contains("not readable")));
    }

    /// Real recordings: `GAP_REPAIR_DIR` includes `God Is a DJ.flac` and `Empty Shell.flac`
    /// (with gap) and both as "(2)" (with no gap in the track). The files are only read.
    #[test]
    #[ignore = "needs real recordings in GAP_REPAIR_DIR"]
    fn real_recordings_are_repaired_sample_by_sample() {
        let folder = PathBuf::from(std::env::var_os("GAP_REPAIR_DIR").unwrap());
        for (name, hole) in [
            ("God Is a DJ", gap(6_301_275, 1440)),
            ("Empty Shell", gap(5_047_475, 960)),
        ] {
            let broken = load(&folder.join(format!("{name}.flac")));
            let donor = folder.join(format!("{name} (2).flac"));
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("new.part");
            save(&path, &broken);
            let outcome = Plan {
                donor: donor.clone(),
                donor_gaps: Some(Vec::new()),
                gaps: Some(vec![hole]),
            }
            .apply(&path);
            assert_eq!(
                outcome,
                Outcome::Filled {
                    places: 1,
                    frames: hole.frames + LEFTOVER
                }
            );
            let (repaired, whole) = (load(&path), load(&donor));
            // Complete track against the second recording, from the first full second and
            // until one second before the end.
            let probe = 48_000..52_800;
            let shift = only_match(&repaired[probe.clone()], &whole[..62_400]).unwrap() - 48_000;
            let end = repaired.len().min(whole.len() - shift) - 48_000;
            assert!(alike(
                &repaired[48_000..end],
                &whole[48_000 + shift..end + shift]
            ));
            assert!(!alike(
                &broken[48_000..end],
                &whole[48_000 + shift..end + shift]
            ));
        }
    }
}
