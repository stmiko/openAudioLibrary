//! Information from `MusicBrainz` and cover from the cover art archive; if `MusicBrainz` is
//! not reachable, text information from the iTunes Search API.
//!
//! Rules of the services (`MusicBrainz` documentation "`MusicBrainz` API" and "Rate
//! Limiting", Cover Art Archive "API"): no key, but a user agent with name, version and
//! contact; at most one request per second to `MusicBrainz`; in case of overload, the server
//! responds with 503.
//!
//! iTunes Search API (Apple, “iTunes Search API”, Notes): no key, about 20 requests per
//! minute. The cover comes via the image address of the hit (`artworkUrl100`) in 500 pixels.

#![forbid(unsafe_code)]

use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use serde_json::Value;

use super::fields::Picture;
use crate::app_log::{self, Area};
use crate::{tr, trf};

const USER_AGENT: &str = concat!(
    "openAudioLibrary/",
    env!("CARGO_PKG_VERSION"),
    " ( contributors@github.com )"
);
const MUSICBRAINZ: &str = "musicbrainz.org";
const COVER_ARCHIVE: &str = "coverartarchive.org";
const ITUNES: &str = "itunes.apple.com";

/// The upper limit of an answer; the measured search for five recordings had about 7 kB, a
/// cover with 500 pixels about 41 kB.
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

/// Searched for recordings per request; each brings its releases.
const RECORDINGS: u8 = 10;

/// Maximum number of hits displayed (recording and release).
const MAX_CANDIDATES: usize = 30;

/// Distance between two requests to `MusicBrainz`.
const SPACING: Duration = Duration::from_secs(1);

/// Attempts per request while the server answers 503. Measured on 12-12-2026 in the app
/// log: a busy `MusicBrainz` still refused four of five searches after 34 seconds of retries,
/// while iTunes answered in under half a second, so the search moves on after three attempts.
const ATTEMPTS: u32 = 3;

/// Pause before a new attempt; the server called `Retry-After: 1`.
const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// Distance between two requests to iTunes: 20 requests per minute.
const ITUNES_SPACING: Duration = Duration::from_secs(3);

/// Searched for track per request to iTunes (allowed are 1 to 200).
const ITUNES_LIMIT: usize = 25;

/// Edge length of the retrieved cover. 500 pixels remain below the limit of the history
/// display (1024 pixels); 250, 500 and 1200 are offered.
const COVER_SIZE: &str = "500";

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_ITUNES: Mutex<Option<Instant>> = Mutex::new(None);

/// Where a hit came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    MusicBrainz,
    Itunes,
}

impl Source {
    /// Name of the service as shown in the dialog and the status line.
    pub const fn label(self) -> &'static str {
        match self {
            Self::MusicBrainz => "MusicBrainz",
            Self::Itunes => "iTunes",
        }
    }
}

/// Steps of an ongoing retrieval so that the window can show them.
#[derive(Clone)]
pub struct Progress {
    steps: Arc<Mutex<Vec<String>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Progress {
    /// `wake` is called after each new step, for example to redraw.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            steps: Arc::default(),
            wake: Arc::new(wake),
        }
    }

    /// Hang on one step; `text` builds it, once in English for the log.
    pub fn step<T: Into<String>>(&self, text: impl Fn() -> T) {
        app_log::debug(
            Area::Output,
            format!("Tag editor: {}", crate::i18n::in_english(|| text().into())),
        );
        let text = text().into();
        self.steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text);
        (self.wake)();
    }

    /// All previous steps, the latest last.
    pub fn steps(&self) -> Vec<String> {
        self.steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A recording on a release. For iTunes results, the `MusicBrainz` identifiers are empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub source: Source,
    pub recording: String,
    pub release: String,
    pub release_group: Option<String>,
    pub artist_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub year: Option<String>,
    /// “n/total” on the medium of the release.
    pub track: Option<String>,
    /// Match according to `MusicBrainz`, 0 to 100; iTunes does not name any.
    pub score: u8,
    /// Genre that already came with the search (only iTunes).
    pub genre: Option<String>,
    /// Cover address (iTunes only).
    pub artwork: Option<String>,
}

