//! All SQL: the schema, its upgrades and every query.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

/// The schema this build writes. Each upgrade step in `migrate` raises
/// `PRAGMA user_version` by one, inside its own transaction.
pub const SCHEMA_VERSION: i64 = 1;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    migrate(&conn)?;
    Ok(conn)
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
    Ok(())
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
