//! Playlists (step 5 of the plan): ordered lists, folders of playlists, and
//! smart playlists whose songs are picked by rules.
//!
//! Every kind comes down to the same thing for the views: a self-contained
//! SQL subquery of track ids (`members`), which `browse::Filter` uses like
//! any other filter. So a playlist can be browsed, searched and sorted like
//! the library. A folder holds the songs of everything in it. Smart
//! playlists are always live: their rules run each time they are shown.
//!
//! A song appears once in a playlist. Playlist rows point at track ids,
//! which survive renames, moves and rescans (see `scan`).

use std::collections::HashMap;
use std::fmt::Write as _;

use anyhow::{Result, bail, ensure};
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    List,
    Smart,
    Folder,
}

impl Kind {
    fn text(self) -> &'static str {
        match self {
            Kind::List => "list",
            Kind::Smart => "smart",
            Kind::Folder => "folder",
        }
    }

    fn parse(s: &str) -> Kind {
        match s {
            "smart" => Kind::Smart,
            "folder" => Kind::Folder,
            _ => Kind::List,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    /// The folder it is in.
    pub parent: Option<i64>,
    pub rules: Option<Rules>,
    pub count: i64,
    pub seconds: i64,
    /// The built-in smart playlist it began as (see `STARTERS`), which
    /// "Back to the default" goes back to.
    pub starter: Option<String>,
    /// Left out of the sidebar (still there everywhere else).
    pub hidden: bool,
}

// ---- Rules --------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Match {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Rules {
    #[serde(default, rename = "match")]
    pub matching: Match,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub limit: Option<Limit>,
    /// Changes the pick of a random limit ("Pick again").
    #[serde(default)]
    pub seed: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Rule {
    Group {
        #[serde(default, rename = "match")]
        matching: Match,
        rules: Vec<Rule>,
    },
    Is {
        field: String,
        op: String,
        #[serde(default)]
        value: Value,
        #[serde(default)]
        value2: Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Limit {
    pub count: f64,
    /// songs, minutes, hours, MB or GB
    pub unit: String,
    /// See `LIMIT_ORDERS`.
    pub by: String,
}

enum FieldKind {
    Text,
    Number,
    Date,
    Bool,
    Library,
    Playlist,
}

/// Every field a rule can test: its name, kind and SQL. The SQL reads
/// `tracks t` and `user_tracks u`; nothing from the request ever becomes
/// SQL text, only parameters.
fn field(name: &str) -> Option<(FieldKind, &'static str)> {
    use FieldKind::{Bool, Date, Library, Number, Playlist, Text};
    Some(match name {
        "title" => (Text, "coalesce(t.title, t.guess_title, '')"),
        "artist" => (Text, "coalesce(t.artist, t.guess_artist, '')"),
        "album_artist" => (Text, "coalesce(t.group_artist, '')"),
        "album" => (Text, "coalesce(t.group_album, '')"),
        "genre" => (Text, "coalesce(t.genre, '')"),
        "composer" => (Text, "coalesce(t.composer, '')"),
        "comment" => (Text, "coalesce(t.comment, '')"),
        "path" => (Text, "t.path"),
        "format" => (Text, "coalesce(t.format, '')"),
        "year" => (Number, "t.year"),
        "track_no" => (Number, "t.track_no"),
        "bitrate" => (Number, "t.bitrate"),
        "seconds" => (Number, "(t.duration_ms / 1000.0)"),
        "minutes" => (Number, "(t.duration_ms / 60000.0)"),
        "size_mb" => (Number, "(t.size / 1e6)"),
        "plays" => (Number, "coalesce(u.plays, 0)"),
        "skips" => (Number, "coalesce(u.skips, 0)"),
        "rating" => (Number, "coalesce(u.rating, 0)"),
        "added" => (Date, "t.added"),
        "last_played" => (Date, "u.last_played"),
        "loved_on" => (Date, "u.starred"),
        "loved" => (Bool, "(u.starred IS NOT NULL)"),
        "unfinished" => (Bool, "(u.resume_ms IS NOT NULL)"),
        "chapters" => (Number, "(SELECT count(*) FROM chapters c WHERE c.track_id = t.id)"),
        "compilation" => (Bool, "(t.compilation != 0)"),
        "library" => (Library, "t.library_id"),
        "library_kind" => (Text, "(SELECT l.kind FROM libraries l WHERE l.id = t.library_id)"),
        "playlist" => (Playlist, "t.id"),
        _ => return None,
    })
}

/// How a limit picks its songs.
const LIMIT_ORDERS: &[(&str, &str)] = &[
    ("random", ""),
    ("most_played", "coalesce(u.plays, 0) DESC, u.last_played DESC"),
    ("least_played", "coalesce(u.plays, 0) ASC, u.last_played ASC"),
    ("highest_rated", "coalesce(u.rating, 0) DESC, coalesce(u.plays, 0) DESC"),
    ("lowest_rated", "coalesce(u.rating, 0) ASC"),
    ("most_recently_added", "t.added DESC"),
    ("least_recently_added", "t.added ASC"),
    ("most_recently_played", "u.last_played IS NULL, u.last_played DESC"),
    ("least_recently_played", "u.last_played IS NOT NULL, u.last_played ASC"),
    ("title", "t.title_key"),
    ("artist", "t.artist_key, t.album_key, t.disc_no, t.track_no"),
    ("album", "t.album_key, t.disc_no, t.track_no"),
];

const MAX_DEPTH: usize = 8;
const MAX_RULES: usize = 200;

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn number_of(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| anyhow::anyhow!("not a number")),
        Value::String(s) => s.trim().parse().map_err(|_| anyhow::anyhow!("“{s}” is not a number")),
        _ => bail!("a number is needed"),
    }
}

/// `%` and `_` match themselves in a LIKE pattern.
fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

struct Builder<'a> {
    conn: &'a Connection,
    /// Whose playlist: its rules read their ratings and plays, and it may
    /// name only their playlists.
    owner: i64,
    args: Vec<Sql>,
    count: usize,
    /// Playlists being expanded, to stop a playlist that includes itself.
    visiting: Vec<i64>,
}