/// Result of a search.
#[derive(Debug)]
pub struct Hits {
    pub candidates: Vec<Candidate>,
    /// Why was iTunes asked instead of `MusicBrainz`?
    pub fallback: Option<String>,
}

/// What is called up only after the choice of a hit.
#[derive(Clone, Debug, Default)]
pub struct Details {
    /// The genre with the most voices and where it came from.
    pub genre: Option<(String, &'static str)>,
    pub cover: Option<Picture>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Percentage encoding for a value in the query: Only the non-reserved characters remain,
/// everything is encoded as UTF-8 bytes (RFC 3986, sections 2.1 and 2.3).
fn percent_encode(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// A search term as a phrase in the Lucene syntax of search. In a phrase, only `\` and `"`
/// need to be masked with `\` (Apache Lucene, “Query Parser Syntax”, Escaping Special
/// Characters).
fn phrase(field: &str, text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        if matches!(c, '\\' | '"') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    format!("{field}:\"{escaped}\"")
}

/// Path of search for `title` and `artist`; blank details are omitted.
fn search_path(title: &str, artist: &str) -> Option<String> {
    let parts: Vec<String> = [("recording", title.trim()), ("artist", artist.trim())]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(field, text)| phrase(field, text))
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "/ws/2/recording?query={}&fmt=json&limit={RECORDINGS}",
        percent_encode(&parts.join(" AND "))
    ))
}

/// `MusicBrainz` identifiers are UUIDs; only those come in a path.
fn is_mbid(id: &str) -> bool {
    id.len() == 36
        && id.chars().enumerate().all(|(index, c)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Artist names with join phrases, such as “A feat. B”.
fn credit(value: &Value) -> Option<String> {
    use std::fmt::Write as _;
    let mut joined = String::new();
    for part in array(value, "artist-credit") {
        let name = part.get("name").and_then(Value::as_str).unwrap_or_default();
        let join = part
            .get("joinphrase")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let _ = write!(joined, "{name}{join}");
    }
    let joined = joined.trim();
    (!joined.is_empty()).then(|| joined.to_owned())
}

/// The year from a date ‘YYYY’, ‘YYYY-MM’ or ‘YYYY-MM-DD’.
fn year(date: Option<&str>) -> Option<String> {
    let year = date?.get(..4)?;
    year.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| year.to_owned())
}

/// Position and track number of the first medium on which the recording is located.
/// `track-offset` counts from zero.
fn track(release: &Value) -> Option<String> {
    let medium = array(release, "media").first()?;
    let offset = medium.get("track-offset")?.as_u64()?;
    let total = medium.get("track-count")?.as_u64()?;
    let number = offset.checked_add(1)?;
    (number <= total && u16::try_from(total).is_ok()).then(|| format!("{number}/{total}"))
}

/// Read the answer of the search.
///
/// # Errors
///
/// No JSON or List `recordings`.
pub fn parse_search(body: &[u8]) -> io::Result<Vec<Candidate>> {
    let root: Value = serde_json::from_slice(body).map_err(|error| {
        invalid(trf!(
            "Antwort von MusicBrainz ist kein JSON: {error}",
            "Response from MusicBrainz is not JSON: {error}"
        ))
    })?;
    let recordings = root
        .get("recordings")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            invalid(tr!(
                "Antwort von MusicBrainz ohne Aufnahmen",
                "Response from MusicBrainz without recordings"
            ))
        })?;
    let mut candidates = Vec::new();
    for recording in recordings {
        let (Some(id), Some(title)) = (text(recording, "id"), text(recording, "title")) else {
            continue;
        };
        if !is_mbid(id) {
            continue;
        }
        let artist = credit(recording).unwrap_or_default();
        let artist_id = array(recording, "artist-credit")
            .first()
            .and_then(|part| part.get("artist"))
            .and_then(|artist| text(artist, "id"))
            .filter(|id| is_mbid(id))
            .map(str::to_owned);
        let score = recording
            .get("score")
            .and_then(Value::as_u64)
            .and_then(|score| u8::try_from(score.min(100)).ok())
            .unwrap_or_default();
        let first_release = text(recording, "first-release-date");
        for release in array(recording, "releases") {
            let Some(release_id) = text(release, "id").filter(|id| is_mbid(id)) else {
                continue;
            };
            candidates.push(Candidate {
                source: Source::MusicBrainz,
                recording: id.to_owned(),
                release: release_id.to_owned(),
                release_group: release
                    .get("release-group")
                    .and_then(|group| text(group, "id"))
                    .filter(|id| is_mbid(id))
                    .map(str::to_owned),
                artist_id: artist_id.clone(),
                title: title.to_owned(),
                artist: artist.clone(),
                album: text(release, "title").map(str::to_owned),
                year: year(text(release, "date")).or_else(|| year(first_release)),
                track: track(release),
                score,
                genre: None,
                artwork: None,
            });
        }
    }
    candidates.truncate(MAX_CANDIDATES);
    Ok(candidates)
}

