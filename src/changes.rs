//! Change plans: the only way Aoede writes into a library (step 7).
//!
//! A plan is a list of steps, made and shown before anything happens, and
//! applied only when you say so, one file at a time:
//!
//! 1. the file is copied next to where it goes, under a hidden temporary
//!    name, and flushed to disk;
//! 2. the copy is read back and must match the upload byte for byte (its
//!    SHA-256 and length);
//! 3. it is given its real name with a hard link, which fails if anything
//!    is there already, so no file is ever overwritten (a filesystem
//!    without hard links gets a check and a rename instead);
//! 4. the temporary name is removed.
//!
//! A failed step stops the plan; files already added stay, whole and
//! indexed. Every step is written to `change_log`, which is never pruned.
//! Folders the new files land in are indexed straight away (no scan), and
//! only then are the uploads removed from the inbox. Plans hold the scan
//! lock, so a scan and a plan never run together.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{db, inbox, library};

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub n: i64,
    pub op: String,
    pub inbox_id: Option<i64>,
    pub name: String,
    pub library_id: i64,
    pub library: String,
    pub path: String,
    pub size: i64,
    pub status: String,
    pub error: Option<String>,
    /// A tag edit: what it sets and what the file had (see `retag`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: i64,
    pub created: i64,
    pub status: String,
    pub finished: Option<i64>,
    pub error: Option<String>,
    pub steps: Vec<Step>,
    /// New files would get another owner (see `library::writable`).
    pub warnings: Vec<String>,
}

/// Why a file cannot be part of a plan.
#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub inbox_id: i64,
    pub name: String,
    pub problem: String,
}

/// Plans adding uploads to their libraries. Nothing is written to any
/// library; either a plan comes back, or the problems that stop one.
pub fn plan(conn: &Connection, ids: &[i64]) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let all = inbox::list(conn)?;
    let mut chosen: Vec<&inbox::Item> = all.iter().filter(|i| ids.contains(&i.id)).collect();
    if chosen.is_empty() {
        bail!("nothing chosen");
    }
    // Music first, so a cue sheet lands after its mix.
    chosen.sort_by_key(|i| (i.kind != "audio", i.id));
    let libraries = library::list(conn)?;
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let mut steps: Vec<(&inbox::Item, &library::Library, String)> = Vec::new();
    let mut taken: Vec<PathBuf> = Vec::new();
    for item in chosen {
        let mut say = |problem: String| problems.push(Problem { inbox_id: item.id, name: item.name.clone(), problem });
        let Some(lib) = item.library_id.and_then(|id| libraries.iter().find(|l| l.id == id)) else {
            say("Choose a library for it.".into());
            continue;
        };
        if let Some(p) = &item.problem {
            say(format!("Its tags cannot be read, so it may be damaged: {p}"));
            continue;
        }
        let Some(path) = item.path() else {
            say("Choose where it goes.".into());
            continue;
        };
        if let Err(e) = crate::names::check(path) {
            say(format!("{e:#}"));
            continue;
        }
        let w = library::writable(lib);
        if !w.ok {
            say(w.problem.unwrap_or_default());
            continue;
        }
        if let Some(w) = w.warning
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        let full = lib.path.join(path);
        if full.symlink_metadata().is_ok() {
            say(format!("There is a file at {path} already; it is never overwritten. Choose another path."));
            continue;
        }
        if taken.contains(&full) {
            say(format!("Another file in this plan goes to {path}."));
            continue;
        }
        taken.push(full);
        steps.push((item, lib, path.to_string()));
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    let id = db::atomic(conn, || -> Result<i64> {
        conn.execute("INSERT INTO change_plans (created, status) VALUES (?1, 'planned')", [db::now()])?;
        let id = conn.last_insert_rowid();
        for (n, (item, lib, path)) in steps.iter().enumerate() {
            conn.execute(
                "INSERT INTO change_steps (plan_id, n, op, inbox_id, name, library_id, path, size, sha256, status)
                 VALUES (?1, ?2, 'add', ?3, ?4, ?5, ?6, ?7, ?8, 'planned')",
                params![id, i64::try_from(n)?, item.id, item.name, lib.id, path, item.size, item.sha256],
            )?;
        }
        Ok(id)
    })?;
    let mut plan = get(conn, id)?.context("the plan vanished")?;
    plan.warnings = warnings;
    Ok(Ok(plan))
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Plan>> {
    let Some((created, status, finished, error)) = conn
        .query_row("SELECT created, status, finished, error FROM change_plans WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?
    else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT s.n, s.op, s.inbox_id, s.name, s.library_id, coalesce(l.name, ''), s.path, s.size, s.status, s.error, s.edit
         FROM change_steps s LEFT JOIN libraries l ON l.id = s.library_id WHERE s.plan_id = ?1 ORDER BY s.n",
    )?;
    let steps = stmt
        .query_map([id], |r| {
            Ok(Step {
                n: r.get(0)?,
                op: r.get(1)?,
                inbox_id: r.get(2)?,
                name: r.get(3)?,
                library_id: r.get(4)?,
                library: r.get(5)?,
                path: r.get(6)?,
                size: r.get(7)?,
                status: r.get(8)?,
                error: r.get(9)?,
                edit: r.get::<_, Option<String>>(10)?.and_then(|e| serde_json::from_str(&e).ok()),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(Plan { id, created, status, finished, error, steps, warnings: Vec::new() }))
}

/// Drops a plan that was never applied.
pub fn cancel(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("UPDATE change_plans SET status = 'cancelled', finished = ?2 WHERE id = ?1 AND status = 'planned'", params![id, db::now()])? > 0)
}

/// Marks a plan as being applied; false if it is not waiting to be.
pub fn claim(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("UPDATE change_plans SET status = 'applying' WHERE id = ?1 AND status = 'planned'", [id])? > 0)
}

pub(crate) fn sha256_of(path: &Path) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hash.update(&buf[..n]);
    }
    Ok((len, hex::encode(hash.finalize())))
}

