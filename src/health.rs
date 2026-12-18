//! Library health (step 8): what is wrong with the music, each problem with
//! a fix you approve. Damaged files come first: the library has survived
//! drive failures.
//!
//! - The damage check (on demand, in the background, at the lowest CPU
//!   priority) decodes every file in full with ffmpeg, and tests FLAC files
//!   against their own checksum with `flac -t`. A file is checked again only
//!   when it changes. Damaged files are flagged, never hidden or moved, and
//!   still play up to the damage.
//! - The report lists duplicates, missing and unreadable files, leftovers
//!   that are not music, albums split by mismatched tags, missing artwork
//!   and numbers, spellings of one artist, and files off the naming
//!   template. All of it is worked out from the database, so it is quick.
//! - Fixes: forgetting missing songs (database only), and moving
//!   duplicates and leftovers to the library's `.aoede-trash/` folder
//!   through a change plan (see `changes`). A duplicate's plays, rating
//!   and playlist places move to the copy that is kept.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::{db, library, names};

// ---- The damage check -----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Verdict {
    pub ok: bool,
    pub problem: Option<String>,
    /// Where the damage starts, when it can be told.
    pub damage_ms: Option<i64>,
    /// Integrated loudness (EBU R128, LUFS) and true peak (linear, 1.0 =
    /// full scale), measured in the same pass, for volume levelling.
    pub loudness: Option<f64>,
    pub peak: Option<f64>,
}

impl Verdict {
    const fn fine() -> Self {
        Self { ok: true, problem: None, damage_ms: None, loudness: None, peak: None }
    }
    fn bad(problem: String, damage_ms: Option<i64>) -> Self {
        Self { ok: false, problem: Some(problem), damage_ms, loudness: None, peak: None }
    }
}

/// The `I:` (integrated loudness) and `Peak:` (true peak, dBFS) of the
/// ebur128 filter's summary; silence measures as `-inf` or `-70`.
fn loudness_of(stderr: &str) -> (Option<f64>, Option<f64>) {
    let mut summary = false;
    let (mut loud, mut peak) = (None, None);
    for line in stderr.lines() {
        if line.contains("Summary:") {
            summary = true;
            continue;
        }
        if !summary {
            continue;
        }
        let line = line.trim();
        let number = |rest: &str| rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
        if let Some(rest) = line.strip_prefix("I:") {
            loud = loud.or_else(|| number(rest).filter(|v| *v > -70.0));
        } else if let Some(rest) = line.strip_prefix("Peak:") {
            peak = peak.or_else(|| number(rest).map(|db| 10f64.powf(db / 20.0)));
        }
    }
    (loud, peak)
}

/// ffmpeg's first error, without its `[mp3float @ 0x…] [error]` prefixes.
/// With `-loglevel level+…` only lines marked as errors count.
fn first_error(stderr: &str) -> String {
    let marked = stderr.contains("[error]") || stderr.contains("[fatal]");
    stderr
        .lines()
        .filter(|l| !marked || l.contains("[error]") || l.contains("[fatal]"))
        .map(|l| {
            let mut l = l.trim();
            while let Some(rest) = l.strip_prefix('[').and_then(|r| r.split_once("] ")).map(|(_, r)| r) {
                l = rest.trim();
            }
            l.to_string()
        })
        .find(|l| !l.is_empty())
        .unwrap_or_else(|| "decoding failed".into())
}