/// The genre with the most voices; in the case of tie, the alphabetically first, so that the
/// result does not depend on the order of the answer.
///
/// # Errors
///
/// No JSON.
pub fn parse_top_genre(body: &[u8]) -> io::Result<Option<String>> {
    let root: Value = serde_json::from_slice(body).map_err(|error| {
        invalid(trf!(
            "Antwort von MusicBrainz ist kein JSON: {error}",
            "Response from MusicBrainz is not JSON: {error}"
        ))
    })?;
    Ok(array(&root, "genres")
        .iter()
        .filter_map(|genre| {
            let name = text(genre, "name")?;
            let count = genre
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            Some((count, name))
        })
        .min_by(|(a_count, a_name), (b_count, b_name)| {
            b_count.cmp(a_count).then_with(|| a_name.cmp(b_name))
        })
        .map(|(_, name)| name.to_owned()))
}

/// A request to `MusicBrainz` at a distance from the previous one; at 503, [`RETRY_PAUSE`]
/// is asked again, at most [`ATTEMPTS`] times. If the server requires a longer break with
/// `Retry-After`, it will not be asked again.
fn musicbrainz(path: &str, progress: &Progress) -> io::Result<Vec<u8>> {
    for attempt in 1..=ATTEMPTS {
        {
            let mut last = LAST_REQUEST.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(wait) = last.and_then(|last| SPACING.checked_sub(last.elapsed())) {
                std::thread::sleep(wait);
            }
            *last = Some(Instant::now());
        }
        let response = crate::https::get(MUSICBRAINZ, path, USER_AGENT, MAX_RESPONSE)?;
        match response.status {
            200 => return Ok(response.body),
            // A longer pause than ours would hold the search up; iTunes is asked instead of
            // waiting.
            503 if attempt < ATTEMPTS
                && response
                    .retry_after
                    .is_none_or(|seconds| u64::from(seconds) <= RETRY_PAUSE.as_secs()) =>
            {
                progress.step(|| {
                    trf!(
                        "MusicBrainz ausgelastet, Versuch {} von {ATTEMPTS} …",
                        "MusicBrainz busy, attempt {} of {ATTEMPTS} …",
                        attempt + 1
                    )
                });
                std::thread::sleep(RETRY_PAUSE);
            }
            503 => break,
            status => {
                return Err(io::Error::other(trf!(
                    "MusicBrainz antwortet mit Status {status}",
                    "MusicBrainz responds with status {status}"
                )))
            }
        }
    }
    Err(io::Error::other(tr!(
        "MusicBrainz is busy right now",
        "MusicBrainz is busy right now"
    )))
}

/// path of the iTunes search for `title` and `artist`; blank details are omitted. `term` is
/// a free search text; `entity=song` only delivers track.
fn itunes_path(title: &str, artist: &str) -> Option<String> {
    let term = [title.trim(), artist.trim()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!term.is_empty()).then(|| {
        format!(
            "/search?term={}&media=music&entity=song&limit={ITUNES_LIMIT}",
            percent_encode(&term)
        )
    })
}

