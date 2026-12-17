//! What you do with your music: plays, skips, ratings and loved songs.
//!
//! The page reports how long it has really played a song (seeking does not
//! count) every 30 seconds or so, and once more when it moves on. The
//! server decides what that adds up to:
//!
//! - A **play** counts after half the song or 4 minutes, whichever comes
//!   first. In a library of mixes, after 30 minutes or the end.
//! - A **skip** is moving on by hand after 2 to 20 seconds.
//! - Every listen of 2 seconds or more is kept in `plays`, counted or not.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db;

/// Seconds of listening after which a song counts as played.
pub fn counts_after(duration_ms: Option<i64>, mixes: bool) -> i64 {
    let length = duration_ms.unwrap_or(0) / 1000;
    if length <= 0 {
        return if mixes { 1800 } else { 240 };
    }
    if mixes {
        // "The end": a little short of it, since the last second or two
        // may not be reported.
        1800.min(length * 95 / 100)
    } else {
        240.min(length / 2).max(1)
    }
}

const SKIP_FROM: i64 = 2;
const SKIP_UNTIL: i64 = 20;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Reported {
    /// The listen's row, for the next report; absent when too short to keep.
    pub play: Option<i64>,
    pub counted: bool,
}

/// Records a report of a listen. `play` is the row an earlier report of the
/// same listen returned. `done` is the last report; `skipped` says the
/// listener moved on by hand.
pub fn report(conn: &Connection, user: i64, track: i64, play: Option<i64>, heard: i64, done: bool, skipped: bool) -> Result<Reported> {
    let Some((duration, mixes)) = conn
        .query_row(
            "SELECT t.duration_ms, l.kind = 'mixes' FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.id = ?1",
            [track],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
    else {
        anyhow::bail!("no such song");
    };
    // Never more than the song is long (plus a little for rounding).
    let heard = heard.clamp(0, duration.map_or(i64::MAX, |d| d / 1000 + 5));
    let now = db::now();
    let reach = counts_after(duration, mixes);
    db::atomic(conn, || -> Result<Reported> {
        let existing = match play {
            Some(id) => conn
                .query_row("SELECT heard, counted FROM plays WHERE id = ?1 AND track_id = ?2 AND user_id = ?3", [id, track, user], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
                })
                .optional()?
                .map(|(h, c)| (id, h, c)),
            None => None,
        };
        let (id, before, was_counted) = match existing {
            Some(row) => row,
            None if heard < SKIP_FROM => {
                return Ok(Reported { play: None, counted: false });
            }
            None => {
                conn.execute(
                    "INSERT INTO plays (track_id, at, heard, counted, user_id) VALUES (?1, ?2, ?3, 0, ?4)",
                    params![track, now - heard, heard, user],
                )?;
                (conn.last_insert_rowid(), 0, false)
            }
        };
        let heard = heard.max(before);
        let counted = was_counted || heard >= reach;
        conn.execute("UPDATE plays SET heard = ?2, counted = ?3 WHERE id = ?1", params![id, heard, counted])?;
        ensure_row(conn, user, track)?;
        if counted && !was_counted {
            conn.execute(
                "UPDATE user_tracks SET plays = plays + 1, last_played = ?2 WHERE track_id = ?1 AND user_id = ?3",
                params![track, now, user],
            )?;
        }
        if done && skipped && !counted && (SKIP_FROM..=SKIP_UNTIL).contains(&heard) {
            conn.execute("UPDATE user_tracks SET skips = skips + 1 WHERE track_id = ?1 AND user_id = ?2", [track, user])?;
        }
        Ok(Reported { play: Some(id), counted })
    })
}

/// Songs at least this long start where you stopped, whatever library
/// they are in: a long file is a mix, a live set or a whole album.
const RESUME_FROM_MS: i64 = 20 * 60 * 1000;
/// Stopping in the first seconds, or the last, is not "part way through".
const RESUME_AFTER_MS: i64 = 15_000;
const RESUME_UNTIL_LEFT_MS: i64 = 30_000;

/// Whether a song picks up where you stopped: anything in a mixes or
/// audiobooks library, and any song of 20 minutes or more.
pub fn resumes(conn: &Connection, track: i64) -> Result<bool> {
    let row: Option<(Option<i64>, String)> = conn
        .query_row(
            "SELECT t.duration_ms, l.kind FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.id = ?1",
            [track],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.is_some_and(|(d, kind)| kind == "mixes" || kind == "audiobooks" || d.is_some_and(|d| d >= RESUME_FROM_MS)))
}

