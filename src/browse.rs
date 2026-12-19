//! Queries behind the library view: the track list, the column browser
//! (genres, artists, albums) and search. Only playable tracks (status
//! `ok`) are shown; missing and unreadable ones belong to library health.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, params_from_iter};
use serde::{Deserialize, Serialize};

/// What the view is narrowed to. A field that is `Some("")` means "has no
/// value" (unknown artist, no genre); `None` means "any".
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Filter {
    pub library: Option<i64>,
    pub genre: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Search text: every word must match the start of a word in the
    /// title, artist, album, composer, genre or file path.
    pub q: Option<String>,
    /// Only songs with a name guessed from the file name: no title, or no
    /// artist or album where one could be guessed. For filling them in.
    #[serde(default)]
    pub guessed: bool,
    /// Only the songs of a playlist: a subquery of track ids and its
    /// parameters (see `playlists::members`).
    #[serde(skip)]
    pub members: Option<(String, Vec<Sql>)>,
    /// A plain playlist being shown, for sorting by its order ("position").
    #[serde(skip)]
    pub list: Option<i64>,
    /// Whose ratings, plays and loved songs the rows show (set from the
    /// session, never from the request).
    #[serde(skip)]
    pub user: i64,
    /// Libraries this person hid: left out when no library or playlist is
    /// chosen (All music).
    #[serde(skip)]
    pub hidden: Vec<i64>,
    /// "Show one copy of each song": the song list leaves out a song with a
    /// better copy (see `dups`) that the same filter shows. Not where an
    /// album is chosen, nor in a plain playlist: those keep every track.
    #[serde(skip)]
    pub one_copy: bool,
}

/// A song shown with a guessed name (the same test as the rows' `guessed`).
const GUESSED: &str = "(t.title IS NULL OR (t.artist IS NULL AND t.guess_artist IS NOT NULL) OR (t.album IS NULL AND t.guess_album IS NOT NULL))";

/// The search box's text as an FTS5 query, or `None` when it has no words.
pub fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

struct Where {
    sql: String,
    args: Vec<Sql>,
}

impl Filter {
    /// The WHERE clause, leaving out the levels named in `skip` (the column
    /// browser lists each level filtered by the levels above it only).
    fn clause(&self, skip: &[&str]) -> Where {
        let mut w = self.clause_as("t", skip);
        if self.one_copy && self.album.is_none() && self.list.is_none() {
            // Left out when a better copy passes the same filter.
            let inner = self.clause_as("o", skip);
            w.sql = format!(
                "{} AND (t.dup_key IS NULL OR NOT EXISTS (SELECT 1 FROM tracks o WHERE o.dup_key = t.dup_key AND o.dup_rank < t.dup_rank AND {}))",
                w.sql, inner.sql
            );
            w.args.extend(inner.args);
        }
        w
    }

    /// The WHERE clause for the tracks table under the name `a`.
    fn clause_as(&self, a: &str, skip: &[&str]) -> Where {
        let mut sql = vec![format!("{a}.status = 'ok'")];
        let mut args: Vec<Sql> = Vec::new();
        if let Some(l) = self.library {
            sql.push(format!("{a}.library_id = ?"));
            args.push(l.into());
        } else if self.members.is_none() && !self.hidden.is_empty() {
            sql.push(format!("{a}.library_id NOT IN ({})", vec!["?"; self.hidden.len()].join(", ")));
            args.extend(self.hidden.iter().map(|&h| Sql::from(h)));
        }
        let mut text = |name: &str, column: &str, value: &Option<String>| {
            if skip.contains(&name) {
                return;
            }
            if let Some(v) = value {
                sql.push(format!("coalesce({a}.{column}, '') = ? COLLATE NOCASE"));
                args.push(v.clone().into());
            }
        };
        text("genre", "genre", &self.genre);
        text("artist", "group_artist", &self.artist);
        text("album", "group_album", &self.album);
        if let Some((members, member_args)) = &self.members {
            sql.push(format!("{a}.id IN ({members})"));
            args.extend(member_args.iter().cloned());
        }
        if self.guessed {
            sql.push(GUESSED.replace("t.", &format!("{a}.")));
        }
        if let Some(q) = self.q.as_deref().and_then(fts_query) {
            sql.push(format!("{a}.id IN (SELECT rowid FROM tracks_fts WHERE tracks_fts MATCH ?)"));
            args.push(q.into());
        }
        Where { sql: sql.join(" AND "), args }
    }
}

/// `order_by`, plus a plain playlist's own order ("position").
fn ordering(f: &Filter, sort: &str, descending: bool) -> String {
    match (sort, f.list) {
        // The id is a number from the database, not text from the request.
        ("position", Some(id)) => format!(
            "(SELECT position FROM playlist_items WHERE playlist_id = {id} AND track_id = t.id) {}",
            if descending { "DESC" } else { "ASC" }
        ),
        _ => order_by(sort, descending),
    }
}

