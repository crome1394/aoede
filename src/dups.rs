//! Copies of one song: the same artist and title, and a length within the
//! same 3 seconds (as Library health's duplicates). Each copy gets a rank
//! in its group, 0 for the copy shown when someone chose "Show one copy of
//! each song": the song list, search and smart playlists then leave the
//! others out, while albums, folders and the browser keep every track, so
//! compilations and sets stay whole. Nothing is moved or changed on disk.
//!
//! The best copy: not damaged, lossless over lossy (more bits, then a
//! higher sample rate), a clearly higher bit rate (AAC, Vorbis and Opus
//! counted as worth more per bit than MP3), then the album's own copy over
//! a compilation's, then the more played, then the one added first. A copy
//! chosen by hand (Library health) comes first whatever its quality.
//!
//! Each copy also knows the copy that sounds clearly better than it, if
//! any (`better_id`), for the song list's Better copy column.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use crate::db;

/// A copy's group: artist, title and 3-second length, folded.
pub fn key(artist: Option<&str>, title: Option<&str>, duration_ms: Option<i64>) -> Option<String> {
    let (artist, title) = (artist?.trim().to_lowercase(), title?.trim().to_lowercase());
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    Some(format!("{artist}\u{1f}{title}\u{1f}{}", duration_ms? / 3000))
}

fn lossless(format: &str) -> bool {
    matches!(format, "flac" | "alac" | "wav" | "aiff" | "ape" | "wavpack")
}

/// How good a copy sounds, higher better: lossless above lossy; within
/// lossy, bit rate in 32 kbit/s steps (so VBR's few kbit/s either way are a
/// tie), AAC, Vorbis and Opus at 1.3 times MP3's worth.
fn quality(format: &str, bitrate: i64, bit_depth: i64, sample_rate: i64) -> (i64, i64, i64) {
    if lossless(format) {
        return (1, bit_depth, sample_rate);
    }
    let worth = match format {
        "aac" | "vorbis" | "opus" => bitrate * 13 / 10,
        _ => bitrate,
    };
    (0, worth / 32, 0)
}

/// Sorts best first: damaged, quality, on a compilation, plays, id.
type RankBy = (bool, std::cmp::Reverse<(i64, i64, i64)>, bool, std::cmp::Reverse<i64>, i64);

/// A copy's group, rank and better copy, as stored.
type Placed = (Option<String>, Option<i64>, Option<i64>);

struct Copy {
    id: i64,
    key: String,
    rank_by: RankBy,
    quality: (i64, i64, i64),
    damaged: bool,
}

/// Whether `a` sounds clearly better than `b`: lossless over lossy; more
/// bits or a higher sample rate between lossless copies; between lossy
/// ones, at least two steps (64 kbit/s of MP3's worth) more.
fn clearly_better(a: (i64, i64, i64), b: (i64, i64, i64)) -> bool {
    match (a.0, b.0) {
        (1, 0) => true,
        (1, 1) => (a.1, a.2) > (b.1, b.2) && a.1 >= b.1 && a.2 >= b.2,
        (0, 0) => a.1 >= b.1 + 2,
        _ => false,
    }
}

/// Works out every group and rank again, writing only what changed.
/// Returns how many songs have another copy.
pub fn refresh(conn: &Connection) -> Result<usize> {
    let chosen: HashMap<String, i64> = {
        let mut stmt = conn.prepare("SELECT key, track_id FROM dup_choices")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let mut stmt = conn.prepare(
        "SELECT t.id, t.artist, t.title, t.duration_ms, coalesce(t.format, ''), coalesce(t.bitrate, 0), coalesce(t.bit_depth, 0),
                coalesce(t.sample_rate, 0), t.compilation = 1 OR t.group_artist = 'Various Artists',
                EXISTS (SELECT 1 FROM track_checks c WHERE c.track_id = t.id AND c.mtime = t.mtime AND c.ok = 0),
                (SELECT coalesce(sum(u.plays), 0) FROM user_tracks u WHERE u.track_id = t.id),
                t.dup_key, t.dup_rank, t.better_id
         FROM tracks t WHERE t.status = 'ok'",
    )?;
    let mut groups: HashMap<String, Vec<Copy>> = HashMap::new();
    let mut now: HashMap<i64, Placed> = HashMap::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        now.insert(id, (r.get(11)?, r.get(12)?, r.get(13)?));
        let Some(key) = key(r.get::<_, Option<String>>(1)?.as_deref(), r.get::<_, Option<String>>(2)?.as_deref(), r.get(3)?) else { continue };
        let format: String = r.get(4)?;
        let q = quality(&format, r.get(5)?, r.get(6)?, r.get(7)?);
        let rank_by = (r.get::<_, bool>(9)?, std::cmp::Reverse(q), r.get::<_, bool>(8)?, std::cmp::Reverse(r.get(10)?), id);
        let damaged: bool = r.get(9)?;
        groups.entry(key.clone()).or_default().push(Copy { id, key, rank_by, quality: q, damaged });
    }
    drop(rows);
    let mut want: HashMap<i64, Placed> = now.keys().map(|&id| (id, (None, None, None))).collect();
    let mut with_copies = 0;
    for (key, mut copies) in groups {
        if copies.len() < 2 {
            continue;
        }
        with_copies += copies.len();
        let pick = chosen.get(&key).copied();
        copies.sort_by_key(|c| (Some(c.id) != pick, c.rank_by));
        for (rank, c) in copies.iter().enumerate() {
            // The best-sounding undamaged copy clearly better than this one.
            let better = copies
                .iter()
                .filter(|o| !o.damaged && clearly_better(o.quality, c.quality))
                .max_by_key(|o| (o.quality, std::cmp::Reverse(o.id)))
                .map(|o| o.id);
            want.insert(c.id, (Some(c.key.clone()), Some(i64::try_from(rank)?), better));
        }
    }
    db::atomic(conn, || -> Result<()> {
        let mut update = conn.prepare("UPDATE tracks SET dup_key = ?2, dup_rank = ?3, better_id = ?4 WHERE id = ?1")?;
        for (id, row) in &want {
            if now.get(id) != Some(row) {
                update.execute(params![id, row.0, row.1, row.2])?;
            }
        }
        // A choice for a group that is gone (its copies removed) is dropped.
        conn.execute("DELETE FROM dup_choices WHERE NOT EXISTS (SELECT 1 FROM tracks t WHERE t.id = dup_choices.track_id AND t.dup_key = dup_choices.key)", [])?;
        Ok(())
    })?;
    Ok(with_copies)
}

/// Shows this copy of its song instead of the best one; false when the
/// song has no other copy.
pub fn choose(conn: &Connection, track: i64) -> Result<bool> {
    let key: Option<String> = conn.query_row("SELECT dup_key FROM tracks WHERE id = ?1", [track], |r| r.get(0)).optional()?.flatten();
    let Some(key) = key else { return Ok(false) };
    conn.execute("INSERT INTO dup_choices (key, track_id) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET track_id = excluded.track_id", params![key, track])?;
    refresh(conn)?;
    Ok(true)
}

/// Whether someone sees one copy of each song in the song list.
pub fn one_copy(conn: &Connection, user: i64) -> Result<bool> {
    Ok(db::setting(conn, &format!("songs.one_copy.{user}"))?.as_deref() == Some("1"))
}

pub fn set_one_copy(conn: &Connection, user: i64, on: bool) -> Result<()> {
    db::set_setting(conn, &format!("songs.one_copy.{user}"), if on { "1" } else { "0" })
}
