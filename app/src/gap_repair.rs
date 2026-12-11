//! Füllt Lücken einer noch nicht veröffentlichten Aufnahme mit den Samples
//! einer früheren Aufnahme desselben Titels.
//!
//! Gemessen am 11-12-2026 an „God Is a DJ“ und „Empty Shell“ (je eine
//! Aufnahme mit und eine ohne Lücke, Aufgabe 113 in
//! `investigation.cany/investigation/handoff.md`):
//! - In einer Lücke fehlen genau so viele Frames, wie Nullframes eingefügt
//!   wurden; der Versatz beider Aufnahmen ist davor und danach gleich.
//! - Die ersten [`LEFTOVER`] Frames hinter den Nullframes sind der Anfang des
//!   verlorenen Stücks und stehen damit an der falschen Stelle.
//! - Außerhalb davon weichen die Aufnahmen höchstens [`MAX_DEVIATION`]
//!   PCM-Stufen voneinander ab.
//!
//! Zwei Aufnahmen derselben Titel-ID können trotzdem verschieden sein
//! (gemessen an „The Sound of Silence (CYRIL Remix)“). Ersetzt wird deshalb
//! nur, wenn beide Seiten der Schadstelle eindeutig und mit demselben Versatz
//! zur früheren Aufnahme passen.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::pcm_file::{self, invalid, Frame};
use crate::process_capture::{Gap, CHANNELS};

/// Frames hinter einer Lücke, die noch zum verlorenen Stück gehören.
pub const LEFTOVER: u64 = 64;
/// Größte Abweichung je Sample zwischen zwei gleichen Aufnahmen, PCM-Stufen.
const MAX_DEVIATION: u16 = 3;
/// Verglichene Frames auf jeder Seite der Schadstelle (100 ms).
const WINDOW: u64 = 4800;
/// Größter geprüfter Versatz der Aufnahmen in Frames (100 ms). Beide beginnen
/// beim ersten Signal; gemessen wurden Versätze von 0 und 942 Frames.
pub const MAX_SHIFT: u64 = 4800;

/// Was für das Füllen gebraucht wird. Die Lücken stehen in Frames der
/// jeweiligen Datei und fehlen, wenn sie nicht vollständig bekannt sind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Frühere, veröffentlichte Aufnahme (FLAC oder WAV); wird nur gelesen.
    pub donor: PathBuf,
    /// Lücken der früheren Aufnahme.
    pub donor_gaps: Option<Vec<Gap>>,
    /// Lücken der neuen Aufnahme, die in der Musik liegen.
    pub gaps: Option<Vec<Gap>>,
}

/// Ergebnis von [`Plan::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    /// Alle Lücken sind gefüllt und zurückgelesen.
    Filled {
        /// Zahl der ersetzten Stellen.
        places: usize,
        /// Zahl der ersetzten Frames.
        frames: u64,
    },
    /// Nichts ersetzt, die Aufnahme ist unverändert; mit Grund.
    Refused(String),
    /// Die Aufnahme ist nach einem Schreibfehler nicht mehr verlässlich.
    Damaged(String),
}

/// Ein Stück der neuen Aufnahme, das ersetzt wird.
struct Patch {
    at: u64,
    frames: Vec<Frame>,
    before: Vec<Frame>,
}

