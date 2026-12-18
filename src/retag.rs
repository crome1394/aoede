//! Editing the tags in files (Get Info). Like every write into a library,
//! through a change plan: made and shown first, then applied when you say
//! so, one file at a time:
//!
//! 1. the file is copied next to itself under a hidden temporary name;
//! 2. the new tags are written into the copy;
//! 3. the copy's audio must be the original's, packet for packet (ffmpeg
//!    reads both without decoding), and its tags must read back as set;
//! 4. unless switched off (`tags.keep_originals`), the original is kept in
//!    the library's trash: a second name for the same file (a hard link,
//!    so nothing is copied), or a checked copy where links are not possible;
//! 5. the copy takes the original's name in one rename.
//!
//! Until step 5 the original is not touched. The song keeps its identity,
//! plays, ratings and playlist places; each step remembers what the file
//! had, so a plan can be undone by writing that back.

use std::io::Write;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::changes::{self, Plan, Problem, TRASH};
use crate::library::{self, Library};
use crate::tags::{self, Meta};
use crate::db;

/// Fields edited as text; an empty one is taken out of the file.
pub const TEXT: &[&str] = &["title", "artist", "album_artist", "album", "composer", "genre", "comment"];
/// Fields edited as numbers, with the values allowed.
pub const NUMBERS: &[(&str, i64, i64)] =
    &[("year", 1000, 2999), ("track_no", 1, 9999), ("track_total", 1, 9999), ("disc_no", 1, 999), ("disc_total", 1, 999)];

/// MusicBrainz identifiers, as written by a lookup (not offered in the
/// editor): each a UUID.
pub const IDS: &[&str] = &["mb_recording_id", "mb_track_id", "mb_album_id", "mb_artist_id", "mb_album_artist_id"];

const KEEP: &str = "tags.keep_originals";

/// Whether editing keeps each original in the trash (the default).
pub fn keep_originals(conn: &Connection) -> Result<bool> {
    Ok(db::setting(conn, KEEP)?.as_deref() != Some("0"))
}

pub fn set_keep_originals(conn: &Connection, on: bool) -> Result<()> {
    db::set_setting(conn, KEEP, if on { "1" } else { "0" })
}

fn label(field: &str) -> &str {
    match field {
        "album_artist" => "Album artist",
        "track_no" => "Track",
        "track_total" => "Tracks on the disc",
        "disc_no" => "Disc",
        "disc_total" => "Discs",
        "title" => "Title",
        "artist" => "Artist",
        "album" => "Album",
        "composer" => "Composer",
        "genre" => "Genre",
        "comment" => "Comment",
        "year" => "Year",
        "compilation" => "Compilation",
        "mb_recording_id" => "MusicBrainz recording",
        "mb_track_id" => "MusicBrainz track",
        "mb_album_id" => "MusicBrainz release",
        "mb_artist_id" => "MusicBrainz artist",
        "mb_album_artist_id" => "MusicBrainz album artist",
        other => other,
    }
}

/// An edit checked and tidied: each field to its value, or null to take
/// it out of the file.
pub fn check(set: &Map<String, Value>) -> Result<Map<String, Value>> {
    if set.is_empty() {
        bail!("nothing to change");
    }
    let mut out = Map::new();
    for (k, v) in set {
        let v = if TEXT.contains(&k.as_str()) {
            match v {
                Value::Null => Value::Null,
                Value::String(s) if s.trim().is_empty() => Value::Null,
                Value::String(s) if s.trim().chars().count() > 1000 => bail!("{} is too long", label(k)),
                Value::String(s) => json!(s.trim()),
                _ => bail!("{} must be text", label(k)),
            }
        } else if let Some(&(_, lo, hi)) = NUMBERS.iter().find(|(n, ..)| n == k) {
            let n = match v {
                Value::Null => None,
                Value::Number(n) => n.as_i64(),
                Value::String(s) if s.trim().is_empty() => None,
                Value::String(s) => Some(s.trim().parse::<i64>().map_err(|_| anyhow::anyhow!("{} must be a number", label(k)))?),
                _ => bail!("{} must be a number", label(k)),
            };
            if let Some(n) = n
                && !(lo..=hi).contains(&n)
            {
                bail!("{} must be from {lo} to {hi}", label(k));
            }
            n.map_or(Value::Null, |n| json!(n))
        } else if IDS.contains(&k.as_str()) {
            match v {
                Value::Null => Value::Null,
                Value::String(s) if s.trim().is_empty() => Value::Null,
                Value::String(s) if is_uuid(s.trim()) => json!(s.trim().to_ascii_lowercase()),
                _ => bail!("{} must be a MusicBrainz identifier", label(k)),
            }
        } else if k == "compilation" {
            match v {
                Value::Bool(b) => json!(b),
                Value::Null => json!(false),
                _ => bail!("Compilation is yes or no"),
            }
        } else {
            bail!("{k} cannot be edited here");
        };
        out.insert(k.clone(), v);
    }
    Ok(out)
}