/// Read the answer from the iTunes search. Field names as in Apple’s “iTunes Search API” and
/// measured on 12-12-2026 (`tests/tag_editor/itunes-search.json`).
///
/// # Errors
///
/// No JSON or List `results`.
pub fn parse_itunes(body: &[u8]) -> io::Result<Vec<Candidate>> {
    let root: Value = serde_json::from_slice(body).map_err(|error| {
        invalid(trf!(
            "Antwort von iTunes ist kein JSON: {error}",
            "Response from iTunes is not JSON: {error}"
        ))
    })?;
    let results = root
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            invalid(tr!(
                "Antwort von iTunes ohne Ergebnisliste",
                "Response from iTunes without result list"
            ))
        })?;
    let mut candidates = Vec::new();
    for result in results {
        if text(result, "wrapperType") != Some("track") || text(result, "kind") != Some("song") {
            continue;
        }
        let (Some(title), Some(artist)) = (text(result, "trackName"), text(result, "artistName"))
        else {
            continue;
        };
        let number = result.get("trackNumber").and_then(Value::as_u64);
        let total = result.get("trackCount").and_then(Value::as_u64);
        let track = match (number, total) {
            (Some(number), Some(total))
                if (1..=total).contains(&number) && u16::try_from(total).is_ok() =>
            {
                Some(format!("{number}/{total}"))
            }
            _ => None,
        };
        candidates.push(Candidate {
            source: Source::Itunes,
            recording: result
                .get("trackId")
                .and_then(Value::as_u64)
                .map(|id| id.to_string())
                .unwrap_or_default(),
            release: String::new(),
            release_group: None,
            artist_id: None,
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: text(result, "collectionName").map(str::to_owned),
            year: year(text(result, "releaseDate")),
            track,
            score: 0,
            genre: text(result, "primaryGenreName").map(str::to_owned),
            artwork: text(result, "artworkUrl100").map(artwork_url),
        });
    }
    candidates.truncate(MAX_CANDIDATES);
    Ok(candidates)
}

/// The size of the iTunes cover. Measured on 12-12-2026: The address in `artworkUrl100` ends
/// on `/100x100bb.jpg`; with `/500x500bb.jpg`, the same server delivers a JPEG with 500 ×
/// 500 pixels, the size of the cover from the Cover Art Archive. Other addresses remain
/// unchanged.
fn artwork_url(url100: &str) -> String {
    url100
        .strip_suffix("/100x100bb.jpg")
        .map_or_else(|| url100.to_owned(), |base| format!("{base}/500x500bb.jpg"))
}

