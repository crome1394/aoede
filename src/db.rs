//! All SQL: the schema, its upgrades and every query.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

/// The schema this build writes. Each upgrade step in `migrate` raises
/// `PRAGMA user_version` by one, inside its own transaction.
pub const SCHEMA_VERSION: i64 = 17;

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
            // The search index is filled straight after its triggers are
            // made: they expect every row they change to be in it already,
            // so no track may change in between. Grouping fills the new
            // columns in the last step, with the code of this version.
            conn.execute_batch(SCHEMA_3)?;
            conn.execute_batch(SCHEMA_3_SEARCH)?;
            conn.execute_batch("INSERT INTO tracks_fts (tracks_fts) VALUES ('rebuild'); PRAGMA user_version = 3;")?;
            Ok(())
        })?;
    }
    if version < 4 {
        atomic(conn, || -> Result<()> {
            conn.execute_batch(SCHEMA_4)?;
            crate::group::regroup_all(conn)?;
            conn.execute_batch("PRAGMA user_version = 4;")?;
            Ok(())
        })?;
    }
    if version < 5 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_5}PRAGMA user_version = 5;COMMIT;"))?;
    }
    if version < 6 {
        atomic(conn, || -> Result<()> {
            conn.execute_batch(SCHEMA_6)?;
            let starters: Vec<(String, String, serde_json::Value)> = serde_json::from_str(crate::playlists::STARTERS)?;
            for (_, name, rules) in starters {
                conn.execute(
                    "INSERT INTO playlists (name, kind, rules, created, changed) VALUES (?1, 'smart', ?2, ?3, ?3)",
                    rusqlite::params![name, rules.to_string(), now()],
                )?;
            }
            conn.execute_batch("PRAGMA user_version = 6;")?;
            Ok(())
        })?;
    }
    if version < 7 {
        atomic(conn, || -> Result<()> {
            conn.execute_batch(SCHEMA_7)?;
            conn.execute(
                "INSERT INTO playlists (name, kind, rules, created, changed) VALUES (?1, 'smart', ?2, ?3, ?3)",
                rusqlite::params!["Mixes I didn't finish", crate::playlists::UNFINISHED, now()],
            )?;
            conn.execute_batch("PRAGMA user_version = 7;")?;
            Ok(())
        })?;
    }
    if version < 8 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_8}PRAGMA user_version = 8;COMMIT;"))?;
    }
    if version < 9 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_9}PRAGMA user_version = 9;COMMIT;"))?;
    }
    if version < 10 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_10}PRAGMA user_version = 10;COMMIT;"))?;
    }
    if version < 11 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_11}PRAGMA user_version = 11;COMMIT;"))?;
    }
    if version < 12 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_12}PRAGMA user_version = 12;COMMIT;"))?;
    }
    if version < 13 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_13}PRAGMA user_version = 13;COMMIT;"))?;
    }
    if version < 14 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA_14}PRAGMA user_version = 14;COMMIT;"))?;
    }
    if version < 15 {
        atomic(conn, || -> Result<()> {
            conn.execute_batch(SCHEMA_15)?;
            crate::playlists::mark_starters(conn)?;
            conn.execute_batch("PRAGMA user_version = 15;")?;
            Ok(())
        })?;
    }
    if version < 16 {
        // Copies are ranked once the database is up to date (below).
        conn.execute_batch(&format!("BEGIN;{SCHEMA_16}PRAGMA user_version = 16;COMMIT;"))?;
    }
    if version < 17 {
        conn.execute_batch("BEGIN;ALTER TABLE tracks ADD COLUMN better_id INTEGER;PRAGMA user_version = 17;COMMIT;")?;
        crate::dups::refresh(conn)?;
    }
    Ok(())
}

/// Copies of one song (see `dups`): each copy's group and its rank in it
/// (0 is shown under "Show one copy of each song"), and copies chosen by
/// hand.
const SCHEMA_16: &str = "
ALTER TABLE tracks ADD COLUMN dup_key TEXT;
ALTER TABLE tracks ADD COLUMN dup_rank INTEGER;
CREATE INDEX tracks_dups ON tracks (dup_key, dup_rank);
CREATE TABLE dup_choices (
    key      TEXT PRIMARY KEY,
    track_id INTEGER NOT NULL
) STRICT;
";

