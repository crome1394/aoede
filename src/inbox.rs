//! The inbox (step 7 of the plan): files uploaded through the page wait
//! here, on Aoede's own disk, until you say where each goes. Nothing here
//! touches a library; `changes` does that.
//!
//! An upload is stored as `<data>/inbox/<id>.<ext>` (names as uploaded are
//! kept in the database, so odd characters never reach the disk), written
//! to a `.part` file and renamed only when whole. Audio files have their
//! tags read and are compared with the library for duplicates. Cue sheets
//! and pictures uploaded with them travel along as extras.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::tags::{self, Meta};
use crate::{db, library, names};

/// Files that may come along with music: a cue sheet for a mix, a cover.
const EXTRAS: &[&str] = &["cue", "jpg", "jpeg", "png", "webp"];
/// Largest single upload.
pub const MAX_FILE: u64 = 8 * 1024 * 1024 * 1024;
/// Free space kept on Aoede's disk after an upload (the database needs room).
pub const KEEP_FREE: u64 = 1024 * 1024 * 1024;

pub fn dir(data: &Path) -> PathBuf {
    data.join("inbox")
}

fn extension(name: &str) -> Option<String> {
    let file = name.rsplit('/').next()?;
    file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).filter(|e| !e.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Whether a file of this name is taken: audio, or an extra.
pub fn kind_of(name: &str) -> Option<&'static str> {
    if tags::is_audio(name) {
        Some("audio")
    } else if extension(name).is_some_and(|e| EXTRAS.contains(&e.as_str())) {
        Some("extra")
    } else {
        None
    }
}

/// A name as uploaded, made tidy: forward slashes, no empty or dot parts.
pub fn clean_name(name: &str) -> Result<String> {
    let parts: Vec<&str> = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.contains(&"..") || parts.iter().any(|p| p.chars().any(char::is_control)) || name.len() > 1000 {
        bail!("that file name cannot be used");
    }
    Ok(parts.join("/"))
}

