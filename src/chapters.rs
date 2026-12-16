//! Chapters inside one long file (step 6 of the plan): the tracks of a mix
//! or a whole-CD rip, so you can see where you are and skip between them.
//!
//! They come from, in order:
//! 1. a `.cue` sheet in the same folder that names the file (or has the
//!    same name, for a sheet whose `FILE` line names a long-gone `.wav`);
//! 2. chapters inside the file (MP4/M4B, Matroska, MP3 `CHAP` frames), or a
//!    cue sheet kept in its tags (FLAC `CUESHEET`), as ffprobe reports them.
//!
//! The scan works them out after the tags (`scan`), and only asks ffprobe
//! about files of 10 minutes or more, so a library of short songs costs a
//! folder listing each. `chapter_checks` remembers what was looked at, so
//! the next scan redoes only files or folders that changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

/// Files at least this long are asked about chapters inside them.
const PROBE_FROM_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Chapter {
    pub start_ms: i64,
    pub title: Option<String>,
    pub performer: Option<String>,
}

/// Text from a file that may not be UTF-8: cue sheets from Windows CD
/// rippers are often Windows-1252 (read here as Latin-1, close enough for
/// names).
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// One `FILE` of a cue sheet and its tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueFile {
    pub name: String,
    pub chapters: Vec<Chapter>,
}

/// A value after a cue keyword: quoted, or the rest of the line.
fn value(rest: &str) -> String {
    let rest = rest.trim();
    if let Some(inner) = rest.strip_prefix('"') {
        inner.split('"').next().unwrap_or("").to_string()
    } else {
        rest.to_string()
    }
}

/// `mm:ss:ff` (75 frames a second) as milliseconds.
fn cue_time(text: &str) -> Option<i64> {
    let mut parts = text.trim().split(':').map(|p| p.parse::<i64>().ok());
    let (m, s, f) = (parts.next()??, parts.next()??, parts.next()??);
    Some(m * 60_000 + s * 1000 + f * 1000 / 75)
}

pub fn parse_cue(text: &str) -> Vec<CueFile> {
    let mut files: Vec<CueFile> = Vec::new();
    let mut album_performer: Option<String> = None;
    // The track being read: title, performer, start.
    let mut track: Option<(Option<String>, Option<String>, Option<i64>)> = None;
    let finish = |files: &mut Vec<CueFile>, track: &mut Option<(Option<String>, Option<String>, Option<i64>)>, album: &Option<String>| {
        if let (Some((title, performer, Some(start))), Some(file)) = (track.take(), files.last_mut()) {
            file.chapters.push(Chapter { start_ms: start, title, performer: performer.or_else(|| album.clone()) });
        }
    };
    for line in text.lines() {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match word.to_ascii_uppercase().as_str() {
            "FILE" => {
                finish(&mut files, &mut track, &album_performer);
                // FILE "name" WAVE: the type word after the name is dropped.
                let name = if rest.trim_start().starts_with('"') {
                    value(rest)
                } else {
                    rest.rsplit_once(char::is_whitespace).map_or(rest, |(n, _)| n).trim().to_string()
                };
                files.push(CueFile { name, chapters: Vec::new() });
            }
            "TRACK" => {
                finish(&mut files, &mut track, &album_performer);
                track = Some((None, None, None));
            }
            "TITLE" if track.is_some() => {
                if let Some(t) = track.as_mut() {
                    t.0 = Some(value(rest)).filter(|v| !v.is_empty());
                }
            }
            "PERFORMER" => {
                let v = Some(value(rest)).filter(|v| !v.is_empty());
                match track.as_mut() {
                    Some(t) => t.1 = v,
                    None => album_performer = v,
                }
            }
            "INDEX" => {
                let (n, time) = rest.trim().split_once(char::is_whitespace).unwrap_or(("", ""));
                if let (Some(t), Ok(1)) = (track.as_mut(), n.parse::<u32>()) {
                    t.2 = cue_time(time);
                }
            }
            _ => {}
        }
    }
    finish(&mut files, &mut track, &album_performer);
    files
}

/// Sorted, without repeats, and only when there are two or more: one
/// chapter says nothing a song does not.
fn tidy(mut chapters: Vec<Chapter>, duration_ms: Option<i64>) -> Vec<Chapter> {
    chapters.retain(|c| c.start_ms >= 0 && duration_ms.is_none_or(|d| c.start_ms < d));
    chapters.sort_by_key(|c| c.start_ms);
    chapters.dedup_by_key(|c| c.start_ms);
    if chapters.len() < 2 { Vec::new() } else { chapters }
}