/// Editing tags (after 0.1): a step that writes tags into a file keeps
/// what it sets and what was there, so it can be shown and undone:
/// `{"set": {field: value}, "before": {field: value}, "size": n, "mtime": ns}`.
const SCHEMA_12: &str = "
ALTER TABLE change_steps ADD COLUMN edit TEXT;
";

/// The starter "Mixes I didn't finish" is called "Unfinished", where its
/// owner has no playlist of that name already.
const SCHEMA_14: &str = "
UPDATE playlists SET name = 'Unfinished'
WHERE name = 'Mixes I didn''t finish' AND kind = 'smart'
  AND NOT EXISTS (SELECT 1 FROM playlists o WHERE o.owner = playlists.owner AND o.name = 'Unfinished' COLLATE NOCASE);
";

/// Smart playlists to set up (after 0.1): which built-in one each began
/// as, and whether the sidebar shows it (see `playlists::mark_starters`).
const SCHEMA_15: &str = "
ALTER TABLE playlists ADD COLUMN starter TEXT;
ALTER TABLE playlists ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
";

/// MusicBrainz's answers, kept a week (see `lookup`).
const SCHEMA_13: &str = "
CREATE TABLE lookup_cache (
  url TEXT PRIMARY KEY,
  body TEXT NOT NULL,
  at INTEGER NOT NULL
) STRICT;
";

/// People (after 0.1): each signs in with a name and has their own plays,
/// ratings, loved songs, places in mixes, queue and playlists. What there
/// was becomes the first person's, an admin named `admin` (renamed on the
/// Users page). Permissions: `admin` (people, libraries, settings,
/// backups: everything), `add_music` (the inbox), `fix_library` (scans and
/// library health).
const SCHEMA_11: &str = "
CREATE TABLE users (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password    TEXT,                                   -- Argon2id hash; NULL until set
    admin       INTEGER NOT NULL DEFAULT 0,
    add_music   INTEGER NOT NULL DEFAULT 0,
    fix_library INTEGER NOT NULL DEFAULT 0,
    created     INTEGER NOT NULL
) STRICT;
INSERT INTO users (id, name, password, admin, add_music, fix_library, created)
    VALUES (1, 'admin', (SELECT value FROM settings WHERE key = 'auth.password'), 1, 1, 1, unixepoch());
DELETE FROM settings WHERE key = 'auth.password';
ALTER TABLE sessions ADD COLUMN user_id INTEGER NOT NULL DEFAULT 1;
CREATE TABLE user_tracks_by_user (
    user_id     INTEGER NOT NULL REFERENCES users ON DELETE CASCADE,
    track_id    INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    rating      INTEGER CHECK (rating BETWEEN 1 AND 5),
    starred     INTEGER,
    plays       INTEGER NOT NULL DEFAULT 0,
    skips       INTEGER NOT NULL DEFAULT 0,
    last_played INTEGER,
    resume_ms   INTEGER,
    resume_at   INTEGER,
    PRIMARY KEY (user_id, track_id)
) STRICT;
INSERT INTO user_tracks_by_user (user_id, track_id, rating, starred, plays, skips, last_played, resume_ms, resume_at)
    SELECT 1, track_id, rating, starred, plays, skips, last_played, resume_ms, resume_at FROM user_tracks;
DROP TABLE user_tracks;
ALTER TABLE user_tracks_by_user RENAME TO user_tracks;
CREATE INDEX user_tracks_track ON user_tracks (track_id);
ALTER TABLE plays ADD COLUMN user_id INTEGER NOT NULL DEFAULT 1;
ALTER TABLE playlists ADD COLUMN owner INTEGER NOT NULL DEFAULT 1;
CREATE INDEX playlists_owner ON playlists (owner);
ALTER TABLE activity ADD COLUMN user_id INTEGER;
UPDATE activity SET user_id = 1;
UPDATE settings SET key = 'queue.tracks.1' WHERE key = 'queue.tracks';
UPDATE settings SET key = 'queue.place.1' WHERE key = 'queue.place';
";