/// Columns the track list can be sorted by.
pub fn order_by(sort: &str, descending: bool) -> String {
    let dir = if descending { "DESC" } else { "ASC" };
    // Kept in step with the indexes in db.rs (SCHEMA_3).
    let album_order = "t.album_key, t.disc_no, t.track_no, t.title_key";
    match sort {
        "title" => format!("t.title_key {dir}, t.artist_key {dir}"),
        "album" => format!("t.album_key {dir}, t.group_artist {dir}, t.disc_no {dir}, t.track_no {dir}"),
        "genre" => format!("coalesce(t.genre, '') = '' , t.genre COLLATE NOCASE {dir}, t.artist_key, {album_order}"),
        "year" => format!("t.year IS NULL, t.year {dir}, t.artist_key, {album_order}"),
        "time" => format!("t.duration_ms {dir}, t.title_key"),
        "added" => format!("t.added {dir}, t.id {dir}"),
        "format" => format!("t.format {dir}, t.bitrate {dir}, t.title_key"),
        "better" => format!("t.better_id IS NULL {dir}, t.artist_key, {album_order}"),
        "rating" => format!("coalesce(u.rating, 0) {dir}, t.artist_key, {album_order}"),
        "starred" => format!("u.starred IS NULL {dir}, u.starred DESC, t.artist_key, {album_order}"),
        "plays" => format!("coalesce(u.plays, 0) {dir}, u.last_played {dir}, t.artist_key, {album_order}"),
        "played" => format!("u.last_played IS NULL, u.last_played {dir}, t.artist_key, {album_order}"),
        // "artist", the default: artist, then their albums in order.
        _ => format!("t.artist_key {dir}, t.album_key {dir}, t.disc_no {dir}, t.track_no {dir}, t.title_key {dir}"),
    }
}

#[derive(Debug, Serialize)]
pub struct TrackRow {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub duration_ms: Option<i64>,
    pub format: String,
    pub bitrate: Option<i64>,
    pub has_art: bool,
    pub library: i64,
    pub path: String,
    pub added: i64,
    /// Which names come from the file name, not tags: 1 title, 2 artist, 4 album.
    pub guessed: u8,
    /// 1 to 5 stars, if rated.
    pub rating: Option<u8>,
    /// Loved (Subsonic calls it starred).
    pub starred: bool,
    pub plays: i64,
    pub last_played: Option<i64>,
    /// What the damage check found wrong with the file (see `health`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damaged: Option<String>,
    /// A clearly better copy of the song elsewhere in the library (see
    /// `dups`): its id, format, bit rate, bits and sample rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub better: Option<Better>,
}