impl Plan {
    /// Füllt alle Lücken der unveröffentlichten WAV `target` oder keine.
    pub fn apply(&self, target: &Path) -> Outcome {
        let patches = match self.patches(target) {
            Ok(patches) => patches,
            Err(reason) => return Outcome::Refused(reason),
        };
        let written = write(target, patches.iter().map(|p| (p.at, &p.frames)))
            .and_then(|()| verify(target, &patches));
        if let Err(error) = written {
            return match write(target, patches.iter().map(|p| (p.at, &p.before))) {
                Ok(()) => Outcome::Refused(format!("Schreiben fehlgeschlagen: {error}")),
                Err(undo) => Outcome::Damaged(format!(
                    "Füllen der Lücken fehlgeschlagen: {error}; nicht zurückgenommen: {undo}"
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
            .ok_or("Die Stellen der Lücken sind nicht vollständig bekannt")?;
        let donor_damage = damage(
            self.donor_gaps
                .as_deref()
                .ok_or("Die Lücken der ersten Aufnahme sind nicht vollständig bekannt")?,
        );
        let damage = damage(gaps);
        let mut near = Vec::new();
        let mut wide = Vec::new();
        for place in &damage {
            let start = place
                .start
                .checked_sub(WINDOW)
                .ok_or("Eine Lücke liegt zu nah am Titelanfang")?;
            near.push(start..place.end + WINDOW);
            wide.push(start.saturating_sub(MAX_SHIFT)..place.end + WINDOW + MAX_SHIFT);
        }
        let own = read_ranges(target, &near).map_err(|e| format!("Aufnahme nicht lesbar: {e}"))?;
        let other = read_ranges(&self.donor, &wide)
            .map_err(|e| format!("Erste Aufnahme nicht lesbar: {e}"))?;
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
                    return Err("Die erste Aufnahme hat an derselben Stelle eine Lücke".into());
                }
                Ok(patch.0)
            })
            .collect()
    }
}

/// Schadstellen zu den Lücken, aufsteigend. Liegen zwei so nah beieinander,
/// dass dazwischen kein Vergleichsfenster passt, werden sie zu einer.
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

/// Ersatz für `place` und dessen Anfang in der früheren Aufnahme. `own` ist
/// die Schadstelle mit je einem Fenster davor und dahinter, `other` der
/// Ausschnitt der früheren Aufnahme ab Frame `other_start`.
fn patch(
    place: &Range<u64>,
    own: &[Frame],
    other_start: u64,
    other: &[Frame],
) -> Result<(Patch, u64), String> {
    let window = WINDOW as usize;
    let length = (place.end - place.start) as usize;
    let after_start = window + length;
    let (Some(before), Some(damaged), Some(after)) = (
        own.get(..window),
        own.get(window..after_start),
        own.get(after_start..after_start + window),
    ) else {
        return Err("Eine Lücke liegt zu nah am Titelende".into());
    };
    let left = only_match(before, other)?;
    let right = only_match(after, other)?;
    if right != left + after_start {
        return Err(
            "Die Aufnahmen sind vor und nach der Lücke verschieden gegeneinander versetzt".into(),
        );
    }
    let frames = other
        .get(left + window..right)
        .ok_or("Das Ersatzstück fehlt in der ersten Aufnahme")?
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

/// Die einzige Stelle in `other`, an der `part` vorkommt. Stille und
/// gleichförmige Töne passen an mehreren Stellen und belegen keinen Versatz.
fn only_match(part: &[Frame], other: &[Frame]) -> Result<usize, String> {
    let mut places = other
        .windows(part.len())
        .enumerate()
        .filter(|(_, candidate)| alike(part, candidate))
        .map(|(index, _)| index);
    match (places.next(), places.next()) {
        (Some(place), None) => Ok(place),
        (None, _) => Err("Beide Aufnahmen stimmen neben der Lücke nicht überein".into()),
        (Some(_), Some(_)) => {
            Err("Der Versatz beider Aufnahmen ist neben der Lücke nicht eindeutig".into())
        }
    }
}

/// Liest aus einer FLAC oder WAV die Frames aller `ranges`. Über das
/// Dateiende hinaus bleiben die Ausschnitte kürzer.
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
            return Err(invalid("zurückgelesene Samples weichen ab"));
        }
    }
    file.sync_all()
}

