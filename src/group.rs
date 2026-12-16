//! Which album a track belongs to, under which artist, and in what order
//! things sort. Worked out from the tags after every scanned folder, never
//! written to the files.
//!
//! - **Album artist** comes from the album-artist tag. Tracks of the same
//!   album in a folder that lack it borrow it from the others, so one
//!   untagged track does not split an album.
//! - **Compilations.** An album whose tracks in one folder have different
//!   main artists goes under "Various Artists" instead of splitting into one
//!   album per artist. "Band feat. Guest" counts as Band. The compilation
//!   flag alone is not enough: iTunes set it on many single-artist
//!   soundtracks, which belong under their artist.
//! - Tracks without an album tag are singles: nothing is shared between
//!   them, even when they sit in the same folder.
//! - **Multi-disc sets.** "(Disc 1)", "[CD2]", "- Disc 3" and the like are
//!   taken off album names, so a box set split into CD1/CD2 folders shows
//!   as one album.
//! - **Sorting** uses the sort tags when present, else the name without a
//!   leading "The " or "A ", case-insensitively.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{Connection, params};

pub const VARIOUS: &str = "Various Artists";

/// The artist before any " feat. Guest" or similar.
pub fn main_artist(artist: &str) -> &str {
    let lower = artist.to_lowercase();
    let cut = [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " (feat", " [feat", " (ft", " with "]
        .iter()
        .filter_map(|m| lower.find(m))
        .min();
    // Byte offsets of the lower-cased copy match the original for ASCII
    // markers only when the text before them lower-cases to the same length.
    match cut {
        Some(i) if artist.is_char_boundary(i) && artist[..i].to_lowercase().len() == i => artist[..i].trim(),
        _ => artist.trim(),
    }
}

/// The album name without a disc marker at the end.
pub fn album_name(album: &str) -> String {
    let mut name = album.trim().to_string();
    loop {
        let before = name.clone();
        name = strip_disc(&name).trim_end_matches([' ', '-', '–', ',', ':']).trim().to_string();
        if name == before || name.is_empty() {
            break;
        }
    }
    if name.is_empty() { album.trim().to_string() } else { name }
}

/// Removes one trailing "(Disc 1)", "[CD 2 of 3]", "Disc 3", "CD1" and the like.
fn strip_disc(name: &str) -> String {
    let lower = name.to_lowercase();
    // Offsets found in the lower-cased copy are only valid in the original
    // when lower-casing kept every character's length.
    if lower.len() != name.len() {
        return name.to_string();
    }
    // A bracketed marker.
    if let Some(close) = lower.chars().last().filter(|c| *c == ')' || *c == ']') {
        let open = if close == ')' { '(' } else { '[' };
        if let Some(start) = lower.rfind(open)
            && is_disc_marker(&lower[start + 1..lower.len() - 1])
        {
            return name[..start].to_string();
        }
        return name.to_string();
    }
    // A bare marker as the last words: "... Disc 2", "... CD2", "... CD 2 of 3".
    for word in ["disc", "disk", "cd"] {
        if let Some(start) = lower.rfind(word) {
            let preceded = start == 0 || lower[..start].ends_with([' ', '-', '_', ',']);
            if preceded && is_disc_marker(&lower[start..]) {
                return name[..start].to_string();
            }
        }
    }
    name.to_string()
}

fn is_disc_marker(s: &str) -> bool {
    let s = s.trim();
    let rest = ["disc", "disk", "cd"].iter().find_map(|w| s.strip_prefix(w));
    let Some(rest) = rest else { return false };
    let rest = rest.trim_start_matches([' ', '.', '#']);
    let (num, tail) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len()));
    if num.is_empty() {
        return false;
    }
    let tail = tail.trim();
    tail.is_empty() || tail.strip_prefix("of").is_some_and(|t| t.trim().chars().all(|c| c.is_ascii_digit()) && !t.trim().is_empty())
}

/// Sorts after every name: unknown artists and albums go last.
pub const LAST: &str = "\u{10FFFF}";

/// A case-insensitive sort key without a leading article.
pub fn sort_key(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    if lower.is_empty() {
        return LAST.to_string();
    }
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(article)
            && !rest.trim().is_empty()
        {
            return rest.trim().to_string();
        }
    }
    lower
}

struct Row {
    id: i64,
    /// Artist and album: the tag, else the guess from the file name.
    artist: Option<String>,
    album_artist: Option<String>,
    album: Option<String>,
    guess_title: Option<String>,
    guess_artist: Option<String>,
    guess_album: Option<String>,
    sort_artist: Option<String>,
    sort_album_artist: Option<String>,
    sort_album: Option<String>,
    sort_title: Option<String>,
    title: Option<String>,
    path: String,
}