/// Fields shared by several songs when editing them together: for each, the
/// value they all have, or `mixed` when they differ.
pub const SHARED: &[&str] =
    &["artist", "album_artist", "album", "composer", "genre", "comment", "year", "track_total", "disc_no", "disc_total", "compilation"];

/// What the songs have in common, from the index (as the list shows them).
pub fn summary(conn: &Connection, ids: &[i64]) -> Result<Value> {
    let mut seen: Vec<Option<Value>> = vec![None; SHARED.len()];
    let mut mixed = vec![false; SHARED.len()];
    let mut stmt = conn.prepare(&format!("SELECT {} FROM tracks WHERE id = ?1 AND status = 'ok'", SHARED.join(", ")))?;
    let mut n = 0;
    for &id in ids {
        let Some(values) = stmt
            .query_row([id], |r| {
                (0..SHARED.len())
                    .map(|i| {
                        Ok(match r.get_ref(i)? {
                            rusqlite::types::ValueRef::Integer(v) if SHARED[i] == "compilation" => json!(v != 0),
                            rusqlite::types::ValueRef::Integer(v) => json!(v),
                            rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                            _ => Value::Null,
                        })
                    })
                    .collect::<rusqlite::Result<Vec<Value>>>()
            })
            .optional()?
        else {
            continue;
        };
        n += 1;
        for (i, v) in values.into_iter().enumerate() {
            match &seen[i] {
                None => seen[i] = Some(v),
                Some(old) if *old != v => mixed[i] = true,
                Some(_) => {}
            }
        }
    }
    let fields: Map<String, Value> = SHARED
        .iter()
        .enumerate()
        .map(|(i, f)| ((*f).to_string(), if mixed[i] { json!({ "mixed": true }) } else { json!({ "value": seen[i].clone().unwrap_or(Value::Null) }) }))
        .collect();
    Ok(json!({ "songs": n, "fields": fields }))
}

/// A UUID as MusicBrainz writes them: 8-4-4-4-12 hex digits.
fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A field's value in a file's tags, in an edit's terms.
fn value_of(m: &Meta, field: &str) -> Value {
    match field {
        "title" => json!(m.title),
        "artist" => json!(m.artist),
        "album_artist" => json!(m.album_artist),
        "album" => json!(m.album),
        "composer" => json!(m.composer),
        "genre" => json!(m.genre),
        "comment" => json!(m.comment),
        "year" => json!(m.year),
        "track_no" => json!(m.track_no),
        "track_total" => json!(m.track_total),
        "disc_no" => json!(m.disc_no),
        "disc_total" => json!(m.disc_total),
        "compilation" => json!(m.compilation),
        "mb_recording_id" => json!(m.mb_recording_id),
        "mb_track_id" => json!(m.mb_track_id),
        "mb_album_id" => json!(m.mb_album_id),
        "mb_artist_id" => json!(m.mb_artist_id),
        "mb_album_artist_id" => json!(m.mb_album_artist_id),
        _ => Value::Null,
    }
}

pub(crate) fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime() * 1_000_000_000 + meta.mtime_nsec()
}

/// Opens a file for its tags, by its content (a temporary copy has no
/// telling name), with pictures, so saving keeps them.
/// How far past a tag to look for the audio. lofty's default, 1 KiB, is
/// less than some rips leave between the `ID3v2` tag and the first frame:
/// with it, those files could be read (by their extension) but not written.
const MAX_JUNK: usize = 1 << 20;

fn parse_options() -> ParseOptions {
    ParseOptions::new().read_cover_art(true).max_junk_bytes(MAX_JUNK)
}

/// Opens a file for its tags: as its extension says it is first, then as
/// its contents suggest (guessing first can be fooled: an MP3 whose audio
/// happens to start like AAC).
fn open_tagged(path: &Path) -> Result<lofty::file::TaggedFile> {
    Ok(open_tagged_noting(path)?.0)
}

