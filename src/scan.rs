//! Scanning: bringing the database in line with the music folders.
//!
//! Scans run only when someone starts one (`aoede scan` or the Scan
//! button). They only read the library. A quick scan lists every folder
//! but looks at the files of only those whose modified time changed (a
//! file was added, removed or renamed in them); a full scan checks every
//! file's size and modified time, which also catches tags edited by other
//! programs. Either way a file is read only when it is new or changed.
//!
//! Each folder is written to the database in one transaction, and its
//! modified time only with it, so a scan that is stopped part way simply
//! carries on from there next time.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::library::{self, Library};
use crate::tags::{self, Meta};
use crate::db;

/// Where a scan is; shown in the web UI and printed by `aoede scan`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub running: bool,
    pub full: bool,
    pub library: String,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    /// Folders listed, and of those, folders whose files were looked at.
    pub folders: u64,
    pub folders_read: u64,
    /// Files whose size and time were checked, and files read in full.
    pub files: u64,
    pub files_read: u64,
    pub added: u64,
    pub updated: u64,
    pub moved: u64,
    pub missing: u64,
    pub unreadable: u64,
    /// Folders or files that could not be listed or opened (left as they were).
    pub errors: u64,
    pub current: String,
    /// Why the last scan ended early, if it did.
    pub error: Option<String>,
    pub stopped: bool,
    /// The waveform pass after the tags (libraries with waveforms on).
    pub waves_total: u64,
    pub waves_done: u64,
    pub waves_failed: u64,
    /// Songs whose chapters were looked for, and those that have some.
    pub chapters_checked: u64,
    pub with_chapters: u64,
}

/// One scanner at a time, across the server and the command line.
#[derive(Default)]
pub struct Scanner {
    pub progress: Mutex<Progress>,
    stop: AtomicBool,
}