/// Volume levelling (step 9): loudness measured by the file check, for songs
/// without ReplayGain tags. `silent`: measured, but nothing to measure.
const SCHEMA_10: &str = "
ALTER TABLE track_checks ADD COLUMN loudness REAL;          -- LUFS (EBU R128)
ALTER TABLE track_checks ADD COLUMN peak REAL;              -- true peak, linear
ALTER TABLE track_checks ADD COLUMN silent INTEGER NOT NULL DEFAULT 0;
";

/// Library health (step 8): the damage check's findings, files beside the
/// music that are not music, and trash steps in change plans.
const SCHEMA_9: &str = "
CREATE TABLE track_checks (
    track_id  INTEGER PRIMARY KEY REFERENCES tracks ON DELETE CASCADE,
    mtime     INTEGER NOT NULL,                     -- the file checked; a change means check again
    checked   INTEGER NOT NULL,
    ok        INTEGER NOT NULL,
    problem   TEXT,
    damage_ms INTEGER                               -- where the damage starts, if known
) STRICT;
CREATE INDEX track_checks_bad ON track_checks (ok) WHERE ok = 0;
CREATE TABLE leftovers (
    library_id INTEGER NOT NULL REFERENCES libraries ON DELETE CASCADE,
    folder     TEXT NOT NULL,
    name       TEXT NOT NULL,
    size       INTEGER NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('junk', 'archive', 'other')),
    PRIMARY KEY (library_id, folder, name)
) STRICT, WITHOUT ROWID;
ALTER TABLE change_steps ADD COLUMN track_id INTEGER;   -- trash: the song moved away
ALTER TABLE change_steps ADD COLUMN keep_id INTEGER;    -- trash: the copy its plays go to
";

/// Adding music (step 7): uploads waiting in the inbox, change plans and
/// their steps, and a log of everything Aoede ever did to a file (kept).
const SCHEMA_8: &str = "
ALTER TABLE libraries ADD COLUMN template TEXT;          -- NULL: the kind's default
CREATE TABLE inbox (
    id          INTEGER PRIMARY KEY,
    batch       TEXT NOT NULL,                           -- one drop or choice of files
    name        TEXT NOT NULL,                           -- as uploaded, with its folders
    stored      TEXT NOT NULL,                           -- file name in the inbox folder
    size        INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('audio', 'extra')),
    meta        TEXT,                                    -- tags::Meta as JSON
    problem     TEXT,                                    -- why the tags could not be read
    added       INTEGER NOT NULL,
    library_id  INTEGER REFERENCES libraries ON DELETE SET NULL,
    target      TEXT                                     -- a path chosen by hand
) STRICT;
CREATE TABLE change_plans (
    id       INTEGER PRIMARY KEY,
    created  INTEGER NOT NULL,
    status   TEXT NOT NULL CHECK (status IN ('planned', 'applying', 'done', 'failed', 'stopped', 'cancelled')),
    finished INTEGER,
    error    TEXT
) STRICT;
CREATE TABLE change_steps (
    plan_id    INTEGER NOT NULL REFERENCES change_plans ON DELETE CASCADE,
    n          INTEGER NOT NULL,
    op         TEXT NOT NULL,
    inbox_id   INTEGER,
    name       TEXT NOT NULL,
    library_id INTEGER NOT NULL,
    path       TEXT NOT NULL,
    size       INTEGER NOT NULL,
    sha256     TEXT NOT NULL,
    status     TEXT NOT NULL CHECK (status IN ('planned', 'done', 'failed')),
    error      TEXT,
    temp       TEXT,                                     -- the copy's name while it is checked
    PRIMARY KEY (plan_id, n)
) STRICT, WITHOUT ROWID;
CREATE TABLE change_log (
    id         INTEGER PRIMARY KEY,
    at         INTEGER NOT NULL,
    plan_id    INTEGER,
    op         TEXT NOT NULL,
    library_id INTEGER,
    path       TEXT NOT NULL,
    detail     TEXT NOT NULL
) STRICT;
";