impl Builder<'_> {
    fn group(&mut self, matching: Match, rules: &[Rule], depth: usize) -> Result<String> {
        ensure!(depth < MAX_DEPTH, "rules are nested too deeply");
        if rules.is_empty() {
            return Ok("1".into());
        }
        let parts = rules.iter().map(|r| self.rule(r, depth)).collect::<Result<Vec<_>>>()?;
        let joiner = if matching == Match::All { " AND " } else { " OR " };
        Ok(format!("({})", parts.join(joiner)))
    }

    fn rule(&mut self, rule: &Rule, depth: usize) -> Result<String> {
        self.count += 1;
        ensure!(self.count <= MAX_RULES, "too many rules");
        let (name, op, value, value2) = match rule {
            Rule::Group { matching, rules } => return self.group(*matching, rules, depth + 1),
            Rule::Is { field, op, value, value2 } => (field.as_str(), op.as_str(), value, value2),
        };
        let Some((kind, col)) = field(name) else { bail!("unknown field “{name}”") };
        let mut arg = |v: Sql| self.args.push(v);
        Ok(match kind {
            FieldKind::Text => {
                let v = text_of(value);
                let (sql, pattern) = match op {
                    "is" => (format!("{col} = ? COLLATE NOCASE"), v),
                    "is_not" => (format!("{col} != ? COLLATE NOCASE"), v),
                    "contains" => (format!("{col} LIKE ? ESCAPE '\\'"), format!("%{}%", like_escape(&v))),
                    "not_contains" => (format!("{col} NOT LIKE ? ESCAPE '\\'"), format!("%{}%", like_escape(&v))),
                    "starts" => (format!("{col} LIKE ? ESCAPE '\\'"), format!("{}%", like_escape(&v))),
                    "ends" => (format!("{col} LIKE ? ESCAPE '\\'"), format!("%{}", like_escape(&v))),
                    _ => bail!("“{op}” does not work on {name}"),
                };
                arg(pattern.into());
                sql
            }
            FieldKind::Number => {
                let a = number_of(value)?;
                if op == "between" {
                    let b = number_of(value2)?;
                    arg(a.min(b).into());
                    arg(a.max(b).into());
                    return Ok(format!("{col} BETWEEN ? AND ?"));
                }
                let sql = match op {
                    "is" => format!("{col} = ?"),
                    "is_not" => format!("({col} IS NULL OR {col} != ?)"),
                    "gt" => format!("{col} > ?"),
                    "lt" => format!("{col} < ?"),
                    _ => bail!("“{op}” does not work on {name}"),
                };
                arg(a.into());
                sql
            }
            FieldKind::Date => match op {
                "in_last" | "not_in_last" => {
                    let n = number_of(value)?;
                    let unit = match text_of(value2).as_str() {
                        "hours" => 3600.0,
                        "weeks" => 7.0 * 86400.0,
                        "months" => 30.0 * 86400.0,
                        _ => 86400.0,
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    arg((db::now() - (n * unit) as i64).into());
                    if op == "in_last" { format!("{col} >= ?") } else { format!("({col} IS NULL OR {col} < ?)") }
                }
                "before" => {
                    arg(text_of(value).into());
                    format!("{col} < unixepoch(?)")
                }
                "after" => {
                    arg(text_of(value).into());
                    format!("{col} >= unixepoch(?, '+1 day')")
                }
                "never" => format!("{col} IS NULL"),
                "ever" => format!("{col} IS NOT NULL"),
                _ => bail!("“{op}” does not work on {name}"),
            },
            FieldKind::Bool => {
                let on = match value {
                    Value::Bool(b) => *b,
                    v => matches!(text_of(v).as_str(), "true" | "yes" | "1"),
                };
                if (op == "is") == on { col.to_string() } else { format!("NOT {col}") }
            }
            FieldKind::Library => {
                arg(number_of(value)?.into());
                match op {
                    "is" => format!("{col} = ?"),
                    "is_not" => format!("{col} != ?"),
                    _ => bail!("“{op}” does not work on {name}"),
                }
            }
            FieldKind::Playlist => {
                #[allow(clippy::cast_possible_truncation)]
                let id = number_of(value)? as i64;
                let inner = self.members(id)?;
                match op {
                    "is" => format!("t.id IN ({inner})"),
                    "is_not" => format!("t.id NOT IN ({inner})"),
                    _ => bail!("“{op}” does not work on {name}"),
                }
            }
        })
    }

    /// The track ids of playlist `id`, as a subquery.
    fn members(&mut self, id: i64) -> Result<String> {
        ensure!(!self.visiting.contains(&id), "a playlist cannot include itself");
        ensure!(self.visiting.len() < MAX_DEPTH, "playlists are nested too deeply");
        let Some((kind, rules)) = self
            .conn
            .query_row("SELECT kind, rules FROM playlists WHERE id = ?1 AND owner = ?2", [id, self.owner], |r| {
                Ok((Kind::parse(&r.get::<_, String>(0)?), r.get::<_, Option<String>>(1)?))
            })
            .optional()?
        else {
            bail!("no such playlist");
        };
        self.visiting.push(id);
        let sql = match kind {
            Kind::List => {
                self.args.push(id.into());
                "SELECT track_id FROM playlist_items WHERE playlist_id = ?".to_string()
            }
            Kind::Folder => {
                let children: Vec<i64> = self
                    .conn
                    .prepare("SELECT id FROM playlists WHERE parent = ?1")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                if children.is_empty() {
                    "SELECT NULL WHERE 0".to_string()
                } else {
                    children.iter().map(|c| self.members(*c)).collect::<Result<Vec<_>>>()?.join(" UNION ")
                }
            }
            Kind::Smart => {
                let rules: Rules = rules.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
                self.smart(&rules)?
            }
        };
        self.visiting.pop();
        Ok(sql)
    }

    fn smart(&mut self, rules: &Rules) -> Result<String> {
        let cond = self.group(rules.matching, &rules.rules, 0)?;
        let from = crate::browse::from(self.owner);
        let Some(limit) = &rules.limit else {
            return Ok(format!("SELECT t.id FROM {from} WHERE t.status = 'ok' AND {cond}"));
        };
        let order = LIMIT_ORDERS.iter().find(|(k, _)| *k == limit.by).map(|(_, o)| *o);
        let Some(order) = order else { bail!("unknown order “{}”", limit.by) };
        // A random pick that holds still: the same songs until "Pick again".
        let order = if order.is_empty() {
            format!("((t.id * 2654435761 + {}) % 4294967291)", rules.seed.rem_euclid(4_294_967_291))
        } else {
            format!("{order}, t.id")
        };
        let count = limit.count.max(0.0);
        let measure = match limit.unit.as_str() {
            "songs" => None,
            "minutes" => Some(("t.duration_ms", count * 60_000.0)),
            "hours" => Some(("t.duration_ms", count * 3_600_000.0)),
            "MB" => Some(("t.size", count * 1e6)),
            "GB" => Some(("t.size", count * 1e9)),
            other => bail!("unknown limit unit “{other}”"),
        };
        Ok(match measure {
            None => {
                #[allow(clippy::cast_possible_truncation)]
                self.args.push((count.round() as i64).into());
                format!("SELECT t.id FROM {from} WHERE t.status = 'ok' AND {cond} ORDER BY {order} LIMIT ?")
            }
            Some((column, most)) => {
                self.args.push(most.into());
                format!(
                    "SELECT id FROM (SELECT t.id, sum(coalesce({column}, 0)) OVER (ORDER BY {order} ROWS UNBOUNDED PRECEDING) AS run \
                     FROM {from} WHERE t.status = 'ok' AND {cond}) WHERE run <= ?"
                )
            }
        })
    }
}