/// Remembers where a song was stopped, if it resumes; a place near either
/// end forgets it (finished, or barely started). Returns the place kept.
pub fn remember(conn: &Connection, user: i64, track: i64, position_ms: i64) -> Result<Option<i64>> {
    if !resumes(conn, track)? {
        return Ok(None);
    }
    let duration: Option<i64> = conn.query_row("SELECT duration_ms FROM tracks WHERE id = ?1", [track], |r| r.get(0))?;
    let near_end = duration.is_some_and(|d| position_ms >= d - RESUME_UNTIL_LEFT_MS);
    let keep = (position_ms >= RESUME_AFTER_MS && !near_end).then_some(position_ms);
    ensure_row(conn, user, track)?;
    conn.execute(
        "UPDATE user_tracks SET resume_ms = ?2, resume_at = CASE WHEN ?2 IS NULL THEN NULL ELSE ?3 END WHERE track_id = ?1 AND user_id = ?4",
        params![track, keep, db::now(), user],
    )?;
    Ok(keep)
}

/// Where to start a song: the place it was stopped, if it resumes.
pub fn resume_point(conn: &Connection, user: i64, track: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT resume_ms FROM user_tracks WHERE track_id = ?1 AND user_id = ?2", [track, user], |r| r.get::<_, Option<i64>>(0))
        .optional()?
        .flatten())
}

fn ensure_row(conn: &Connection, user: i64, track: i64) -> rusqlite::Result<()> {
    conn.execute("INSERT INTO user_tracks (user_id, track_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING", [user, track])?;
    Ok(())
}

/// Rates songs 1 to 5 stars; 0 clears the rating. Returns how many changed.
pub fn rate(conn: &Connection, user: i64, tracks: &[i64], rating: u8) -> Result<usize> {
    anyhow::ensure!(rating <= 5, "a rating is 0 to 5 stars");
    let value = (rating > 0).then_some(rating);
    db::atomic(conn, || -> Result<usize> {
        let mut n = 0;
        for &t in tracks {
            if exists(conn, t)? {
                ensure_row(conn, user, t)?;
                n += conn.execute("UPDATE user_tracks SET rating = ?2 WHERE track_id = ?1 AND user_id = ?3", params![t, value, user])?;
            }
        }
        Ok(n)
    })
}

/// Loves songs, or stops loving them.
pub fn star(conn: &Connection, user: i64, tracks: &[i64], on: bool) -> Result<usize> {
    let value = on.then(db::now);
    db::atomic(conn, || -> Result<usize> {
        let mut n = 0;
        for &t in tracks {
            if exists(conn, t)? {
                ensure_row(conn, user, t)?;
                // Loving a loved song keeps the date it was first loved.
                n += conn.execute(
                    "UPDATE user_tracks SET starred = CASE WHEN ?2 IS NULL THEN NULL ELSE coalesce(starred, ?2) END
                     WHERE track_id = ?1 AND user_id = ?3",
                    params![t, value, user],
                )?;
            }
        }
        Ok(n)
    })
}

fn exists(conn: &Connection, track: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM tracks WHERE id = ?1)", [track], |r| r.get(0))
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub rating: Option<u8>,
    pub starred: Option<i64>,
    pub plays: i64,
    pub skips: i64,
    pub last_played: Option<i64>,
    /// The most recent listens, newest first: (when, seconds heard, counted).
    pub recent: Vec<(i64, i64, bool)>,
}

/// One song's numbers, for the info window.
pub fn of(conn: &Connection, user: i64, track: i64) -> Result<Stats> {
    let (rating, starred, plays, skips, last_played) = conn
        .query_row("SELECT rating, starred, plays, skips, last_played FROM user_tracks WHERE track_id = ?1 AND user_id = ?2", [track, user], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()?
        .unwrap_or((None, None, 0, 0, None));
    let mut stmt = conn.prepare("SELECT at, heard, counted FROM plays WHERE track_id = ?1 AND user_id = ?2 ORDER BY at DESC LIMIT 20")?;
    let recent = stmt.query_map([track, user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(Stats { rating, starred, plays, skips, last_played, recent })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_rule() {
        assert_eq!(counts_after(Some(200_000), false), 100, "half of a short song");
        assert_eq!(counts_after(Some(600_000), false), 240, "4 minutes of a long one");
        assert_eq!(counts_after(Some(7_000_000), true), 1800, "30 minutes of a mix");
        assert_eq!(counts_after(Some(1_200_000), true), 1140, "the end of a short mix");
        assert_eq!(counts_after(None, false), 240);
    }
}
