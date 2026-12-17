//! Looking an album up on MusicBrainz, like a media server's "Identify":
//! the releases that could be it, each with your songs matched to its
//! tracks and the details it would give them. Nothing is written here: the
//! page turns a chosen release into a tag edit plan, approved as any other.
//!
//! MusicBrainz asks for at most one request a second and a User-Agent
//! naming the program; answers are kept for a week, so looking the same
//! album up again asks nothing.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub const DEFAULT_URL: &str = "https://musicbrainz.org/ws/2";
const AGENT: &str = concat!("Aoede/", env!("CARGO_PKG_VERSION"), " ( https://github.com/crome1394/aoede )");
const CACHE_SECONDS: i64 = 7 * 24 * 3600;
/// MusicBrainz's "Various Artists".
const VARIOUS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";
/// A song's length may differ this much from the release's and still match.
pub const LENGTH_SLACK_MS: i64 = 3000;
/// Releases read in full (one request each) for one search.
const DETAILED: usize = 5;

/// When the last request went out, for every lookup in the process.
static LAST: StdMutex<Option<Instant>> = StdMutex::new(None);

/// Where to ask, and the database for the cache. The database is locked
/// only to read and write the cache, never while waiting for an answer.
pub struct Source<'a> {
    pub base: &'a str,
    pub db: &'a parking_lot::Mutex<Connection>,
}

impl Source<'_> {
    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut url = format!("{}/{path}?fmt=json", self.base.trim_end_matches('/'));
        for (k, v) in query {
            url.push('&');
            url.push_str(k);
            url.push('=');
            url.push_str(&encode(v));
        }
        let now = crate::db::now();
        let cached: Option<String> = self
            .db
            .lock()
            .query_row("SELECT body FROM lookup_cache WHERE url = ?1 AND at > ?2", params![url, now - CACHE_SECONDS], |r| r.get(0))
            .optional()?;
        if let Some(body) = cached {
            return Ok(serde_json::from_str(&body)?);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
        // MusicBrainz turns away some requests when busy: try a few times.
        for attempt in 1..=5u64 {
            {
                // One request a second, whoever asks.
                let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(at) = *last {
                    let wait = Duration::from_millis(1100).saturating_sub(at.elapsed());
                    std::thread::sleep(wait);
                }
                *last = Some(Instant::now());
            }
            match agent.get(&url).header("User-Agent", AGENT).call() {
                Ok(mut answer) => {
                    let body = answer.body_mut().read_to_string().context("reading MusicBrainz's answer")?;
                    let value: Value = serde_json::from_str(&body).context("MusicBrainz's answer was not JSON")?;
                    self.db.lock().execute(
                        "INSERT INTO lookup_cache (url, body, at) VALUES (?1, ?2, ?3)
                         ON CONFLICT (url) DO UPDATE SET body = excluded.body, at = excluded.at",
                        params![url, body, now],
                    )?;
                    return Ok(value);
                }
                // Busy (or asked too often): wait and try again.
                Err(ureq::Error::StatusCode(503)) => std::thread::sleep(Duration::from_secs(1 + attempt)),
                Err(ureq::Error::StatusCode(404)) => bail!("MusicBrainz has no such release"),
                Err(e) => bail!("could not reach MusicBrainz: {e}"),
            }
        }
        bail!("MusicBrainz is busy right now; try again in a minute")
    }
}