/// As `open_tagged`; also whether the tags were damaged, and read only
/// by leaving out what could not be (a year of blank spaces, say), which
/// writing then drops.
fn open_tagged_noting(path: &Path) -> Result<(lofty::file::TaggedFile, bool)> {
    let open = |mode: ParsingMode, guess: bool| -> Result<lofty::file::TaggedFile> {
        let probe = Probe::open(path)?.options(parse_options().parsing_mode(mode));
        let probe = if guess { probe.guess_file_type()? } else { probe };
        if probe.file_type().is_none() {
            bail!("unknown kind of file");
        }
        Ok(probe.read()?)
    };
    for (mode, damaged) in [(ParsingMode::BestAttempt, false), (ParsingMode::Relaxed, true)] {
        if let Ok(f) = open(mode, false) {
            return Ok((f, damaged));
        }
        if let Ok(f) = open(mode, true) {
            return Ok((f, damaged));
        }
    }
    // An ID3v2 tag running on past its last frame into what is not one:
    // read with those bytes blanked (see `id3_junk`).
    if let Some(range) = id3_junk(path) {
        let mut bytes = std::fs::read(path)?;
        bytes[range].fill(0);
        let probe = Probe::new(std::io::Cursor::new(bytes)).options(parse_options().parsing_mode(ParsingMode::Relaxed));
        let by_name = Probe::open(path)?.file_type();
        let probe = match by_name {
            Some(t) => probe.set_file_type(t),
            None => probe.guess_file_type()?,
        };
        return Ok((probe.read()?, true));
    }
    Ok((open(ParsingMode::BestAttempt, true)?, false))
}

/// Where an `ID3v2` tag at the start of the file holds bytes that are no
/// frame, after its last frame: its size claims more than its frames fill,
/// and what follows is not zero padding (some rippers' tags run on over
/// the first bytes of the audio). Those bytes are inside the tag, so no
/// player plays them; blanked, the tag reads again. `None` when the tag is
/// sound, or is of a kind not looked at (`ID3v2.2`, unsynchronised, or with
/// an extended header).
pub fn id3_junk(path: &Path) -> Option<std::ops::Range<usize>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 10];
    f.read_exact(&mut head).ok()?;
    if &head[..3] != b"ID3" || !(3..=4).contains(&head[3]) || head[5] & 0xC0 != 0 {
        return None;
    }
    let size = usize::try_from(syncsafe(&head[6..10])).ok()?;
    let mut tag = vec![0u8; size];
    f.read_exact(&mut tag).ok()?;
    let v4 = head[3] == 4;
    let mut at = 0;
    while at + 10 <= tag.len() {
        let id = &tag[at..at + 4];
        if id[0] == 0 {
            // Padding: zeros to the end, or junk.
            let junk = tag[at..].iter().position(|b| *b != 0)?;
            return Some(10 + at + junk..10 + size);
        }
        let n = if v4 { syncsafe(&tag[at + 4..at + 8]) } else { u64::from(u32::from_be_bytes(tag[at + 4..at + 8].try_into().ok()?)) };
        let n = usize::try_from(n).ok()?;
        let good_id = id.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        if !good_id || n == 0 || at + 10 + n > tag.len() {
            return Some(10 + at..10 + size);
        }
        at += 10 + n;
    }
    (at < tag.len() && tag[at..].iter().any(|b| *b != 0)).then_some(10 + at..10 + size)
}

/// Blanks the junk `id3_junk` finds, in place: for the copy being edited.
fn blank_id3_junk(path: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    if let Some(range) = id3_junk(path) {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        f.seek(SeekFrom::Start(range.start as u64))?;
        f.write_all(&vec![0u8; range.len()])?;
        f.sync_all()?;
    }
    Ok(())
}

/// Plans writing tags: each song with what to set in it. A song whose file
/// has those values already is left out. Nothing is written.
pub fn plan(conn: &Connection, edits: &[(i64, Map<String, Value>)]) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let found = gather(conn, edits)?;
    match read_files(found)? {
        Ok(read) => save(conn, read).map(Ok),
        Err(problems) => Ok(Err(problems)),
    }
}

/// As `plan`, holding the shared database only to look the songs up and to
/// save the plan: reading thousands of files over the network takes a while,
/// and everything else goes on meanwhile.
pub fn plan_shared(db: &parking_lot::Mutex<Connection>, edits: &[(i64, Map<String, Value>)]) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let found = gather(&db.lock(), edits)?;
    match read_files(found)? {
        Ok(read) => save(&db.lock(), read).map(Ok),
        Err(problems) => Ok(Err(problems)),
    }
}