/// The track ids of a playlist (of any kind) as a subquery and its
/// parameters, for `browse::Filter`.
pub fn members(conn: &Connection, id: i64) -> Result<(String, Vec<Sql>)> {
    let Some(owner) = owner_of(conn, id)? else { bail!("no such playlist") };
    let mut b = Builder { conn, owner, args: Vec::new(), count: 0, visiting: Vec::new() };
    let sql = b.members(id)?;
    Ok((sql, b.args))
}

/// Checks rules without saving them, so the editor can say what is wrong.
pub fn check_rules(conn: &Connection, owner: i64, rules: &Rules) -> Result<i64> {
    let mut b = Builder { conn, owner, args: Vec::new(), count: 0, visiting: Vec::new() };
    let sql = b.smart(rules)?;
    Ok(conn.query_row(&format!("SELECT count(*) FROM ({sql})"), rusqlite::params_from_iter(&b.args), |r| r.get(0))?)
}

// ---- Playlists ------------------------------------------------------------------

/// id, name, kind, parent, rules
type Row = (i64, String, Kind, Option<i64>, Option<String>);

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok((r.get(0)?, r.get(1)?, Kind::parse(&r.get::<_, String>(2)?), r.get(3)?, r.get(4)?))
}

/// Every playlist, folders first, then smart, then plain, each by name;
/// with how many playable songs each holds.
/// Someone's playlists.
pub fn list(conn: &Connection, owner: i64) -> Result<Vec<Playlist>> {
    let rows: Vec<(Row, Option<String>, bool)> = conn
        .prepare(
            "SELECT id, name, kind, parent, rules, starter, hidden FROM playlists WHERE owner = ?1
             ORDER BY CASE kind WHEN 'folder' THEN 0 WHEN 'smart' THEN 1 ELSE 2 END, name COLLATE NOCASE, id",
        )?
        .query_map([owner], |r| Ok((row(r)?, r.get(5)?, r.get(6)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for ((id, name, kind, parent, rules), starter, hidden) in rows {
        let (count, seconds) = match members(conn, id) {
            Ok((sql, args)) => conn.query_row(
                &format!("SELECT count(*), coalesce(sum(t.duration_ms), 0) / 1000 FROM tracks t WHERE t.status = 'ok' AND t.id IN ({sql})"),
                rusqlite::params_from_iter(&args),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
            // Broken rules (a playlist they named was deleted): shown empty.
            Err(_) => (0, 0),
        };
        let rules = rules.as_deref().and_then(|r| serde_json::from_str(r).ok());
        out.push(Playlist { id, name, kind, parent, rules, count, seconds, starter, hidden });
    }
    Ok(out)
}

/// Whose playlist this is.
pub fn owner_of(conn: &Connection, id: i64) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT owner FROM playlists WHERE id = ?1", [id], |r| r.get(0)).optional()?)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<(String, Kind, Option<i64>)>> {
    Ok(conn
        .query_row("SELECT name, kind, parent FROM playlists WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, Kind::parse(&r.get::<_, String>(1)?), r.get(2)?))
        })
        .optional()?)
}

fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(!name.is_empty(), "a playlist needs a name");
    ensure!(name.chars().count() <= 200, "that name is too long");
    Ok(name.to_string())
}

fn check_parent(conn: &Connection, owner: i64, parent: Option<i64>, moving: Option<i64>) -> Result<()> {
    let mut at = parent;
    let mut steps = 0;
    while let Some(p) = at {
        ensure!(Some(p) != moving, "a folder cannot go inside itself");
        ensure!(owner_of(conn, p)? == Some(owner), "no such folder");
        let Some((_, kind, up)) = get(conn, p)? else { bail!("no such folder") };
        ensure!(kind == Kind::Folder, "playlists go in folders only");
        at = up;
        steps += 1;
        ensure!(steps < MAX_DEPTH, "folders are nested too deeply");
    }
    Ok(())
}

pub fn create(conn: &Connection, owner: i64, name: &str, kind: Kind, parent: Option<i64>, rules: Option<&Rules>) -> Result<i64> {
    let name = check_name(name)?;
    check_parent(conn, owner, parent, None)?;
    let rules = match (kind, rules) {
        (Kind::Smart, Some(r)) => {
            check_rules(conn, owner, r)?;
            Some(serde_json::to_string(r)?)
        }
        (Kind::Smart, None) => Some(serde_json::to_string(&Rules::default())?),
        _ => None,
    };
    let now = db::now();
    conn.execute(
        "INSERT INTO playlists (name, kind, parent, rules, created, changed, owner) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
        params![name, kind.text(), parent, rules, now, owner],
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Debug, Deserialize, Default)]
#[allow(clippy::option_option)]
pub struct Change {
    pub name: Option<String>,
    /// `Some(None)`: out of any folder.
    #[serde(default, deserialize_with = "present")]
    pub parent: Option<Option<i64>>,
    pub rules: Option<Rules>,
    /// Shown in the sidebar or not.
    pub hidden: Option<bool>,
}

/// Tells a field sent as `null` (`Some(None)`) from one not sent (`None`).
#[allow(clippy::option_option)]
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Option::<i64>::deserialize(d).map(Some)
}

