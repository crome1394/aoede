//! Export and import of what you made in Aoede: ratings, loved songs, play
//! counts, places in mixes, and playlists, as one JSON file.
//!
//! Songs are named by library and path, with their tags as well, so an
//! import finds them again after the database is rebuilt, and mostly even
//! after the files were moved: by path first, then by artist, title and
//! album, then by artist and title at nearly the same length. An import
//! only adds: it never lowers a play count or removes a rating or playlist.

use std::collections::HashMap;

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db;
use crate::playlists::{self, Kind};

pub const FORMAT: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct Export {
    pub aoede_export: u32,
    pub made: i64,
    #[serde(default)]
    pub version: String,
    /// Library ids as smart playlist rules name them.
    #[serde(default)]
    pub libraries: Vec<LibraryName>,
    #[serde(default)]
    pub songs: Vec<SongData>,
    #[serde(default)]
    pub playlists: Vec<PlaylistData>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LibraryName {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SongRef {
    pub library: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SongData {
    #[serde(flatten)]
    pub song: SongRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<i64>,
    /// When it was loved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loved: Option<i64>,
    #[serde(default)]
    pub plays: i64,
    #[serde(default)]
    pub skips: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_ms: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaylistData {
    /// Its id when exported: how folders and smart rules refer to it.
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub songs: Vec<SongRef>,
}

fn song_ref(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<SongRef> {
    Ok(SongRef {
        library: r.get(at)?,
        path: r.get(at + 1)?,
        artist: r.get(at + 2)?,
        title: r.get(at + 3)?,
        album: r.get(at + 4)?,
        duration_ms: r.get(at + 5)?,
    })
}

const REF_COLUMNS: &str = "l.name, t.path, t.artist, t.title, t.album, t.duration_ms";

/// Someone's ratings, plays and playlists.
pub fn export(conn: &Connection, user: i64) -> Result<Export> {
    let mut stmt = conn.prepare("SELECT id, name FROM libraries ORDER BY id")?;
    let libraries = stmt.query_map([], |r| Ok(LibraryName { id: r.get(0)?, name: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {REF_COLUMNS}, u.rating, u.starred, u.plays, u.skips, u.last_played, u.resume_ms
         FROM user_tracks u JOIN tracks t ON t.id = u.track_id JOIN libraries l ON l.id = t.library_id
         WHERE u.user_id = ?1 AND (u.rating IS NOT NULL OR u.starred IS NOT NULL OR u.plays > 0 OR u.skips > 0 OR u.resume_ms IS NOT NULL)
         ORDER BY l.name, t.path"
    ))?;
    let songs = stmt
        .query_map([user], |r| {
            Ok(SongData {
                song: song_ref(r, 0)?,
                rating: r.get(6)?,
                loved: r.get(7)?,
                plays: r.get(8)?,
                skips: r.get(9)?,
                last_played: r.get(10)?,
                resume_ms: r.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut lists = Vec::new();
    for p in playlists::list(conn, user)? {
        let songs = if p.kind == Kind::List {
            let mut stmt = conn.prepare(&format!(
                "SELECT {REF_COLUMNS} FROM playlist_items i JOIN tracks t ON t.id = i.track_id JOIN libraries l ON l.id = t.library_id
                 WHERE i.playlist_id = ?1 ORDER BY i.position"
            ))?;
            stmt.query_map([p.id], |r| song_ref(r, 0))?.collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        };
        lists.push(PlaylistData {
            id: p.id,
            name: p.name,
            kind: p.kind,
            parent: p.parent,
            rules: p.rules.map(serde_json::to_value).transpose()?,
            songs,
        });
    }
    Ok(Export { aoede_export: FORMAT, made: db::now(), version: env!("CARGO_PKG_VERSION").into(), libraries, songs, playlists: lists })
}

/// What an import did.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct Imported {
    pub songs_matched: usize,
    pub songs_changed: usize,
    /// Songs not found in the library (a few, by name).
    pub songs_missing: usize,
    pub playlists_made: usize,
    /// Already there by that name, so left alone.
    pub playlists_kept: Vec<String>,
    pub playlist_songs_missing: usize,
    pub missing: Vec<String>,
}

fn key(s: Option<&str>) -> String {
    s.unwrap_or_default().trim().to_lowercase()
}

/// Finds songs of this library from an export's names for them.
struct Matcher {
    path: HashMap<(String, String), i64>,
    tags: HashMap<(String, String, String), Vec<i64>>,
    name: HashMap<(String, String), Vec<(i64, i64)>>,
}

impl Matcher {
    fn new(conn: &Connection) -> Result<Self> {
        let mut m = Matcher { path: HashMap::new(), tags: HashMap::new(), name: HashMap::new() };
        let mut stmt = conn.prepare(&format!(
            "SELECT t.id, {REF_COLUMNS} FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.status != 'missing'"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, song_ref(r, 1)?)))?;
        for row in rows {
            let (id, s) = row?;
            m.path.insert((s.library.clone(), s.path.clone()), id);
            if s.title.is_some() && s.artist.is_some() {
                let (artist, title) = (key(s.artist.as_deref()), key(s.title.as_deref()));
                m.tags.entry((artist.clone(), title.clone(), key(s.album.as_deref()))).or_default().push(id);
                m.name.entry((artist, title)).or_default().push((id, s.duration_ms.unwrap_or(0)));
            }
        }
        Ok(m)
    }

    fn find(&self, s: &SongRef) -> Option<i64> {
        if let Some(id) = self.path.get(&(s.library.clone(), s.path.clone())) {
            return Some(*id);
        }
        // Moved: the only song with these tags.
        s.title.as_ref()?;
        let (artist, title) = (key(s.artist.as_deref()), key(s.title.as_deref()));
        if let Some([id]) = self.tags.get(&(artist.clone(), title.clone(), key(s.album.as_deref()))).map(Vec::as_slice) {
            return Some(*id);
        }
        let length = s.duration_ms?;
        let near: Vec<i64> = self.name.get(&(artist, title))?.iter().filter(|(_, d)| (d - length).abs() <= 3000).map(|(id, _)| *id).collect();
        match near.as_slice() {
            [id] => Some(*id),
            _ => None,
        }
    }
}

/// Rewrites the library and playlist ids smart rules name.
fn map_rules(v: &mut Value, libraries: &HashMap<i64, i64>, lists: &HashMap<i64, i64>) -> Result<()> {
    match v {
        Value::Array(items) => {
            for item in items {
                map_rules(item, libraries, lists)?;
            }
        }
        Value::Object(o) => {
            let field = o.get("field").and_then(Value::as_str).map(str::to_string);
            if let (Some(field @ ("library" | "playlist")), Some(old)) = (field.as_deref(), o.get("value").and_then(Value::as_i64)) {
                let map = if field == "library" { libraries } else { lists };
                let Some(new) = map.get(&old) else { bail!("it names a {field} that is not here") };
                o.insert("value".into(), Value::from(*new));
            }
            for (k, item) in o.iter_mut() {
                if k != "value" {
                    map_rules(item, libraries, lists)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Adds an export to someone's ratings, plays and playlists.
pub fn import(conn: &Connection, user: i64, ex: &Export) -> Result<Imported> {
    if ex.aoede_export != FORMAT {
        bail!("this is an Aoede export of a format this version does not know ({})", ex.aoede_export);
    }
    let matcher = Matcher::new(conn)?;
    let mut done = Imported::default();
    let missing = |done: &mut Imported, s: &SongRef| {
        if done.missing.len() < 50 {
            done.missing.push(format!("{} › {}", s.library, s.path));
        }
    };
    db::atomic(conn, || {
        for s in &ex.songs {
            let Some(id) = matcher.find(&s.song) else {
                done.songs_missing += 1;
                missing(&mut done, &s.song);
                continue;
            };
            done.songs_matched += 1;
            let changed = conn.execute(
                "INSERT INTO user_tracks (track_id, rating, starred, plays, skips, last_played, resume_ms, resume_at, user_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, CASE WHEN ?7 IS NULL THEN NULL ELSE ?8 END, ?9)
                 ON CONFLICT (user_id, track_id) DO UPDATE SET
                   rating = coalesce(rating, excluded.rating),
                   starred = coalesce(starred, excluded.starred),
                   plays = max(plays, excluded.plays),
                   skips = max(skips, excluded.skips),
                   last_played = max(coalesce(last_played, 0), coalesce(excluded.last_played, 0)),
                   resume_ms = coalesce(resume_ms, excluded.resume_ms),
                   resume_at = coalesce(resume_at, excluded.resume_at)
                 WHERE rating IS NULL AND excluded.rating IS NOT NULL
                    OR starred IS NULL AND excluded.starred IS NOT NULL
                    OR plays < excluded.plays OR skips < excluded.skips
                    OR coalesce(last_played, 0) < coalesce(excluded.last_played, 0)
                    OR resume_ms IS NULL AND excluded.resume_ms IS NOT NULL",
                params![id, s.rating, s.loved, s.plays, s.skips, s.last_played, s.resume_ms, db::now(), user],
            )?;
            if changed > 0 {
                done.songs_changed += 1;
            }
        }
        // `last_played` 0 means never.
        conn.execute("UPDATE user_tracks SET last_played = NULL WHERE last_played = 0 AND user_id = ?1", [user])?;

        let mut libraries = HashMap::new();
        for l in &ex.libraries {
            if let Some(id) = conn.query_row("SELECT id FROM libraries WHERE name = ?1", [&l.name], |r| r.get::<_, i64>(0)).optional()? {
                libraries.insert(l.id, id);
            }
        }
        let existing: HashMap<(String, Option<i64>), i64> = playlists::list(conn, user)?.into_iter().map(|p| ((p.name, p.parent), p.id)).collect();
        let mut lists: HashMap<i64, i64> = HashMap::new();
        // Folders before what is in them, and smart playlists once what their
        // rules name exists; a few rounds settle any order.
        let mut left: Vec<&PlaylistData> = ex.playlists.iter().collect();
        for _ in 0..=ex.playlists.len() {
            let before = left.len();
            let mut later = Vec::new();
            for p in left {
                let parent = match p.parent {
                    None => None,
                    Some(old) => match lists.get(&old) {
                        Some(new) => Some(*new),
                        None => {
                            later.push(p);
                            continue;
                        }
                    },
                };
                if let Some(id) = existing.get(&(p.name.clone(), parent)) {
                    lists.insert(p.id, *id);
                    done.playlists_kept.push(p.name.clone());
                    continue;
                }
                let rules = match (&p.rules, p.kind) {
                    (Some(r), Kind::Smart) => {
                        let mut r = r.clone();
                        if map_rules(&mut r, &libraries, &lists).is_err() {
                            later.push(p);
                            continue;
                        }
                        Some(serde_json::from_value::<playlists::Rules>(r)?)
                    }
                    _ => None,
                };
                let id = playlists::create(conn, user, &p.name, p.kind, parent, rules.as_ref())?;
                lists.insert(p.id, id);
                done.playlists_made += 1;
                if p.kind == Kind::List {
                    let mut ids = Vec::new();
                    for s in &p.songs {
                        match matcher.find(s) {
                            Some(t) => ids.push(t),
                            None => {
                                done.playlist_songs_missing += 1;
                                missing(&mut done, s);
                            }
                        }
                    }
                    ids.dedup();
                    playlists::add(conn, id, &ids, None)?;
                }
            }
            left = later;
            if left.is_empty() || left.len() == before {
                break;
            }
        }
        for p in left {
            done.playlists_kept.push(format!("{} (names a library or playlist that is not here)", p.name));
        }
        anyhow::Ok(())
    })?;
    Ok(done)
}