impl Scanner {
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn update(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.progress.lock());
    }

    /// Scans `libraries` (all of them when empty) one after another.
    /// `data` is the data folder, where the scan lock lives.
    pub fn run(&self, db_path: &Path, data: &Path, libraries: &[i64], full: bool) -> Result<()> {
        let _lock = match lock(data) {
            Ok(l) => l,
            Err(e) => {
                self.update(|p| {
                    p.running = false;
                    p.error = Some(format!("{e:#}"));
                });
                return Err(e);
            }
        };
        self.stop.store(false, Ordering::Relaxed);
        *self.progress.lock() = Progress { running: true, full, started: Some(db::now()), ..Progress::default() };
        let result = (|| {
            let conn = db::open(db_path)?;
            let libs = if libraries.is_empty() {
                library::list(&conn)?
            } else {
                libraries.iter().filter_map(|id| library::get(&conn, *id).transpose()).collect::<Result<Vec<_>>>()?
            };
            for lib in &libs {
                if self.stopping() {
                    break;
                }
                self.update(|p| p.library.clone_from(&lib.name));
                self.library(&conn, lib, full)?;
                if !self.stopping() {
                    self.chapters(&conn, lib, full)?;
                }
            }
            // Tags first for every library, so the whole collection can be
            // browsed sooner; the slow waveforms after.
            for lib in libs.iter().filter(|l| l.waveforms) {
                if self.stopping() {
                    break;
                }
                self.update(|p| p.library.clone_from(&lib.name));
                self.waveforms(&conn, lib)?;
            }
            Ok(())
        })();
        let stopped = self.stopping();
        self.update(|p| {
            p.running = false;
            p.finished = Some(db::now());
            p.current.clear();
            p.stopped = stopped;
            p.error = result.as_ref().err().map(|e| format!("{e:#}"));
        });
        result
    }

    /// Indexes folders where files were just added (by a change plan), as a
    /// scan would, without walking the library. Holds no lock: the caller
    /// has the scan lock.
    pub fn index_folders(&self, conn: &Connection, lib: &Library, folders: &[String]) -> Result<()> {
        for rel in folders {
            let abs = lib.path.join(rel);
            let meta = std::fs::metadata(&abs)?;
            let mut files: Vec<String> = std::fs::read_dir(&abs)?
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            files.sort();
            self.folder(conn, lib, rel, &files, mtime_ns(&meta))?;
        }
        self.chapters(conn, lib, false)
    }

    /// Finds chapters for songs new or changed since the last look: a cue
    /// sheet beside them, or chapters inside long files. Written in batches,
    /// so a scan of many short songs costs little.
    fn chapters(&self, conn: &Connection, lib: &Library, full: bool) -> Result<()> {
        let todo = crate::chapters::todo(conn, lib.id, full)?;
        let mut cues = crate::chapters::Cues::default();
        for batch in todo.chunks(500) {
            if self.stopping() {
                break;
            }
            let mut found = Vec::with_capacity(batch.len());
            for t in batch {
                let worked = crate::chapters::work_out(t, &mut cues);
                if worked.2 == "file" {
                    self.update(|p| p.current = t.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                }
                found.push(worked);
            }
            db::atomic(conn, || -> Result<()> {
                for (t, (chapters, cue, source)) in batch.iter().zip(&found) {
                    crate::chapters::save(conn, t, chapters, cue.as_deref(), source)?;
                }
                Ok(())
            })?;
            let with = found.iter().filter(|f| !f.0.is_empty()).count() as u64;
            self.update(|p| {
                p.chapters_checked += batch.len() as u64;
                p.with_chapters += with;
            });
        }
        Ok(())
    }

    /// Measures each song still without a waveform, one at a time at the
    /// lowest CPU priority. A stopped scan carries on from there next time.
    fn waveforms(&self, conn: &Connection, lib: &Library) -> Result<()> {
        let todo = crate::wave::missing(conn, lib.id)?;
        self.update(|p| p.waves_total += todo.len() as u64);
        for (id, file, mtime) in todo {
            if self.stopping() {
                break;
            }
            self.update(|p| p.current = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            match crate::wave::measure(&file, true) {
                Ok(bars) => crate::wave::save(conn, id, mtime, &bars)?,
                Err(e) => {
                    tracing::warn!("waveform for {}: {e:#}", file.display());
                    self.update(|p| p.waves_failed += 1);
                }
            }
            self.update(|p| p.waves_done += 1);
        }
        Ok(())
    }

    fn library(&self, conn: &Connection, lib: &Library, full: bool) -> Result<()> {
        let root = &lib.path;
        // A share that is not mounted looks like an empty folder. Never take
        // that as "every file was deleted".
        let has_entries = std::fs::read_dir(root).map(|mut d| d.next().is_some());
        let known: i64 =
            conn.query_row("SELECT count(*) FROM tracks WHERE library_id = ?1 AND status != 'missing'", [lib.id], |r| r.get(0))?;
        match has_entries {
            Err(e) => bail!("cannot open {} ({e}); is the share mounted? Nothing was changed.", root.display()),
            Ok(false) if known > 0 => {
                bail!("{} is empty but {known} tracks were there; is the share mounted? Nothing was changed.", root.display())
            }
            Ok(_) => {}
        }
        let folders: HashMap<String, i64> = {
            let mut stmt = conn.prepare("SELECT path, mtime FROM folders WHERE library_id = ?1")?;
            stmt.query_map([lib.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut stack = vec![String::new()];
        while let Some(rel) = stack.pop() {
            if self.stopping() {
                return Ok(());
            }
            let abs = root.join(&rel);
            let listing = std::fs::metadata(&abs).and_then(|m| Ok((m, std::fs::read_dir(&abs)?)));
            let (meta, entries) = match listing {
                Ok(x) => x,
                Err(e) => {
                    // Leave what is known about it alone.
                    tracing::warn!("cannot list {}: {e}", abs.display());
                    self.update(|p| p.errors += 1);
                    seen.insert(rel);
                    continue;
                }
            };
            let mut files = Vec::new();
            let mut subdirs = Vec::new();
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    tracing::warn!("skipping a name that is not UTF-8 in {}", abs.display());
                    continue;
                };
                let Ok(kind) = entry.file_type() else { continue };
                let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
                if kind.is_dir() {
                    // Hidden folders and NAS housekeeping (@eaDir, #recycle, .@__thumb).
                    if !name.starts_with(['.', '@', '#']) && !lib.skip.contains(&child) {
                        subdirs.push(child);
                    }
                } else if kind.is_file() {
                    files.push(name);
                }
            }
            subdirs.sort();
            stack.extend(subdirs.into_iter().rev());
            let mtime = mtime_ns(&meta);
            self.update(|p| p.folders += 1);
            if full || folders.get(&rel) != Some(&mtime) {
                self.update(|p| {
                    p.folders_read += 1;
                    p.current.clone_from(&rel);
                });
                files.sort();
                self.folder(conn, lib, &rel, &files, mtime)?;
            }
            seen.insert(rel);
        }
        // Folders that are gone (or now skipped): their tracks are missing.
        let gone: Vec<String> = folders.keys().filter(|f| !seen.contains(*f)).cloned().collect();
        for folder in gone {
            db::atomic(conn, || -> Result<()> {
                let n = conn.execute(
                    "UPDATE tracks SET status = 'missing', missing_since = ?3
                     WHERE library_id = ?1 AND folder = ?2 AND status != 'missing'",
                    params![lib.id, folder, db::now()],
                )?;
                conn.execute("DELETE FROM folders WHERE library_id = ?1 AND path = ?2", params![lib.id, folder])?;
                conn.execute("DELETE FROM leftovers WHERE library_id = ?1 AND folder = ?2", params![lib.id, folder])?;
                self.update(|p| p.missing += n as u64);
                Ok(())
            })?;
        }
        conn.execute("UPDATE libraries SET last_scan = ?1 WHERE id = ?2", params![db::now(), lib.id])?;
        Ok(())
    }

    /// Brings one folder's tracks in line with its files.
    fn folder(&self, conn: &Connection, lib: &Library, rel: &str, files: &[String], mtime: i64) -> Result<()> {
        let root = &lib.path;
        let mut known: HashMap<String, (i64, i64, i64, String)> = {
            let mut stmt = conn.prepare("SELECT path, id, size, mtime, status FROM tracks WHERE library_id = ?1 AND folder = ?2")?;
            stmt.query_map(params![lib.id, rel], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?
                .collect::<rusqlite::Result<_>>()?
        };
        // Files are read before the transaction starts, so the database is
        // never held while waiting for the network.
        let mut work = Vec::new();
        for name in files.iter().filter(|n| tags::is_audio(n)) {
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let abs = root.join(&path);
            self.update(|p| p.files += 1);
            let Ok(meta) = std::fs::metadata(&abs) else {
                self.update(|p| p.errors += 1);
                known.remove(&path);
                continue;
            };
            let (size, mtime) = (i64::try_from(meta.len()).unwrap_or(i64::MAX), mtime_ns(&meta));
            let existing = known.remove(&path);
            if let Some((_, s, m, status)) = &existing
                && *s == size
                && *m == mtime
                && status != "missing"
            {
                continue;
            }
            self.update(|p| p.files_read += 1);
            let fingerprint = match tags::fingerprint(&abs, meta.len()) {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("cannot read {}: {e}", abs.display());
                    self.update(|p| p.errors += 1);
                    continue;
                }
            };
            let read = tags::read(&abs);
            work.push((path, existing.map(|k| k.0), size, mtime, fingerprint, read));
        }
        let now = db::now();
        db::atomic(conn, || -> Result<()> {
            for (path, id, size, mtime, fingerprint, read) in &work {
                let (status, problem, meta) = match read {
                    Ok(m) => ("ok", None, m.clone()),
                    Err(e) => ("unreadable", Some(e.as_str()), Meta::default()),
                };
                if status == "unreadable" {
                    self.update(|p| p.unreadable += 1);
                }
                let id = match id {
                    Some(id) => {
                        self.update(|p| p.updated += 1);
                        Some(*id)
                    }
                    None => {
                        let started = self.progress.lock().started.unwrap_or(now);
                        match moved_from(conn, lib, *size, fingerprint)? {
                            Some((id, missing_since)) => {
                                self.update(|p| {
                                    p.moved += 1;
                                    // Its old folder came first in this scan and
                                    // counted it as missing; it is not.
                                    if missing_since.is_some_and(|t| t >= started) {
                                        p.missing = p.missing.saturating_sub(1);
                                    }
                                });
                                Some(id)
                            }
                            None => {
                                self.update(|p| p.added += 1);
                                None
                            }
                        }
                    }
                };
                save(conn, lib.id, id, path, rel, *size, *mtime, fingerprint, status, problem, &meta, now)?;
            }
            // Tracks whose files were not found here any more.
            for (path, (id, _, _, status)) in &known {
                if status != "missing" {
                    conn.execute("UPDATE tracks SET status = 'missing', missing_since = ?2 WHERE id = ?1", params![id, now])?;
                    self.update(|p| p.missing += 1);
                    tracing::info!("missing: {path}");
                }
            }
            crate::group::regroup(conn, lib.id, rel)?;
            crate::health::record_leftovers(conn, lib.id, root, rel, files)?;
            conn.execute(
                "INSERT INTO folders (library_id, path, mtime, cover) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (library_id, path) DO UPDATE SET mtime = excluded.mtime, cover = excluded.cover",
                params![lib.id, rel, mtime, cover(files)],
            )?;
            Ok(())
        })
    }
}

/// A track this new file is a moved or renamed copy of: same size and
/// content, and its old file is gone.
/// Returns its id and when it was marked missing, if it was.
fn moved_from(conn: &Connection, lib: &Library, size: i64, fingerprint: &str) -> Result<Option<(i64, Option<i64>)>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, status, missing_since FROM tracks WHERE library_id = ?1 AND size = ?2 AND fingerprint = ?3
         ORDER BY status = 'missing' DESC, id",
    )?;
    let candidates: Vec<(i64, String, String, Option<i64>)> = stmt
        .query_map(params![lib.id, size, fingerprint], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(candidates
        .into_iter()
        .find(|(_, path, status, _)| status == "missing" || !lib.path.join(path).exists())
        .map(|(id, _, _, since)| (id, since)))
}

fn save(
    conn: &Connection,
    library_id: i64,
    id: Option<i64>,
    path: &str,
    folder: &str,
    size: i64,
    mtime: i64,
    fingerprint: &str,
    status: &str,
    problem: Option<&str>,
    m: &Meta,
    now: i64,
) -> Result<()> {
    let id = match id {
        Some(id) => id,
        None => {
            conn.execute(
                "INSERT INTO tracks (library_id, path, folder, size, mtime, fingerprint, added, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![library_id, path, folder, size, mtime, fingerprint, now],
            )?;
            conn.last_insert_rowid()
        }
    };
    conn.execute(
        "UPDATE tracks SET path = ?2, folder = ?3, size = ?4, mtime = ?5, fingerprint = ?6, status = ?7, problem = ?8,
            missing_since = NULL, format = ?9, duration_ms = ?10, bitrate = ?11, sample_rate = ?12, channels = ?13,
            bit_depth = ?14, has_art = ?15, title = ?16, artist = ?17, album_artist = ?18, album = ?19, track_no = ?20,
            track_total = ?21, disc_no = ?22, disc_total = ?23, year = ?24, date = ?25, genre = ?26, composer = ?27,
            compilation = ?28, sort_title = ?29, sort_artist = ?30, sort_album_artist = ?31, sort_album = ?32,
            mb_recording_id = ?33, mb_track_id = ?34, mb_album_id = ?35, mb_artist_id = ?36, mb_album_artist_id = ?37,
            rg_track_gain = ?38, rg_track_peak = ?39, rg_album_gain = ?40, rg_album_peak = ?41, comment = ?42, updated = ?43
         WHERE id = ?1",
        params![
            id, path, folder, size, mtime, fingerprint, status, problem,
            (!m.format.is_empty()).then_some(&m.format), m.duration_ms, m.bitrate, m.sample_rate, m.channels,
            m.bit_depth, m.has_art, m.title, m.artist, m.album_artist, m.album, m.track_no,
            m.track_total, m.disc_no, m.disc_total, m.year, m.date, m.genre, m.composer,
            m.compilation, m.sort_title, m.sort_artist, m.sort_album_artist, m.sort_album,
            m.mb_recording_id, m.mb_track_id, m.mb_album_id, m.mb_artist_id, m.mb_album_artist_id,
            m.rg_track_gain, m.rg_track_peak, m.rg_album_gain, m.rg_album_peak, m.comment, now
        ],
    )?;
    Ok(())
}

/// The folder's picture: a conventionally named one, else the only one.
fn cover(files: &[String]) -> Option<String> {
    let images: Vec<&String> = files
        .iter()
        .filter(|f| {
            let l = f.to_ascii_lowercase();
            [".jpg", ".jpeg", ".png", ".webp"].iter().any(|e| l.ends_with(e))
        })
        .collect();
    for wanted in ["cover", "folder", "front", "album"] {
        if let Some(f) = images.iter().find(|f| f.to_ascii_lowercase().rsplit_once('.').is_some_and(|(stem, _)| stem == wanted)) {
            return Some((*f).clone());
        }
    }
    (images.len() == 1).then(|| images[0].clone())
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.mtime().saturating_mul(1_000_000_000).saturating_add(meta.mtime_nsec())
}

pub(crate) fn lock(data: &Path) -> Result<std::fs::File> {
    let path = data.join("scan.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => bail!("a scan is running already"),
        Err(std::fs::TryLockError::Error(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

/// How many tracks a library holds, by status (for tests and the CLI).
pub fn counts(conn: &Connection, library_id: i64) -> Result<(i64, i64, i64)> {
    Ok(conn
        .query_row(
            "SELECT count(*) FILTER (WHERE status = 'ok'), count(*) FILTER (WHERE status = 'missing'),
                    count(*) FILTER (WHERE status = 'unreadable') FROM tracks WHERE library_id = ?1",
            [library_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .unwrap_or((0, 0, 0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers() {
        let names = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(cover(&names(&["a.mp3", "Folder.JPG", "back.jpg"])).as_deref(), Some("Folder.JPG"));
        assert_eq!(cover(&names(&["a.mp3", "scan.png"])).as_deref(), Some("scan.png"));
        assert_eq!(cover(&names(&["a.mp3", "x.jpg", "y.jpg"])), None);
    }
}