/// A song to edit, looked up: its library, path and what to set.
struct Wanted {
    track: i64,
    lib: Option<Library>,
    path: String,
    status: String,
    set: Map<String, Value>,
}

fn gather(conn: &Connection, edits: &[(i64, Map<String, Value>)]) -> Result<Vec<Wanted>> {
    let libraries = library::list(conn)?;
    let mut stmt = conn.prepare("SELECT library_id, path, status FROM tracks WHERE id = ?1")?;
    let mut out = Vec::new();
    for (track, set) in edits {
        let set = check(set)?;
        let row: Option<(i64, String, String)> = stmt.query_row([track], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        let Some((lib_id, path, status)) = row else { continue };
        out.push(Wanted { track: *track, lib: libraries.iter().find(|l| l.id == lib_id).cloned(), path, status, set });
    }
    Ok(out)
}

/// The steps, from each file as it is now; or what stops them.
struct Read {
    steps: Vec<(i64, String, i64, i64, Value)>,
    warnings: Vec<String>,
}

fn read_files(wanted: Vec<Wanted>) -> Result<std::result::Result<Read, Vec<Problem>>> {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let mut steps = Vec::new();
    let mut damaged_files = 0;
    for Wanted { track, lib, path, status, set } in wanted {
        let mut say = |p: String| problems.push(Problem { inbox_id: 0, name: path.clone(), problem: p });
        if status == "missing" {
            say("The file is gone.".into());
            continue;
        }
        let Some(lib) = lib else { continue };
        let w = library::writable(&lib);
        if !w.ok {
            say(w.problem.unwrap_or_default());
            continue;
        }
        if let Some(w) = w.warning
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        let full = lib.path.join(&path);
        let Ok(fs) = std::fs::metadata(&full) else {
            say("The file cannot be opened.".into());
            continue;
        };
        if crate::mp4fix::is_mp4(&full) && matches!(crate::mp4fix::sound(&full), Ok(false)) {
            say("This file is damaged: its table of contents runs over its audio, so it does not play in full anywhere. Repair it first in Library health › Damaged M4A files.".into());
            continue;
        }
        if crate::asf::is_asf(&full) {
            if let Err(e) = crate::asf::writable(&full) {
                say(format!("This WMA file cannot be written: {e}."));
                continue;
            }
        } else if let Ok((_, damaged)) = open_tagged_noting(&full) {
            if damaged {
                damaged_files += 1;
            }
        } else {
            say("Aoede cannot write tags into this kind of file (it writes MP3, FLAC, M4A, Ogg, Opus, WMA, WAV, AIFF and a few more).".into());
            continue;
        }
        let Ok(now) = tags::read(&full) else {
            say("Its tags cannot be read.".into());
            continue;
        };
        let mut changed = Map::new();
        let mut before = Map::new();
        for (k, v) in &set {
            let was = value_of(&now, k);
            if &was != v {
                changed.insert(k.clone(), v.clone());
                before.insert(k.clone(), was);
            }
        }
        if changed.is_empty() {
            continue;
        }
        let size = i64::try_from(fs.len())?;
        let edit = json!({ "set": changed, "before": before, "size": size, "mtime": mtime_ns(&fs) });
        steps.push((lib.id, path, size, track, edit));
    }
    if damaged_files > 0 {
        let which = if damaged_files == 1 { "One file has".to_string() } else { format!("{damaged_files} files have") };
        warnings.push(format!(
            "{which} damaged tags: what cannot be read in them (a year of blank spaces, an empty frame, a tag running on over bytes that are no tag) is left out when they are written; the rest, and the audio, are kept."
        ));
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    if steps.is_empty() {
        bail!("the files have these details already; nothing would change");
    }
    Ok(Ok(Read { steps, warnings }))
}

fn save(conn: &Connection, read: Read) -> Result<Plan> {
    let Read { steps, warnings } = read;
    let id = db::atomic(conn, || -> Result<i64> {
        conn.execute("INSERT INTO change_plans (created, status) VALUES (?1, 'planned')", [db::now()])?;
        let id = conn.last_insert_rowid();
        for (n, (lib, path, size, track, edit)) in steps.iter().enumerate() {
            conn.execute(
                "INSERT INTO change_steps (plan_id, n, op, name, library_id, path, size, sha256, status, track_id, edit)
                 VALUES (?1, ?2, 'retag', ?3, ?4, ?3, ?5, '', 'planned', ?6, ?7)",
                params![id, i64::try_from(n)?, path, lib, size, track, edit.to_string()],
            )?;
        }
        Ok(id)
    })?;
    let mut plan = changes::get(conn, id)?.context("the plan vanished")?;
    plan.warnings = warnings;
    Ok(plan)
}

/// Plans undoing a plan's tag edits: what each file had, written back.
pub fn plan_undo(conn: &Connection, plan_id: i64) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    plan(conn, &undo_edits(conn, plan_id)?)
}

/// As `plan_undo`, holding the shared database only briefly (see `plan_shared`).
pub fn plan_undo_shared(db: &parking_lot::Mutex<Connection>, plan_id: i64) -> Result<std::result::Result<Plan, Vec<Problem>>> {
    let repairs: i64 = db.lock().query_row("SELECT count(*) FROM change_steps WHERE plan_id = ?1 AND op = 'repair'", [plan_id], |r| r.get(0))?;
    if repairs > 0 {
        return crate::mp4fix::plan_undo(&db.lock(), plan_id);
    }
    let edits = undo_edits(&db.lock(), plan_id)?;
    plan_shared(db, &edits)
}

/// What each file had before a tag edit plan wrote it.
fn undo_edits(conn: &Connection, plan_id: i64) -> Result<Vec<(i64, Map<String, Value>)>> {
    let mut stmt =
        conn.prepare("SELECT track_id, edit FROM change_steps WHERE plan_id = ?1 AND op = 'retag' AND status = 'done' ORDER BY n")?;
    let rows: Vec<(Option<i64>, Option<String>)> = stmt.query_map([plan_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let edits: Vec<(i64, Map<String, Value>)> = rows
        .into_iter()
        .filter_map(|(track, edit)| {
            let before = serde_json::from_str::<Value>(&edit?).ok()?.get("before")?.as_object()?.clone();
            Some((track?, before))
        })
        .collect();
    if edits.is_empty() {
        bail!("that plan wrote no tags");
    }
    Ok(edits)
}

/// Sets the fields in one tag of a file (`ID3v2`, `ID3v1`, Vorbis comments…);
/// a format that cannot hold a field just goes without it.
fn apply_to(tag: &mut Tag, set: &Map<String, Value>) {
    let put = |tag: &mut Tag, key: ItemKey, v: &Value| {
        tag.remove_key(key);
        if let Some(s) = v.as_str() {
            tag.insert_text(key, s.to_string());
        }
    };
    let number = |v: &Value| v.as_i64().and_then(|n| u32::try_from(n).ok());
    for (k, v) in set {
        match k.as_str() {
            "title" => put(tag, ItemKey::TrackTitle, v),
            "artist" => put(tag, ItemKey::TrackArtist, v),
            "album_artist" => put(tag, ItemKey::AlbumArtist, v),
            "album" => put(tag, ItemKey::AlbumTitle, v),
            "composer" => put(tag, ItemKey::Composer, v),
            "genre" => put(tag, ItemKey::Genre, v),
            "comment" => put(tag, ItemKey::Comment, v),
            "mb_recording_id" => put(tag, ItemKey::MusicBrainzRecordingId, v),
            "mb_track_id" => put(tag, ItemKey::MusicBrainzTrackId, v),
            "mb_album_id" => put(tag, ItemKey::MusicBrainzReleaseId, v),
            "mb_artist_id" => put(tag, ItemKey::MusicBrainzArtistId, v),
            "mb_album_artist_id" => put(tag, ItemKey::MusicBrainzReleaseArtistId, v),
            "year" => {
                tag.remove_key(ItemKey::Year);
                tag.remove_key(ItemKey::RecordingDate);
                if let Some(y) = v.as_i64()
                    && !tag.insert_text(ItemKey::RecordingDate, y.to_string())
                {
                    tag.insert_text(ItemKey::Year, y.to_string());
                }
            }
            "track_no" => match number(v) {
                Some(n) => tag.set_track(n),
                None => tag.remove_track(),
            },
            "track_total" => match number(v) {
                Some(n) => tag.set_track_total(n),
                None => tag.remove_track_total(),
            },
            "disc_no" => match number(v) {
                Some(n) => tag.set_disk(n),
                None => tag.remove_disk(),
            },
            "disc_total" => match number(v) {
                Some(n) => tag.set_disk_total(n),
                None => tag.remove_disk_total(),
            },
            "compilation" => {
                tag.remove_key(ItemKey::FlagCompilation);
                if v.as_bool() == Some(true) {
                    tag.insert_text(ItemKey::FlagCompilation, "1".into());
                }
            }
            _ => {}
        }
    }
}

/// Gives comments and lyrics whose language is not three letters (some
/// rippers wrote zero bytes) "XXX", ID3's "unknown": the tag writer will not
/// write them back otherwise. Their text is kept as it is.
fn fix_languages(tag: &mut Tag) {
    let bad = |i: &lofty::tag::TagItem| !i.lang().iter().all(u8::is_ascii_alphabetic);
    let mut keys: Vec<ItemKey> = tag.items().filter(|i| bad(i)).map(lofty::tag::TagItem::key).collect();
    keys.dedup();
    for key in keys {
        let items: Vec<_> = tag.take(key).collect();
        for mut item in items {
            if bad(&item) {
                item.set_lang(*b"XXX");
            }
            tag.push(item);
        }
    }
}

/// Writes the fields into every tag the file has (or a new one of its
/// format's main kind). MP3s get ID3v2.3, which every player reads.
pub fn write(path: &Path, set: &Map<String, Value>) -> Result<()> {
    if crate::asf::is_asf(path) {
        return crate::asf::write(path, set);
    }
    blank_id3_junk(path)?;
    // Ratings and play counts (POPM) go through the tag writer as star
    // ratings and come back changed (another player's name, 0 stars as 1):
    // they are put back as they were afterwards.
    let ratings = mp3_ratings(path);
    write_tags(path, set)?;
    if let Some(frames) = ratings {
        put_back_ratings(path, frames)?;
    }
    Ok(())
}

fn mp3_options(mode: ParsingMode) -> ParseOptions {
    parse_options().parsing_mode(mode).read_properties(false)
}

/// An MP3's `ID3v2` tag, read the way `open_tagged` would.
fn read_mp3(path: &Path) -> Option<lofty::mpeg::MpegFile> {
    use lofty::file::AudioFile;
    let is_mp3 = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
    if !is_mp3 {
        return None;
    }
    [ParsingMode::BestAttempt, ParsingMode::Relaxed]
        .into_iter()
        .find_map(|mode| std::fs::File::open(path).ok().and_then(|mut f| lofty::mpeg::MpegFile::read_from(&mut f, mp3_options(mode)).ok()))
}

/// The POPM frames of an MP3, when it has any.
fn mp3_ratings(path: &Path) -> Option<Vec<lofty::id3::v2::Frame<'static>>> {
    let mp3 = read_mp3(path)?;
    let frames: Vec<_> = mp3.id3v2()?.into_iter().filter(|f| f.id_str() == "POPM").cloned().collect();
    (!frames.is_empty()).then_some(frames)
}

fn put_back_ratings(path: &Path, frames: Vec<lofty::id3::v2::Frame<'static>>) -> Result<()> {
    let mut mp3 = read_mp3(path).context("reading the written copy again")?;
    let tag = mp3.id3v2_mut().context("the written copy has no ID3v2 tag")?;
    tag.retain(|f| f.id_str() != "POPM");
    for f in frames {
        tag.insert(f);
    }
    tag.save_to_path(path, WriteOptions::default().use_id3v23(true)).context("putting the ratings back")?;
    Ok(())
}

fn write_tags(path: &Path, set: &Map<String, Value>) -> Result<()> {
    let mut tagged = open_tagged(path)?;
    // No tag of the format's main kind (an MP3 with only an ID3v1 tag,
    // which holds only a list of genres and 30 letters): one is added, with
    // what the others say, and the edit goes into all of them.
    let primary = tagged.primary_tag_type();
    if tagged.tag(primary).is_none() {
        let mut main = Tag::new(primary);
        for other in tagged.tags() {
            for item in other.items() {
                if main.get(item.key()).is_none() {
                    main.push(item.clone());
                }
            }
            for picture in other.pictures() {
                main.push_picture(picture.clone());
            }
        }
        tagged.insert_tag(main);
    }
    let kinds: Vec<_> = tagged.tags().iter().map(Tag::tag_type).collect();
    for kind in kinds {
        if let Some(tag) = tagged.tag_mut(kind) {
            apply_to(tag, set);
            if kind == lofty::tag::TagType::Id3v2 {
                fix_languages(tag);
            }
        }
    }
    tagged.save_to_path(path, WriteOptions::default().use_id3v23(true).parse_options(parse_options())).context("writing the tags")?;
    Ok(())
}

/// A digest of a file's audio as stored (not decoded), leaving out the
/// tags: equal for two files exactly when their audio is. MP3s: the bytes
/// between the tags; others: ffmpeg's digest of the audio packets.
pub fn audio_digest(path: &Path) -> Result<String> {
    let mp3 = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
    if mp3 { mp3_digest(path) } else { packet_digest(path) }
}

/// Where an MP3's audio starts and ends: after the `ID3v2` tags (and any
/// zero padding) at the front, before `ID3v1`, `APEv2`, `Lyrics3` and appended
/// `ID3v2` tags at the end. `ffmpeg` cannot be used for MP3s: when the last
/// frame is cut short (common in old rips), its last packet runs on into
/// the `ID3v1` tag, so editing that tag looks like changed audio.
pub fn mp3_audio_range(path: &Path) -> Result<(u64, u64)> {
    let (_, start) = mp3_front(path)?;
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut at = |pos: u64, n: usize| read_at(&mut f, pos, n);
    let mut end = len;
    loop {
        if end >= start + 128 && at(end - 128, 3)? == b"TAG" {
            end -= 128;
        } else if end >= start + 32 && at(end - 32, 8)? == b"APETAGEX" {
            let foot = at(end - 32, 32)?;
            let size = u64::from(u32::from_le_bytes(foot[12..16].try_into()?));
            let flags = u32::from_le_bytes(foot[20..24].try_into()?);
            end = end.checked_sub(size + if flags & 0x8000_0000 != 0 { 32 } else { 0 }).context("an APE tag longer than the file")?;
        } else if end >= start + 15 && at(end - 9, 9)? == b"LYRICS200" {
            let size: u64 = String::from_utf8(at(end - 15, 6)?)?.parse().context("a Lyrics3 tag with no size")?;
            end = end.checked_sub(size + 15).context("a Lyrics3 tag longer than the file")?;
        } else if end >= start + 10 && at(end - 10, 3)? == b"3DI" {
            let foot = at(end - 10, 10)?;
            end = end.checked_sub(syncsafe(&foot[6..10]) + 20).context("an ID3v2 tag longer than the file")?;
        } else {
            break;
        }
        if end < start {
            bail!("the tags overlap");
        }
    }
    Ok((start, end))
}

fn read_at(f: &mut std::fs::File, pos: u64, n: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = vec![0u8; n];
    f.seek(SeekFrom::Start(pos))?;
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn syncsafe(b: &[u8]) -> u64 {
    (u64::from(b[0] & 0x7f) << 21) | (u64::from(b[1] & 0x7f) << 14) | (u64::from(b[2] & 0x7f) << 7) | u64::from(b[3] & 0x7f)
}

/// The front of an MP3: where its `ID3v2` tags end, and where its audio
/// starts after any zero padding left outside the tags' size.
fn mp3_front(path: &Path) -> Result<(u64, u64)> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut tags_end = 0u64;
    while tags_end + 10 <= len {
        let h = read_at(&mut f, tags_end, 10)?;
        if &h[..3] != b"ID3" {
            break;
        }
        tags_end += 10 + syncsafe(&h[6..10]) + if h[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let mut start = tags_end.min(len);
    while start < len && read_at(&mut f, start, 1)?[0] == 0 {
        start += 1;
    }
    Ok((tags_end.min(len), start))
}

fn mp3_digest(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let (start, end) = mp3_audio_range(path)?;
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut rest = f.take(end - start);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = rest.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{}:{}", end - start, hex::encode(hash.finalize())))
}

fn packet_digest(path: &Path) -> Result<String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-c", "copy", "-f", "md5", "-"])
        .output()
        .context("running ffmpeg to check the audio")?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || !text.starts_with("MD5=") {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("ffmpeg could not read the audio: {}", err.lines().next().unwrap_or("no reason given"));
    }
    Ok(text)
}

/// Keeps the original in the trash, under its own path: a second name
/// for the same file where hard links work, else a copy checked byte for
/// byte. Returns where, relative to the library.
pub(crate) fn keep_original(root: &Path, rel: &str, plan: i64) -> Result<String> {
    let to_rel = format!("{TRASH}/plan-{plan}/{rel}");
    let to = root.join(&to_rel);
    if to.symlink_metadata().is_ok() {
        bail!("{to_rel} exists already");
    }
    std::fs::create_dir_all(to.parent().unwrap_or(root))?;
    let from = root.join(rel);
    if std::fs::hard_link(&from, &to).is_err() {
        let (size, sha) = changes::sha256_of(&from)?;
        let temp = to.with_file_name(format!(".aoede-part-keep-{plan}"));
        changes::place_file(&from, &to, &temp, size, &sha)?;
    }
    Ok(to_rel)
}

fn show(v: &Value) -> String {
    match v {
        Value::Null => "(none)".into(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        Value::String(s) => format!("“{s}”"),
        other => other.to_string(),
    }
}

/// What an edit changes, in words: `Year: 1998 → 1999; Genre: (none) → “Rock”`.
pub fn describe(edit: &Value) -> String {
    let empty = Map::new();
    let set = edit.get("set").and_then(Value::as_object).unwrap_or(&empty);
    let before = edit.get("before").and_then(Value::as_object).unwrap_or(&empty);
    set.iter()
        .map(|(k, v)| format!("{}: {} → {}", label(k), show(before.get(k).unwrap_or(&Value::Null)), show(v)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Writes one step's tags into its file, by the steps at the top. Returns
/// what to put in the change log.
pub fn apply_step(conn: &Connection, lib: &Library, rel: &str, plan: i64, n: i64, edit: &Value, keep: bool) -> Result<String> {
    let set = check(edit.get("set").and_then(Value::as_object).context("the step has nothing to set")?)?;
    let full = lib.path.join(rel);
    let fs = std::fs::metadata(&full).with_context(|| format!("{rel} is not there any more"))?;
    if Some(i64::try_from(fs.len())?) != edit["size"].as_i64() || Some(mtime_ns(&fs)) != edit["mtime"].as_i64() {
        bail!("the file changed since the edit was planned; nothing was written (make the edit again)");
    }
    let ext = full.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let temp = full.with_file_name(format!(".aoede-part-{plan}-{n}{ext}"));
    conn.execute("UPDATE change_steps SET temp = ?3 WHERE plan_id = ?1 AND n = ?2", params![plan, n, temp.to_string_lossy()])?;
    let _ = std::fs::remove_file(&temp);
    let result = (|| -> Result<String> {
        {
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).context("making the copy")?;
            let mut input = std::fs::File::open(&full)?;
            std::io::copy(&mut input, &mut out)?;
            out.flush()?;
            out.sync_all()?;
        }
        std::fs::set_permissions(&temp, fs.permissions())?;
        write(&temp, &set)?;
        std::fs::File::open(&temp)?.sync_all()?;
        if audio_digest(&full)? != audio_digest(&temp)? {
            bail!("the copy's audio was not the same as the original's, so the original was left as it was");
        }
        let back = tags::read(&temp).map_err(|e| anyhow::anyhow!("the copy's tags could not be read back ({e}); the original was left as it was"))?;
        for (k, v) in &set {
            let got = value_of(&back, k);
            if &got != v {
                bail!("{} read back as {} instead of {}; the original was left as it was", label(k), show(&got), show(v));
            }
        }
        let kept = if keep { Some(keep_original(&lib.path, rel, plan)?) } else { None };
        std::fs::rename(&temp, &full).context("putting the edited copy in place")?;
        if let Some(dir) = full.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(match kept {
            Some(k) => format!("{}; the original is kept at {k}", describe(edit)),
            None => format!("{}; no copy of the original kept", describe(edit)),
        })
    })();
    let _ = std::fs::remove_file(&temp);
    conn.execute("UPDATE change_steps SET temp = NULL WHERE plan_id = ?1 AND n = ?2", params![plan, n])?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_checked_and_tidied() {
        let m = |v: Value| v.as_object().unwrap().clone();
        let ok = check(&m(json!({ "title": "  New  ", "genre": "", "year": "1999", "track_no": 3, "compilation": true }))).unwrap();
        assert_eq!(Value::Object(ok), json!({ "title": "New", "genre": null, "year": 1999, "track_no": 3, "compilation": true }));
        assert!(check(&m(json!({ "year": 85 }))).is_err());
        assert!(check(&m(json!({ "track_no": "three" }))).is_err());
        assert!(check(&m(json!({ "path": "/etc/passwd" }))).is_err());
        assert!(check(&Map::new()).is_err());
        let id = check(&m(json!({ "mb_album_id": "B10BBBFC-cf9e-42e0-be17-e2c3e1d2600d" }))).unwrap();
        assert_eq!(id["mb_album_id"], "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d");
        assert!(check(&m(json!({ "mb_album_id": "not-an-id" }))).is_err());
        let d = describe(&json!({ "set": { "year": 1999, "genre": "Rock" }, "before": { "year": 1998, "genre": null } }));
        assert_eq!(d, "Genre: (none) → “Rock”; Year: 1998 → 1999");
    }
}