/// Shares a cover address of iTunes in Host and Path. Only HTTPS and the image server
/// `*.mzstatic.com` (measured: `is1-ssl.mzstatic.com`) are retrieved.
fn artwork_location(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let allowed = host.strip_suffix(".mzstatic.com").is_some_and(|name| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    allowed.then_some((host, path))
}

/// Loads the cover of an iTunes hit; `None` if there is none.
fn itunes_cover(candidate: &Candidate) -> io::Result<Option<Picture>> {
    let Some(url) = &candidate.artwork else {
        return Ok(None);
    };
    let (host, path) = artwork_location(url).ok_or_else(|| {
        invalid(trf!(
            "Unerwartete Coveradresse von iTunes: {url}",
            "Unexpected cover address from iTunes: {url}"
        ))
    })?;
    let response = crate::https::get(host, path, USER_AGENT, MAX_RESPONSE)?;
    match response.status {
        200 => Picture::from_file_bytes(response.body).map(Some),
        404 => Ok(None),
        status => Err(io::Error::other(trf!(
            "iTunes-Cover: Server antwortet mit Status {status}",
            "iTunes cover: server responds with status {status}"
        ))),
    }
}

/// A request to iTunes with at least [`ITUNES_SPACING`] distance.
fn itunes(path: &str) -> io::Result<Vec<u8>> {
    {
        let mut last = LAST_ITUNES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(wait) = last.and_then(|last| ITUNES_SPACING.checked_sub(last.elapsed())) {
            std::thread::sleep(wait);
        }
        *last = Some(Instant::now());
    }
    let response = crate::https::get(ITUNES, path, USER_AGENT, MAX_RESPONSE)?;
    match response.status {
        200 => Ok(response.body),
        status => Err(io::Error::other(trf!(
            "iTunes antwortet mit Status {status}",
            "iTunes responds with status {status}"
        ))),
    }
}

/// Seek recordings for track and artist at `MusicBrainz`. If the service is unavailable or
/// busy, search iTunes.
///
/// # Errors
///
/// Both data empty, or both services fail.
pub fn search(title: &str, artist: &str, progress: &Progress) -> io::Result<Hits> {
    search_with(
        title,
        artist,
        progress,
        |path| musicbrainz(path, progress),
        itunes,
    )
}

/// [`search`] with the two requests passed in, so tests can replace them.
fn search_with(
    title: &str,
    artist: &str,
    progress: &Progress,
    musicbrainz: impl FnOnce(&str) -> io::Result<Vec<u8>>,
    itunes: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> io::Result<Hits> {
    let path = search_path(title, artist).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("Titel oder Künstler angeben", "Enter title or artist"),
        )
    })?;
    app_log::info(Area::Output, "Tag editor: searching MusicBrainz");
    progress.step(|| tr!("Suche bei MusicBrainz …", "Searching MusicBrainz …"));
    let failure = match musicbrainz(&path).and_then(|body| parse_search(&body)) {
        Ok(candidates) => {
            app_log::info(
                Area::Output,
                format!("Tag editor: {} hits from MusicBrainz", candidates.len()),
            );
            progress.step(|| {
                trf!(
                    "{} Treffer von MusicBrainz",
                    "{} hits from MusicBrainz",
                    candidates.len()
                )
            });
            return Ok(Hits {
                candidates,
                fallback: None,
            });
        }
        Err(error) => error,
    };
    app_log::info(
        Area::Output,
        format!("Tag editor: MusicBrainz not available ({failure}), searching iTunes"),
    );
    progress.step(|| {
        trf!(
            "{failure}. Suche bei iTunes …",
            "{failure}. Searching iTunes …"
        )
    });
    let path = itunes_path(title, artist).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("Titel oder Künstler angeben", "Enter title or artist"),
        )
    })?;
    match itunes(&path).and_then(|body| parse_itunes(&body)) {
        Ok(candidates) => {
            app_log::info(
                Area::Output,
                format!("Tag editor: {} hits from iTunes", candidates.len()),
            );
            progress.step(|| {
                trf!(
                    "{} Treffer von iTunes",
                    "{} hits from iTunes",
                    candidates.len()
                )
            });
            Ok(Hits {
                candidates,
                fallback: Some(failure.to_string()),
            })
        }
        Err(error) => {
            app_log::info(
                Area::Output,
                format!("Tag editor: iTunes search failed: {error}"),
            );
            Err(io::Error::other(format!(
                "MusicBrainz: {failure} – iTunes: {error}"
            )))
        }
    }
}

/// The genre with the most votes for `candidate` and where it came from: the first of
/// recording, release, release group and artist that has genres at `MusicBrainz`.
fn musicbrainz_genre(
    candidate: &Candidate,
    progress: &Progress,
) -> io::Result<Option<(String, &'static str)>> {
    let sources = [
        (
            "recording",
            Some(&candidate.recording),
            tr!("Aufnahme", "recording"),
        ),
        ("release", Some(&candidate.release), "Release"),
        (
            "release-group",
            candidate.release_group.as_ref(),
            tr!("Release-Gruppe", "release group"),
        ),
        (
            "artist",
            candidate.artist_id.as_ref(),
            tr!("Künstler", "artist"),
        ),
    ];
    for (entity, id, label) in sources {
        let Some(id) = id.filter(|id| is_mbid(id)) else {
            continue;
        };
        progress.step(|| {
            trf!(
                "Frage Genre bei MusicBrainz ab ({label}) …",
                "Asking MusicBrainz for the genre ({label}) …"
            )
        });
        let body = musicbrainz(
            &format!("/ws/2/{entity}/{id}?inc=genres&fmt=json"),
            progress,
        )?;
        if let Some(name) = parse_top_genre(&body)? {
            return Ok(Some((name, label)));
        }
    }
    Ok(None)
}

