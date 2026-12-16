//! All SQL: the schema, its upgrades and every query.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

/// The schema this build writes. Each upgrade step in `migrate` raises
/// `PRAGMA user_version` by one, inside its own transaction.
pub const SCHEMA_VERSION: i64 = 3;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    migrate(&conn)?;
    Ok(conn)
}

/// Rolls an open savepoint back if `atomic`'s work unwinds, so a panic can
/// never leave a connection inside a half-done transaction.
struct Savepoint<'a> {
    conn: &'a Connection,
    open: bool,
}

impl Drop for Savepoint<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.conn.execute_batch("ROLLBACK TO aoede; RELEASE aoede");
        }
    }
}

/// Runs `work` so that all of its writes happen or, if it fails, none do.
pub fn atomic<T, E: From<rusqlite::Error>>(conn: &Connection, work: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    conn.execute_batch("SAVEPOINT aoede")?;
    let mut guard = Savepoint { conn, open: true };
    let value = work()?;
    conn.execute_batch("RELEASE aoede")?;
    guard.open = false;
    Ok(value)
}

/// Brings an older database up to `SCHEMA_VERSION`. A database written by a
/// newer Aoede is refused rather than guessed at.
pub fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("the database is from a newer Aoede (schema {version}, this build knows {SCHEMA_VERSION}); install that version or newer");
    }
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
            CREATE TABLE settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            ) STRICT;
            PRAGMA user_version = 1;
            COMMIT;",
        )?;
    }
    if version < 2 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_2}PRAGMA user_version = 2;COMMIT;"))?;
    }
    if version < 3 {
        atomic(conn, || -> Result<()> {
            conn.execute_batch(SCHEMA_3)?;
            crate::group::regroup_all(conn)?;
            conn.execute_batch("INSERT INTO tracks_fts (tracks_fts) VALUES ('rebuild'); PRAGMA user_version = 3;")?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Libraries, their folders and their tracks (step 1 of the plan).
///
/// A track's `id` is its identity: it stays when the file is renamed or
/// moved (the row's `path` changes) and when its tags change (the row is
/// updated). A file that disappears keeps its row, marked `missing`, so
/// what belongs to it survives until it turns up again.
const SCHEMA_2: &str = "
CREATE TABLE libraries (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL UNIQUE,
    path      TEXT NOT NULL,
    kind      TEXT NOT NULL CHECK (kind IN ('music', 'mixes', 'audiobooks')),
    skip      TEXT NOT NULL DEFAULT '[]',     -- JSON list of folders to leave out
    added     INTEGER NOT NULL,
    last_scan INTEGER
) STRICT;

-- Folders as last seen, to tell a quick scan which ones changed.
CREATE TABLE folders (
    id         INTEGER PRIMARY KEY,
    library_id INTEGER NOT NULL REFERENCES libraries ON DELETE CASCADE,
    path       TEXT NOT NULL,                 -- relative to the library, '' for its root
    mtime      INTEGER NOT NULL,              -- nanoseconds
    cover      TEXT,                          -- picture file in the folder, if any
    UNIQUE (library_id, path)
) STRICT;

CREATE TABLE tracks (
    id            INTEGER PRIMARY KEY,
    library_id    INTEGER NOT NULL REFERENCES libraries ON DELETE CASCADE,
    path          TEXT NOT NULL,              -- relative to the library
    folder        TEXT NOT NULL,              -- relative folder of path
    size          INTEGER NOT NULL,
    mtime         INTEGER NOT NULL,           -- nanoseconds
    fingerprint   TEXT NOT NULL,              -- tags::fingerprint
    status        TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok', 'unreadable', 'missing')),
    problem       TEXT,
    missing_since INTEGER,
    format        TEXT,
    duration_ms   INTEGER,
    bitrate       INTEGER,                    -- kbit/s
    sample_rate   INTEGER,
    channels      INTEGER,
    bit_depth     INTEGER,
    has_art       INTEGER NOT NULL DEFAULT 0,
    title TEXT, artist TEXT, album_artist TEXT, album TEXT,
    track_no INTEGER, track_total INTEGER, disc_no INTEGER, disc_total INTEGER,
    year INTEGER, date TEXT, genre TEXT, composer TEXT,
    compilation   INTEGER NOT NULL DEFAULT 0,
    sort_title TEXT, sort_artist TEXT, sort_album_artist TEXT, sort_album TEXT,
    mb_recording_id TEXT, mb_track_id TEXT, mb_album_id TEXT, mb_artist_id TEXT, mb_album_artist_id TEXT,
    rg_track_gain REAL, rg_track_peak REAL, rg_album_gain REAL, rg_album_peak REAL,
    comment       TEXT,
    added         INTEGER NOT NULL,
    updated       INTEGER NOT NULL,
    UNIQUE (library_id, path)
) STRICT;
CREATE INDEX tracks_content ON tracks (size, fingerprint);
CREATE INDEX tracks_folder ON tracks (library_id, folder);
";

/// Browsing and search (step 2): how tracks group into albums and sort
/// (see `group`), and a full-text index kept in step by triggers.
const SCHEMA_3: &str = "
ALTER TABLE tracks ADD COLUMN group_artist TEXT;   -- album artist, 'Various Artists', or main artist
ALTER TABLE tracks ADD COLUMN group_album TEXT;    -- album without disc marker
ALTER TABLE tracks ADD COLUMN artist_key TEXT;     -- sort keys, lower-case
ALTER TABLE tracks ADD COLUMN album_key TEXT;
ALTER TABLE tracks ADD COLUMN title_key TEXT;
-- Each sort order of the song list has an index in the same order, so
-- scrolling far down a big library does not sort the whole table.
CREATE INDEX tracks_artist ON tracks (artist_key, album_key, disc_no, track_no, title_key);
CREATE INDEX tracks_album ON tracks (album_key, group_artist, disc_no, track_no);
CREATE INDEX tracks_title ON tracks (title_key, artist_key);
CREATE INDEX tracks_added ON tracks (added, id);
CREATE INDEX tracks_genre ON tracks (genre COLLATE NOCASE);
CREATE INDEX tracks_group ON tracks (group_artist COLLATE NOCASE, group_album COLLATE NOCASE);

CREATE VIRTUAL TABLE tracks_fts USING fts5 (
    title, artist, album, group_artist, composer, genre, path,
    content = 'tracks', content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER tracks_fts_insert AFTER INSERT ON tracks BEGIN
    INSERT INTO tracks_fts (rowid, title, artist, album, group_artist, composer, genre, path)
    VALUES (new.id, new.title, new.artist, new.album, new.group_artist, new.composer, new.genre, new.path);
END;
CREATE TRIGGER tracks_fts_delete AFTER DELETE ON tracks BEGIN
    INSERT INTO tracks_fts (tracks_fts, rowid, title, artist, album, group_artist, composer, genre, path)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.group_artist, old.composer, old.genre, old.path);
END;
CREATE TRIGGER tracks_fts_update AFTER UPDATE ON tracks BEGIN
    INSERT INTO tracks_fts (tracks_fts, rowid, title, artist, album, group_artist, composer, genre, path)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.group_artist, old.composer, old.genre, old.path);
    INSERT INTO tracks_fts (rowid, title, artist, album, group_artist, composer, genre, path)
    VALUES (new.id, new.title, new.artist, new.album, new.group_artist, new.composer, new.genre, new.path);
END;
";

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX))
}

pub fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Marks the data folder as in use by a running server, for as long as the
/// returned file is kept, so a second server on the same folder is refused.
pub fn lock_data_dir(data: &Path) -> Result<std::fs::File> {
    let path = data.join("aoede.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            bail!("an Aoede server is running on {} already. Stop it first (systemctl stop aoede).", data.display())
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_database_gets_the_current_schema_and_reopens() {
        let dir = std::env::temp_dir().join(format!("aoede-db-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("aoede.db");
        let _ = std::fs::remove_file(&path);
        assert_eq!(schema_version(&open(&path).unwrap()).unwrap(), SCHEMA_VERSION);
        assert_eq!(schema_version(&open(&path).unwrap()).unwrap(), SCHEMA_VERSION);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn newer_database_is_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        assert!(migrate(&conn).is_err());
    }
}