/// Liest die ersetzten Stellen über den WAV-Leser zurück.
fn verify(target: &Path, patches: &[Patch]) -> io::Result<()> {
    let ranges: Vec<_> = patches
        .iter()
        .map(|p| p.at..p.at + p.frames.len() as u64)
        .collect();
    let stored = read_ranges(target, &ranges)?;
    if stored.iter().eq(patches.iter().map(|p| &p.frames)) {
        Ok(())
    } else {
        Err(invalid("ersetzte Stelle liest sich anders zurück"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rauschen mit festem Startwert, damit jeder Versatz eindeutig ist.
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

    /// Schaden wie gemessen: Nullframes, danach die ersten 64 Frames des
    /// verlorenen Stücks.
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

    /// Wendet den Plan an und liefert Ergebnis und Samples danach. Die
    /// frühere Aufnahme darf sich nie ändern.
    fn run(
        target: &[Frame],
        donor: &[Frame],
        gaps: Option<Vec<Gap>>,
        donor_gaps: Option<Vec<Gap>>,
    ) -> (Outcome, Vec<Frame>) {
        let dir = tempfile::tempdir().unwrap();
        let (path, first) = (dir.path().join("neu.part"), dir.path().join("erste.wav"));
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
        // Die erste Aufnahme beginnt 942 Frames früher und weicht überall um
        // bis zu drei Stufen ab; ihre eigene Lücke liegt woanders.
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
        assert!(alike(&result, &clean), "überall wieder die Musik");
        // Außerhalb der Schadstellen bleibt jedes Sample unverändert.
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
        // Andere Fassung: ein einziges Sample über der Grenze genügt.
        let mut other = clean.clone();
        other[19_000][1] += 4;
        refused(&other, known(), Some(Vec::new()), "stimmen neben der Lücke");
        // Nach der Lücke anders versetzt: Dort wurde Zeit eingefügt.
        let mut shifted = clean.clone();
        shifted.drain(20_100..20_200);
        refused(&shifted, known(), Some(Vec::new()), "verschieden");
        // Beide Aufnahmen an derselben Stelle beschädigt.
        refused(&target, known(), known(), "an derselben Stelle");
        refused(&clean, None, Some(Vec::new()), "nicht vollständig bekannt");
        refused(&clean, known(), None, "ersten Aufnahme sind nicht");
        refused(&clean[..21_000], known(), Some(Vec::new()), "stimmen neben");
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
        assert!(matches!(outcome, Outcome::Refused(text) if text.contains("nicht eindeutig")));
        assert_eq!(result, quiet);
    }

    #[test]
    fn gaps_at_the_edges_and_unreadable_takes_are_refused() {
        let clean = music(30_000);
        for (g, reason) in [
            (gap(100, 480), "Titelanfang"),
            (gap(29_000, 480), "Titelende"),
        ] {
            let (outcome, _) = run(&clean, &clean, Some(vec![g]), Some(Vec::new()));
            assert!(matches!(outcome, Outcome::Refused(text) if text.contains(reason)));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neu.part");
        save(&path, &clean);
        let outcome = Plan {
            donor: dir.path().join("gelöscht.flac"),
            donor_gaps: Some(Vec::new()),
            gaps: Some(vec![gap(20_000, 480)]),
        }
        .apply(&path);
        assert!(matches!(outcome, Outcome::Refused(text) if text.contains("nicht lesbar")));
    }

    /// Echte Aufnahmen: `GAP_REPAIR_DIR` enthält `God Is a DJ.flac` und
    /// `Empty Shell.flac` (mit Lücke) sowie beide als „ (2)“ (ohne Lücke im
    /// Titel). Die Dateien werden nur gelesen.
    #[test]
    #[ignore = "braucht echte Aufnahmen in GAP_REPAIR_DIR"]
    fn real_recordings_are_repaired_sample_by_sample() {
        let folder = PathBuf::from(std::env::var_os("GAP_REPAIR_DIR").unwrap());
        for (name, hole) in [
            ("God Is a DJ", gap(6_301_275, 1440)),
            ("Empty Shell", gap(5_047_475, 960)),
        ] {
            let broken = load(&folder.join(format!("{name}.flac")));
            let donor = folder.join(format!("{name} (2).flac"));
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("neu.part");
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
            // Ganzer Titel gegen die zweite Aufnahme, ab der ersten vollen
            // Sekunde und bis eine Sekunde vor dem Ende.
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