/// Free bytes on the disk holding `path`.
pub fn free_space(path: &Path) -> Result<u64> {
    let s = rustix::fs::statvfs(path).with_context(|| format!("checking free space on {}", path.display()))?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

/// Writes an upload as it arrives. `finish` checks the length and makes it
/// visible; dropping it unfinished deletes the partial file.
pub struct Upload {
    part: PathBuf,
    file: Option<std::fs::File>,
    hash: Sha256,
    written: u64,
    limit: u64,
}

impl Upload {
    pub fn start(data: &Path, expected: u64) -> Result<Self> {
        let dir = dir(data);
        std::fs::create_dir_all(&dir)?;
        if expected > MAX_FILE {
            bail!("files of more than {} GB cannot be uploaded", MAX_FILE >> 30);
        }
        let free = free_space(&dir)?;
        if free < expected.saturating_add(KEEP_FREE) {
            bail!("not enough room on Aoede's disk ({} MB free, {} MB needed and 1 GB kept free)", free >> 20, expected >> 20);
        }
        let mut name = [0u8; 8];
        getrandom::fill(&mut name).map_err(|e| anyhow::anyhow!("{e}"))?;
        let part = dir.join(format!("{}.part", hex::encode(name)));
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        Ok(Self { part, file: Some(file), hash: Sha256::new(), written: 0, limit: expected })
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.written += chunk.len() as u64;
        if self.written > self.limit {
            bail!("more arrived than the upload said it would send");
        }
        self.hash.update(chunk);
        self.file.as_mut().context("upload already finished")?.write_all(chunk)?;
        Ok(())
    }

    /// The whole file is here: returns its temporary path, size and SHA-256.
    pub fn finish(mut self) -> Result<(PathBuf, u64, String)> {
        if self.written != self.limit {
            bail!("the upload stopped part way ({} of {} bytes)", self.written, self.limit);
        }
        let file = self.file.take().context("upload already finished")?;
        file.sync_all()?;
        let hash = hex::encode(std::mem::take(&mut self.hash).finalize());
        Ok((std::mem::take(&mut self.part), self.written, hash))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.part.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

/// What reading an upload found, worked out off the async runtime.
pub struct Examined {
    pub meta: Option<Meta>,
    pub problem: Option<String>,
    pub fingerprint: String,
}

pub fn examine(path: &Path, size: u64, audio: bool) -> Examined {
    let fingerprint = tags::fingerprint(path, size).unwrap_or_default();
    if !audio {
        return Examined { meta: None, problem: None, fingerprint };
    }
    match tags::read(path) {
        Ok(m) => Examined { meta: Some(m), problem: None, fingerprint },
        Err(e) => Examined { meta: None, problem: Some(e), fingerprint },
    }
}

/// Records a finished upload and moves its file into place.
pub fn add(conn: &Connection, data: &Path, batch: &str, name: &str, part: &Path, size: u64, sha256: &str, found: &Examined) -> Result<Item> {
    let kind = kind_of(name).context("not a music file")?;
    let ext = extension(name).unwrap_or_default();
    let meta = found.meta.as_ref().map(serde_json::to_string).transpose()?;
    let size = i64::try_from(size)?;
    let id = db::atomic(conn, || -> Result<i64> {
        conn.execute(
            "INSERT INTO inbox (batch, name, stored, size, sha256, fingerprint, kind, meta, problem, added)
             VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![batch, name, size, sha256, found.fingerprint, kind, meta, found.problem, db::now()],
        )?;
        let id = conn.last_insert_rowid();
        let stored = format!("{id}.{ext}");
        std::fs::rename(part, dir(data).join(&stored))?;
        conn.execute("UPDATE inbox SET stored = ?2 WHERE id = ?1", params![id, stored])?;
        Ok(id)
    })?;
    get(conn, id)?.context("the upload vanished")
}

#[derive(Debug, Clone, Serialize)]
pub struct Duplicate {
    pub id: i64,
    pub path: String,
    pub library: String,
    /// Same bytes, or only the same artist, title and length.
    pub exact: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: i64,
    pub batch: String,
    pub name: String,
    pub stored: String,
    pub size: i64,
    pub sha256: String,
    pub kind: String,
    pub meta: Option<Meta>,
    pub problem: Option<String>,
    pub added: i64,
    pub library_id: Option<i64>,
    /// A path chosen by hand; otherwise `proposed` is used.
    pub target: Option<String>,
    pub proposed: Option<String>,
    pub duplicate: Option<Duplicate>,
}

impl Item {
    /// Where it will go: the path chosen by hand, or the template's.
    pub fn path(&self) -> Option<&str> {
        self.target.as_deref().or(self.proposed.as_deref())
    }
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    let meta: Option<String> = r.get("meta")?;
    Ok(Item {
        id: r.get("id")?,
        batch: r.get("batch")?,
        name: r.get("name")?,
        stored: r.get("stored")?,
        size: r.get("size")?,
        sha256: r.get("sha256")?,
        kind: r.get("kind")?,
        meta: meta.and_then(|m| serde_json::from_str(&m).ok()),
        problem: r.get("problem")?,
        added: r.get("added")?,
        library_id: r.get("library_id")?,
        target: r.get("target")?,
        proposed: None,
        duplicate: None,
    })
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Item>> {
    Ok(conn.query_row("SELECT * FROM inbox WHERE id = ?1", [id], row).optional()?)
}

fn duplicate(conn: &Connection, item: &Item, fingerprint: &str) -> Result<Option<Duplicate>> {
    let exact = conn
        .query_row(
            "SELECT t.id, t.path, l.name FROM tracks t JOIN libraries l ON l.id = t.library_id
             WHERE t.size = ?1 AND t.fingerprint = ?2 AND t.status != 'missing' LIMIT 1",
            params![item.size, fingerprint],
            |r| Ok(Duplicate { id: r.get(0)?, path: r.get(1)?, library: r.get(2)?, exact: true }),
        )
        .optional()?;
    if exact.is_some() {
        return Ok(exact);
    }
    let Some(m) = &item.meta else { return Ok(None) };
    let (Some(title), Some(artist), Some(ms)) = (&m.title, m.artist.as_ref().or(m.album_artist.as_ref()), m.duration_ms) else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT t.id, t.path, l.name FROM tracks t JOIN libraries l ON l.id = t.library_id
             WHERE t.title = ?1 COLLATE NOCASE AND coalesce(t.artist, t.album_artist) = ?2 COLLATE NOCASE
               AND abs(t.duration_ms - ?3) <= 2000 AND t.status != 'missing' LIMIT 1",
            params![title, artist, ms],
            |r| Ok(Duplicate { id: r.get(0)?, path: r.get(1)?, library: r.get(2)?, exact: false }),
        )
        .optional()?)
}

/// Everything in the inbox, with where each file would go. Extras go to
/// the folder of the music uploaded with them (a cue sheet takes the name
/// of its mix when there is just one).
pub fn list(conn: &Connection) -> Result<Vec<Item>> {
    let libraries: Vec<library::Library> = library::list(conn)?;
    let mut items: Vec<(Item, String)> = {
        let mut stmt = conn.prepare("SELECT * FROM inbox ORDER BY batch, name")?;
        stmt.query_map([], |r| Ok((row(r)?, r.get::<_, String>("fingerprint")?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (item, fingerprint) in &mut items {
        if item.kind != "audio" {
            continue;
        }
        item.duplicate = duplicate(conn, item, fingerprint)?;
        if let (Some(lib), Some(meta)) = (item.library_id.and_then(|id| libraries.iter().find(|l| l.id == id)), &item.meta) {
            item.proposed = names::render(&lib.template, meta, &item.name).ok();
        }
    }
    let mut items: Vec<Item> = items.into_iter().map(|(i, _)| i).collect();
    // Extras: the destination folder of the audio from the same upload folder.
    let folder = |name: &str| name.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_string());
    let audio: Vec<(String, String, Option<i64>, String)> = items
        .iter()
        .filter(|i| i.kind == "audio")
        .filter_map(|i| Some((i.batch.clone(), folder(&i.name), i.library_id, i.path()?.to_string())))
        .collect();
    for item in items.iter_mut().filter(|i| i.kind == "extra") {
        let mates: Vec<&(String, String, Option<i64>, String)> = audio.iter().filter(|a| a.0 == item.batch && a.1 == folder(&item.name)).collect();
        let Some(first) = mates.first() else { continue };
        let dest = folder(&first.3);
        if mates.iter().any(|m| folder(&m.3) != dest || m.2 != first.2) {
            continue; // music from this folder is going to different places
        }
        if item.library_id.is_none() {
            item.library_id = first.2;
        }
        let file = item.name.rsplit('/').next().unwrap_or(&item.name);
        let ext = extension(file).unwrap_or_default();
        let file = if ext == "cue" && mates.len() == 1 {
            let mate = first.3.rsplit('/').next().unwrap_or(&first.3);
            format!("{}.cue", mate.rsplit_once('.').map_or(mate, |(s, _)| s))
        } else {
            names::clean_part(file)
        };
        item.proposed = Some(if dest.is_empty() { file } else { format!("{dest}/{file}") });
    }
    Ok(items)
}

/// Chooses a library for files (`None` leaves them unplaced), and
/// optionally a path by hand (empty goes back to the template's).
pub fn place(conn: &Connection, ids: &[i64], library_id: Option<Option<i64>>, target: Option<&str>) -> Result<usize> {
    if let Some(t) = target.filter(|t| !t.is_empty()) {
        names::check(t)?;
        if ids.len() != 1 {
            bail!("a path is chosen for one file at a time");
        }
        let item = get(conn, ids[0])?.context("no such upload")?;
        if extension(t) != extension(&item.name) {
            bail!("the path must keep the file's extension (.{})", extension(&item.name).unwrap_or_default());
        }
    }
    if let Some(Some(lib)) = library_id
        && library::get(conn, lib)?.is_none()
    {
        bail!("no such library");
    }
    db::atomic(conn, || -> Result<usize> {
        let mut n = 0;
        for id in ids {
            if let Some(lib) = library_id {
                n += conn.execute("UPDATE inbox SET library_id = ?2 WHERE id = ?1", params![id, lib])?;
            }
            if let Some(t) = target {
                n += conn.execute("UPDATE inbox SET target = ?2 WHERE id = ?1", params![id, Some(t).filter(|t| !t.is_empty())])?;
            }
        }
        Ok(n)
    })
}

/// Deletes uploads (only ever files in the inbox).
pub fn remove(conn: &Connection, data: &Path, ids: &[i64]) -> Result<usize> {
    let mut n = 0;
    for &id in ids {
        if let Some(item) = get(conn, id)? {
            if conn.execute("DELETE FROM inbox WHERE id = ?1", [id])? > 0 {
                n += 1;
            }
            let _ = std::fs::remove_file(dir(data).join(&item.stored));
        }
    }
    Ok(n)
}

/// Leftover `.part` files of uploads cut off by a restart.
pub fn tidy(data: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir(data)) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().ends_with(".part") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kinds() {
        assert_eq!(clean_name("Album\\01.mp3").unwrap(), "Album/01.mp3");
        assert_eq!(clean_name("/./a//b.flac").unwrap(), "a/b.flac");
        assert!(clean_name("../x.mp3").is_err());
        assert!(clean_name("").is_err());
        assert_eq!(kind_of("a/b.FLAC"), Some("audio"));
        assert_eq!(kind_of("a/set.cue"), Some("extra"));
        assert_eq!(kind_of("a/notes.txt"), None);
        assert_eq!(kind_of("noext"), None);
    }
}