/// The temporary name a step's copy has until it is checked.
fn temp_for(dest: &Path, plan: i64, n: i64) -> PathBuf {
    let parent = dest.parent().unwrap_or(dest);
    parent.join(format!(".aoede-part-{plan}-{n}"))
}

/// Permissions like the library's own: a new folder copies its parent's;
/// a new file gets its folder's, less the execute bits. (Aoede's own files
/// are private to it; the music is not.)
fn like_parent(path: &Path, file: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().unwrap_or(path);
    let mode = std::fs::metadata(parent)?.permissions().mode() & 0o7777;
    let mode = if file { mode & 0o666 } else { mode };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Copies `from` to `dest`, never over anything, checked against `sha256`.
/// Returns the folders it had to make.
pub fn place_file(from: &Path, dest: &Path, temp: &Path, size: u64, sha256: &str) -> Result<Vec<PathBuf>> {
    let parent = dest.parent().context("no folder")?;
    let mut made = Vec::new();
    let mut up = Some(parent);
    while let Some(dir) = up {
        if dir.exists() {
            break;
        }
        made.push(dir.to_path_buf());
        up = dir.parent();
    }
    made.reverse();
    std::fs::create_dir_all(parent).with_context(|| format!("making the folder {}", parent.display()))?;
    for dir in &made {
        like_parent(dir, false)?;
    }
    if dest.symlink_metadata().is_ok() {
        bail!("a file appeared at {} since the plan was made; it was left alone", dest.display());
    }
    // A temporary file of this step left by an earlier, cut-off attempt.
    let _ = std::fs::remove_file(temp);
    let result = (|| -> Result<()> {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(temp).with_context(|| format!("writing in {}", parent.display()))?;
        let mut input = std::fs::File::open(from).context("opening the upload")?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
        }
        out.sync_all()?;
        drop(out);
        like_parent(temp, true)?;
        let (len, hash) = sha256_of(temp)?;
        if len != size || hash != sha256 {
            bail!("the copy did not match the upload when read back ({len} of {size} bytes); nothing was added");
        }
        match std::fs::hard_link(temp, dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                bail!("a file appeared at {} meanwhile; it was left alone", dest.display())
            }
            Err(_) => {
                // No hard links here (some shares): check, then rename.
                if dest.symlink_metadata().is_ok() {
                    bail!("a file appeared at {} meanwhile; it was left alone", dest.display());
                }
                std::fs::rename(temp, dest)?;
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(temp);
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    result.map(|()| made)
}

fn log(conn: &Connection, plan: i64, op: &str, library_id: i64, path: &str, detail: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO change_log (at, plan_id, op, library_id, path, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![db::now(), plan, op, library_id, path, detail],
    )?;
    Ok(())
}

/// The library's trash, which you empty yourself: `.aoede-trash/` (hidden,
/// so scans pass it by), a folder per plan, the file's own path inside.
pub const TRASH: &str = ".aoede-trash";

/// Moves a file into the trash with a rename (same filesystem, nothing
/// copied). Returns where it went, relative to the library.
pub fn trash_file(root: &Path, rel: &str, plan: i64) -> Result<String> {
    // Names already in the library may be anything; only the shape is checked.
    if rel.starts_with('/') || rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") || rel.starts_with(TRASH) {
        bail!("{rel} is not a path in the library");
    }
    let from = root.join(rel);
    if from.symlink_metadata().is_err() {
        bail!("{rel} is not there any more");
    }
    let to_rel = format!("{TRASH}/plan-{plan}/{rel}");
    let to = root.join(&to_rel);
    if to.symlink_metadata().is_ok() {
        bail!("{to_rel} exists already; nothing was moved");
    }
    std::fs::create_dir_all(to.parent().unwrap_or(root))?;
    std::fs::rename(&from, &to).with_context(|| format!("moving {rel} to the trash"))?;
    Ok(to_rel)
}

/// A trash step: library, path, size, the song (if one), the copy kept.
type TrashStep = (i64, String, i64, Option<i64>, Option<i64>);

/// Plans moving songs (each with the copy that keeps its plays, if any)
/// and leftover files to their library's trash. Writes nothing.
pub fn plan_trash(conn: &Connection, tracks: &[(i64, Option<i64>)], leftovers: &[(i64, String)]) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let mut steps: Vec<TrashStep> = Vec::new();
    let libraries = library::list(conn)?;
    let mut check_library = |lib_id: i64, name: &str, problems: &mut Vec<Problem>| -> bool {
        let Some(lib) = libraries.iter().find(|l| l.id == lib_id) else { return false };
        let w = library::writable(lib);
        if !w.ok {
            problems.push(Problem { inbox_id: 0, name: name.to_string(), problem: w.problem.unwrap_or_default() });
            return false;
        }
        if let Some(w) = w.warning
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        true
    };
    for &(track, keep) in tracks {
        let row: Option<(i64, String, i64, String)> = conn
            .query_row("SELECT library_id, path, size, status FROM tracks WHERE id = ?1", [track], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        let Some((lib, path, size, status)) = row else { continue };
        if status == "missing" {
            problems.push(Problem { inbox_id: 0, name: path, problem: "The file is gone already; forget it instead.".into() });
            continue;
        }
        if let Some(k) = keep {
            let kept: Option<String> = conn.query_row("SELECT status FROM tracks WHERE id = ?1", [k], |r| r.get(0)).optional()?;
            if k == track || kept.as_deref() != Some("ok") {
                problems.push(Problem { inbox_id: 0, name: path, problem: "The copy to keep is not there.".into() });
                continue;
            }
        }
        if check_library(lib, &path, &mut problems) {
            steps.push((lib, path, size, Some(track), keep));
        }
    }
    for (lib, path) in leftovers {
        let found: Option<i64> = conn
            .query_row(
                "SELECT size FROM leftovers WHERE library_id = ?1 AND (CASE WHEN folder = '' THEN name ELSE folder || '/' || name END) = ?2",
                params![lib, path],
                |r| r.get(0),
            )
            .optional()?;
        let Some(size) = found else { continue };
        if check_library(*lib, path, &mut problems) {
            steps.push((*lib, path.clone(), size, None, None));
        }
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    if steps.is_empty() {
        bail!("nothing chosen");
    }
    let id = db::atomic(conn, || -> Result<i64> {
        conn.execute("INSERT INTO change_plans (created, status) VALUES (?1, 'planned')", [db::now()])?;
        let id = conn.last_insert_rowid();
        for (n, (lib, path, size, track, keep)) in steps.iter().enumerate() {
            conn.execute(
                "INSERT INTO change_steps (plan_id, n, op, name, library_id, path, size, sha256, status, track_id, keep_id)
                 VALUES (?1, ?2, 'trash', ?3, ?4, ?3, ?5, '', 'planned', ?6, ?7)",
                params![id, i64::try_from(n)?, path, lib, size, track, keep],
            )?;
        }
        Ok(id)
    })?;
    let mut plan = get(conn, id)?.context("the plan vanished")?;
    plan.warnings = warnings;
    Ok(Ok(plan))
}

/// Applies a claimed plan. Blocking; runs on its own connection.
pub fn apply(db_path: &Path, data: &Path, id: i64) -> Result<()> {
    let conn = db::open(db_path)?;
    let result = (|| -> Result<()> {
        let _lock = crate::scan::lock(data).map_err(|_| anyhow::anyhow!("a scan is running; apply the plan when it has finished"))?;
        let plan = get(&conn, id)?.context("no such plan")?;
        let keep_originals = crate::retag::keep_originals(&conn)?;
        let mut touched: Vec<(i64, String)> = Vec::new();
        let mut done_uploads = Vec::new();
        let mut failure = None;
        let mut unrepaired = 0usize;
        for step in plan.steps.iter().filter(|s| s.status == "planned") {
            let Some(lib) = library::get(&conn, step.library_id)? else {
                failure = Some(format!("the library of {} was removed", step.name));
                break;
            };
            if step.op == "retag" {
                let edit = step.edit.clone().unwrap_or_default();
                match crate::retag::apply_step(&conn, &lib, &step.path, id, step.n, &edit, keep_originals) {
                    Ok(detail) => {
                        log(&conn, id, "retag", lib.id, &step.path, &detail)?;
                        conn.execute("UPDATE change_steps SET status = 'done' WHERE plan_id = ?1 AND n = ?2", params![id, step.n])?;
                        let folder = step.path.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_string());
                        if !touched.contains(&(lib.id, folder.clone())) {
                            touched.push((lib.id, folder));
                        }
                    }
                    Err(e) => {
                        let message = format!("{e:#}");
                        log(&conn, id, "failed", lib.id, &step.path, &message)?;
                        conn.execute("UPDATE change_steps SET status = 'failed', error = ?3 WHERE plan_id = ?1 AND n = ?2", params![id, step.n, message])?;
                        failure = Some(format!("{}: {message}", step.name));
                        break;
                    }
                }
                continue;
            }
            if step.op == "repair" || step.op == "unrepair" {
                let edit = step.edit.clone().unwrap_or_default();
                let done = if step.op == "repair" {
                    crate::mp4fix::apply_step(&conn, &lib, &step.path, id, step.n, &edit)
                } else {
                    crate::mp4fix::undo_step(&lib, &step.path, &edit)
                };
                match done {
                    Ok(detail) => {
                        log(&conn, id, &step.op, lib.id, &step.path, &detail)?;
                        conn.execute("UPDATE change_steps SET status = 'done' WHERE plan_id = ?1 AND n = ?2", params![id, step.n])?;
                        let folder = step.path.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_string());
                        if !touched.contains(&(lib.id, folder.clone())) {
                            touched.push((lib.id, folder));
                        }
                    }
                    Err(e) => {
                        // One file that cannot be repaired does not stop the rest.
                        let message = format!("{e:#}");
                        log(&conn, id, "failed", lib.id, &step.path, &message)?;
                        conn.execute("UPDATE change_steps SET status = 'failed', error = ?3 WHERE plan_id = ?1 AND n = ?2", params![id, step.n, message])?;
                        unrepaired += 1;
                    }
                }
                continue;
            }
            if step.op == "trash" {
                let (track, keep): (Option<i64>, Option<i64>) =
                    conn.query_row("SELECT track_id, keep_id FROM change_steps WHERE plan_id = ?1 AND n = ?2", params![id, step.n], |r| Ok((r.get(0)?, r.get(1)?)))?;
                match trash_file(&lib.path, &step.path, id) {
                    Ok(to) => {
                        db::atomic(&conn, || -> Result<()> {
                            if let Some(track) = track {
                                if let Some(keep) = keep {
                                    crate::health::merge_into(&conn, track, keep)?;
                                }
                                conn.execute("DELETE FROM tracks WHERE id = ?1", [track])?;
                            }
                            let detail = match keep {
                                Some(_) => format!("moved to {to}; its plays and playlist places went to the copy kept"),
                                None => format!("moved to {to}"),
                            };
                            log(&conn, id, "trash", lib.id, &step.path, &detail)?;
                            conn.execute("UPDATE change_steps SET status = 'done' WHERE plan_id = ?1 AND n = ?2", params![id, step.n])?;
                            Ok(())
                        })?;
                        let folder = step.path.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_string());
                        if !touched.contains(&(lib.id, folder.clone())) {
                            touched.push((lib.id, folder));
                        }
                    }
                    Err(e) => {
                        let message = format!("{e:#}");
                        log(&conn, id, "failed", lib.id, &step.path, &message)?;
                        conn.execute("UPDATE change_steps SET status = 'failed', error = ?3 WHERE plan_id = ?1 AND n = ?2", params![id, step.n, message])?;
                        failure = Some(format!("{}: {message}", step.name));
                        break;
                    }
                }
                continue;
            }
            let dest = lib.path.join(&step.path);
            let temp = temp_for(&dest, id, step.n);
            let sha: String = conn.query_row("SELECT sha256 FROM change_steps WHERE plan_id = ?1 AND n = ?2", params![id, step.n], |r| r.get(0))?;
            let upload = step.inbox_id.and_then(|i| inbox::get(&conn, i).ok().flatten());
            let outcome = match &upload {
                None => Err(anyhow::anyhow!("the upload is no longer in the inbox")),
                Some(u) => {
                    conn.execute("UPDATE change_steps SET temp = ?3 WHERE plan_id = ?1 AND n = ?2", params![id, step.n, temp.to_string_lossy()])?;
                    place_file(&inbox::dir(data).join(&u.stored), &dest, &temp, u64::try_from(step.size)?, &sha)
                }
            };
            match outcome {
                Ok(made) => {
                    for dir in made {
                        let rel = dir.strip_prefix(&lib.path).unwrap_or(&dir).to_string_lossy().into_owned();
                        log(&conn, id, "folder", lib.id, &rel, "made")?;
                    }
                    log(&conn, id, "add", lib.id, &step.path, &format!("from upload “{}”, {} bytes, sha256 {sha}", step.name, step.size))?;
                    conn.execute("UPDATE change_steps SET status = 'done', temp = NULL WHERE plan_id = ?1 AND n = ?2", params![id, step.n])?;
                    let folder = step.path.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_string());
                    if !touched.contains(&(lib.id, folder.clone())) {
                        touched.push((lib.id, folder));
                    }
                    done_uploads.extend(step.inbox_id);
                }
                Err(e) => {
                    let message = format!("{e:#}");
                    log(&conn, id, "failed", lib.id, &step.path, &message)?;
                    conn.execute(
                        "UPDATE change_steps SET status = 'failed', error = ?3, temp = NULL WHERE plan_id = ?1 AND n = ?2",
                        params![id, step.n, message],
                    )?;
                    failure = Some(format!("{}: {message}", step.name));
                    break;
                }
            }
        }
        // Index what landed, then let the uploads go.
        let scanner = crate::scan::Scanner::default();
        let mut by_library: Vec<(i64, Vec<String>)> = Vec::new();
        for (lib, folder) in touched {
            match by_library.iter_mut().find(|(l, _)| *l == lib) {
                Some((_, f)) => f.push(folder),
                None => by_library.push((lib, vec![folder])),
            }
        }
        for (lib, folders) in by_library {
            if let Some(lib) = library::get(&conn, lib)? {
                scanner.index_folders(&conn, &lib, &folders)?;
            }
        }
        crate::dups::refresh(&conn)?;
        inbox::remove(&conn, data, &done_uploads)?;
        if failure.is_none() && unrepaired > 0 {
            failure = Some(format!("{unrepaired} of the files could not be repaired and were left as they were; the History lists why"));
        }
        match failure {
            Some(f) => bail!(f),
            None => Ok(()),
        }
    })();
    let (status, error) = match &result {
        Ok(()) => ("done", None),
        Err(e) => ("failed", Some(format!("{e:#}"))),
    };
    conn.execute("UPDATE change_plans SET status = ?2, finished = ?3, error = ?4 WHERE id = ?1", params![id, status, db::now(), error])?;
    result
}

