//! Libraries: named music folders, each with a kind and folders to skip.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::db;

pub const KINDS: &[&str] = &["music", "mixes", "audiobooks"];

#[derive(Debug, Clone, Serialize)]
pub struct Library {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    pub kind: String,
    /// Folders (relative to `path`) left out of scans.
    pub skip: Vec<String>,
    pub last_scan: Option<i64>,
    /// Scans work out waveforms for the seek bar ahead of time.
    pub waveforms: bool,
    /// Where new files go (see `names`): the library's own, or its kind's.
    pub template: String,
    pub custom_template: bool,
}

/// A library with what is in it, for lists.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    #[serde(flatten)]
    pub library: Library,
    pub tracks: i64,
    pub missing: i64,
    pub unreadable: i64,
    pub seconds: i64,
    pub bytes: i64,
}

fn from_row(r: &Row) -> rusqlite::Result<Library> {
    let skip: String = r.get("skip")?;
    let kind: String = r.get("kind")?;
    let template: Option<String> = r.get("template")?;
    Ok(Library {
        id: r.get("id")?,
        name: r.get("name")?,
        path: PathBuf::from(r.get::<_, String>("path")?),
        skip: serde_json::from_str(&skip).unwrap_or_default(),
        last_scan: r.get("last_scan")?,
        waveforms: r.get("waveforms")?,
        template: template.clone().unwrap_or_else(|| crate::names::default_template(&kind).to_string()),
        custom_template: template.is_some(),
        kind,
    })
}

/// Adds a library. The folder must exist; it may not lie inside another
/// library or hold one, so no file is ever counted twice.
pub fn add(conn: &Connection, name: &str, path: &Path, kind: &str) -> Result<Library> {
    let name = check_name(conn, name, None)?;
    if !KINDS.contains(&kind) {
        bail!("kind must be one of: {}", KINDS.join(", "));
    }
    let path = check_folder(conn, path, None)?;
    let text = path.to_str().context("the folder's name is not valid UTF-8")?;
    conn.execute(
        "INSERT INTO libraries (name, path, kind, added) VALUES (?1, ?2, ?3, ?4)",
        params![name, text, kind, db::now()],
    )
    .map_err(|e| taken(e, name))?;
    get(conn, conn.last_insert_rowid())?.context("library vanished")
}

/// A name for a library: not empty, and no other library's, whatever the
/// case (the command line finds libraries by name).
fn check_name<'a>(conn: &Connection, name: &'a str, except: Option<i64>) -> Result<&'a str> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a library needs a name");
    }
    if by_name(conn, name)?.is_some_and(|l| Some(l.id) != except) {
        bail!("there is a library called {name:?} already");
    }
    Ok(name)
}

fn taken(e: rusqlite::Error, name: &str) -> anyhow::Error {
    match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            anyhow::anyhow!("there is a library called {name:?} already")
        }
        e => e.into(),
    }
}

/// A folder a library may use: a full path to a folder that exists, apart
/// from every other library (`except`: the one being changed).
fn check_folder(conn: &Connection, path: &Path, except: Option<i64>) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!("give the library's folder as a full path (starting with /)");
    }
    let path = path.canonicalize().with_context(|| format!("cannot open {}", path.display()))?;
    if !path.is_dir() {
        bail!("{} is not a folder", path.display());
    }
    for other in list(conn)?.into_iter().filter(|o| Some(o.id) != except) {
        if path.starts_with(&other.path) || other.path.starts_with(&path) {
            bail!("{} overlaps library {:?} ({})", path.display(), other.name, other.path.display());
        }
    }
    Ok(path)
}

/// Renames a library.
pub fn rename(conn: &Connection, id: i64, name: &str) -> Result<Library> {
    let name = check_name(conn, name, Some(id))?;
    conn.execute("UPDATE libraries SET name = ?2 WHERE id = ?1", params![id, name]).map_err(|e| taken(e, name))?;
    get(conn, id)?.context("no such library")
}

/// Points a library at another folder. Its songs keep their places and
/// plays: the next scan finds each one again where the same file is (by
/// size and content), and marks the rest missing. Every folder is read on
/// that scan, as all of them look changed.
pub fn set_path(conn: &Connection, id: i64, path: &Path) -> Result<Library> {
    let path = check_folder(conn, path, Some(id))?;
    let text = path.to_str().context("the folder's name is not valid UTF-8")?;
    db::atomic(conn, || -> Result<()> {
        if conn.execute("UPDATE libraries SET path = ?2 WHERE id = ?1", params![id, text])? == 0 {
            bail!("no such library");
        }
        conn.execute("UPDATE folders SET mtime = -1 WHERE library_id = ?1", [id])?;
        Ok(())
    })?;
    get(conn, id)?.context("no such library")
}

/// Takes a library out of Aoede: its songs, with their plays, ratings and
/// places in playlists. The files are not touched. False if there was none.
pub fn remove(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM libraries WHERE id = ?1", [id])? == 1)
}

/// The folders in a folder, for choosing a library's: names only, sorted,
/// leaving out hidden ones and NAS housekeeping.
pub fn subfolders(path: &Path) -> Result<Vec<String>> {
    if !path.is_absolute() {
        bail!("give a full path (starting with /)");
    }
    let mut out: Vec<String> = std::fs::read_dir(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with(['.', '@', '#']))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    Ok(out)
}