/// Renames, moves into or out of a folder, or changes rules.
pub fn change(conn: &Connection, id: i64, c: &Change) -> Result<()> {
    let Some((_, kind, _)) = get(conn, id)? else { bail!("no such playlist") };
    db::atomic(conn, || -> Result<()> {
        if let Some(name) = &c.name {
            conn.execute("UPDATE playlists SET name = ?2 WHERE id = ?1", params![id, check_name(name)?])?;
        }
        if let Some(parent) = c.parent {
            let owner = owner_of(conn, id)?.unwrap_or_default();
            check_parent(conn, owner, parent, Some(id))?;
            conn.execute("UPDATE playlists SET parent = ?2 WHERE id = ?1", params![id, parent])?;
        }
        if let Some(hidden) = c.hidden {
            conn.execute("UPDATE playlists SET hidden = ?2 WHERE id = ?1", params![id, hidden])?;
        }
        if let Some(rules) = &c.rules {
            ensure!(kind == Kind::Smart, "only smart playlists have rules");
            conn.execute("UPDATE playlists SET rules = ?2 WHERE id = ?1", params![id, serde_json::to_string(rules)?])?;
            // Checked in place, so a rule naming this very playlist is caught.
            members(conn, id)?;
        }
        conn.execute("UPDATE playlists SET changed = ?2 WHERE id = ?1", params![id, db::now()])?;
        Ok(())
    })
}