/// After a restart: plans cut off part way are marked stopped, and their
/// temporary files (named for the step, so certainly Aoede's) removed.
pub fn recover(conn: &Connection) -> Result<()> {
    let temps: Vec<String> = {
        let mut stmt = conn.prepare("SELECT temp FROM change_steps WHERE temp IS NOT NULL")?;
        stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    for t in temps {
        if Path::new(&t).file_name().is_some_and(|n| n.to_string_lossy().starts_with(".aoede-part-")) {
            let _ = std::fs::remove_file(&t);
        }
    }
    conn.execute("UPDATE change_steps SET temp = NULL WHERE temp IS NOT NULL", [])?;
    conn.execute(
        "UPDATE change_plans SET status = 'stopped', finished = ?1, error = 'Aoede restarted while applying it; added files are kept' WHERE status = 'applying'",
        [db::now()],
    )?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Logged {
    pub at: i64,
    pub plan_id: Option<i64>,
    pub op: String,
    pub library: String,
    pub path: String,
    pub detail: String,
}

/// Everything Aoede has done to files, newest first.
pub fn history(conn: &Connection, limit: i64) -> Result<Vec<Logged>> {
    let mut stmt = conn.prepare(
        "SELECT c.at, c.plan_id, c.op, coalesce(l.name, ''), c.path, c.detail FROM change_log c
         LEFT JOIN libraries l ON l.id = c.library_id ORDER BY c.id DESC LIMIT ?1",
    )?;
    let rows = stmt
        .query_map([limit], |r| Ok(Logged { at: r.get(0)?, plan_id: r.get(1)?, op: r.get(2)?, library: r.get(3)?, path: r.get(4)?, detail: r.get(5)? }))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_over_an_existing_file() {
        let dir = std::env::temp_dir().join(format!("aoede-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("upload");
        std::fs::write(&from, b"new music").unwrap();
        let (size, sha) = sha256_of(&from).unwrap();
        let dest = dir.join("lib/Artist/Album/01 Song.mp3");
        let made = place_file(&from, &dest, &temp_for(&dest, 1, 0), size, &sha).unwrap();
        assert_eq!(made, vec![dir.join("lib"), dir.join("lib/Artist"), dir.join("lib/Artist/Album")]);
        assert_eq!(std::fs::read(&dest).unwrap(), b"new music");
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(perms(&dest), perms(&dir.join("lib/Artist/Album")) & 0o666, "a file like its folder");
            assert_eq!(perms(&dir.join("lib/Artist")), perms(&dir.join("lib")), "a folder like its parent");
        }
        // Again to the same place: refused, and the first copy is untouched.
        std::fs::write(&from, b"other").unwrap();
        let (size2, sha2) = sha256_of(&from).unwrap();
        assert!(place_file(&from, &dest, &temp_for(&dest, 1, 1), size2, &sha2).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"new music");
        // A copy that does not match what was uploaded is not added.
        let other = dir.join("lib/x.mp3");
        assert!(place_file(&from, &other, &temp_for(&other, 1, 2), size2, &sha).is_err());
        assert!(!other.exists());
        let left: Vec<_> = std::fs::read_dir(dir.join("lib")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!left.iter().any(|n| n.to_string_lossy().starts_with(".aoede-part")), "no temporary files left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
