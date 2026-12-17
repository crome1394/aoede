//! The libraries' trash folders (`.aoede-trash/`, see `changes::TRASH`):
//! what is in each, and emptying them, which only an admin can do and
//! cannot be undone. Edits never need what is there to be undone (they
//! write the old details back), but songs a plan took out of a library
//! may have no other copy.
//!
//! A trash folder just above a library (left from when a larger folder
//! was the library) is shown too, unless that folder is itself a library.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::changes::TRASH;
use crate::library;

/// One trash folder.
#[derive(Debug, Serialize)]
pub struct Bin {
    /// The library it belongs to; `None` for one above the libraries.
    pub library_id: Option<i64>,
    pub library: String,
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// What went in, a folder per plan.
    pub plans: Vec<Batch>,
}

/// What one plan put in the trash.
#[derive(Debug, Serialize)]
pub struct Batch {
    /// The folder's name inside the trash (`plan-12`, usually).
    pub name: String,
    pub plan: Option<i64>,
    /// When the plan was made.
    pub at: Option<i64>,
    /// `edited`: originals kept by a details edit (the songs are still in
    /// the library); `removed`: songs or files taken out of the library;
    /// `other`: anything else.
    pub what: &'static str,
    pub files: u64,
    pub bytes: u64,
}

/// Every trash folder that holds something. The database is held only
/// to look things up, not while the folders are read.
pub fn list(db: &parking_lot::Mutex<Connection>) -> Result<Vec<Bin>> {
    let mut out = Vec::new();
    let places = places(&db.lock())?;
    for (library_id, library, root) in places {
        let dir = root.join(TRASH);
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut plans = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let (files, bytes) = size(&entry.path());
            let plan = name.strip_prefix("plan-").and_then(|n| n.parse::<i64>().ok());
            let (at, what) = match plan {
                Some(id) => describe(&db.lock(), id)?,
                None => (None, "other"),
            };
            plans.push(Batch { name, plan, at, what, files, bytes });
        }
        if plans.is_empty() {
            continue;
        }
        plans.sort_by_key(|b| std::cmp::Reverse((b.plan, b.name.clone())));
        let files = plans.iter().map(|b| b.files).sum();
        let bytes = plans.iter().map(|b| b.bytes).sum();
        out.push(Bin { library_id, library, path: dir, files, bytes, plans });
    }
    Ok(out)
}

/// Deletes what is in a trash folder: everything, or one plan's folder
/// (`name`). The trash folder itself stays. Returns the files deleted.
pub fn empty(db: &parking_lot::Mutex<Connection>, trash: &Path, name: Option<&str>) -> Result<u64> {
    let places = places(&db.lock())?;
    let Some((_, _, root)) = places.into_iter().find(|(_, _, root)| root.join(TRASH) == trash) else {
        bail!("that is not a trash folder of Aoede's");
    };
    let dir = root.join(TRASH);
    let targets: Vec<PathBuf> = match name {
        Some(n) => {
            if n.is_empty() || n == "." || n == ".." || n.contains('/') {
                bail!("{n} is not in the trash");
            }
            let p = dir.join(n);
            if p.symlink_metadata().is_err() {
                bail!("{n} is not in the trash any more");
            }
            vec![p]
        }
        None => std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).collect(),
    };
    let mut deleted = 0;
    for p in targets {
        let (files, _) = size(&p);
        // Never follows a link: a link is deleted, not what it points to.
        if p.symlink_metadata()?.is_dir() {
            std::fs::remove_dir_all(&p)?;
        } else {
            std::fs::remove_file(&p)?;
        }
        deleted += files;
        tracing::info!("emptied {} from the trash ({files} files)", p.display());
    }
    Ok(deleted)
}

/// Where trash folders may be: each library, and the folder above each
/// library unless that is a library itself.
fn places(conn: &Connection) -> Result<Vec<(Option<i64>, String, PathBuf)>> {
    let libs = library::list(conn)?;
    let mut out: Vec<(Option<i64>, String, PathBuf)> = libs.iter().map(|l| (Some(l.id), l.name.clone(), l.path.clone())).collect();
    for l in &libs {
        if let Some(parent) = l.path.parent()
            && parent != Path::new("/")
            && !out.iter().any(|(_, _, p)| p == parent)
        {
            out.push((None, format!("Above the libraries ({})", parent.display()), parent.to_path_buf()));
        }
    }
    Ok(out)
}

/// When a plan was made, and what it put in the trash.
fn describe(conn: &Connection, plan: i64) -> Result<(Option<i64>, &'static str)> {
    let at: Option<i64> = conn.query_row("SELECT created FROM change_plans WHERE id = ?1", [plan], |r| r.get(0)).optional()?;
    let retag: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM change_steps WHERE plan_id = ?1 AND op = 'retag')", [plan], |r| r.get(0))?;
    let trash: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM change_steps WHERE plan_id = ?1 AND op = 'trash')", [plan], |r| r.get(0))?;
    Ok((at, if retag { "edited" } else if trash { "removed" } else { "other" }))
}

/// Files and bytes under a path, links not followed.
fn size(p: &Path) -> (u64, u64) {
    let Ok(meta) = p.symlink_metadata() else { return (0, 0) };
    if !meta.is_dir() {
        return (1, meta.len());
    }
    let mut total = (0, 0);
    for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
        let (f, b) = size(&e.path());
        total.0 += f;
        total.1 += b;
    }
    total
}