/// Deletes a playlist. What was in a folder moves up to the folder's own
/// place, so deleting a folder never loses a playlist.
pub fn delete(conn: &Connection, id: i64) -> Result<bool> {
    let Some((_, _, parent)) = get(conn, id)? else { return Ok(false) };
    db::atomic(conn, || -> Result<bool> {
        conn.execute("UPDATE playlists SET parent = ?2 WHERE parent = ?1", params![id, parent])?;
        Ok(conn.execute("DELETE FROM playlists WHERE id = ?1", [id])? == 1)
    })
}

fn plain(conn: &Connection, id: i64) -> Result<()> {
    match get(conn, id)? {
        Some((_, Kind::List, _)) => Ok(()),
        Some(_) => bail!("songs can only be added to and removed from plain playlists"),
        None => bail!("no such playlist"),
    }
}

fn order(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    Ok(conn
        .prepare("SELECT track_id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn write_order(conn: &Connection, id: i64, tracks: &[i64]) -> Result<()> {
    let mut stmt = conn.prepare("UPDATE playlist_items SET position = ?3 WHERE playlist_id = ?1 AND track_id = ?2")?;
    for (i, t) in tracks.iter().enumerate() {
        stmt.execute(params![id, t, i64::try_from(i)?])?;
    }
    conn.execute("UPDATE playlists SET changed = ?2 WHERE id = ?1", params![id, db::now()])?;
    Ok(())
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Added {
    pub added: usize,
    /// Songs that were in the playlist already, so were left where they were.
    pub already: usize,
}

/// Adds songs at the end, or before position `at`.
pub fn add(conn: &Connection, id: i64, tracks: &[i64], at: Option<usize>) -> Result<Added> {
    plain(conn, id)?;
    db::atomic(conn, || -> Result<Added> {
        let mut current = order(conn, id)?;
        let mut new = Vec::new();
        let mut already = 0;
        let now = db::now();
        for &t in tracks {
            if current.contains(&t) || new.contains(&t) {
                already += 1;
                continue;
            }
            let ok: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM tracks WHERE id = ?1)", [t], |r| r.get(0))?;
            if ok {
                conn.execute(
                    "INSERT INTO playlist_items (playlist_id, track_id, position, added) VALUES (?1, ?2, -1, ?3)",
                    params![id, t, now],
                )?;
                new.push(t);
            }
        }
        let at = at.unwrap_or(current.len()).min(current.len());
        let added = new.len();
        current.splice(at..at, new);
        write_order(conn, id, &current)?;
        Ok(Added { added, already })
    })
}

pub fn remove(conn: &Connection, id: i64, tracks: &[i64]) -> Result<usize> {
    plain(conn, id)?;
    db::atomic(conn, || -> Result<usize> {
        let mut n = 0;
        for t in tracks {
            n += conn.execute("DELETE FROM playlist_items WHERE playlist_id = ?1 AND track_id = ?2", params![id, t])?;
        }
        let rest = order(conn, id)?;
        write_order(conn, id, &rest)?;
        Ok(n)
    })
}

/// Moves songs (kept in their order) so they stand before the song now at
/// position `to`; `to` past the end puts them last.
pub fn reorder(conn: &Connection, id: i64, tracks: &[i64], to: usize) -> Result<()> {
    plain(conn, id)?;
    db::atomic(conn, || -> Result<()> {
        let current = order(conn, id)?;
        let moving: Vec<i64> = current.iter().copied().filter(|t| tracks.contains(t)).collect();
        // Where `to` lands once the moving songs are taken out.
        let before = current.iter().take(to).filter(|t| tracks.contains(t)).count();
        let mut rest: Vec<i64> = current.into_iter().filter(|t| !tracks.contains(t)).collect();
        let at = (to - before).min(rest.len());
        rest.splice(at..at, moving);
        write_order(conn, id, &rest)
    })
}

// ---- .m3u -------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Imported {
    pub id: i64,
    pub added: usize,
    /// Entries no song was found for.
    pub missing: Vec<String>,
}

/// Reads an `.m3u` or `.m3u8` playlist into a new playlist. Entries are
/// matched to songs by their path, from the most of it that matches down
/// to the file name alone (when only one song has it), so a playlist made
/// on another machine, or before the music moved, still finds its songs.
pub fn import_m3u(conn: &Connection, owner: i64, name: &str, text: &str, parent: Option<i64>) -> Result<Imported> {
    let mut by_tail: HashMap<String, Vec<i64>> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT t.id, l.path || '/' || t.path FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.status = 'ok'")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, path) = row?;
            let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
            // Tails of one to four path parts: "song.mp3", "album/song.mp3", ...
            for n in 1..=parts.len().min(4) {
                by_tail.entry(parts[parts.len() - n..].join("/").to_lowercase()).or_default().push(id);
            }
        }
    }
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for line in text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let clean = line.strip_prefix("file://").unwrap_or(line).replace('\\', "/");
        let parts: Vec<&str> = clean.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
        let hit = (1..=parts.len().min(4)).rev().find_map(|n| {
            let ids = by_tail.get(&parts[parts.len() - n..].join("/").to_lowercase())?;
            (ids.len() == 1).then(|| ids[0])
        });
        match hit {
            Some(id) => found.push(id),
            None => missing.push(line.to_string()),
        }
    }
    db::atomic(conn, || -> Result<Imported> {
        let id = create(conn, owner, name, Kind::List, parent, None)?;
        let added = add(conn, id, &found, None)?.added;
        Ok(Imported { id, added, missing })
    })
}