/// Percent-encoding for a query value.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A phrase for MusicBrainz's search (Lucene): quoted, quotes escaped.
fn phrase(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A name as said, from the way some files sort it: "Beatles, The" is
/// "The Beatles".
fn natural(name: &str) -> String {
    for article in ["The", "A", "An"] {
        if let Some(rest) = name.strip_suffix(&format!(", {article}")) {
            return format!("{article} {rest}");
        }
    }
    name.to_string()
}

/// Takes cached answers older than a week out.
pub fn tidy(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM lookup_cache WHERE at <= ?1", [crate::db::now() - CACHE_SECONDS])?;
    Ok(())
}

/// One of your songs, as the lookup sees it.
#[derive(Debug, Clone)]
pub struct Song {
    pub id: i64,
    pub title: String,
    pub duration_ms: i64,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    /// What its tags say now, in an edit's terms (see `retag`).
    pub current: Map<String, Value>,
}

/// The songs, in the order given; unknown ids are left out.
pub fn songs(conn: &Connection, ids: &[i64]) -> Result<Vec<Song>> {
    let mut stmt = conn.prepare(
        "SELECT id, coalesce(title, guess_title, ''), coalesce(duration_ms, 0), track_no, disc_no,
                title, artist, album, album_artist, year, track_total, disc_total, compilation,
                mb_recording_id, mb_track_id, mb_album_id, mb_artist_id, mb_album_artist_id, path, genre
         FROM tracks WHERE id = ?1 AND status = 'ok'",
    )?;
    let mut out = Vec::new();
    for &id in ids {
        let song = stmt
            .query_row([id], |r| {
                let mut current = Map::new();
                for (i, field) in ["title", "artist", "album", "album_artist"].iter().enumerate() {
                    current.insert((*field).into(), json!(r.get::<_, Option<String>>(5 + i)?));
                }
                current.insert("year".into(), json!(r.get::<_, Option<i64>>(9)?));
                current.insert("track_no".into(), json!(r.get::<_, Option<i64>>(3)?));
                current.insert("track_total".into(), json!(r.get::<_, Option<i64>>(10)?));
                current.insert("disc_no".into(), json!(r.get::<_, Option<i64>>(4)?));
                current.insert("disc_total".into(), json!(r.get::<_, Option<i64>>(11)?));
                current.insert("compilation".into(), json!(r.get::<_, i64>(12)? != 0));
                current.insert("genre".into(), json!(r.get::<_, Option<String>>(19)?));
                for (i, field) in crate::retag::IDS.iter().enumerate() {
                    current.insert((*field).into(), json!(r.get::<_, Option<String>>(13 + i)?));
                }
                let path: String = r.get(18)?;
                let tagged_title: Option<String> = r.get(5)?;
                // Untagged: the number, disc and title from the file name.
                let (n, disc, name) = from_name(&path);
                let title = if tagged_title.is_some() { r.get(1)? } else { name };
                let track_no = r.get::<_, Option<i64>>(3)?.or(n);
                let disc_no = r.get::<_, Option<i64>>(4)?.or(disc);
                Ok(Song { id: r.get(0)?, title, duration_ms: r.get(2)?, track_no, disc_no, current })
            })
            .optional()?;
        out.extend(song);
    }
    Ok(out)
}

/// A disc number in a name: "CD 2", "cd2", "Disc 1", "disk3".
fn disc_in(name: &str) -> Option<i64> {
    let lower = name.to_lowercase();
    let bytes = lower.as_bytes();
    for word in ["cd", "disc", "disk"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(word).map(|i| i + from) {
            let before_ok = at == 0 || !bytes[at - 1].is_ascii_alphabetic();
            let rest = lower[at + word.len()..].trim_start_matches([' ', '_', '-', '.']);
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if before_ok && !digits.is_empty() && digits.len() <= 2 {
                return digits.parse().ok();
            }
            from = at + word.len();
        }
    }
    None
}

/// What a file's name tells of an untagged song: its number, its disc and
/// its title. "(01) cd1 Tenchi.mp3" is track 1 of disc 1, "Tenchi";
/// "03 - Song.mp3" is track 3, "Song".
pub fn from_name(path: &str) -> (Option<i64>, Option<i64>, String) {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let folder = path.rsplit('/').nth(1).unwrap_or("");
    let mut rest = stem.trim();
    let mut number = None;
    let open = rest.strip_prefix(['(', '[']).unwrap_or(rest);
    let digits: String = open.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() && digits.len() <= 3 {
        number = digits.parse().ok();
        rest = open[digits.len()..].trim_start_matches([')', ']', ' ', '.', '-', '_']);
    }
    let mut disc = disc_in(stem);
    // A leading "cd1" is the disc, not part of the title.
    let lower = rest.to_lowercase();
    for word in ["cd", "disc", "disk"] {
        if let Some(after) = lower.strip_prefix(word) {
            let digits: String = after.trim_start().chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                disc = disc.or(digits.parse().ok());
                let cut = rest.len() - after.trim_start().len() + digits.len();
                rest = rest[cut..].trim_start_matches([' ', '-', '_', '.']);
            }
            break;
        }
    }
    if disc.is_none() {
        disc = disc_in(folder);
    }
    (number, disc, rest.trim().to_string())
}

