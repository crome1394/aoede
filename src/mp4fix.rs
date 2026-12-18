//! Repairing M4A (MP4) files a tag editor left damaged: the `moov` box
//! (the file's table of contents) claims more than it holds, running on over
//! the `mdat` box (the audio), and its table of where each chunk of audio
//! is (`stco`) points at where the audio was before it was moved. Such a
//! file plays a fraction of a second, or nothing, anywhere.
//!
//! The audio is all there: an `mdat` box exactly the size of the samples
//! the file lists. The repair writes a new file from the old one's parts:
//! the `ftyp` box, the `moov` box cut back to the boxes that fit before that
//! `mdat`, and the `mdat`; then the chunk table is worked out again from the
//! samples' sizes, the chunks one after the other. Like every write, it is
//! a plan: made on a copy, kept only when ffmpeg decodes the whole copy
//! without an error and for as long as the file says it lasts, the original
//! kept in the library's trash and put back by Undo.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::changes::{self, Plan, Problem};
use crate::library::{self, Library};
use crate::db;

/// Boxes that hold other boxes (`meta` after 4 bytes of version and flags).
const CONTAINERS: &[&[u8; 4]] = &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"udta", b"meta", b"dinf", b"edts"];

pub fn is_mp4(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["m4a", "m4b", "mp4", "m4p", "m4v"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Whether an MP4 file's top-level boxes are sound: each inside the file,
/// one after the other, with a `moov` and an `mdat`. Reads only their
/// headers.
pub fn sound(path: &Path) -> Result<bool> {
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let (mut at, mut moov, mut mdat) = (0u64, false, false);
    while at + 8 <= size {
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        let got = f.read(&mut h)?;
        ensure!(got >= 8, "cut short");
        let mut n = u64::from(u32::from_be_bytes(h[..4].try_into()?));
        if n == 1 && got == 16 {
            n = u64::from_be_bytes(h[8..16].try_into()?);
        } else if n == 0 {
            n = size - at;
        }
        if n < 8 || at + n > size {
            return Ok(false);
        }
        moov |= &h[4..8] == b"moov";
        mdat |= &h[4..8] == b"mdat";
        at += n;
    }
    Ok(moov && mdat)
}

/// A box: where it starts, its header length, its whole length (as stored).
#[derive(Clone, Copy)]
struct Boxed {
    kind: [u8; 4],
    at: usize,
    header: usize,
    size: usize,
}

fn read_box(b: &[u8], at: usize) -> Option<Boxed> {
    let n = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
    let kind: [u8; 4] = b.get(at + 4..at + 8)?.try_into().ok()?;
    let (size, header) = if n == 1 { (usize::try_from(u64::from_be_bytes(b.get(at + 8..at + 16)?.try_into().ok()?)).ok()?, 16) } else { (n, 8) };
    (size >= header).then_some(Boxed { kind, at, header, size })
}

fn children(b: &[u8], start: usize, end: usize) -> Vec<Boxed> {
    let mut out = Vec::new();
    let mut at = start;
    while at + 8 <= end {
        let Some(x) = read_box(b, at) else { break };
        if at + x.size > end {
            out.push(x);
            break;
        }
        out.push(x);
        at += x.size;
    }
    out
}

fn body_start(x: &Boxed) -> usize {
    x.at + x.header + if &x.kind == b"meta" { 4 } else { 0 }
}

/// A box rebuilt from what of it lies before `limit`: boxes that fit are
/// copied as they are; a box holding others that runs past `limit` is
/// rebuilt the same way; anything else that does not fit ends it.
fn rebuild(b: &[u8], x: &Boxed, limit: usize) -> Option<Vec<u8>> {
    if x.at + x.size <= limit {
        return Some(b[x.at..x.at + x.size].to_vec());
    }
    if !CONTAINERS.contains(&&x.kind) {
        return None;
    }
    let start = body_start(x);
    let mut body = b.get(x.at + x.header..start)?.to_vec();
    for c in children(b, start, limit.min(x.at + x.size)) {
        if c.at >= limit {
            break;
        }
        match rebuild(b, &c, limit) {
            Some(bytes) => body.extend(bytes),
            None => break,
        }
    }
    let mut out = u32::try_from(body.len() + 8).ok()?.to_be_bytes().to_vec();
    out.extend_from_slice(&x.kind);
    out.extend(body);
    Some(out)
}

fn find(b: &[u8], start: usize, end: usize, path: &[&[u8; 4]]) -> Option<Boxed> {
    let (first, rest) = path.split_first()?;
    let x = children(b, start, end).into_iter().find(|c| &&c.kind == first && c.at + c.size <= end)?;
    if rest.is_empty() { Some(x) } else { find(b, body_start(&x), x.at + x.size, rest) }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Whether `target` is where a box would start, walking the boxes inside
/// `[start, end)` and into those that hold others: the audio box a tag
/// editor moved up starts right after the last box it kept, never inside
/// one (such as in the bytes of the cover picture).
fn on_boundary(b: &[u8], start: usize, end: usize, target: usize) -> bool {
    let mut at = start;
    while at + 8 <= end && at <= target {
        if at == target {
            return true;
        }
        let Some(x) = read_box(b, at) else { return false };
        if target < at + x.size {
            return CONTAINERS.contains(&&x.kind) && on_boundary(b, body_start(&x), at + x.size, target);
        }
        at += x.size;
    }
    at == target
}

/// The samples' sizes (`stsz`) and chunks (`stsc`: first chunk, samples per
/// chunk) of the one track in a `moov` box.
struct Table {
    sizes: Vec<u64>,
    runs: Vec<(u32, u32)>,
    /// Where the chunk offsets are, and whether 64-bit.
    offsets: Boxed,
    wide: bool,
}

fn table(b: &[u8], moov: &Boxed) -> Result<Table> {
    let traks = children(b, moov.at + moov.header, moov.at + moov.size).into_iter().filter(|c| &c.kind == b"trak").count();
    ensure!(traks == 1, "it has {traks} tracks; only files with one are repaired");
    let stbl = find(b, moov.at + moov.header, moov.at + moov.size, &[b"trak", b"mdia", b"minf", b"stbl"]).context("it has no sample table")?;
    let (from, to) = (stbl.at + stbl.header, stbl.at + stbl.size);
    let sizes_box = find(b, from, to, &[b"stsz"]).context("it has no sample sizes")?;
    let chunks_box = find(b, from, to, &[b"stsc"]).context("it has no chunk table")?;
    let (offsets, wide) = match find(b, from, to, &[b"stco"]) {
        Some(x) => (x, false),
        None => (find(b, from, to, &[b"co64"]).context("it has no chunk offsets")?, true),
    };
    let p = sizes_box.at + sizes_box.header + 4;
    let (each, count) = (u32_at(b, p).context("bad stsz")?, u32_at(b, p + 4).context("bad stsz")? as usize);
    let sizes = if each > 0 {
        vec![u64::from(each); count]
    } else {
        (0..count).map(|i| u32_at(b, p + 8 + 4 * i).map(u64::from)).collect::<Option<_>>().context("bad stsz")?
    };
    let p = chunks_box.at + chunks_box.header + 4;
    let n = u32_at(b, p).context("bad stsc")? as usize;
    let runs = (0..n).map(|i| Some((u32_at(b, p + 4 + 12 * i)?, u32_at(b, p + 8 + 12 * i)?))).collect::<Option<_>>().context("bad stsc")?;
    Ok(Table { sizes, runs, offsets, wide })
}

/// Each chunk's length in bytes, from the samples' sizes.
fn chunk_lengths(t: &Table, chunks: usize) -> Option<Vec<u64>> {
    let mut out = Vec::with_capacity(chunks);
    let mut sample = 0usize;
    for c in 1..=chunks {
        let per = t.runs.iter().rev().find(|(first, _)| *first as usize <= c)?.1 as usize;
        out.push(t.sizes.get(sample..sample + per)?.iter().sum());
        sample += per;
    }
    (sample == t.sizes.len()).then_some(out)
}

/// The repaired files that could be made from this one, most likely first
/// (one for each `mdat` box exactly the size of the audio, the last first),
/// or why there is none.
pub fn candidates(b: &[u8]) -> Result<Vec<Vec<u8>>> {
    let ftyp = read_box(b, 0).filter(|x| &x.kind == b"ftyp" && x.size <= b.len()).context("it does not start like an MP4 file")?;
    let moov = read_box(b, ftyp.size).filter(|x| &x.kind == b"moov").context("its table of contents is not where it should be")?;
    let t = table(b, &moov)?;
    let total: u64 = t.sizes.iter().sum();
    let mut found = Vec::new();
    let mut from = moov.at + 8;
    while let Some(i) = b.get(from..).and_then(|s| s.windows(4).position(|w| w == b"mdat")) {
        let at = from + i - 4;
        if u32_at(b, at).map(u64::from) == Some(total + 8)
            && at + 8 + usize::try_from(total)? <= b.len()
            && (at >= moov.at + moov.size || on_boundary(b, body_start(&moov), moov.at + moov.size, at))
        {
            found.push(at);
        }
        from += i + 1;
    }
    ensure!(!found.is_empty(), "no part of it holds exactly the song's audio");
    let mut out = Vec::new();
    for at in found.into_iter().rev() {
        let Some(new_moov) = rebuild(b, &moov, at) else { continue };
        let chunks = u32_at(b, t.offsets.at + t.offsets.header + 4).unwrap_or(0) as usize;
        let Some(lengths) = chunk_lengths(&t, chunks) else { continue };
        let mut file = b[..ftyp.size].to_vec();
        let moov_at = file.len();
        file.extend(&new_moov);
        let data = file.len() + 8;
        file.extend(&b[at..at + 8 + usize::try_from(total)?]);
        // The chunk table again, in the new moov, the chunks one after another.
        let Some(m) = read_box(&file, moov_at) else { continue };
        let Some(st) = find(&file, m.at + m.header, m.at + m.size, &[b"trak", b"mdia", b"minf", b"stbl"]) else { continue };
        let name: &[u8; 4] = if t.wide { b"co64" } else { b"stco" };
        let Some(co) = find(&file, st.at + st.header, st.at + st.size, &[name]) else { continue };
        let mut offset = data as u64;
        let mut p = co.at + co.header + 8;
        for len in lengths {
            if t.wide {
                file[p..p + 8].copy_from_slice(&offset.to_be_bytes());
                p += 8;
            } else {
                file[p..p + 4].copy_from_slice(&u32::try_from(offset)?.to_be_bytes());
                p += 4;
            }
            offset += len;
        }
        out.push(file);
    }
    ensure!(!out.is_empty(), "its table of contents could not be cut back to the audio");
    Ok(out)
}

/// Checks a repaired copy: ffmpeg decodes all of it without an error, and
/// what it decodes lasts as long as the file says (within half a second).
pub fn verify(path: &Path) -> Result<()> {
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .context("running ffprobe")?;
    let said: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().context("ffprobe found no length")?;
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
        .output()
        .context("running ffmpeg")?;
    let errors = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || !errors.trim().is_empty() {
        bail!("the repaired copy does not decode cleanly: {}", errors.lines().next().unwrap_or("ffmpeg failed"));
    }
    #[allow(clippy::cast_precision_loss)]
    let heard = out.stdout.len() as f64 / 16000.0;
    ensure!((heard - said).abs() <= 0.5, "the repaired copy plays {heard:.1} s of the {said:.1} s it should");
    Ok(())
}

/// A damaged M4A in a library.
#[derive(Debug, Serialize)]
pub struct Damaged {
    pub id: i64,
    pub library: String,
    pub path: String,
    pub size: i64,
}

/// Every M4A song whose boxes are not sound (reads only their headers),
/// in the libraries shown (`hidden` left out) or the one asked for.
pub fn damaged(conn: &Connection, library: Option<i64>, hidden: &[i64]) -> Result<Vec<Damaged>> {
    let libs = library::list(conn)?;
    let mut stmt = conn.prepare(
        "SELECT t.id, t.library_id, t.path, t.size FROM tracks t WHERE t.status = 'ok' AND (?1 IS NULL OR t.library_id = ?1)
           AND (lower(t.path) LIKE '%.m4a' OR lower(t.path) LIKE '%.m4b' OR lower(t.path) LIKE '%.mp4') ORDER BY t.path",
    )?;
    let rows: Vec<(i64, i64, String, i64)> = stmt.query_map([library], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, lib_id, path, size) in rows {
        if library.is_none() && hidden.contains(&lib_id) {
            continue;
        }
        let Some(lib) = libs.iter().find(|l| l.id == lib_id) else { continue };
        if matches!(sound(&lib.path.join(&path)), Ok(false)) {
            out.push(Damaged { id, library: lib.name.clone(), path, size });
        }
    }
    Ok(out)
}

/// Plans repairing these songs' files. Each must be damaged and have a
/// part holding exactly its audio; nothing is written.
pub fn plan(conn: &Connection, tracks: &[i64]) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    ensure!(!tracks.is_empty(), "no songs chosen");
    let libs = library::list(conn)?;
    let mut problems = Vec::new();
    let mut cannot = Vec::new();
    let mut steps: Vec<(i64, String, i64, i64, Value)> = Vec::new();
    for &track in tracks {
        let row: Option<(i64, String)> =
            conn.query_row("SELECT library_id, path FROM tracks WHERE id = ?1 AND status = 'ok'", [track], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let Some((lib_id, path)) = row else { continue };
        let Some(lib) = libs.iter().find(|l| l.id == lib_id) else { continue };
        let mut say = |p: String| problems.push(Problem { inbox_id: 0, name: path.clone(), problem: p });
        let w = library::writable(lib);
        if !w.ok {
            say(w.problem.unwrap_or_default());
            continue;
        }
        let full = lib.path.join(&path);
        if sound(&full).unwrap_or(false) {
            say("This file is not damaged.".into());
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            say("The file cannot be read.".into());
            continue;
        };
        if let Err(e) = candidates(&bytes) {
            cannot.push(Problem { inbox_id: 0, name: path.clone(), problem: format!("It cannot be repaired: {e}.") });
            continue;
        }
        let meta = std::fs::metadata(&full)?;
        let size = i64::try_from(meta.len())?;
        steps.push((lib.id, path, size, track, json!({ "size": size, "mtime": crate::retag::mtime_ns(&meta) })));
    }
    if !problems.is_empty() || steps.is_empty() && !cannot.is_empty() {
        problems.extend(cannot);
        return Ok(Err(problems));
    }
    ensure!(!steps.is_empty(), "none of these songs is there to repair");
    // Those past repair are left out, and said so: choosing all still works.
    let mut plan = save(conn, "repair", &steps)?;
    plan.warnings = cannot.into_iter().map(|p| format!("{}: {} It is left as it is.", p.name, p.problem)).collect();
    Ok(Ok(plan))
}

fn save(conn: &Connection, op: &str, steps: &[(i64, String, i64, i64, Value)]) -> Result<Plan> {
    let id = db::atomic(conn, || -> Result<i64> {
        conn.execute("INSERT INTO change_plans (created, status) VALUES (?1, 'planned')", [db::now()])?;
        let id = conn.last_insert_rowid();
        for (n, (lib, path, size, track, edit)) in steps.iter().enumerate() {
            conn.execute(
                "INSERT INTO change_steps (plan_id, n, op, name, library_id, path, size, sha256, status, track_id, edit)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?6, '', 'planned', ?7, ?8)",
                params![id, i64::try_from(n)?, op, path, lib, size, track, edit.to_string()],
            )?;
        }
        Ok(id)
    })?;
    changes::get(conn, id)?.context("the plan vanished")
}

/// Repairs one file: the repaired copy is made next to it and checked,
/// the original kept in the trash, then the copy takes its name. Returns
/// what was done, and remembers where the original went (for Undo).
pub fn apply_step(conn: &Connection, lib: &Library, rel: &str, plan: i64, n: i64, edit: &Value) -> Result<String> {
    let full = lib.path.join(rel);
    let meta = std::fs::metadata(&full).with_context(|| format!("{rel} is not there any more"))?;
    if Some(i64::try_from(meta.len())?) != edit["size"].as_i64() || Some(crate::retag::mtime_ns(&meta)) != edit["mtime"].as_i64() {
        bail!("the file changed since the repair was planned; nothing was written");
    }
    let ext = full.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let temp = full.with_file_name(format!(".aoede-part-{plan}-{n}{ext}"));
    conn.execute("UPDATE change_steps SET temp = ?3 WHERE plan_id = ?1 AND n = ?2", params![plan, n, temp.to_string_lossy()])?;
    let result = (|| -> Result<String> {
        let bytes = std::fs::read(&full)?;
        let mut why = String::new();
        for (i, candidate) in candidates(&bytes)?.into_iter().enumerate() {
            let _ = std::fs::remove_file(&temp);
            {
                let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).context("making the copy")?;
                std::io::Write::write_all(&mut out, &candidate)?;
                out.sync_all()?;
            }
            std::fs::set_permissions(&temp, meta.permissions())?;
            match verify(&temp) {
                Ok(()) => {
                    let kept = crate::retag::keep_original(&lib.path, rel, plan)?;
                    std::fs::rename(&temp, &full).context("putting the repaired copy in place")?;
                    let now = std::fs::metadata(&full)?;
                    let record = json!({ "size": edit["size"], "mtime": edit["mtime"], "kept": kept,
                        "repaired_size": now.len(), "repaired_mtime": crate::retag::mtime_ns(&now) });
                    conn.execute("UPDATE change_steps SET edit = ?3 WHERE plan_id = ?1 AND n = ?2", params![plan, n, record.to_string()])?;
                    return Ok(format!("repaired ({} → {} bytes); the original is kept at {kept}", meta.len(), now.len()));
                }
                Err(e) => why = format!("{e:#}{}", if i > 0 { " (and the other ways to read it failed too)" } else { "" }),
            }
        }
        bail!("{why}; the original was left as it was")
    })();
    let _ = std::fs::remove_file(&temp);
    conn.execute("UPDATE change_steps SET temp = NULL WHERE plan_id = ?1 AND n = ?2", params![plan, n])?;
    result
}

/// Plans undoing a repair plan: each original put back from the trash,
/// where the repaired file has not changed since.
pub fn plan_undo(conn: &Connection, plan_id: i64) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let mut stmt = conn.prepare("SELECT library_id, path, track_id, edit FROM change_steps WHERE plan_id = ?1 AND op = 'repair' AND status = 'done' ORDER BY n")?;
    let rows: Vec<(i64, String, Option<i64>, Option<String>)> =
        stmt.query_map([plan_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    ensure!(!rows.is_empty(), "that plan repaired nothing");
    let libs = library::list(conn)?;
    let mut problems = Vec::new();
    let mut steps = Vec::new();
    for (lib_id, path, track, edit) in rows {
        let edit: Value = edit.and_then(|e| serde_json::from_str(&e).ok()).unwrap_or_default();
        let Some(lib) = libs.iter().find(|l| l.id == lib_id) else { continue };
        let mut say = |p: &str| problems.push(Problem { inbox_id: 0, name: path.clone(), problem: p.to_string() });
        let Some(kept) = edit["kept"].as_str() else {
            say("Where its original went is not known.");
            continue;
        };
        if !lib.path.join(kept).is_file() {
            say("Its original is no longer in the trash.");
            continue;
        }
        let Ok(now) = std::fs::metadata(lib.path.join(&path)) else {
            say("The repaired file is gone.");
            continue;
        };
        if Some(now.len()) != edit["repaired_size"].as_u64() || Some(crate::retag::mtime_ns(&now)) != edit["repaired_mtime"].as_i64() {
            say("The repaired file changed since; putting the original back would lose that.");
            continue;
        }
        let size = i64::try_from(now.len())?;
        steps.push((lib.id, path.clone(), size, track.unwrap_or_default(), json!({ "kept": kept, "size": size, "mtime": crate::retag::mtime_ns(&now) })));
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    save(conn, "unrepair", &steps).map(Ok)
}

/// Puts an original back from the trash over its repaired file.
pub fn undo_step(lib: &Library, rel: &str, edit: &Value) -> Result<String> {
    let full = lib.path.join(rel);
    let now = std::fs::metadata(&full).with_context(|| format!("{rel} is not there any more"))?;
    if Some(i64::try_from(now.len())?) != edit["size"].as_i64() || Some(crate::retag::mtime_ns(&now)) != edit["mtime"].as_i64() {
        bail!("the file changed since the undo was planned; nothing was moved");
    }
    let kept = edit["kept"].as_str().context("no original recorded")?;
    std::fs::rename(lib.path.join(kept), &full).context("putting the original back")?;
    Ok(format!("the original is back (from {kept})"))
}