/// Leaves a folder (relative to the library) out of future scans, or
/// takes it back in.
pub fn set_skip(conn: &Connection, id: i64, folder: &str, skip: bool) -> Result<Library> {
    let mut lib = get(conn, id)?.context("no such library")?;
    let folder = folder.trim().trim_matches('/').to_string();
    if folder.is_empty() || folder.split('/').any(|p| p == ".." || p == ".") {
        bail!("give a folder inside the library, such as AudioBooks");
    }
    lib.skip.retain(|f| f != &folder);
    if skip {
        lib.skip.push(folder);
        lib.skip.sort();
    }
    conn.execute("UPDATE libraries SET skip = ?1 WHERE id = ?2", params![serde_json::to_string(&lib.skip)?, id])?;
    Ok(lib)
}

/// Switches scan-time waveforms on or off; false when there is no such library.
pub fn set_waveforms(conn: &Connection, id: i64, on: bool) -> Result<bool> {
    Ok(conn.execute("UPDATE libraries SET waveforms = ?2 WHERE id = ?1", rusqlite::params![id, on])? == 1)
}

/// Sets where new files go; an empty template goes back to the kind's.
pub fn set_template(conn: &Connection, id: i64, template: &str) -> Result<Library> {
    let template = template.trim();
    if !template.is_empty() {
        crate::names::check_template(template)?;
    }
    conn.execute("UPDATE libraries SET template = ?2 WHERE id = ?1", params![id, Some(template).filter(|t| !t.is_empty())])?;
    get(conn, id)?.context("no such library")
}

/// Whether Aoede can add files to a library, and anything to know first.
#[derive(Debug, Clone, Serialize)]
pub struct Writable {
    pub ok: bool,
    /// Why not, in words.
    pub problem: Option<String>,
    /// Can write, but: new files would get a different owner.
    pub warning: Option<String>,
}

/// Looks without writing anything: the mount, permission, and owner.
pub fn writable(lib: &Library) -> Writable {
    use std::os::unix::fs::MetadataExt;
    let no = |problem: String| Writable { ok: false, problem: Some(problem), warning: None };
    match rustix::fs::statvfs(&lib.path) {
        Ok(s) if s.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY) => {
            return no(format!("{} is mounted read-only, so nothing can be added to it.", lib.path.display()));
        }
        Ok(_) => {}
        Err(e) => return no(format!("{} cannot be reached ({e}); is the share mounted?", lib.path.display())),
    }
    if let Err(e) = rustix::fs::access(&lib.path, rustix::fs::Access::WRITE_OK) {
        return no(format!("Aoede may not write to {} ({e}).", lib.path.display()));
    }
    let me = rustix::process::geteuid().as_raw();
    let warning = std::fs::metadata(&lib.path).ok().map(|m| m.uid()).filter(|owner| *owner != me && me != 0).map(|owner| {
        format!("New files would belong to user {me}, but {} belongs to user {owner}.", lib.path.display())
    });
    Writable { ok: true, problem: None, warning }
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Library>> {
    Ok(conn.query_row("SELECT * FROM libraries WHERE id = ?1", [id], from_row).optional()?)
}

pub fn by_name(conn: &Connection, name: &str) -> Result<Option<Library>> {
    Ok(conn.query_row("SELECT * FROM libraries WHERE name = ?1 COLLATE NOCASE", [name], from_row).optional()?)
}

pub fn list(conn: &Connection) -> Result<Vec<Library>> {
    let mut stmt = conn.prepare("SELECT * FROM libraries ORDER BY name COLLATE NOCASE")?;
    let rows = stmt.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The libraries someone has hidden: left out of their All music (and its
/// search and browser), still there to open on their own.
pub fn hidden(conn: &Connection, user: i64) -> Result<Vec<i64>> {
    Ok(crate::db::setting(conn, &format!("libraries.hidden.{user}"))?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

/// The libraries someone has not hidden.
pub fn shown(conn: &Connection, user: i64) -> Result<Vec<i64>> {
    let hidden = hidden(conn, user)?;
    Ok(list(conn)?.into_iter().map(|l| l.id).filter(|id| !hidden.contains(id)).collect())
}

/// Hides a library from someone's All music, or shows it again.
pub fn set_hidden(conn: &Connection, user: i64, library: i64, hide: bool) -> Result<Vec<i64>> {
    let mut ids = hidden(conn, user)?;
    ids.retain(|&i| i != library);
    if hide {
        ids.push(library);
        ids.sort_unstable();
    }
    crate::db::set_setting(conn, &format!("libraries.hidden.{user}"), &serde_json::to_string(&ids)?)?;
    Ok(ids)
}

pub fn summaries(conn: &Connection) -> Result<Vec<Summary>> {
    let mut out = Vec::new();
    for library in list(conn)? {
        let (tracks, missing, unreadable, ms, bytes) = conn.query_row(
            "SELECT count(*) FILTER (WHERE status = 'ok'),
                    count(*) FILTER (WHERE status = 'missing'),
                    count(*) FILTER (WHERE status = 'unreadable'),
                    coalesce(sum(duration_ms) FILTER (WHERE status = 'ok'), 0),
                    coalesce(sum(size) FILTER (WHERE status != 'missing'), 0)
             FROM tracks WHERE library_id = ?1",
            [library.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?, r.get(4)?)),
        )?;
        out.push(Summary { library, tracks, missing, unreadable, seconds: ms / 1000, bytes });
    }
    Ok(out)
}