/// Works out grouping and sort keys for every track in one folder.
pub fn regroup(conn: &Connection, library_id: i64, folder: &str) -> Result<()> {
    let rows: Vec<Row> = {
        let mut stmt = conn.prepare(
            "SELECT id, artist, album_artist, album, sort_artist, sort_album_artist, sort_album, sort_title, title, path
             FROM tracks WHERE library_id = ?1 AND folder = ?2",
        )?;
        stmt.query_map(params![library_id, folder], |r| {
            let title: Option<String> = r.get(8)?;
            let artist: Option<String> = r.get(1)?;
            let album: Option<String> = r.get(3)?;
            let path: String = r.get(9)?;
            // Only for files whose tags say nothing about themselves.
            let guess = (title.is_none() || artist.is_none()).then(|| crate::guess::from_path(&path));
            let guess_title = title.is_none().then(|| guess.as_ref().map(|g| g.title.clone())).flatten();
            let guess_artist = if artist.is_none() { guess.as_ref().and_then(|g| g.artist.clone()) } else { None };
            let guess_album = if album.is_none() { guess.as_ref().and_then(|g| g.album.clone()) } else { None };
            Ok(Row {
                id: r.get(0)?,
                artist: artist.or_else(|| guess_artist.clone()),
                album_artist: r.get(2)?,
                album: album.or_else(|| guess_album.clone()),
                guess_title,
                guess_artist,
                guess_album,
                sort_artist: r.get(4)?,
                sort_album_artist: r.get(5)?,
                sort_album: r.get(6)?,
                sort_title: r.get(7)?,
                title,
                path,
            })
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    // Tracks of one album in this folder, by album name without disc marker.
    let mut albums: HashMap<String, Vec<&Row>> = HashMap::new();
    for row in &rows {
        let key = row.album.as_deref().map(album_name).unwrap_or_default().to_lowercase();
        albums.entry(key).or_default().push(row);
    }
    let mut stmt = conn.prepare(
        "UPDATE tracks SET group_artist = ?2, group_album = ?3, artist_key = ?4, album_key = ?5, title_key = ?6,
                guess_title = ?7, guess_artist = ?8, guess_album = ?9 WHERE id = ?1",
    )?;
    for (key, members) in &albums {
        let single = key.is_empty();
        let shared_album_artist =
            if single { None } else { most_common(members.iter().filter_map(|r| r.album_artist.as_deref())) };
        let mains: std::collections::HashSet<String> =
            members.iter().filter_map(|r| r.artist.as_deref()).map(|a| main_artist(a).to_lowercase()).collect();
        let various = !single && shared_album_artist.is_none() && members.len() >= 2 && mains.len() >= 2;
        for r in members {
            let (group_artist, artist_sort) = if let Some(aa) = r.album_artist.as_deref().or(shared_album_artist) {
                (aa.to_string(), r.sort_album_artist.clone())
            } else if various {
                (VARIOUS.to_string(), None)
            } else {
                let a = r.artist.as_deref().map(main_artist).unwrap_or_default().to_string();
                (a, r.sort_artist.clone().filter(|_| r.artist.as_deref().map(main_artist) == r.artist.as_deref()))
            };
            let group_album = r.album.as_deref().map(album_name).unwrap_or_default();
            let title = r.title.clone().or_else(|| r.guess_title.clone()).unwrap_or_else(|| file_stem(&r.path));
            stmt.execute(params![
                r.id,
                group_artist,
                group_album,
                artist_sort.map_or_else(|| sort_key(&group_artist), |s| s.to_lowercase()),
                r.sort_album.as_deref().map_or_else(|| sort_key(&group_album), str::to_lowercase),
                r.sort_title.as_deref().map_or_else(|| sort_key(&title), str::to_lowercase),
                r.guess_title,
                r.guess_artist,
                r.guess_album,
            ])?;
        }
    }
    Ok(())
}

/// Regroups every folder (after a schema upgrade).
pub fn regroup_all(conn: &Connection) -> Result<()> {
    let folders: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT DISTINCT library_id, folder FROM tracks")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (library_id, folder) in folders {
        regroup(conn, library_id, &folder)?;
    }
    Ok(())
}

/// The file name without folder or extension, for tracks without a title.
pub fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_string()
}

fn most_common<'a>(items: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for i in items {
        *counts.entry(i).or_default() += 1;
    }
    counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|(k, _)| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_artists() {
        assert_eq!(main_artist("Daft Punk feat. Pharrell"), "Daft Punk");
        assert_eq!(main_artist("Band (feat. X)"), "Band");
        assert_eq!(main_artist("Simon & Garfunkel"), "Simon & Garfunkel");
        assert_eq!(main_artist("Ÿ Band ft. Z"), "Ÿ Band");
    }

    #[test]
    fn disc_markers() {
        assert_eq!(album_name("TRON Legacy (Disc 1)"), "TRON Legacy");
        assert_eq!(album_name("TRON Legacy [CD 2 of 2]"), "TRON Legacy");
        assert_eq!(album_name("Greatest Hits - Disc 2"), "Greatest Hits");
        assert_eq!(album_name("Hits CD1"), "Hits");
        assert_eq!(album_name("Hits Disc 2 (Disc 2)"), "Hits");
        assert_eq!(album_name("The Disc"), "The Disc");
        assert_eq!(album_name("Discovery"), "Discovery");
        assert_eq!(album_name("CD 1"), "CD 1");
        assert_eq!(album_name("Volume (Live)"), "Volume (Live)");
    }

    #[test]
    fn sort_keys() {
        assert_eq!(sort_key("The Beatles"), "beatles");
        assert_eq!(sort_key("A Tribe Called Quest"), "tribe called quest");
        assert_eq!(sort_key("The"), "the");
        assert_eq!(sort_key(""), LAST);
        assert!(sort_key("") > sort_key("zzz") && sort_key("") > sort_key("ÿ"));
        assert_eq!(file_stem("A/01 - Song.mp3"), "01 - Song");
    }

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute("INSERT INTO libraries (id, name, path, kind, added) VALUES (1, 'L', '/x', 'music', 0)", []).unwrap();
        c
    }

    fn add(c: &Connection, folder: &str, n: i64, artist: &str, album_artist: Option<&str>, album: &str) {
        c.execute(
            "INSERT INTO tracks (id, library_id, path, folder, size, mtime, fingerprint, artist, album_artist, album, title, added, updated)
             VALUES (?1, 1, ?2 || '/' || ?1 || '.mp3', ?2, 1, 1, 'f', ?3, ?4, ?5, 'T' || ?1, 0, 0)",
            params![n, folder, artist, album_artist, album],
        )
        .unwrap();
    }

    fn group(c: &Connection, id: i64) -> (String, String) {
        c.query_row("SELECT group_artist, group_album FROM tracks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
    }

    #[test]
    fn albums_stay_together() {
        let c = conn();
        // A compilation without album-artist tags.
        add(&c, "Hits", 1, "Madonna", None, "Hits of 1985");
        add(&c, "Hits", 2, "Lionel Richie", None, "Hits of 1985");
        // One track lacks the album artist its album mates have.
        add(&c, "Tron/CD1", 3, "Daft Punk", Some("Daft Punk"), "TRON: Legacy (Disc 1)");
        add(&c, "Tron/CD1", 4, "Daft Punk feat. Someone", None, "TRON: Legacy (Disc 1)");
        add(&c, "Tron/CD2", 5, "Daft Punk", None, "TRON: Legacy (Disc 2)");
        // Same artist, guest on one track: not a compilation.
        add(&c, "Solo", 6, "Band", None, "Record");
        add(&c, "Solo", 7, "Band feat. Guest", None, "Record");
        // A single-artist soundtrack flagged as a compilation stays with its artist.
        add(&c, "Gattaca", 8, "Michael Nyman", None, "Gattaca");
        add(&c, "Gattaca", 9, "Michael Nyman", None, "Gattaca");
        c.execute("UPDATE tracks SET compilation = 1 WHERE folder = 'Gattaca'", []).unwrap();
        // Loose singles in one folder share nothing.
        add(&c, "", 10, "Wham!", None, "");
        add(&c, "", 11, "Phil Collins", None, "");
        add(&c, "", 12, "Honeymoon Suite", Some("Honeymoon Suite"), "");
        c.execute("UPDATE tracks SET album = NULL WHERE folder = ''", []).unwrap();
        regroup_all(&c).unwrap();
        assert_eq!(group(&c, 8), ("Michael Nyman".into(), "Gattaca".into()));
        assert_eq!(group(&c, 10), ("Wham!".into(), String::new()));
        assert_eq!(group(&c, 11), ("Phil Collins".into(), String::new()));
        assert_eq!(group(&c, 12), ("Honeymoon Suite".into(), String::new()));
        assert_eq!(group(&c, 1), (VARIOUS.into(), "Hits of 1985".into()));
        assert_eq!(group(&c, 2), (VARIOUS.into(), "Hits of 1985".into()));
        assert_eq!(group(&c, 4), ("Daft Punk".into(), "TRON: Legacy".into()));
        assert_eq!(group(&c, 5), ("Daft Punk".into(), "TRON: Legacy".into()));
        assert_eq!(group(&c, 7), ("Band".into(), "Record".into()));
    }
}