/// The playlist as `.m3u8`, with each song's full path.
/// A song of a playlist, in the playlist's order (see `in_order`).
#[derive(Debug, Clone)]
pub struct Listed {
    pub id: i64,
    pub seconds: i64,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub library: String,
    /// Inside its library.
    pub path: String,
    pub full_path: String,
    pub size: i64,
}

/// The playable songs of a playlist in order: a list's own order, a smart
/// playlist's by artist, album and track.
pub fn in_order(conn: &Connection, id: i64) -> Result<Vec<Listed>> {
    let (sql, args) = members(conn, id)?;
    let position = if matches!(get(conn, id)?, Some((_, Kind::List, _))) {
        format!("(SELECT position FROM playlist_items WHERE playlist_id = {id} AND track_id = t.id)")
    } else {
        "t.artist_key, t.album_key, t.disc_no, t.track_no".to_string()
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT t.id, coalesce(t.duration_ms, 0) / 1000, coalesce(t.artist, t.guess_artist, ''), coalesce(t.title, t.guess_title, ''),
                coalesce(t.album, ''), l.name, t.path, l.path || '/' || t.path, t.size
         FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.status = 'ok' AND t.id IN ({sql}) ORDER BY {position}"
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(&args), |r| {
        Ok(Listed {
            id: r.get(0)?,
            seconds: r.get(1)?,
            artist: r.get(2)?,
            title: r.get(3)?,
            album: r.get(4)?,
            library: r.get(5)?,
            path: r.get(6)?,
            full_path: r.get(7)?,
            size: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// An `#EXTM3U` line pair per song; `path` says what to write for each.
pub fn m3u(songs: &[Listed], path: impl Fn(usize, &Listed) -> String) -> String {
    let mut out = String::from("#EXTM3U\n");
    for (i, song) in songs.iter().enumerate() {
        let shown = if song.artist.is_empty() { song.title.clone() } else { format!("{} - {}", song.artist, song.title) };
        let _ = write!(out, "#EXTINF:{},{}\n{}\n", song.seconds, shown.replace(['\n', '\r'], " "), path(i, song));
    }
    out
}

pub fn export_m3u(conn: &Connection, id: i64) -> Result<String> {
    Ok(m3u(&in_order(conn, id)?, |_, s| s.full_path.clone()))
}

/// Someone's starter smart playlists (each person has their own).
pub fn add_starters(conn: &Connection, owner: i64) -> Result<()> {
    let starters: Vec<(String, String, Value)> = serde_json::from_str(STARTERS)?;
    for (key, name, rules) in starters {
        add_starter(conn, owner, &key, &name, &rules)?;
    }
    let mixes = add_starter(conn, owner, "mixes", "Mixes", &serde_json::from_str(MIXES)?)?;
    add_starter(conn, owner, "unfinished", "Unfinished", &unfinished(Some(mixes)))?;
    Ok(())
}

fn add_starter(conn: &Connection, owner: i64, key: &str, name: &str, rules: &Value) -> Result<i64> {
    conn.execute(
        "INSERT INTO playlists (name, kind, rules, created, changed, owner, starter) VALUES (?1, 'smart', ?2, ?3, ?3, ?4, ?5)",
        params![name, rules.to_string(), db::now(), owner, key],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The built-in playlists' own rules, for "Back to the default".
pub fn starter_rules(conn: &Connection, owner: i64, key: &str) -> Result<Option<Value>> {
    Ok(match key {
        "mixes" => Some(serde_json::from_str(MIXES)?),
        "unfinished" => Some(unfinished(starter_of(conn, owner, "mixes")?)),
        _ => {
            let starters: Vec<(String, String, Value)> = serde_json::from_str(STARTERS)?;
            starters.into_iter().find(|s| s.0 == key).map(|s| s.2)
        }
    })
}

/// Someone's playlist that began as built-in `key`.
fn starter_of(conn: &Connection, owner: i64, key: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT min(id) FROM playlists WHERE owner = ?1 AND starter = ?2", params![owner, key], |r| r.get(0))
        .optional()?
        .flatten())
}

/// Songs stopped partway: those in Mixes, when there is one.
fn unfinished(mixes: Option<i64>) -> Value {
    let mut rules = vec![serde_json::json!({"field": "unfinished", "op": "is", "value": true})];
    if let Some(id) = mixes {
        rules.push(serde_json::json!({"field": "playlist", "op": "is", "value": id}));
    }
    serde_json::json!({ "rules": rules })
}

/// A built-in playlist's rules again.
pub fn reset(conn: &Connection, id: i64) -> Result<()> {
    let (owner, starter): (i64, Option<String>) =
        conn.query_row("SELECT owner, starter FROM playlists WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let Some(key) = starter else { bail!("this playlist was not built in") };
    let Some(rules) = starter_rules(conn, owner, &key)? else { bail!("no such built-in playlist") };
    change(conn, id, &Change { name: None, parent: None, rules: Some(serde_json::from_value(rules)?), hidden: None })
}

/// Schema 15: the built-in playlists are marked as such (by name: the
/// first of each per person), everyone gets Mixes, and Unfinished, as
/// it was made, keeps to Mixes.
pub fn mark_starters(conn: &Connection) -> Result<()> {
    let mut names: Vec<(String, String)> =
        serde_json::from_str::<Vec<(String, String, Value)>>(STARTERS)?.into_iter().map(|s| (s.0, s.1)).collect();
    names.push(("unfinished".into(), "Unfinished".into()));
    names.push(("unfinished".into(), "Mixes I didn't finish".into()));
    let owners: Vec<i64> = conn.prepare("SELECT id FROM users")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let old: Value = serde_json::from_str(UNFINISHED)?;
    for owner in owners {
        for (key, name) in &names {
            conn.execute(
                "UPDATE playlists SET starter = ?3 WHERE id = (SELECT min(id) FROM playlists WHERE owner = ?1 AND kind = 'smart' AND name = ?2 COLLATE NOCASE)
                   AND NOT EXISTS (SELECT 1 FROM playlists WHERE owner = ?1 AND starter = ?3)",
                params![owner, name, key],
            )?;
        }
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM playlists WHERE owner = ?1 AND name = 'Mixes' COLLATE NOCASE)",
            [owner],
            |r| r.get(0),
        )?;
        let mixes = add_starter(conn, owner, "mixes", if taken { "Mixes (smart)" } else { "Mixes" }, &serde_json::from_str(MIXES)?)?;
        if let Some(id) = starter_of(conn, owner, "unfinished")? {
            let rules: Option<String> = conn.query_row("SELECT rules FROM playlists WHERE id = ?1", [id], |r| r.get(0))?;
            if rules.and_then(|r| serde_json::from_str::<Value>(&r).ok()) == Some(old.clone()) {
                conn.execute("UPDATE playlists SET rules = ?2 WHERE id = ?1", params![id, unfinished(Some(mixes)).to_string()])?;
            }
        }
    }
    Ok(())
}

/// The starter added with schema 7 (before Mixes).
pub const UNFINISHED: &str = r#"{"rules": [{"field": "unfinished", "op": "is", "value": true}]}"#;

/// What a mix is, to begin with: in a mixes library, long, or called one
/// by its genre.
pub const MIXES: &str = r#"{"match": "any", "rules": [{"field": "library_kind", "op": "is", "value": "mixes"}, {"field": "minutes", "op": "gt", "value": 20}, {"field": "genre", "op": "is", "value": "Mixes"}, {"field": "genre", "op": "is", "value": "Mix"}, {"field": "genre", "op": "is", "value": "DJ Mix"}]}"#;

/// The smart playlists everyone starts with (and Mixes, then Unfinished):
/// key, name, rules.
pub const STARTERS: &str = r#"[
  ["recently_added", "Recently added", {"rules": [{"field": "added", "op": "in_last", "value": 30, "value2": "days"}], "limit": {"count": 250, "unit": "songs", "by": "most_recently_added"}}],
  ["recently_played", "Recently played", {"rules": [{"field": "last_played", "op": "in_last", "value": 14, "value2": "days"}], "limit": {"count": 100, "unit": "songs", "by": "most_recently_played"}}],
  ["top_25", "Top 25 most played", {"rules": [{"field": "plays", "op": "gt", "value": 0}], "limit": {"count": 25, "unit": "songs", "by": "most_played"}}],
  ["never_played", "Never played", {"rules": [{"field": "plays", "op": "is", "value": 0}]}],
  ["loved", "Loved", {"rules": [{"field": "loved", "op": "is", "value": true}]}],
  ["five_stars", "Five stars", {"rules": [{"field": "rating", "op": "is", "value": 5}]}]
]"#;