/// Where a lookup starts from one song: which songs, and the names to
/// look for.
#[derive(Debug, Serialize)]
pub struct Start {
    pub tracks: Vec<i64>,
    pub album: String,
    pub artist: String,
    /// Where they were found: "album" (by its name) or "folder".
    pub by: &'static str,
}

/// The song's album, by name; or, for songs with no album, its folder (a
/// disc folder, "CD 1", brings its sister discs, and the folder above names
/// the album).
pub fn start(conn: &Connection, track: i64) -> Result<Start> {
    let (library, folder, group_album, group_artist): (i64, String, String, String) = conn
        .query_row(
            "SELECT library_id, folder, coalesce(group_album, ''), coalesce(group_artist, '') FROM tracks WHERE id = ?1",
            [track],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .context("no such song")?;
    if !group_album.is_empty() {
        let f = crate::browse::Filter { artist: Some(group_artist.clone()), album: Some(group_album.clone()), ..Default::default() };
        let mut tracks = crate::browse::ids(conn, &f, "album", false)?;
        if !tracks.contains(&track) {
            tracks.insert(0, track);
        }
        return Ok(Start { tracks, album: group_album, artist: group_artist, by: "album" });
    }
    let parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    // "Album/CD 1": the album is the folder above.
    let base = if parts.len() > 1 && parts.last().is_some_and(|p| disc_in(p).is_some()) { parts.len() - 1 } else { parts.len() };
    let base_path = parts[..base].join("/");
    let album = parts.get(base.wrapping_sub(1)).map_or(String::new(), |p| (*p).to_string());
    // Genre/Artist/Album: the folder above the album names the artist; a
    // top folder is a genre, not an artist.
    let artist = if base >= 3 { parts[base - 2].to_string() } else { String::new() };
    let slash = format!("{base_path}/");
    let mut stmt = conn.prepare(
        "SELECT id FROM tracks WHERE library_id = ?1 AND status = 'ok'
           AND (folder = ?2 OR (?3 AND substr(folder, 1, length(?4)) = ?4))
         ORDER BY path LIMIT 500",
    )?;
    let sisters = base < parts.len();
    let tracks = stmt.query_map(params![library, base_path, sisters, slash], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(Start { tracks, album, artist, by: "folder" })
}

/// A release that could be the album.
#[derive(Debug, Serialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// This release's date, and the year the album first came out.
    pub date: Option<String>,
    pub year: Option<i64>,
    pub original_year: Option<i64>,
    pub country: Option<String>,
    pub label: Option<String>,
    /// "CD", "2×CD", "Digital Media"…
    pub format: String,
    pub track_count: usize,
    /// Genres people gave the release (or else its album), most votes
    /// first, as names are written in tags ("Pop Rock"); the first is
    /// offered for the songs.
    pub genres: Vec<String>,
    /// MusicBrainz's own score for the search (100 for one found by id).
    pub score: i64,
    /// Your songs that match one of its tracks.
    pub matched: usize,
    /// Every song matches by title and length, and the release has no
    /// tracks you do not have.
    pub exact: bool,
    pub songs: Vec<SongMatch>,
}

#[derive(Debug, Serialize)]
pub struct SongMatch {
    pub track: i64,
    /// The song's title as matched (from its file name when it has none).
    pub title: String,
    pub current: Map<String, Value>,
    /// What the release would give the song (its year: the release's own;
    /// `original_year` is offered beside it). Empty when nothing matched.
    pub set: Map<String, Value>,
    pub title_ok: bool,
    /// The song's length minus the release track's, when both are known.
    pub length_diff_ms: Option<i64>,
}

/// How many of the songs' titles are looked for when only the artist is
/// known (a second each).
const TITLES_ASKED: usize = 3;

/// With only the artist: the releases holding the songs. A few of their
/// titles (the longest, which say the most) are looked for among the
/// artist's recordings; releases are ranked by how many were found on them,
/// then by score.
fn by_titles(src: &Source<'_>, songs: &[Song], artist: &str) -> Result<Vec<(String, i64, i64)>> {
    let mut titles: Vec<&str> = songs.iter().map(|s| s.title.trim()).filter(|t| norm(t).len() >= 3).collect();
    titles.sort_by_key(|t| std::cmp::Reverse(norm(t).len()));
    titles.dedup_by(|a, b| norm(a) == norm(b));
    let mut tally: HashMap<String, (i64, i64)> = HashMap::new(); // id -> (titles found, track count)
    for title in titles.into_iter().take(TITLES_ASKED) {
        let query = format!("recording:{} AND artist:{}", phrase(base(title).trim()), phrase(&natural(artist)));
        let found = src.get("recording", &[("query", &query), ("limit", "25")])?;
        let mut seen: HashSet<String> = HashSet::new();
        for rec in found["recordings"].as_array().into_iter().flatten() {
            if !same_title(rec["title"].as_str().unwrap_or(""), title) {
                continue;
            }
            for rel in rec["releases"].as_array().into_iter().flatten() {
                let Some(id) = rel["id"].as_str() else { continue };
                if seen.insert(id.to_string()) {
                    let entry = tally.entry(id.to_string()).or_insert((0, rel["track-count"].as_i64().unwrap_or(0)));
                    entry.0 += 1;
                }
            }
        }
    }
    // Found on the most first; the score stands for that.
    Ok(tally.into_iter().map(|(id, (hits, tracks))| (id, hits * 100 / i64::try_from(TITLES_ASKED).unwrap_or(1), tracks)).collect())
}

/// The releases holding a song of this title (by this artist, on this
/// album, when given), each counted once.
fn by_title(src: &Source<'_>, title: &str, artist: &str, album: &str) -> Result<Vec<(String, i64, i64)>> {
    let mut query = format!("recording:{}", phrase(base(title).trim()));
    if !artist.is_empty() {
        let _ = write!(query, " AND artist:{}", phrase(&natural(artist)));
    }
    if !album.is_empty() {
        let _ = write!(query, " AND release:{}", phrase(album));
    }
    let found = src.get("recording", &[("query", &query), ("limit", "25")])?;
    let mut out: Vec<(String, i64, i64)> = Vec::new();
    for rec in found["recordings"].as_array().into_iter().flatten() {
        if !same_title(rec["title"].as_str().unwrap_or(""), title) {
            continue;
        }
        let score = rec["score"].as_i64().unwrap_or(0);
        for rel in rec["releases"].as_array().into_iter().flatten() {
            let Some(id) = rel["id"].as_str() else { continue };
            if !out.iter().any(|(i, _, _)| i == id) {
                out.push((id.to_string(), score, rel["track-count"].as_i64().unwrap_or(0)));
            }
        }
    }
    Ok(out)
}

/// Finds the album: the releases already named in the songs' tags, then a
/// search: by a song's title when one is given; else by album and artist
/// (by the songs' own titles when only the artist is given). The closest
/// come first.
pub fn album(src: &Source<'_>, songs: &[Song], artist: &str, album: &str, title: &str) -> Result<Vec<Candidate>> {
    if songs.is_empty() {
        bail!("no songs to look up");
    }
    let (album, artist, title) = (album.trim(), artist.trim(), title.trim());
    if album.is_empty() && artist.is_empty() && title.is_empty() {
        bail!("give a song's title, the album's name or its artist to look for");
    }
    let mut ids: Vec<(String, i64)> = Vec::new();
    let known: HashSet<&str> = songs.iter().filter_map(|s| s.current.get("mb_album_id").and_then(Value::as_str)).collect();
    ids.extend(known.into_iter().map(|id| (id.to_string(), 100)));
    let mut listed = if !title.is_empty() {
        by_title(src, title, artist, album)?
    } else if album.is_empty() {
        by_titles(src, songs, artist)?
    } else {
        Vec::new()
    };
    let by_hits = !listed.is_empty() && title.is_empty();
    if listed.is_empty() && (!album.is_empty() || !artist.is_empty()) {
        let query = match (album.is_empty(), artist.is_empty()) {
            (false, true) => format!("release:{}", phrase(album)),
            (false, false) => format!("release:{} AND artist:{}", phrase(album), phrase(&natural(artist))),
            _ => format!("artist:{}", phrase(&natural(artist))),
        };
        listed = releases(src, &query)?;
    }
    // Found by the most titles, then with as many tracks as you have
    // songs, first.
    let want = i64::try_from(songs.len()).unwrap_or(i64::MAX);
    listed.sort_by_key(|(_, score, tracks)| (if by_hits { -score } else { 0 }, (tracks - want).abs(), -score));
    for (id, score, _) in listed {
        if ids.len() >= DETAILED {
            break;
        }
        if !ids.iter().any(|(i, _)| *i == id) {
            ids.push((id, score));
        }
    }
    let mut out = Vec::new();
    for (id, score) in ids {
        let release = src.get(&format!("release/{id}"), &[("inc", "recordings artist-credits release-groups labels genres")])?;
        out.push(candidate(&release, score, songs));
    }
    out.sort_by_key(|c| (!c.exact, std::cmp::Reverse(c.matched), std::cmp::Reverse(c.score)));
    Ok(out)
}

/// A release search: (id, score, track count) of each found.
fn releases(src: &Source<'_>, query: &str) -> Result<Vec<(String, i64, i64)>> {
    let found = src.get("release", &[("query", query), ("limit", "25")])?;
    Ok(found["releases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["id"].as_str()?.to_string(), r["score"].as_i64().unwrap_or(0), r["track-count"].as_i64().unwrap_or(0))))
        .collect())
}

/// How many genres a release offers to choose from.
const GENRES_SHOWN: usize = 5;

/// The release's genres, or its album's (release group's) when it has
/// none: most votes first, written as in tags.
fn genres_of(r: &Value) -> Vec<String> {
    let pick = |v: &Value| -> Vec<(i64, String)> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| Some((g["count"].as_i64().unwrap_or(0), g["name"].as_str()?.trim().to_string())))
            .filter(|(n, name)| *n > 0 && !name.is_empty())
            .collect()
    };
    let mut found = pick(&r["genres"]);
    if found.is_empty() {
        found = pick(&r["release-group"]["genres"]);
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(GENRES_SHOWN).map(|(_, name)| genre_name(&name)).collect()
}

/// A MusicBrainz genre ("pop rock", "synth-pop", "r&b") as tags have
/// them: "Pop Rock", "Synth-Pop", "R&B", "Drum and Bass".
pub fn genre_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for (i, word) in name.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if i > 0 && ["and", "of", "the", "in", "n"].contains(&word) {
            out.push_str(word);
            continue;
        }
        if word.contains('&') {
            out.push_str(&word.to_uppercase());
            continue;
        }
        let mut up = true;
        for c in word.chars() {
            if up {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
            up = c == '-' || c == '/';
        }
    }
    out
}