/// Genre and cover for the selected hit. The genre comes from the first place with genres in
/// the order of recording, release, release group, artist; the cover from the release,
/// otherwise from the release group.
///
/// # Errors
///
/// Network error, an unreadable response or an inappropriate image.
pub fn details(candidate: &Candidate, progress: &Progress) -> io::Result<Details> {
    if candidate.source == Source::Itunes {
        // The text came with the search; only the cover is still missing.
        progress.step(|| tr!("Lade Cover von iTunes …", "Loading cover from iTunes …"));
        let cover = itunes_cover(candidate)?;
        app_log::info(
            Area::Output,
            format!(
                "Tag editor: details from iTunes, cover {}",
                if cover.is_some() { "found" } else { "none" }
            ),
        );
        progress.step(|| {
            if cover.is_some() {
                tr!("Cover von iTunes geladen", "Cover loaded from iTunes")
            } else {
                tr!("iTunes hat kein Cover", "iTunes has no cover")
            }
        });
        return Ok(Details {
            genre: candidate.genre.clone().map(|name| (name, "iTunes")),
            cover,
        });
    }
    let genre = musicbrainz_genre(candidate, progress)?;
    let mut cover = None;
    for (entity, id) in [
        ("release", Some(&candidate.release)),
        ("release-group", candidate.release_group.as_ref()),
    ] {
        let Some(id) = id.filter(|id| is_mbid(id)) else {
            continue;
        };
        progress.step(|| {
            trf!(
                "Lade Cover vom Cover Art Archive ({}) …",
                "Loading cover from the Cover Art Archive ({}) …",
                if entity == "release" {
                    "Release"
                } else {
                    tr!("Release-Gruppe", "release group")
                }
            )
        });
        let path = format!("/{entity}/{id}/front-{COVER_SIZE}");
        let response = crate::https::get(COVER_ARCHIVE, &path, USER_AGENT, MAX_RESPONSE)?;
        match response.status {
            200 => {
                cover = Some(Picture::from_file_bytes(response.body)?);
                break;
            }
            // No front cover was chosen.
            404 => {}
            status => {
                return Err(io::Error::other(trf!(
                    "Cover Art Archive antwortet mit Status {status}",
                    "Cover Art Archive responds with status {status}"
                )))
            }
        }
    }
    app_log::info(
        Area::Output,
        format!(
            "Tag editor: details from MusicBrainz, genre {}, cover {}",
            if genre.is_some() { "found" } else { "none" },
            if cover.is_some() { "found" } else { "none" }
        ),
    );
    progress.step(|| {
        trf!(
            "Fertig: {}, {}",
            "Done: {}, {}",
            genre.as_ref().map_or_else(
                || tr!("kein Genre", "no genre").to_owned(),
                |(name, _)| trf!("Genre {name}", "genre {name}")
            ),
            if cover.is_some() {
                tr!("Cover geladen", "cover loaded")
            } else {
                tr!("kein Cover", "no cover")
            }
        )
    });
    Ok(Details { genre, cover })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/tag_editor")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn search_lists_every_release_with_position_and_year() {
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            u8,
        );
        let candidates = parse_search(&fixture("musicbrainz-search.json")).unwrap();
        let summary: Vec<Row> = candidates
            .iter()
            .map(|c| {
                (
                    c.title.as_str(),
                    c.album.as_deref(),
                    c.year.as_deref(),
                    c.track.as_deref(),
                    c.score,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "Empty Shell",
                    Some("Split CD"),
                    Some("2020"),
                    Some("12/16"),
                    100
                ),
                // Without a date on the release, this applies to the first release.
                (
                    "Empty Shell",
                    Some("Infrarouge"),
                    Some("2019"),
                    Some("4/10"),
                    100
                ),
                (
                    "Empty Shell",
                    Some("Infrarouge"),
                    Some("2019"),
                    Some("4/10"),
                    100
                ),
                (
                    "Empty Shell (live)",
                    Some("Sainte Rave"),
                    Some("2021"),
                    Some("6/8"),
                    93
                ),
            ]
        );
        let first = &candidates[0];
        assert_eq!(first.artist, "Minuit Machine");
        assert_eq!(
            first.artist_id.as_deref(),
            Some("2e65e357-b0e0-4d7a-91a6-c4999bcf2795")
        );
        assert_eq!(
            candidates[1].release_group.as_deref(),
            Some("758995c8-3d76-4c05-9633-e8da7e97d5fd")
        );
    }

    #[test]
    fn broken_answers_are_errors_not_empty_results() {
        assert!(parse_search(b"<html>").is_err());
        assert!(parse_search(br#"{"error":"busy"}"#).is_err());
        assert_eq!(parse_search(br#"{"recordings":[]}"#).unwrap(), []);
        // Identifiers that are not UUID never get into a path.
        let odd = br#"{"recordings":[{"id":"../x","title":"T","releases":[{"id":"1"}]}]}"#;
        assert_eq!(parse_search(odd).unwrap(), []);
    }

    #[test]
    fn top_genre_has_most_votes_and_ties_are_alphabetical() {
        // Measured: all three genres with one voice.
        let genre = parse_top_genre(&fixture("musicbrainz-release-group-genres.json")).unwrap();
        assert_eq!(genre.as_deref(), Some("coldwave"));
        let voted =
            br#"{"genres":[{"name":"b","count":2},{"name":"c","count":5},{"name":"a","count":5}]}"#;
        assert_eq!(parse_top_genre(voted).unwrap().as_deref(), Some("a"));
        assert_eq!(parse_top_genre(br#"{"genres":[]}"#).unwrap(), None);
    }

    #[test]
    fn query_is_a_quoted_and_encoded_phrase() {
        assert_eq!(search_path(" ", ""), None);
        assert_eq!(
            search_path("Say \"Hi\" \\ ok", "Bebe Rexha & David").unwrap(),
            "/ws/2/recording?query=recording%3A%22Say%20%5C%22Hi%5C%22%20%5C%5C%20ok%22%20AND%20\
             artist%3A%22Bebe%20Rexha%20%26%20David%22&fmt=json&limit=10"
        );
        assert_eq!(
            search_path("Café", "").unwrap(),
            "/ws/2/recording?query=recording%3A%22Caf%C3%A9%22&fmt=json&limit=10"
        );
    }

    #[test]
    fn itunes_hits_carry_text_genre_and_no_identifiers() {
        let candidates = parse_itunes(&fixture("itunes-search.json")).unwrap();
        let summary: Vec<_> = candidates
            .iter()
            .map(|c| {
                (
                    c.title.as_str(),
                    c.artist.as_str(),
                    c.album.as_deref(),
                    c.year.as_deref(),
                    c.track.as_deref(),
                    c.genre.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "Empty Shell",
                    "Minuit Machine",
                    Some("Infrarouge"),
                    Some("2019"),
                    Some("4/10"),
                    Some("Electronic")
                ),
                (
                    "Empty Shell (Live)",
                    "Minuit Machine",
                    Some("Sainte Rave (Live)"),
                    Some("2021"),
                    Some("6/8"),
                    Some("Electronic")
                ),
            ]
        );
        for candidate in &candidates {
            assert_eq!(candidate.source, Source::Itunes);
            assert!(candidate.release.is_empty() && candidate.release_group.is_none());
        }
        assert_eq!(
            candidates[0].artwork.as_deref(),
            Some(
                "https://is1-ssl.mzstatic.com/image/thumb/Music211/v4/eb/96/dd/\
                 eb96dded-5b5e-8e1e-f2b6-03d0e0fea932/10213.jpg/500x500bb.jpg"
            )
        );
        assert_eq!(
            artwork_location(candidates[0].artwork.as_deref().unwrap()).map(|(host, _)| host),
            Some("is1-ssl.mzstatic.com")
        );
        // Only HTTPS from Apple's image servers is fetched.
        for url in [
            "http://is1-ssl.mzstatic.com/a.jpg",
            "https://example.com/a.jpg",
            "https://mzstatic.com.example.com/a.jpg",
            "https://.mzstatic.com/a.jpg",
            "https://is1-ssl.mzstatic.com",
        ] {
            assert_eq!(artwork_location(url), None, "{url}");
        }
        assert_eq!(
            artwork_url("https://x.mzstatic.com/a.png"),
            "https://x.mzstatic.com/a.png"
        );
        assert!(parse_itunes(b"<html>").is_err());
        assert_eq!(
            parse_itunes(br#"{"resultCount":0,"results":[]}"#).unwrap(),
            []
        );
        assert_eq!(
            itunes_path("Café", " A&B ").unwrap(),
            "/search?term=Caf%C3%A9%20A%26B&media=music&entity=song&limit=25"
        );
        assert_eq!(itunes_path(" ", ""), None);
    }

    #[test]
    fn itunes_is_asked_only_when_musicbrainz_fails() {
        let busy = || Err(io::Error::other("MusicBrainz is busy right now"));
        let progress = Progress::new(|| {});
        let hits = search_with(
            "Empty Shell",
            "Minuit Machine",
            &progress,
            |_| busy(),
            |path| {
                assert!(path.starts_with("/search?term=Empty%20Shell%20Minuit%20Machine&"));
                Ok(fixture("itunes-search.json"))
            },
        )
        .unwrap();
        assert_eq!(hits.candidates.len(), 2);
        assert_eq!(
            hits.fallback.as_deref(),
            Some("MusicBrainz is busy right now")
        );
        assert_eq!(
            progress.steps(),
            [
                "Searching MusicBrainz …",
                "MusicBrainz is busy right now. Searching iTunes …",
                "2 hits from iTunes"
            ]
        );

        let hits = search_with(
            "Empty Shell",
            "Minuit Machine",
            &Progress::new(|| {}),
            |_| Ok(fixture("musicbrainz-search.json")),
            |_| panic!("iTunes must not be asked"),
        )
        .unwrap();
        assert!(hits.fallback.is_none());
        assert!(hits
            .candidates
            .iter()
            .all(|c| c.source == Source::MusicBrainz));

        let error = search_with(
            "Empty Shell",
            "",
            &Progress::new(|| {}),
            |_| busy(),
            |_| Err(io::Error::other("iTunes answers with status 403")),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("busy") && error.contains("403"), "{error}");
    }

    #[test]
    fn only_uuids_count_as_identifiers() {
        assert!(is_mbid("758995c8-3d76-4c05-9633-e8da7e97d5fd"));
        assert!(!is_mbid("758995c8-3d76-4c05-9633-e8da7e97d5f"));
        assert!(!is_mbid("758995c8/3d76-4c05-9633-e8da7e97d5fd"));
    }

    /// Ask the real services; just start by hand.
    #[test]
    #[ignore = "needs network access to MusicBrainz and the Cover Art Archive"]
    fn live_search_and_details() {
        let candidates = search("Empty Shell", "Minuit Machine", &Progress::new(|| {}))
            .unwrap()
            .candidates;
        let infrarouge = candidates
            .iter()
            .find(|c| c.album.as_deref() == Some("Infrarouge") && c.year.is_some())
            .unwrap();
        assert_eq!(infrarouge.track.as_deref(), Some("4/10"));
        let details = details(infrarouge, &Progress::new(|| {})).unwrap();
        println!("{:?}", details.genre);
        assert!(details.genre.is_some());
        let cover = details.cover.unwrap();
        assert_eq!(cover.dimensions().unwrap().0, 500);
    }

    /// Asks for the real iTunes search; just start by hand.
    #[test]
    #[ignore = "needs network access to itunes.apple.com"]
    fn live_itunes_search() {
        let path = itunes_path("Empty Shell", "Minuit Machine").unwrap();
        let candidates = parse_itunes(&itunes(&path).unwrap()).unwrap();
        println!("{candidates:#?}");
        let infrarouge = candidates
            .iter()
            .find(|c| {
                c.album.as_deref() == Some("Infrarouge") && c.track.as_deref() == Some("4/10")
            })
            .unwrap();
        let details = details(infrarouge, &Progress::new(|| {})).unwrap();
        assert_eq!(details.genre, Some(("Electronic".to_owned(), "iTunes")));
        let (width, height, _) = details.cover.unwrap().dimensions().unwrap();
        assert_eq!((width, height), (500, 500));
    }
}