#[derive(Debug, Serialize)]
pub struct Better {
    pub id: i64,
    pub format: String,
    pub bitrate: Option<i64>,
    pub bit_depth: Option<i64>,
    pub sample_rate: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    /// Songs in the view; -1 (and left out of the JSON) when not counted.
    #[serde(skip_serializing_if = "is_negative")]
    pub total: i64,
    /// Length of all the tracks in the view, not just this page.
    #[serde(skip_serializing_if = "is_negative")]
    pub seconds: i64,
    pub offset: i64,
    pub rows: Vec<TrackRow>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_negative(n: &i64) -> bool {
    *n < 0
}

pub fn tracks(conn: &Connection, f: &Filter, sort: &str, descending: bool, offset: i64, limit: i64) -> Result<Page> {
    page(conn, f, sort, descending, offset, limit, true)
}

/// A page of the track list; `count`: also count the whole view (which
/// takes longer than the page on a big library, so the list asks only once).
pub fn page(conn: &Connection, f: &Filter, sort: &str, descending: bool, offset: i64, limit: i64, count: bool) -> Result<Page> {
    let w = f.clause(&[]);
    let (total, ms): (i64, i64) = if count {
        conn.query_row(
            &format!("SELECT count(*), coalesce(sum(t.duration_ms), 0) FROM tracks t WHERE {}", w.sql),
            params_from_iter(&w.args),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
    } else {
        (-1, -1000)
    };
    let sql = format!("SELECT {ROW} FROM {} WHERE {} ORDER BY {} LIMIT ? OFFSET ?", from(f.user), w.sql, ordering(f, sort, descending));
    let mut args = w.args;
    args.push(limit.clamp(1, 1000).into());
    args.push(offset.max(0).into());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(&args), track_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Page { total, seconds: ms / 1000, offset, rows })
}

/// The columns `track_row` reads, in its order.
const ROW: &str = "t.id, coalesce(t.title, t.guess_title), t.path, coalesce(t.artist, t.guess_artist, ''), coalesce(t.group_album, ''),
    coalesce(t.group_artist, ''), coalesce(t.genre, ''), t.year, t.track_no, t.disc_no, t.duration_ms, coalesce(t.format, ''), t.bitrate,
    t.has_art, t.library_id, t.added,
    (t.title IS NULL) | ((t.artist IS NULL AND t.guess_artist IS NOT NULL) << 1) | ((t.album IS NULL AND t.guess_album IS NOT NULL) << 2),
    u.rating, u.starred IS NOT NULL, coalesce(u.plays, 0), u.last_played,
    (SELECT c.problem FROM track_checks c WHERE c.track_id = t.id AND c.ok = 0 AND c.mtime = t.mtime),
    b.id, coalesce(b.format, ''), b.bitrate, b.bit_depth, b.sample_rate";
/// What `ROW` reads from: a track and what this person has done with it.
/// (The id is a number from the session, not text from the request.)
pub fn from(user: i64) -> String {
    format!("tracks t LEFT JOIN user_tracks u ON u.track_id = t.id AND u.user_id = {user} LEFT JOIN tracks b ON b.id = t.better_id AND b.status = 'ok'")
}

fn track_row(r: &rusqlite::Row) -> rusqlite::Result<TrackRow> {
    let path: String = r.get(2)?;
    Ok(TrackRow {
        id: r.get(0)?,
        title: r.get::<_, Option<String>>(1)?.unwrap_or_else(|| crate::group::file_stem(&path)),
        artist: r.get(3)?,
        album: r.get(4)?,
        album_artist: r.get(5)?,
        genre: r.get(6)?,
        year: r.get(7)?,
        track_no: r.get(8)?,
        disc_no: r.get(9)?,
        duration_ms: r.get(10)?,
        format: r.get(11)?,
        bitrate: r.get(12)?,
        has_art: r.get(13)?,
        library: r.get(14)?,
        added: r.get(15)?,
        guessed: r.get(16)?,
        rating: r.get(17)?,
        starred: r.get(18)?,
        plays: r.get(19)?,
        last_played: r.get(20)?,
        damaged: r.get(21)?,
        better: match r.get::<_, Option<i64>>(22)? {
            Some(id) => Some(Better { id, format: r.get(23)?, bitrate: r.get(24)?, bit_depth: r.get(25)?, sample_rate: r.get(26)? }),
            None => None,
        },
        path,
    })
}

/// Every track id in the view, in its order (what "play" queues up).
pub fn ids(conn: &Connection, f: &Filter, sort: &str, descending: bool) -> Result<Vec<i64>> {
    let w = f.clause(&[]);
    let mut stmt = conn.prepare(&format!("SELECT t.id FROM {} WHERE {} ORDER BY {}", from(f.user), w.sql, ordering(f, sort, descending)))?;
    let ids = stmt.query_map(params_from_iter(&w.args), |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// Tracks by id, in the order asked for; ids of tracks that are gone or not
/// playable are left out.
pub fn by_ids(conn: &Connection, user: i64, ids: &[i64]) -> Result<Vec<TrackRow>> {
    let mut found = std::collections::HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn.prepare(&format!("SELECT {ROW} FROM {} WHERE t.status = 'ok' AND t.id IN ({marks})", from(user)))?;
        for row in stmt.query_map(params_from_iter(chunk), track_row)? {
            let row = row?;
            found.insert(row.id, row);
        }
    }
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub tracks: i64,
    /// From file names, not tags.
    pub guessed: bool,
}

#[derive(Debug, Serialize)]
pub struct Album {
    pub album: String,
    pub artist: String,
    pub year: Option<i64>,
    pub tracks: i64,
    pub seconds: i64,
    /// A track to take the album's picture from.
    pub art: i64,
    /// From file names, not tags.
    pub guessed_artist: bool,
    pub guessed_album: bool,
}

#[derive(Debug, Serialize)]
pub struct Columns {
    pub genres: Vec<Entry>,
    pub artists: Vec<Entry>,
    pub albums: Vec<Album>,
}

/// Every genre in the libraries, each once: spellings that differ only in
/// case ("rock", "Rock") are one, under the spelling most songs have. For
/// choosing a genre while editing, so the same one is used again.
pub fn genres(conn: &Connection) -> Result<Vec<Entry>> {
    let mut stmt = conn.prepare(
        "SELECT trim(genre), count(*) FROM tracks WHERE status = 'ok' AND trim(coalesce(genre, '')) != '' GROUP BY trim(genre)",
    )?;
    let mut by_key: HashMap<String, (String, i64, i64)> = HashMap::new(); // key -> (spelling, its songs, all songs)
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (name, n) = row?;
        let e = by_key.entry(name.to_lowercase()).or_insert_with(|| (name.clone(), 0, 0));
        if n > e.1 {
            e.0 = name;
            e.1 = n;
        }
        e.2 += n;
    }
    let mut out: Vec<Entry> = by_key.into_values().map(|(name, _, tracks)| Entry { name, tracks, guessed: false }).collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

/// The column browser: genres (filtered by search), artists (by genre too)
/// and albums (by genre and artist too).
/// A track whose listed artist comes from its file name alone.
const GUESSED_ARTIST: &str = "(t.artist IS NULL AND t.album_artist IS NULL AND t.guess_artist IS NOT NULL)";

pub fn columns(conn: &Connection, f: &Filter) -> Result<Columns> {
    // `guessed`: every track's value for this entry comes from file names.
    let list = |column: &str, guessed: &str, order: &str, skip: &[&str]| -> Result<Vec<Entry>> {
        let w = f.clause_as("t", skip);
        let mut stmt = conn.prepare(&format!(
            "SELECT coalesce({column}, '') AS name, count(*), min({guessed}) FROM tracks t WHERE {} GROUP BY name COLLATE NOCASE ORDER BY {order}",
            w.sql
        ))?;
        let rows = stmt
            .query_map(params_from_iter(&w.args), |r| Ok(Entry { name: r.get(0)?, tracks: r.get(1)?, guessed: r.get(2)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    };
    Ok(Columns {
        genres: list("t.genre", "0", "name = '', name COLLATE NOCASE", &["genre", "artist", "album"])?,
        artists: list("t.group_artist", GUESSED_ARTIST, "name = '', min(t.artist_key)", &["artist", "album"])?,
        albums: albums(conn, f, &["album"])?,
    })
}

/// Albums matching the filter (all levels but those in `skip`), sorted by
/// artist then album, as for the album grid.
pub fn albums(conn: &Connection, f: &Filter, skip: &[&str]) -> Result<Vec<Album>> {
    let w = f.clause_as("t", skip);
    let mut stmt = conn.prepare(&format!(
        // The names must not be "album" or "artist": GROUP BY would take
        // those as the tag columns and split compilations by artist.
        "SELECT coalesce(t.group_album, '') AS album_name, coalesce(t.group_artist, '') AS artist_name, max(t.year),
                count(*), coalesce(sum(t.duration_ms), 0) / 1000,
                coalesce(min(CASE WHEN t.has_art THEN t.id END), min(t.id)),
                min({GUESSED_ARTIST}), min(t.album IS NULL AND t.guess_album IS NOT NULL)
         FROM tracks t WHERE {}
         GROUP BY album_name COLLATE NOCASE, artist_name COLLATE NOCASE
         ORDER BY album_name = '', min(t.artist_key), min(t.album_key)",
        w.sql
    ))?;
    let rows = stmt
        .query_map(params_from_iter(&w.args), |r| {
            Ok(Album {
                album: r.get(0)?,
                artist: r.get(1)?,
                year: r.get(2)?,
                tracks: r.get(3)?,
                seconds: r.get(4)?,
                art: r.get(5)?,
                guessed_artist: r.get(6)?,
                guessed_album: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_words() {
        assert_eq!(fts_query("daft  pu").as_deref(), Some("\"daft\"* \"pu\"*"));
        assert_eq!(fts_query("AC/DC").as_deref(), Some("\"AC\"* \"DC\"*"));
        // Search syntax is never passed through: OR is just a word.
        assert_eq!(fts_query("\" OR *").as_deref(), Some("\"OR\"*"));
        assert_eq!(fts_query(" \"* "), None);
        assert_eq!(fts_query("Beyoncé").as_deref(), Some("\"Beyoncé\"*"));
    }

    #[test]
    fn every_sort_is_valid_sql() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        let f = Filter { q: Some("x".into()), genre: Some(String::new()), guessed: true, ..Filter::default() };
        for sort in ["artist", "title", "album", "genre", "year", "time", "added", "format", "nonsense"] {
            tracks(&conn, &f, sort, true, 0, 10).unwrap();
        }
        columns(&conn, &f).unwrap();
        // Uncounted pages leave the totals out.
        let json = serde_json::to_value(page(&conn, &f, "artist", false, 0, 10, false).unwrap()).unwrap();
        assert!(json.get("total").is_none() && json.get("seconds").is_none() && json["rows"].is_array(), "{json}");
        let json = serde_json::to_value(tracks(&conn, &f, "artist", false, 0, 10).unwrap()).unwrap();
        assert_eq!(json["total"], 0);
    }
}