/// Chapters inside the file, from ffprobe. Blocking.
pub fn probe(file: &Path) -> Result<Vec<Chapter>> {
    let out = Command::new("nice")
        .args(["-n", "19", "ffprobe", "-v", "error", "-of", "json", "-show_chapters", "-show_entries", "format_tags"])
        .arg(file)
        .output()
        .context("running ffprobe")?;
    anyhow::ensure!(out.status.success(), "ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let mut chapters: Vec<Chapter> = v["chapters"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|c| {
                    let start: f64 = c["start_time"].as_str()?.parse().ok()?;
                    let tags = &c["tags"];
                    let title = tags["title"].as_str().or_else(|| tags["TITLE"].as_str()).map(str::to_string);
                    let performer = tags["artist"].as_str().or_else(|| tags["ARTIST"].as_str()).map(str::to_string);
                    #[allow(clippy::cast_possible_truncation)]
                    Some(Chapter { start_ms: (start * 1000.0).round() as i64, title, performer })
                })
                .collect()
        })
        .unwrap_or_default();
    if chapters.is_empty() {
        // A cue sheet kept in the file's own tags.
        let tags = v["format"]["tags"].as_object();
        if let Some(sheet) = tags.and_then(|t| t.iter().find(|(k, _)| k.eq_ignore_ascii_case("cuesheet"))).and_then(|(_, v)| v.as_str()) {
            chapters = parse_cue(sheet).into_iter().flat_map(|f| f.chapters).collect();
        }
    }
    Ok(chapters)
}

/// A track the chapter pass needs to look at.
pub struct Todo {
    pub id: i64,
    pub file: PathBuf,
    pub folder: PathBuf,
    pub mtime: i64,
    pub folder_mtime: i64,
    pub duration_ms: Option<i64>,
}