/// Mixes (step 6): chapters inside long files, and where you stopped.
/// `chapter_checks` records what the scan looked at, so it looks again only
/// when the file or its folder (a new or edited cue sheet) changes.
const SCHEMA_7: &str = "
CREATE TABLE chapters (
    track_id  INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    n         INTEGER NOT NULL,
    start_ms  INTEGER NOT NULL,
    title     TEXT,
    performer TEXT,
    PRIMARY KEY (track_id, n)
) STRICT, WITHOUT ROWID;
CREATE TABLE chapter_checks (
    track_id     INTEGER PRIMARY KEY REFERENCES tracks ON DELETE CASCADE,
    mtime        INTEGER NOT NULL,
    folder_mtime INTEGER NOT NULL,
    cue          TEXT,                            -- the cue sheet used, if any
    source       TEXT NOT NULL                    -- 'cue', 'file' or ''
) STRICT;
ALTER TABLE user_tracks ADD COLUMN resume_ms INTEGER;   -- where you stopped, or NULL
ALTER TABLE user_tracks ADD COLUMN resume_at INTEGER;   -- when
";

/// Playlists, folders of them, and smart playlists (step 5). A song is in
/// a playlist once; `position` orders it.
const SCHEMA_6: &str = "
CREATE TABLE playlists (
    id      INTEGER PRIMARY KEY,
    name    TEXT NOT NULL,
    kind    TEXT NOT NULL CHECK (kind IN ('list', 'smart', 'folder')),
    parent  INTEGER REFERENCES playlists ON DELETE SET NULL,   -- the folder it is in
    rules   TEXT,                                               -- smart: playlists::Rules as JSON
    created INTEGER NOT NULL,
    changed INTEGER NOT NULL
) STRICT;
CREATE TABLE playlist_items (
    playlist_id INTEGER NOT NULL REFERENCES playlists ON DELETE CASCADE,
    track_id    INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    added       INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX playlist_items_order ON playlist_items (playlist_id, position);
CREATE INDEX playlist_items_track ON playlist_items (track_id);
";

/// Signing in, and what you do with your music (step 4 of the plan).
///
/// One person uses Aoede, so there are no users: the password is the
/// `auth.password` setting. What belongs to a song is keyed by its track
/// id, which survives renames and moves, and is kept while it is missing.
const SCHEMA_5: &str = "
CREATE TABLE sessions (
    id         INTEGER PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,              -- SHA-256 of the cookie
    created    INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL,
    expires    INTEGER NOT NULL,
    long       INTEGER NOT NULL,                  -- 'keep me signed in'
    ip         TEXT NOT NULL,
    agent      TEXT NOT NULL
) STRICT;
CREATE TABLE user_tracks (
    track_id    INTEGER PRIMARY KEY REFERENCES tracks ON DELETE CASCADE,
    rating      INTEGER CHECK (rating BETWEEN 1 AND 5),
    starred     INTEGER,                          -- when, or NULL
    plays       INTEGER NOT NULL DEFAULT 0,
    skips       INTEGER NOT NULL DEFAULT 0,
    last_played INTEGER
) STRICT;
CREATE TABLE plays (
    id       INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    at       INTEGER NOT NULL,                    -- when it started
    heard    INTEGER NOT NULL,                    -- seconds actually played
    counted  INTEGER NOT NULL                     -- reached the play rule
) STRICT;
CREATE INDEX plays_track ON plays (track_id);
CREATE INDEX plays_at ON plays (at);
CREATE TABLE activity (
    id     INTEGER PRIMARY KEY,
    at     INTEGER NOT NULL,
    what   TEXT NOT NULL,                         -- signed-in, wrong-password, ...
    detail TEXT NOT NULL DEFAULT '',
    ip     TEXT NOT NULL DEFAULT '',
    agent  TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX activity_at ON activity (at);
";

/// Writes a line to the activity log (Settings → Account), keeping a year.
pub fn log(conn: &Connection, what: &str, detail: &str, ip: &str, agent: &str) {
    write_log(conn, None, what, detail, ip, agent);
}

/// `log`, for something a person did.
pub fn log_as(conn: &Connection, user: i64, what: &str, detail: &str, ip: &str, agent: &str) {
    write_log(conn, Some(user), what, detail, ip, agent);
}

fn write_log(conn: &Connection, user: Option<i64>, what: &str, detail: &str, ip: &str, agent: &str) {
    let now = now();
    let done = conn
        .execute(
            "INSERT INTO activity (at, what, detail, ip, agent, user_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![now, what, detail, ip, agent.chars().take(300).collect::<String>(), user],
        )
        .and_then(|_| conn.execute("DELETE FROM activity WHERE at < ?1", [now - 365 * 86400]));
    if let Err(e) = done {
        tracing::warn!("could not log {what}: {e}");
    }
}

/// Names guessed from file names (see `guess`), waveforms kept in the
/// database rather than as thousands of small files, and a per-library
/// choice of working them out while scanning.
const SCHEMA_4: &str = "
ALTER TABLE tracks ADD COLUMN guess_title TEXT;    -- only when the tag is missing
ALTER TABLE tracks ADD COLUMN guess_artist TEXT;
ALTER TABLE tracks ADD COLUMN guess_album TEXT;
CREATE TABLE waves (
    track_id INTEGER PRIMARY KEY REFERENCES tracks ON DELETE CASCADE,
    mtime    INTEGER NOT NULL,                     -- the file's time when measured
    bars     BLOB NOT NULL                         -- wave::BARS bytes
) STRICT;
ALTER TABLE libraries ADD COLUMN waveforms INTEGER NOT NULL DEFAULT 0;
";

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
";

/// The search index of schema 3, created after the grouping is filled in.
const SCHEMA_3_SEARCH: &str = "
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

/// A stored setting, if set.
pub fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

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

    /// Upgrading a database that already holds tracks, one schema at a
    /// time, as a real installation does.
    #[test]
    fn upgrades_keep_existing_tracks() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT; {SCHEMA_2} PRAGMA user_version = 2;"))
            .unwrap();
        conn.execute("INSERT INTO libraries (id, name, path, kind, added) VALUES (1, 'L', '/x', 'music', 0)", []).unwrap();
        for (id, artist) in [(1, "Madonna"), (2, "Lionel Richie")] {
            conn.execute(
                "INSERT INTO tracks (id, library_id, path, folder, size, mtime, fingerprint, title, artist, album, added, updated)
                 VALUES (?1, 1, 'Hits/' || ?1 || '.mp3', 'Hits', 1, 1, 'f', 'Song ' || ?1, ?2, 'Hits (Disc 1)', 0, 0)",
                rusqlite::params![id, artist],
            )
            .unwrap();
        }
        migrate(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let (artist, album): (String, String) =
            conn.query_row("SELECT group_artist, group_album FROM tracks WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((artist.as_str(), album.as_str()), ("Various Artists", "Hits"));
        // The search index holds the old rows and follows changes to them.
        let found = |q: &str| -> i64 {
            conn.query_row("SELECT count(*) FROM tracks_fts WHERE tracks_fts MATCH ?1", [q], |r| r.get(0)).unwrap()
        };
        assert_eq!(found("madonna"), 1);
        conn.execute("UPDATE tracks SET artist = 'Cher' WHERE id = 1", []).unwrap();
        assert_eq!((found("madonna"), found("cher")), (0, 1));
        conn.execute("DELETE FROM tracks WHERE id = 2", []).unwrap();
        assert_eq!(found("lionel"), 0);
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok");
        conn.execute("INSERT INTO tracks_fts (tracks_fts) VALUES ('integrity-check')", []).unwrap();
    }

    #[test]
    fn newer_database_is_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        assert!(migrate(&conn).is_err());
    }
}