fn at(ms: i64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Decodes a whole file. Blocking, slow (reads all of it): run in the
/// background. `expected_ms` is the length its header gives.
pub fn check_file(path: &Path, expected_ms: Option<i64>) -> Result<Verdict> {
    let size = std::fs::metadata(path)?.len();
    if size == 0 {
        return Ok(Verdict::bad("The file is empty.".into(), Some(0)));
    }
    let out = Command::new("nice")
        .args(["-n", "19", "ffmpeg", "-nostdin", "-hide_banner", "-nostats", "-loglevel", "level+info", "-xerror", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af", "ebur128=peak=true:framelog=quiet", "-f", "null", "-", "-progress", "pipe:1"])
        .output()?;
    let (loudness, peak) = loudness_of(&String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let decoded_ms = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("out_time_us="))
        .filter_map(|v| v.trim().parse::<i64>().ok())
        .next_back()
        .map(|us| us / 1000);
    if !out.status.success() {
        let why = first_error(&String::from_utf8_lossy(&out.stderr));
        return Ok(match decoded_ms {
            Some(ms) if ms > 0 => Verdict::bad(format!("Damaged from {}: {why}", at(ms)), Some(ms)),
            _ => Verdict::bad(format!("Cannot be decoded: {why}"), Some(0)),
        });
    }
    let measured = |mut v: Verdict| {
        v.loudness = loudness;
        v.peak = peak;
        v
    };
    // Decoded without a fault, but shorter than its header says: cut off.
    if let (Some(expected), Some(decoded)) = (expected_ms, decoded_ms)
        && decoded < expected - (expected / 50).max(2000)
    {
        return Ok(measured(Verdict::bad(format!("Ends early: {} of {} plays", at(decoded), at(expected)), Some(decoded))));
    }
    let flac = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac"));
    if flac && Command::new("flac").arg("--version").output().is_ok() {
        let out = Command::new("nice").args(["-n", "19", "flac", "-t", "-s", "-w"]).arg(path).output()?;
        let err = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || err.contains("***") || err.contains("MD5") {
            let line = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("the flac test failed").trim();
            let line = line.split_once(": ").map_or(line, |(_, r)| r);
            return Ok(measured(Verdict::bad(format!("Fails the FLAC check: {line}"), None)));
        }
    }
    Ok(measured(Verdict::fine()))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CheckProgress {
    pub running: bool,
    pub library: String,
    pub total: u64,
    pub done: u64,
    pub damaged: u64,
    pub current: String,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub stopped: bool,
    pub error: Option<String>,
}

/// One damage check at a time.
#[derive(Default)]
pub struct Checker {
    pub progress: Mutex<CheckProgress>,
    stop: AtomicBool,
}

impl Checker {
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Claims the checker; false if a check is running.
    pub fn claim(&self) -> bool {
        let mut p = self.progress.lock();
        if p.running {
            return false;
        }
        *p = CheckProgress { running: true, started: Some(db::now()), ..CheckProgress::default() };
        self.stop.store(false, Ordering::Relaxed);
        true
    }

    /// Checks files of `libraries` (all when empty) not checked since they
    /// last changed; `again` checks every file. Call after `claim`.
    pub fn run(&self, db_path: &Path, libraries: &[i64], again: bool) {
        let result = (|| -> Result<()> {
            let conn = db::open(db_path)?;
            let libs: Vec<library::Library> =
                library::list(&conn)?.into_iter().filter(|l| libraries.is_empty() || libraries.contains(&l.id)).collect();
            let mut todo = Vec::new();
            for lib in &libs {
                let mut stmt = conn.prepare(
                    "SELECT t.id, t.path, t.mtime, t.duration_ms FROM tracks t LEFT JOIN track_checks c ON c.track_id = t.id
                     WHERE t.library_id = ?1 AND t.status != 'missing'
                       AND (?2 OR c.track_id IS NULL OR c.mtime != t.mtime OR (c.ok AND c.loudness IS NULL AND NOT c.silent))
                     ORDER BY t.path",
                )?;
                let rows: Vec<(i64, String, i64, Option<i64>)> =
                    stmt.query_map(params![lib.id, again], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
                todo.extend(rows.into_iter().map(|r| (lib, r)));
            }
            self.progress.lock().total = todo.len() as u64;
            for (lib, (id, path, mtime, expected)) in todo {
                if self.stop.load(Ordering::Relaxed) {
                    break;
                }
                {
                    let mut p = self.progress.lock();
                    p.library.clone_from(&lib.name);
                    p.current.clone_from(&path);
                }
                let verdict = match check_file(&lib.path.join(&path), expected) {
                    Ok(v) => v,
                    // Not there or not readable: the scan's business, not damage.
                    Err(e) => {
                        tracing::warn!("damage check of {path}: {e:#}");
                        self.progress.lock().done += 1;
                        continue;
                    }
                };
                conn.execute(
                    "INSERT INTO track_checks (track_id, mtime, checked, ok, problem, damage_ms, loudness, peak, silent)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT (track_id) DO UPDATE SET mtime = excluded.mtime, checked = excluded.checked, ok = excluded.ok,
                       problem = excluded.problem, damage_ms = excluded.damage_ms, loudness = excluded.loudness, peak = excluded.peak,
                       silent = excluded.silent",
                    params![id, mtime, db::now(), verdict.ok, verdict.problem, verdict.damage_ms, verdict.loudness, verdict.peak, verdict.loudness.is_none()],
                )?;
                let mut p = self.progress.lock();
                p.done += 1;
                if !verdict.ok {
                    p.damaged += 1;
                }
            }
            Ok(())
        })();
        let stopped = self.stop.load(Ordering::Relaxed);
        let mut p = self.progress.lock();
        p.running = false;
        p.finished = Some(db::now());
        p.current.clear();
        p.stopped = stopped;
        p.error = result.err().map(|e| format!("{e:#}"));
    }
}

// ---- Leftovers (recorded by the scan) ---------------------------------------

/// What a file that is not music is: `junk` (system and download debris),
/// `archive`, `other`; `None` for what belongs beside music (pictures,
/// cue sheets, playlists, rip logs, notes).
pub fn leftover_kind(name: &str) -> Option<&'static str> {
    const JUNK_NAMES: &[&str] = &["desktop.ini", "thumbs.db", "ehthumbs.db", ".ds_store", "albumartsmall.jpg"];
    const JUNK_EXT: &[&str] = &["tmp", "part", "crdownload", "!ut", "lnk", "url", "bak", "partial"];
    const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz"];
    const BESIDE: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "cue", "m3u", "m3u8", "pls", "nfo", "txt", "log", "sfv", "md5", "ffp", "accurip",
        "pdf", "lrc", "aoede-part",
    ];
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    if JUNK_NAMES.contains(&lower.as_str()) || lower.starts_with("._") || lower.starts_with("albumart_{") || JUNK_EXT.contains(&ext) {
        Some("junk")
    } else if ARCHIVES.contains(&ext) {
        Some("archive")
    } else if crate::tags::is_audio(name) || BESIDE.contains(&ext) || lower.starts_with(".aoede-part") {
        None
    } else {
        Some("other")
    }
}

/// Records the leftovers of a folder the scan has just read (in its
/// transaction).
pub fn record_leftovers(conn: &Connection, library_id: i64, root: &Path, folder: &str, files: &[String]) -> Result<()> {
    conn.execute("DELETE FROM leftovers WHERE library_id = ?1 AND folder = ?2", params![library_id, folder])?;
    for name in files {
        if let Some(kind) = leftover_kind(name) {
            let rel = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };
            let size = std::fs::metadata(root.join(&rel)).map_or(0, |m| m.len());
            conn.execute(
                "INSERT INTO leftovers (library_id, folder, name, size, kind) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![library_id, folder, name, i64::try_from(size).unwrap_or(i64::MAX), kind],
            )?;
        }
    }
    Ok(())
}

// ---- The report -------------------------------------------------------------

/// The most of any one kind listed; counts are always whole.
const SHOWN: usize = 500;

#[derive(Debug, Clone, Serialize)]
pub struct Song {
    pub id: i64,
    pub library: String,
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub format: Option<String>,
    pub bitrate: Option<i64>,
    pub duration_ms: Option<i64>,
    pub size: i64,
    pub problem: Option<String>,
    pub damaged: bool,
    pub plays: i64,
    pub when: Option<i64>,
    /// Its place among copies of the song (see `dups`): 0 is shown under
    /// "Show one copy of each song"; none when it has no other copy.
    pub copy_rank: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Group<T> {
    pub what: String,
    pub items: Vec<T>,
}

#[derive(Debug, Serialize)]
pub struct Duplicates {
    /// Same bytes, or the same artist, title and length.
    pub exact: bool,
    /// The copy to keep: not damaged, best quality, oldest.
    pub keep: i64,
    pub songs: Vec<Song>,
}

#[derive(Debug, Serialize)]
pub struct Leftover {
    pub library_id: i64,
    pub library: String,
    pub path: String,
    pub size: i64,
    pub kind: String,
}

#[derive(Debug, Serialize)]
pub struct Listed<T> {
    pub count: usize,
    pub items: Vec<T>,
}

impl<T> Listed<T> {
    fn of(all: Vec<T>) -> Self {
        let count = all.len();
        Self { count, items: all.into_iter().take(SHOWN).collect() }
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub songs: i64,
    pub checked: i64,
    pub damaged: Listed<Song>,
    pub duplicates: Listed<Duplicates>,
    pub missing: Listed<Song>,
    pub unreadable: Listed<Song>,
    pub leftovers: Listed<Leftover>,
    pub split_albums: Listed<Group<String>>,
    pub spellings: Listed<Group<String>>,
    pub no_art: Listed<Group<String>>,
    pub no_numbers: Listed<Group<String>>,
    pub off_template: Listed<Group<String>>,
}

const SONG: &str = "SELECT t.id, l.name, t.path, t.title, t.artist, t.format, t.bitrate, t.duration_ms, t.size,
    coalesce(c.problem, t.problem), coalesce(c.ok = 0, 0), (SELECT coalesce(sum(u.plays), 0) FROM user_tracks u WHERE u.track_id = t.id),
    t.missing_since, t.dup_rank
    FROM tracks t JOIN libraries l ON l.id = t.library_id
    LEFT JOIN track_checks c ON c.track_id = t.id AND c.mtime = t.mtime";

fn song(r: &rusqlite::Row) -> rusqlite::Result<Song> {
    Ok(Song {
        id: r.get(0)?,
        library: r.get(1)?,
        path: r.get(2)?,
        title: r.get(3)?,
        artist: r.get(4)?,
        format: r.get(5)?,
        bitrate: r.get(6)?,
        duration_ms: r.get(7)?,
        size: r.get(8)?,
        problem: r.get(9)?,
        damaged: r.get(10)?,
        plays: r.get(11)?,
        when: r.get(12)?,
        copy_rank: r.get(13)?,
    })
}

fn songs(conn: &Connection, hidden: &[i64], filter: &str, library: Option<i64>) -> Result<Vec<Song>> {
    let mut stmt = conn.prepare(&scope(&format!("{SONG} WHERE ({filter}) AND (?1 IS NULL OR t.library_id = ?1) ORDER BY l.name, t.path"), hidden))?;
    let rows = stmt.query_map([library], song)?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Which copy to keep: undamaged, lossless, higher bit rate, more played,
/// then the one added first.
fn best(songs: &[Song]) -> i64 {
    let lossless = |s: &Song| matches!(s.format.as_deref(), Some("flac" | "alac" | "wav" | "aiff" | "ape" | "wavpack"));
    songs
        .iter()
        .min_by_key(|s| (s.damaged, !lossless(s), std::cmp::Reverse(s.bitrate.unwrap_or(0)), std::cmp::Reverse(s.plays), s.id))
        .map_or(0, |s| s.id)
}

/// "The Beatles", "Beatles" and "beatles, the" are one artist written
/// differently; so are "&" and "and".
pub fn spelling_key(name: &str) -> String {
    let lower = name.to_lowercase().replace('&', " and ");
    let lower = lower.trim();
    let lower = lower.strip_prefix("the ").unwrap_or(lower);
    let lower = lower.strip_suffix(", the").unwrap_or(lower);
    lower.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn folder_groups(conn: &Connection, sql: &str, library: Option<i64>) -> Result<Vec<Group<String>>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map([library], |r| Ok(Group { what: format!("{} › {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?), items: vec![r.get(2)?] }))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// A report query for every library but the `hidden` ones when none is
/// chosen: each "?1 IS NULL OR <column> = ?1" also leaves those out (the
/// ids are numbers, written in).
fn scope(sql: &str, hidden: &[i64]) -> String {
    if hidden.is_empty() {
        return sql.to_string();
    }
    let list = hidden.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let mut out = sql.to_string();
    for column in ["t.library_id", "o.library_id", "library_id"] {
        out = out.replace(&format!("(?1 IS NULL OR {column} = ?1)"), &format!("((?1 IS NULL AND {column} NOT IN ({list})) OR {column} = ?1)"));
    }
    out
}

pub fn report(conn: &Connection, library: Option<i64>, hidden: &[i64]) -> Result<Report> {
    let prep = |sql: &str| conn.prepare(&scope(sql, hidden));
    let count = |sql: &str| -> Result<i64> { Ok(conn.query_row(&scope(sql, hidden), [library], |r| r.get(0))?) };
    let songs_total = count("SELECT count(*) FROM tracks WHERE status != 'missing' AND (?1 IS NULL OR library_id = ?1)")?;
    let checked = count(
        "SELECT count(*) FROM tracks t JOIN track_checks c ON c.track_id = t.id AND c.mtime = t.mtime
         WHERE t.status != 'missing' AND (?1 IS NULL OR t.library_id = ?1)",
    )?;
    let damaged = songs(conn, hidden, "c.ok = 0 AND t.status != 'missing'", library)?;
    let missing = songs(conn, hidden, "t.status = 'missing'", library)?;
    let unreadable = songs(conn, hidden, "t.status = 'unreadable'", library)?;

    // Duplicates: the same bytes; then the same artist, title and length.
    let mut duplicates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    {
        let mut stmt = prep(&format!(
            "{SONG} WHERE t.status != 'missing' AND (?1 IS NULL OR t.library_id = ?1) AND (t.size, t.fingerprint) IN
               (SELECT size, fingerprint FROM tracks WHERE status != 'missing' AND (?1 IS NULL OR library_id = ?1)
                GROUP BY size, fingerprint HAVING count(*) > 1)
             ORDER BY t.size, t.fingerprint, t.id"
        ))?;
        let mut rows: Vec<(Song, String)> = Vec::new();
        let mut q = stmt.query([library])?;
        while let Some(r) = q.next()? {
            rows.push((song(r)?, String::new()));
        }
        let mut stmt = prep("SELECT fingerprint FROM tracks WHERE id = ?1")?;
        for row in &mut rows {
            row.1 = stmt.query_row([row.0.id], |r| r.get(0))?;
        }
        for chunk in rows.chunk_by(|a, b| a.0.size == b.0.size && a.1 == b.1) {
            let group: Vec<Song> = chunk.iter().map(|(s, _)| s.clone()).collect();
            seen.extend(group.iter().map(|s| s.id));
            duplicates.push(Duplicates { exact: true, keep: best(&group), songs: group });
        }
    }
    {
        let mut stmt = prep(&format!(
            "{SONG} JOIN (SELECT lower(trim(artist)) AS a, lower(trim(title)) AS ti, duration_ms / 3000 AS d FROM tracks
                    WHERE status != 'missing' AND title IS NOT NULL AND artist IS NOT NULL AND (?1 IS NULL OR library_id = ?1)
                    GROUP BY 1, 2, 3 HAVING count(*) > 1) g
               ON lower(trim(t.artist)) = g.a AND lower(trim(t.title)) = g.ti AND t.duration_ms / 3000 = g.d
             WHERE t.status != 'missing' AND (?1 IS NULL OR t.library_id = ?1) ORDER BY g.a, g.ti, g.d, t.id"
        ))?;
        let rows: Vec<Song> = stmt.query_map([library], song)?.collect::<rusqlite::Result<_>>()?;
        let key = |s: &Song| (s.artist.as_deref().map(|a| a.trim().to_lowercase()), s.title.as_deref().map(|t| t.trim().to_lowercase()), s.duration_ms.map(|d| d / 3000));
        for chunk in rows.chunk_by(|a, b| key(a) == key(b)) {
            let group: Vec<Song> = chunk.iter().filter(|s| !seen.contains(&s.id)).cloned().collect();
            if group.len() > 1 {
                duplicates.push(Duplicates { exact: false, keep: best(&group), songs: group });
            }
        }
    }

    let leftovers: Vec<Leftover> = {
        let mut stmt = prep(
            "SELECT o.library_id, l.name, CASE WHEN o.folder = '' THEN o.name ELSE o.folder || '/' || o.name END, o.size, o.kind
             FROM leftovers o JOIN libraries l ON l.id = o.library_id WHERE (?1 IS NULL OR o.library_id = ?1)
             ORDER BY o.kind = 'other', l.name, o.folder, o.name",
        )?;
        stmt.query_map([library], |r| Ok(Leftover { library_id: r.get(0)?, library: r.get(1)?, path: r.get(2)?, size: r.get(3)?, kind: r.get(4)? }))?
            .collect::<rusqlite::Result<_>>()?
    };

    // One album in one folder whose songs disagree on its artist or year,
    // so players show it as several.
    let split_albums = {
        let mut stmt = prep(
            "SELECT l.name, t.folder, max(t.album),
                    group_concat(DISTINCT coalesce(t.album_artist, '(none)')), group_concat(DISTINCT coalesce(t.year, '(none)')),
                    count(DISTINCT coalesce(t.album_artist, '')), count(DISTINCT coalesce(t.year, 0)), count(DISTINCT coalesce(t.disc_total, 0))
             FROM tracks t JOIN libraries l ON l.id = t.library_id
             WHERE t.status != 'missing' AND t.album IS NOT NULL AND t.compilation = 0 AND (?1 IS NULL OR t.library_id = ?1)
             GROUP BY t.library_id, t.folder, t.album_key
             HAVING count(DISTINCT coalesce(t.album_artist, '')) > 1 OR count(DISTINCT coalesce(t.year, 0)) > 1 OR count(DISTINCT coalesce(t.disc_total, 0)) > 1
             ORDER BY l.name, t.folder",
        )?;
        stmt.query_map([library], |r| {
            let mut items = Vec::new();
            if r.get::<_, i64>(5)? > 1 {
                items.push(format!("album artist: {}", r.get::<_, String>(3)?.replace(',', ", ")));
            }
            if r.get::<_, i64>(6)? > 1 {
                items.push(format!("year: {}", r.get::<_, String>(4)?.replace(',', ", ")));
            }
            if r.get::<_, i64>(7)? > 1 {
                items.push("disc count differs".into());
            }
            Ok(Group { what: format!("{} › {} (“{}”)", r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?), items })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };

    let spellings = {
        let mut stmt = prep(
            "SELECT artist, count(*) FROM tracks WHERE status != 'missing' AND artist IS NOT NULL AND (?1 IS NULL OR library_id = ?1) GROUP BY artist",
        )?;
        let mut by_key: HashMap<String, Vec<(String, i64)>> = HashMap::new();
        for row in stmt.query_map([library], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (name, n) = row?;
            let key = spelling_key(&name);
            if !key.is_empty() {
                by_key.entry(key).or_default().push((name, n));
            }
        }
        let mut groups: Vec<Group<String>> = by_key
            .into_values()
            .filter(|v| v.len() > 1)
            .map(|mut v| {
                v.sort_by_key(|x| std::cmp::Reverse(x.1));
                Group { what: v[0].0.clone(), items: v.into_iter().map(|(name, n)| format!("{name} ({n})")).collect() }
            })
            .collect();
        groups.sort_by_key(|g| g.what.to_lowercase());
        groups
    };

    let no_art = folder_groups(
        conn,
        "SELECT l.name, t.folder, count(*) || ' songs' FROM tracks t JOIN libraries l ON l.id = t.library_id
         LEFT JOIN folders f ON f.library_id = t.library_id AND f.path = t.folder
         WHERE t.status = 'ok' AND t.has_art = 0 AND f.cover IS NULL AND (?1 IS NULL OR t.library_id = ?1)
         GROUP BY t.library_id, t.folder ORDER BY l.name, t.folder",
        library,
    )?;
    // Albums (more than one song in the folder) whose songs lack numbers or album artist.
    let no_numbers = folder_groups(
        conn,
        "SELECT l.name, t.folder,
                trim(CASE WHEN sum(t.track_no IS NULL) > 0 THEN sum(t.track_no IS NULL) || ' without a track number ' ELSE '' END ||
                     CASE WHEN sum(t.album_artist IS NULL) > 0 THEN sum(t.album_artist IS NULL) || ' without an album artist' ELSE '' END)
         FROM tracks t JOIN libraries l ON l.id = t.library_id
         WHERE t.status = 'ok' AND t.album IS NOT NULL AND (?1 IS NULL OR t.library_id = ?1)
         GROUP BY t.library_id, t.folder, t.album_key
         HAVING count(*) > 1 AND (sum(t.track_no IS NULL) > 0 OR sum(t.album_artist IS NULL) > 0)
         ORDER BY l.name, t.folder",
        library,
    )?;

    // Files not where the naming template would put them (a report only).
    let off_template = {
        let libs = library::list(conn)?;
        let mut stmt = prep(
            "SELECT library_id, path, title, artist, album_artist, album, track_no, disc_no, disc_total, year, date, genre
             FROM tracks WHERE status = 'ok' AND (?1 IS NULL OR library_id = ?1) ORDER BY library_id, path",
        )?;
        let mut out = Vec::new();
        let mut rows = stmt.query([library])?;
        while let Some(r) = rows.next()? {
            let Some(lib) = libs.iter().find(|l| l.id == r.get::<_, i64>(0).unwrap_or(0)) else { continue };
            let path: String = r.get(1)?;
            let meta = crate::tags::Meta {
                title: r.get(2)?,
                artist: r.get(3)?,
                album_artist: r.get(4)?,
                album: r.get(5)?,
                track_no: r.get(6)?,
                disc_no: r.get(7)?,
                disc_total: r.get(8)?,
                year: r.get(9)?,
                date: r.get(10)?,
                genre: r.get(11)?,
                ..crate::tags::Meta::default()
            };
            if let Ok(want) = names::render(&lib.template, &meta, &path)
                && want != path
            {
                out.push(Group { what: format!("{} › {path}", lib.name), items: vec![want] });
            }
        }
        out
    };

    Ok(Report {
        songs: songs_total,
        checked,
        damaged: Listed::of(damaged),
        duplicates: Listed::of(duplicates),
        missing: Listed::of(missing),
        unreadable: Listed::of(unreadable),
        leftovers: Listed::of(leftovers),
        split_albums: Listed::of(split_albums),
        spellings: Listed::of(spellings),
        no_art: Listed::of(no_art),
        no_numbers: Listed::of(no_numbers),
        off_template: Listed::of(off_template),
    })
}

// ---- Fixes ------------------------------------------------------------------

/// Forgets songs whose files are gone: their rows, plays, rating and
/// playlist places. Only songs marked missing; returns how many.
pub fn forget_missing(conn: &Connection, ids: &[i64]) -> Result<usize> {
    db::atomic(conn, || -> Result<usize> {
        let mut n = 0;
        for id in ids {
            n += conn.execute("DELETE FROM tracks WHERE id = ?1 AND status = 'missing'", [id])?;
        }
        Ok(n)
    })
}

/// Whose, rating, loved, plays, skips, last played.
type Theirs = (i64, Option<i64>, Option<i64>, i64, i64, Option<i64>);

/// Moves what each person had of a duplicate onto the copy kept: plays,
/// skips, the higher rating, loved, playlist places.
pub fn merge_into(conn: &Connection, from: i64, to: i64) -> Result<()> {
    if from == to {
        bail!("a song cannot be merged into itself");
    }
    let everyone: Vec<Theirs> = conn
        .prepare("SELECT user_id, rating, starred, plays, skips, last_played FROM user_tracks WHERE track_id = ?1")?
        .query_map([from], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (user, rating, starred, plays, skips, last) in everyone {
        conn.execute("INSERT INTO user_tracks (user_id, track_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING", [user, to])?;
        conn.execute(
            "UPDATE user_tracks SET rating = max(coalesce(rating, 0), coalesce(?2, 0)), starred = coalesce(min(starred, ?3), starred, ?3),
               plays = plays + ?4, skips = skips + ?5, last_played = max(coalesce(last_played, 0), coalesce(?6, 0))
             WHERE track_id = ?1 AND user_id = ?7",
            params![to, rating, starred, plays, skips, last, user],
        )?;
        conn.execute("UPDATE user_tracks SET rating = NULL WHERE track_id = ?1 AND user_id = ?2 AND rating = 0", [to, user])?;
        conn.execute("UPDATE user_tracks SET last_played = NULL WHERE track_id = ?1 AND user_id = ?2 AND last_played = 0", [to, user])?;
    }
    conn.execute("UPDATE plays SET track_id = ?2 WHERE track_id = ?1", [from, to])?;
    // A playlist that has both keeps the kept copy where it was.
    conn.execute("UPDATE OR IGNORE playlist_items SET track_id = ?2 WHERE track_id = ?1", [from, to])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_and_leftovers() {
        assert_eq!(spelling_key("The Beatles"), spelling_key("Beatles"));
        assert_eq!(spelling_key("Beatles, The"), spelling_key("beatles"));
        assert_eq!(spelling_key("Simon & Garfunkel"), spelling_key("Simon and Garfunkel"));
        assert_ne!(spelling_key("The The"), spelling_key("Them"));
        assert_eq!(leftover_kind("desktop.ini"), Some("junk"));
        assert_eq!(leftover_kind("._01.mp3"), Some("junk"));
        assert_eq!(leftover_kind("Album.zip"), Some("archive"));
        assert_eq!(leftover_kind("cover.jpg"), None);
        assert_eq!(leftover_kind("rip.log"), None);
        assert_eq!(leftover_kind("01.flac"), None);
        assert_eq!(leftover_kind("video.avi"), Some("other"));
    }

    #[test]
    fn loudness_summary() {
        let log = "[Parsed_ebur128_0 @ 0x1] [info] Summary:\n\n  Integrated loudness:\n    I:         -22.2 LUFS\n    Threshold: -32.2 LUFS\n\n  Loudness range:\n    LRA:         0.0 LU\n\n  True peak:\n    Peak:      -18.5 dBFS";
        let (loud, peak) = loudness_of(log);
        assert_eq!(loud, Some(-22.2));
        assert!((peak.unwrap() - 0.1189).abs() < 0.001);
        assert_eq!(loudness_of("    I:  -inf LUFS\n"), (None, None), "outside the summary, or silence");
    }

    #[test]
    fn ffmpeg_prefixes_go() {
        assert_eq!(first_error("[ebur128 @ 0x1] [info] fine\n[mp3float @ 0x2] [error] Header missing"), "Header missing");
        assert_eq!(first_error("[mp3float @ 0x55] Header missing\nmore"), "Header missing");
        assert_eq!(first_error("[aist#0:0/mp3 @ 0x1] [dec:mp3float @ 0x2] Error submitting packet"), "Error submitting packet");
    }
}