/// Tracks never looked at, or whose file or folder changed since; with
/// `full`, also every track that has a cue sheet (it may have been edited).
pub fn todo(conn: &Connection, library: i64, full: bool) -> Result<Vec<Todo>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, l.path, t.path, t.folder, t.mtime, coalesce(f.mtime, 0), t.duration_ms
         FROM tracks t JOIN libraries l ON l.id = t.library_id
         LEFT JOIN folders f ON f.library_id = t.library_id AND f.path = t.folder
         LEFT JOIN chapter_checks c ON c.track_id = t.id
         WHERE t.library_id = ?1 AND t.status = 'ok'
           AND (c.track_id IS NULL OR c.mtime != t.mtime OR c.folder_mtime != coalesce(f.mtime, 0) OR (?2 AND c.cue IS NOT NULL))
         ORDER BY t.folder, t.id",
    )?;
    let rows = stmt
        .query_map(params![library, full], |r| {
            let root = PathBuf::from(r.get::<_, String>(1)?);
            Ok(Todo {
                id: r.get(0)?,
                file: root.join(r.get::<_, String>(2)?),
                folder: root.join(r.get::<_, String>(3)?),
                mtime: r.get(4)?,
                folder_mtime: r.get(5)?,
                duration_ms: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The cue sheets of folders, each read once per scan.
#[derive(Default)]
pub struct Cues {
    folders: HashMap<PathBuf, Vec<(String, Vec<CueFile>)>>,
}

impl Cues {
    fn sheets(&mut self, folder: &Path) -> &[(String, Vec<CueFile>)] {
        self.folders.entry(folder.to_path_buf()).or_insert_with(|| {
            let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
            let mut sheets: Vec<(String, Vec<CueFile>)> = entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_lowercase().ends_with(".cue"))
                .filter_map(|n| {
                    let bytes = std::fs::read(folder.join(&n)).ok()?;
                    // Cue sheets are small; anything big is not one.
                    (bytes.len() < 512 * 1024).then(|| (n, parse_cue(&decode(&bytes))))
                })
                .collect();
            sheets.sort_by(|a, b| a.0.cmp(&b.0));
            sheets
        })
    }

    /// The chapters a cue sheet gives this file, and the sheet's name.
    pub fn find(&mut self, file: &Path) -> Option<(String, Vec<Chapter>)> {
        let name = file.file_name()?.to_string_lossy().to_lowercase();
        let stem = file.file_stem()?.to_string_lossy().to_lowercase();
        let sheets = self.sheets(file.parent()?);
        // A FILE line naming this file.
        for (sheet, files) in sheets {
            for f in files {
                let named = f.name.rsplit(['/', '\\']).next().unwrap_or(&f.name).to_lowercase();
                if named == name {
                    return Some((sheet.clone(), f.chapters.clone()));
                }
            }
        }
        // A sheet with the file's name, for one long file (its FILE line
        // may name the .wav it was ripped to).
        sheets.iter().find_map(|(sheet, files)| {
            let sheet_stem = sheet.rsplit_once('.').map_or(sheet.as_str(), |(s, _)| s).to_lowercase();
            (sheet_stem == stem && files.len() == 1).then(|| (sheet.clone(), files[0].chapters.clone()))
        })
    }
}

/// Works out one track's chapters: from a cue sheet, else from the file
/// (long files only). Returns the chapters and where they came from.
pub fn work_out(t: &Todo, cues: &mut Cues) -> (Vec<Chapter>, Option<String>, &'static str) {
    if let Some((sheet, chapters)) = cues.find(&t.file) {
        let chapters = tidy(chapters, t.duration_ms);
        if !chapters.is_empty() {
            return (chapters, Some(sheet), "cue");
        }
    }
    let audiobook = t.file.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4b"));
    let long = t.duration_ms.is_some_and(|d| d >= PROBE_FROM_MS) || audiobook;
    if long {
        match probe(&t.file) {
            Ok(found) => return (tidy(found, t.duration_ms), None, "file"),
            Err(e) => tracing::warn!("chapters of {}: {e:#}", t.file.display()),
        }
    }
    (Vec::new(), None, "")
}

pub fn save(conn: &Connection, t: &Todo, chapters: &[Chapter], cue: Option<&str>, source: &str) -> Result<()> {
    crate::db::atomic(conn, || -> Result<()> {
        conn.execute("DELETE FROM chapters WHERE track_id = ?1", [t.id])?;
        let mut stmt = conn.prepare("INSERT INTO chapters (track_id, n, start_ms, title, performer) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for (n, c) in chapters.iter().enumerate() {
            stmt.execute(params![t.id, i64::try_from(n)?, c.start_ms, c.title, c.performer])?;
        }
        conn.execute(
            "INSERT INTO chapter_checks (track_id, mtime, folder_mtime, cue, source) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (track_id) DO UPDATE SET mtime = excluded.mtime, folder_mtime = excluded.folder_mtime, cue = excluded.cue, source = excluded.source",
            params![t.id, t.mtime, t.folder_mtime, cue, source],
        )?;
        Ok(())
    })
}

#[derive(Debug, Serialize)]
pub struct Shown {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub title: Option<String>,
    pub performer: Option<String>,
}

/// A track's chapters with where each ends, for the page.
pub fn of(conn: &Connection, track: i64) -> Result<Vec<Shown>> {
    let duration: Option<i64> = conn.query_row("SELECT duration_ms FROM tracks WHERE id = ?1", [track], |r| r.get(0)).unwrap_or(None);
    let mut stmt = conn.prepare("SELECT start_ms, title, performer FROM chapters WHERE track_id = ?1 ORDER BY start_ms")?;
    let rows: Vec<(i64, Option<String>, Option<String>)> =
        stmt.query_map([track], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let ends: Vec<Option<i64>> = rows.iter().skip(1).map(|r| Some(r.0)).chain(std::iter::once(duration)).collect();
    Ok(rows.into_iter().zip(ends).map(|((start_ms, title, performer), end_ms)| Shown { start_ms, end_ms, title, performer }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cue_sheets() {
        let sheet = "\u{feff}REM GENRE Hardcore\r\nPERFORMER \"DJ Viper\"\r\nTITLE \"Raver Raver Raver\"\r\n\
            FILE \"DJ_Viper_-_Raver.mp3\" MP3\r\n  TRACK 01 AUDIO\r\n    TITLE \"Intro\"\r\n    INDEX 01 00:00:00\r\n\
              TRACK 02 AUDIO\r\n    TITLE \"Second\"\r\n    PERFORMER \"Guest\"\r\n    INDEX 00 03:58:00\r\n    INDEX 01 04:00:37\r\n\
            FILE other.wav WAVE\r\n  TRACK 03 AUDIO\r\n    INDEX 01 00:00:00\r\n";
        let files = parse_cue(sheet);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "DJ_Viper_-_Raver.mp3");
        assert_eq!(files[1].name, "other.wav");
        assert_eq!(
            files[0].chapters,
            vec![
                Chapter { start_ms: 0, title: Some("Intro".into()), performer: Some("DJ Viper".into()) },
                Chapter { start_ms: 240_493, title: Some("Second".into()), performer: Some("Guest".into()) },
            ]
        );
        assert_eq!(files[1].chapters[0].title, None);
    }

    #[test]
    fn latin1_cue_text() {
        assert_eq!(decode(b"TITLE \"Caf\xe9\""), "TITLE \"Café\"");
        assert_eq!(decode("Café".as_bytes()), "Café");
    }

    #[test]
    fn one_chapter_is_none() {
        let one = vec![Chapter { start_ms: 0, title: None, performer: None }];
        assert_eq!(tidy(one, Some(1000)), Vec::new());
        let past_end = vec![
            Chapter { start_ms: 0, title: None, performer: None },
            Chapter { start_ms: 5000, title: None, performer: None },
        ];
        assert_eq!(tidy(past_end, Some(4000)), Vec::new(), "a chapter after the end is dropped");
    }
}