/// "Artist feat. Other": the names as credited, with their joins.
fn credit(v: &Value) -> String {
    let mut out = String::new();
    for c in v.as_array().into_iter().flatten() {
        out.push_str(c["name"].as_str().unwrap_or(""));
        out.push_str(c["joinphrase"].as_str().unwrap_or(""));
    }
    out
}

fn first_artist(v: &Value) -> Option<String> {
    v.get(0)?.get("artist")?.get("id")?.as_str().map(str::to_string)
}

fn year_of(date: Option<&str>) -> Option<i64> {
    date.and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).filter(|y| (1000..3000).contains(y))
}

/// A title for comparing: lower case, letters and digits only, "&" as
/// "and", without a leading "the".
pub fn norm(s: &str) -> String {
    let s = s.to_lowercase().replace('&', "and");
    let s: String = s.chars().filter(|c| c.is_alphanumeric()).collect();
    s.strip_prefix("the").filter(|rest| !rest.is_empty()).unwrap_or(&s).to_string()
}

/// A title without what is added after it: "(Remastered 2009)",
/// "[Live]", " - 2009 Remaster".
fn base(s: &str) -> &str {
    let cut = [s.find('('), s.find('['), s.find(" - ")].into_iter().flatten().filter(|&i| i > 0).min();
    cut.map_or(s, |i| &s[..i])
}

