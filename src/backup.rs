//! Database backups: copies of `aoede.db` in `<data>/backups/`.
//!
//! A backup is made with `VACUUM INTO`, which writes a consistent copy while
//! Aoede keeps running, then checked (`PRAGMA integrity_check`) before it
//! is given its name, so a backup in the list is a good one. Kinds:
//!
//! - `manual`: made from the page or `aoede backup`; the last 10 are kept;
//! - `daily`: made once a day while Aoede runs; the last 7 are kept;
//! - `before-upgrade`: made by the install script; the last 5 are kept
//!   (older ones it made by copying files may have a `-wal` beside them,
//!   which a restore takes along);
//! - `before-restore`: the database a restore replaced; the last 5 are kept.
//!
//! The music is never part of a backup: only what Aoede knows about it
//! (plays, ratings, playlists, settings).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::Connection;
use serde::Serialize;

use crate::db;

const KEEP: &[(&str, usize)] = &[("manual", 10), ("daily", 7), ("before-upgrade", 5), ("before-restore", 5)];
const DAY: i64 = 24 * 60 * 60;

pub fn dir(data: &Path) -> PathBuf {
    data.join("backups")
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub kind: String,
    pub size: u64,
    /// Unix seconds.
    pub made: i64,
}

/// `aoede-manual-2026-12-16-184435.db` → `manual`; the install script's
/// `before-upgrade-2026-12-16-184435.db` → `before-upgrade`.
fn kind_of(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".db")?;
    let stem = stem.strip_prefix("aoede-").unwrap_or(stem);
    // The kind is what comes before the date (four digits).
    let at = stem.char_indices().find(|&(i, _)| stem[i..].len() >= 4 && stem[i..i + 4].bytes().all(|b| b.is_ascii_digit()))?.0;
    let kind = stem[..at].trim_end_matches('-');
    (!kind.is_empty() && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')).then(|| kind.to_string())
}

/// The backups there are, newest first.
pub fn list(data: &Path) -> Result<Vec<Backup>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir(data)) else { return Ok(out) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(kind) = kind_of(&name) else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let made = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        out.push(Backup { name, kind, size: meta.len(), made: i64::try_from(made).unwrap_or(0) });
    }
    out.sort_by(|a, b| b.made.cmp(&a.made).then_with(|| b.name.cmp(&a.name)));
    Ok(out)
}

/// The path of a backup by its name, if it is one (never anything else).
pub fn find(data: &Path, name: &str) -> Result<Option<PathBuf>> {
    Ok(list(data)?.into_iter().find(|b| b.name == name).map(|b| dir(data).join(b.name)))
}

fn stamp() -> String {
    // UTC, from the clock, without pulling in a date library.
    let secs = db::now();
    let days = secs.div_euclid(DAY);
    let rest = secs.rem_euclid(DAY);
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Days since 1970-01-01 to a date (Howard Hinnant's algorithm).
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Makes a backup of the database `conn` is open on.
pub fn make(conn: &Connection, data: &Path, kind: &str) -> Result<Backup> {
    let folder = dir(data);
    std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    let mut name = format!("aoede-{kind}-{}.db", stamp());
    let mut n = 1;
    while folder.join(&name).exists() {
        n += 1;
        name = format!("aoede-{kind}-{}-{n}.db", stamp());
    }
    let part = folder.join(format!("{name}.part"));
    let _ = std::fs::remove_file(&part);
    let made = (|| {
        conn.execute("VACUUM INTO ?1", [part.to_string_lossy()])?;
        check(&part)?;
        std::fs::rename(&part, folder.join(&name))?;
        anyhow::Ok(())
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&part);
        return Err(e.context("making the backup"));
    }
    prune(data)?;
    let size = std::fs::metadata(folder.join(&name)).map_or(0, |m| m.len());
    tracing::info!("backup {name} made ({size} bytes)");
    Ok(Backup { name, kind: kind.into(), size, made: db::now() })
}

/// That a file is a sound Aoede database, and which schema it has.
pub fn check(path: &Path) -> Result<i64> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening {}", path.display()))?;
    let ok: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).context("not an SQLite database")?;
    if ok != "ok" {
        bail!("{} is damaged: {ok}", path.display());
    }
    let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('tracks', 'libraries')", [], |r| r.get(0))?;
    if tables != 2 {
        bail!("{} is not an Aoede database", path.display());
    }
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Removes the oldest of each kind beyond what is kept.
fn prune(data: &Path) -> Result<()> {
    let all = list(data)?;
    for (kind, keep) in KEEP {
        for old in all.iter().filter(|b| b.kind == *kind).skip(*keep) {
            let _ = std::fs::remove_file(dir(data).join(&old.name));
            for extra in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(dir(data).join(format!("{}{extra}", old.name)));
            }
        }
    }
    Ok(())
}

pub fn remove(data: &Path, name: &str) -> Result<bool> {
    let Some(path) = find(data, name)? else { return Ok(false) };
    std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    Ok(true)
}

/// Whether a daily backup is due: none in the last day.
pub fn daily_due(data: &Path) -> Result<bool> {
    let newest = list(data)?.into_iter().filter(|b| b.kind == "daily").map(|b| b.made).max();
    Ok(newest.is_none_or(|t| db::now() - t >= DAY - 600))
}

/// Puts a backup in place of the database at `db_path`, keeping the one
/// replaced as a `before-restore` backup. Aoede must not be running: the
/// caller holds the data folder's lock.
pub fn restore(data: &Path, db_path: &Path, from: &Path) -> Result<i64> {
    let schema = check(from)?;
    if schema > db::SCHEMA_VERSION {
        bail!("that backup is from a newer Aoede (schema {schema}; this one knows {})", db::SCHEMA_VERSION);
    }
    let folder = dir(data);
    std::fs::create_dir_all(&folder)?;
    if db_path.exists() {
        // A consistent copy of the current database, WAL and all.
        let current = Connection::open(db_path)?;
        let keep = folder.join(format!("aoede-before-restore-{}.db", stamp()));
        current.execute("VACUUM INTO ?1", [keep.to_string_lossy()])?;
        drop(current);
    }
    let part = db_path.with_extension("db.restoring");
    std::fs::copy(from, &part).with_context(|| format!("copying {}", from.display()))?;
    for extra in ["db-wal", "db-shm"] {
        let _ = std::fs::remove_file(db_path.with_extension(extra));
    }
    // A copy made as files, with its write-ahead log: that holds the newest
    // changes, and SQLite reads it in when the database is next opened.
    let wal = PathBuf::from(format!("{}-wal", from.display()));
    if wal.is_file() {
        std::fs::copy(&wal, db_path.with_extension("db-wal"))?;
    }
    std::fs::rename(&part, db_path)?;
    prune(data)?;
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_names() {
        assert_eq!(kind_of("aoede-manual-2026-12-16-184435.db").as_deref(), Some("manual"));
        assert_eq!(kind_of("aoede-daily-2026-12-16-184435-2.db").as_deref(), Some("daily"));
        assert_eq!(kind_of("before-upgrade-2026-12-16-184435.db").as_deref(), Some("before-upgrade"));
        assert_eq!(kind_of("aoede-before-restore-2026-12-16-000000.db").as_deref(), Some("before-restore"));
        assert_eq!(kind_of("before-upgrade-2026-12-16-184435.db-wal"), None);
        assert_eq!(kind_of("notes.txt"), None);
        assert_eq!(kind_of("../x-2026.db"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_803), (2026, 12, 16));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }
}
