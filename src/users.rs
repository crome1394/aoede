//! The people who use Aoede, and what each may do.
//!
//! Everyone listens, rates, loves and makes their own playlists; their
//! plays, ratings, places in mixes, queue and playlists are their own.
//! Changes that touch everyone's library need a permission:
//!
//! - `admin`: people and their permissions, libraries, network settings,
//!   backups: everything, the two below included;
//! - `add_music`: the inbox (uploading, and adding files to libraries);
//! - `fix_library`: scans, and library health (the damage check, moving
//!   duplicates and leftovers to the trash, forgetting missing songs).
//!
//! There is always at least one admin: the last one can be neither removed
//! nor made an ordinary user.

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db;

// The flags are the table's columns and the page's JSON, one each.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub admin: bool,
    pub add_music: bool,
    pub fix_library: bool,
    /// Whether a password is set.
    pub has_password: bool,
    pub created: i64,
}

/// What may be changed about someone (each field optional).
#[derive(Debug, Default, Deserialize)]
pub struct Change {
    pub name: Option<String>,
    pub admin: Option<bool>,
    pub add_music: Option<bool>,
    pub fix_library: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Admin,
    AddMusic,
    FixLibrary,
}

impl User {
    pub fn may(&self, p: Permission) -> bool {
        self.admin
            || match p {
                Permission::Admin => false,
                Permission::AddMusic => self.add_music,
                Permission::FixLibrary => self.fix_library,
            }
    }
}

const COLUMNS: &str = "id, name, admin, add_music, fix_library, password IS NOT NULL, created";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(0)?,
        name: r.get(1)?,
        admin: r.get(2)?,
        add_music: r.get(3)?,
        fix_library: r.get(4)?,
        has_password: r.get(5)?,
        created: r.get(6)?,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<User>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM users ORDER BY name COLLATE NOCASE"))?;
    Ok(stmt.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<User>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM users WHERE id = ?1"), [id], row).optional()?)
}

pub fn by_name(conn: &Connection, name: &str) -> Result<Option<User>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM users WHERE name = ?1"), [name.trim()], row).optional()?)
}

/// The admin a setup code sets the password of: the first one made.
pub fn first_admin(conn: &Connection) -> Result<Option<User>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM users WHERE admin ORDER BY id LIMIT 1"), [], row).optional()?)
}

pub fn password_hash(conn: &Connection, id: i64) -> Result<Option<String>> {
    Ok(conn.query_row("SELECT password FROM users WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
}

/// A name: 1 to 40 characters, no control characters.
pub fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        bail!("a name is 1 to 40 characters");
    }
    Ok(name.to_string())
}

/// Adds someone, with their own starter smart playlists.
pub fn create(conn: &Connection, name: &str, hash: Option<&str>, admin: bool, add_music: bool, fix_library: bool) -> Result<User> {
    let name = check_name(name)?;
    db::atomic(conn, || -> Result<User> {
        if by_name(conn, &name)?.is_some() {
            bail!("there is someone called “{name}” already");
        }
        conn.execute(
            "INSERT INTO users (name, password, admin, add_music, fix_library, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![name, hash, admin, add_music, fix_library, db::now()],
        )?;
        let id = conn.last_insert_rowid();
        crate::playlists::add_starters(conn, id)?;
        get(conn, id)?.ok_or_else(|| anyhow::anyhow!("the new user is gone"))
    })
}

fn admins(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT count(*) FROM users WHERE admin", [], |r| r.get(0))?)
}

pub fn change(conn: &Connection, id: i64, c: &Change) -> Result<User> {
    db::atomic(conn, || -> Result<User> {
        let Some(before) = get(conn, id)? else { bail!("there is no such person") };
        if let Some(name) = &c.name {
            let name = check_name(name)?;
            if by_name(conn, &name)?.is_some_and(|u| u.id != id) {
                bail!("there is someone called “{name}” already");
            }
            conn.execute("UPDATE users SET name = ?2 WHERE id = ?1", params![id, name])?;
        }
        if c.admin == Some(false) && before.admin && admins(conn)? <= 1 {
            bail!("{} is the only admin; make someone else an admin first", before.name);
        }
        for (column, value) in [("admin", c.admin), ("add_music", c.add_music), ("fix_library", c.fix_library)] {
            if let Some(v) = value {
                conn.execute(&format!("UPDATE users SET {column} = ?2 WHERE id = ?1"), params![id, v])?;
            }
        }
        get(conn, id)?.ok_or_else(|| anyhow::anyhow!("gone"))
    })
}

/// Sets someone's password (hashed already) and signs them out everywhere.
pub fn set_password_hash(conn: &Connection, id: i64, hash: &str) -> Result<()> {
    db::atomic(conn, || -> Result<()> {
        if conn.execute("UPDATE users SET password = ?2 WHERE id = ?1", params![id, hash])? != 1 {
            bail!("there is no such person");
        }
        conn.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
        Ok(())
    })
}

/// Removes someone with all that was theirs: plays, ratings, queue,
/// playlists. The music and everyone else's are untouched.
pub fn remove(conn: &Connection, id: i64) -> Result<bool> {
    db::atomic(conn, || -> Result<bool> {
        let Some(u) = get(conn, id)? else { return Ok(false) };
        if u.admin && admins(conn)? <= 1 {
            bail!("{} is the only admin and cannot be removed", u.name);
        }
        conn.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
        conn.execute("DELETE FROM plays WHERE user_id = ?1", [id])?;
        conn.execute("DELETE FROM playlists WHERE owner = ?1", [id])?;
        conn.execute("DELETE FROM settings WHERE key IN (?1, ?2)", [format!("queue.tracks.{id}"), format!("queue.place.{id}")])?;
        conn.execute("DELETE FROM users WHERE id = ?1", [id])?;
        Ok(true)
    })
}