/// Titles that are the same song: equal once tidied, or once what was
/// added after them is left out ("Love Me Do (Remastered 2009)").
pub fn same_title(a: &str, b: &str) -> bool {
    let (x, y) = (norm(a), norm(b));
    !x.is_empty() && !y.is_empty() && (x == y || (!norm(base(a)).is_empty() && norm(base(a)) == norm(base(b))))
}

struct Track {
    disc: i64,
    position: i64,
    title: String,
    length: Option<i64>,
    artist: String,
    artist_id: Option<String>,
    recording: Option<String>,
    id: Option<String>,
    on_disc: i64,
}

fn candidate(r: &Value, score: i64, songs: &[Song]) -> Candidate {
    let media = r["media"].as_array().cloned().unwrap_or_default();
    let mut tracks = Vec::new();
    for (i, m) in media.iter().enumerate() {
        let disc = m["position"].as_i64().unwrap_or(i64::try_from(i).unwrap_or(0) + 1);
        let list = m["tracks"].as_array().cloned().unwrap_or_default();
        let on_disc = i64::try_from(list.len()).unwrap_or(0);
        for t in list {
            let credit_v = if t["artist-credit"].is_array() { &t["artist-credit"] } else { &t["recording"]["artist-credit"] };
            tracks.push(Track {
                disc,
                position: t["position"].as_i64().unwrap_or(0),
                title: t["title"].as_str().or(t["recording"]["title"].as_str()).unwrap_or("").to_string(),
                length: t["length"].as_i64().or(t["recording"]["length"].as_i64()),
                artist: credit(credit_v),
                artist_id: first_artist(credit_v),
                recording: t["recording"]["id"].as_str().map(str::to_string),
                id: t["id"].as_str().map(str::to_string),
                on_disc,
            });
        }
    }
    let discs = i64::try_from(media.len()).unwrap_or(0);
    let album_artist = credit(&r["artist-credit"]);
    let album_artist_id = first_artist(&r["artist-credit"]);
    let various = album_artist_id.as_deref() == Some(VARIOUS);
    let date = r["date"].as_str().filter(|d| !d.is_empty()).map(str::to_string);
    let year = year_of(date.as_deref());
    let original_year = year_of(r["release-group"]["first-release-date"].as_str());
    let genres = genres_of(r);

    // Each song to a track: by its number when that fits, else by title.
    let mut used = vec![false; tracks.len()];
    let mut matches = Vec::new();
    for s in songs {
        let fits = |t: &Track| same_title(&s.title, &t.title) || t.length.is_some_and(|l| (s.duration_ms - l).abs() <= LENGTH_SLACK_MS);
        let by_number = s.track_no.and_then(|n| {
            let disc = s.disc_no.unwrap_or(1);
            tracks.iter().position(|t| t.disc == disc && t.position == n)
        });
        let pick = by_number.filter(|&i| !used[i] && fits(&tracks[i])).or_else(|| {
            tracks
                .iter()
                .enumerate()
                .filter(|(i, t)| !used[*i] && same_title(&s.title, &t.title))
                .min_by_key(|(_, t)| t.length.map_or(i64::MAX, |l| (s.duration_ms - l).abs()))
                .map(|(i, _)| i)
        });
        let Some(i) = pick else {
            matches.push(SongMatch { track: s.id, title: s.title.clone(), current: s.current.clone(), set: Map::new(), title_ok: false, length_diff_ms: None });
            continue;
        };
        used[i] = true;
        let t = &tracks[i];
        let mut set = Map::new();
        set.insert("title".into(), json!(t.title));
        set.insert("artist".into(), json!(t.artist));
        set.insert("album".into(), json!(r["title"].as_str().unwrap_or("")));
        set.insert("album_artist".into(), json!(album_artist));
        set.insert("year".into(), json!(year.or(original_year)));
        set.insert("track_no".into(), json!(t.position));
        set.insert("track_total".into(), json!(t.on_disc));
        if discs > 1 {
            set.insert("disc_no".into(), json!(t.disc));
            set.insert("disc_total".into(), json!(discs));
        }
        set.insert("compilation".into(), json!(various));
        set.insert("genre".into(), json!(genres.first()));
        set.insert("mb_recording_id".into(), json!(t.recording));
        set.insert("mb_track_id".into(), json!(t.id));
        set.insert("mb_album_id".into(), json!(r["id"].as_str()));
        set.insert("mb_artist_id".into(), json!(t.artist_id));
        set.insert("mb_album_artist_id".into(), json!(album_artist_id));
        set.retain(|_, v| !v.is_null() && v.as_str() != Some(""));
        matches.push(SongMatch {
            track: s.id,
            title: s.title.clone(),
            current: s.current.clone(),
            set,
            title_ok: same_title(&s.title, &t.title),
            length_diff_ms: t.length.filter(|_| s.duration_ms > 0).map(|l| s.duration_ms - l),
        });
    }
    let found = matches.iter().filter(|m| !m.set.is_empty()).count();
    let exact = found == songs.len()
        && songs.len() == tracks.len()
        && matches.iter().all(|m| m.title_ok && m.length_diff_ms.is_none_or(|d| d.abs() <= LENGTH_SLACK_MS));
    let mut formats: Vec<(String, usize)> = Vec::new();
    for m in &media {
        let f = m["format"].as_str().unwrap_or("Unknown").to_string();
        match formats.iter_mut().find(|(name, _)| *name == f) {
            Some((_, n)) => *n += 1,
            None => formats.push((f, 1)),
        }
    }
    let format = formats.iter().map(|(f, n)| if *n > 1 { format!("{n}×{f}") } else { f.clone() }).collect::<Vec<_>>().join(" + ");
    let label = r["label-info"].as_array().into_iter().flatten().find_map(|l| l["label"]["name"].as_str().map(str::to_string));
    Candidate {
        id: r["id"].as_str().unwrap_or("").to_string(),
        title: r["title"].as_str().unwrap_or("").to_string(),
        artist: album_artist,
        date,
        year,
        original_year,
        country: r["country"].as_str().map(str::to_string),
        label,
        format,
        track_count: tracks.len(),
        genres,
        score,
        matched: found,
        exact,
        songs: matches,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: i64, title: &str, ms: i64, n: Option<i64>) -> Song {
        Song { id, title: title.into(), duration_ms: ms, track_no: n, disc_no: None, current: Map::new() }
    }

    fn release() -> Value {
        json!({
            "id": "11111111-2222-3333-4444-555555555555", "title": "1", "date": "2000-11-13", "country": "GB",
            "artist-credit": [{ "name": "The Beatles", "joinphrase": "", "artist": { "id": "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d" } }],
            "release-group": { "first-release-date": "2000-11-13" },
            "label-info": [{ "label": { "name": "Apple Records" } }],
            "media": [{ "position": 1, "format": "CD", "tracks": [
                { "id": "aaaaaaaa-0000-0000-0000-000000000001", "position": 1, "title": "Love Me Do", "length": 140_000,
                  "recording": { "id": "bbbbbbbb-0000-0000-0000-000000000001" },
                  "artist-credit": [{ "name": "The Beatles", "joinphrase": "", "artist": { "id": "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d" } }] },
                { "id": "aaaaaaaa-0000-0000-0000-000000000002", "position": 2, "title": "From Me to You", "length": 116_000,
                  "recording": { "id": "bbbbbbbb-0000-0000-0000-000000000002" },
                  "artist-credit": [{ "name": "The Beatles", "joinphrase": "", "artist": { "id": "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d" } }] }
            ]}]
        })
    }

    #[test]
    fn songs_are_matched_to_tracks_by_number_or_title() {
        // Numbered and close in length: exact.
        let c = candidate(&release(), 90, &[song(1, "Love Me Do", 140_500, Some(1)), song(2, "From Me To You", 115_000, Some(2))]);
        assert!(c.exact, "{c:?}");
        assert_eq!(c.songs[0].set["artist"], "The Beatles");
        assert_eq!(c.songs[1].set["title"], "From Me to You");
        assert_eq!(c.songs[1].set["track_total"], 2);
        assert!(!c.songs[1].set.contains_key("disc_no"), "one disc: no disc numbers");
        assert_eq!((c.year, c.original_year, c.format.as_str(), c.label.as_deref()), (Some(2000), Some(2000), "CD", Some("Apple Records")));
        // No numbers, out of order: matched by title.
        let c = candidate(&release(), 90, &[song(2, "from me to you", 116_000, None), song(1, "Love Me Do (Remastered 2009)", 141_000, None)]);
        assert!(c.exact, "{c:?}");
        assert_eq!(c.songs[0].set["track_no"], 2);
        // One song only, and one that is not on it: not exact.
        let c = candidate(&release(), 90, &[song(1, "Love Me Do", 140_000, Some(1)), song(9, "Yesterday", 125_000, Some(9))]);
        assert_eq!((c.matched, c.exact), (1, false));
        assert!(c.songs[1].set.is_empty());
        // A wrong number whose title and length do not fit: found by title.
        let c = candidate(&release(), 90, &[song(1, "From Me to You", 116_000, Some(1))]);
        assert_eq!(c.songs[0].set["track_no"], 2);
        // A much longer song: matched, but not exact.
        let c = candidate(&release(), 90, &[song(1, "Love Me Do", 200_000, Some(1)), song(2, "From Me to You", 116_000, Some(2))]);
        assert_eq!((c.matched, c.exact), (2, false));
    }

    #[test]
    fn titles_are_compared_loosely() {
        assert!(same_title("The Long & Winding Road", "Long and Winding Road"));
        assert!(same_title("Help!", "help"));
        assert!(!same_title("Help", "Helpless Dancer"));
        assert!(same_title("Something - 2009 Remaster", "Something [Live]"));
        assert!(!same_title("", ""));
        assert_eq!(phrase(r#"Say "hi""#), r#""Say \"hi\"""#);
        assert_eq!(encode("a b&c"), "a%20b%26c");
        assert_eq!(natural("Beatles, The"), "The Beatles");
        assert_eq!((genre_name("pop rock"), genre_name("synth-pop"), genre_name("r&b"), genre_name("drum and bass")), ("Pop Rock".into(), "Synth-Pop".into(), "R&B".into(), "Drum and Bass".into()));
        let r = json!({ "genres": [], "release-group": { "genres": [{ "name": "pop", "count": 11 }, { "name": "rock", "count": 25 }, { "name": "pop rock", "count": 14 }] } });
        assert_eq!(genres_of(&r), ["Rock", "Pop Rock", "Pop"], "the album's, most votes first");
        assert_eq!(from_name("S/Tenchi/Tenchi CD 1/(01) cd1 Tenchi.mp3"), (Some(1), Some(1), "Tenchi".into()));
        assert_eq!(from_name("Rock/Queen/Live/CD2/03 - Somebody to Love.flac"), (Some(3), Some(2), "Somebody to Love".into()));
        assert_eq!(from_name("Pop/x/Untitled.mp3"), (None, None, "Untitled".into()));
        assert_eq!(from_name("Pop/x/1999.mp3"), (None, None, "1999".into()), "four digits: a title, not a number");
        assert_eq!(disc_in("Discovery"), None);
        assert_eq!(natural("Crosby, Stills & Nash"), "Crosby, Stills & Nash");
    }
}
