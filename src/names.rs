//! Where a new file goes in a library: a naming template filled in from its
//! tags, and the rules every path Aoede writes must follow.
//!
//! A template is text with fields in braces, and optional parts in square
//! brackets that are left out when a field in them is empty:
//!
//! ```text
//! {albumartist}/[{year} - ]{album}/[{disc}-][{track:02} ]{title}.{ext}
//! ```
//!
//! Fields: `artist`, `albumartist` (the artist when empty), `album`,
//! `title`, `year`, `date`, `genre`, `track` (`track:02` pads to two
//! digits), `disc` (only for albums of more than one disc), `ext`. Missing
//! artist, album and title get "Unknown Artist", "Unknown Album" and the
//! original file name, so a path is always whole.

use anyhow::{Result, bail};

use crate::tags::Meta;

pub fn default_template(kind: &str) -> &'static str {
    match kind {
        "mixes" => "{artist}/[{date} - ]{title}.{ext}",
        "audiobooks" => "{albumartist}/{album}/[{track:02} ]{title}.{ext}",
        _ => "{albumartist}/[{year} - ]{album}/[{disc}-][{track:02} ]{title}.{ext}",
    }
}

/// Longest name of one folder or file, in bytes (filesystems allow 255;
/// some NAS shares and Windows copies are stricter about the whole path).
const MAX_PART: usize = 120;

/// One folder or file name made safe for any filesystem the music may be
/// copied to: no slashes or characters Windows refuses, no leading dots
/// (hidden) or trailing dots and spaces, not empty, not too long.
pub fn clean_part(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '/' | '\\' | '|' => out.push('-'),
            ':' => out.push_str(" -"),
            '*' | '?' | '"' | '<' | '>' => out.push('_'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s = collapsed.trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if s.len() > MAX_PART {
        let mut cut = MAX_PART;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s = s.trim_end_matches(['.', ' ']).to_string();
    }
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3"];
    if reserved.iter().any(|r| s.split('.').next().is_some_and(|stem| stem.eq_ignore_ascii_case(r))) {
        s.push('_');
    }
    if s.is_empty() { "_".to_string() } else { s }
}

fn field(meta: &Meta, original_stem: &str, ext: &str, name: &str) -> Result<String> {
    let text = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let (name, width) = match name.split_once(':') {
        Some((n, w)) => (n, w.parse::<usize>().ok()),
        None => (name, None),
    };
    let number = |n: Option<i64>| n.filter(|n| *n > 0).map(|n| format!("{n:0width$}", width = width.unwrap_or(0))).unwrap_or_default();
    Ok(match name {
        "artist" => text(&meta.artist).or_else(|| text(&meta.album_artist)).unwrap_or_else(|| "Unknown Artist".into()),
        "albumartist" => text(&meta.album_artist).or_else(|| text(&meta.artist)).unwrap_or_else(|| "Unknown Artist".into()),
        "album" => text(&meta.album).unwrap_or_else(|| "Unknown Album".into()),
        "title" => text(&meta.title).unwrap_or_else(|| original_stem.to_string()),
        "year" => number(meta.year),
        "date" => text(&meta.date).unwrap_or_else(|| number(meta.year)),
        "genre" => text(&meta.genre).unwrap_or_default(),
        "track" => number(meta.track_no),
        // A disc number only means something when there is more than one.
        "disc" => {
            if meta.disc_total.unwrap_or(0) > 1 || meta.disc_no.unwrap_or(0) > 1 { number(meta.disc_no) } else { String::new() }
        }
        "ext" => ext.to_ascii_lowercase(),
        other => bail!("unknown field {{{other}}}"),
    })
}

/// Fills in a template. Errors name what is wrong with the template.
pub fn render(template: &str, meta: &Meta, original_name: &str) -> Result<String> {
    let (stem, ext) = original_name.rsplit_once('.').unwrap_or((original_name, ""));
    let stem = stem.rsplit('/').next().unwrap_or(stem);
    let mut parts: Vec<String> = Vec::new();
    for part in template.split('/') {
        let mut out = String::new();
        // (text so far in an optional section, any field in it empty)
        let mut optional: Option<(String, bool)> = None;
        let mut chars = part.chars();
        while let Some(c) = chars.next() {
            match c {
                '[' if optional.is_none() => optional = Some((String::new(), false)),
                ']' if optional.is_some() => {
                    let (text, empty) = optional.take().unwrap_or_default();
                    if !empty {
                        out.push_str(&text);
                    }
                }
                '{' => {
                    let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
                    let raw = field(meta, stem, ext, &name)?;
                    let value = if raw.is_empty() { raw } else { clean_part(&raw) };
                    match optional.as_mut() {
                        Some((text, empty)) => {
                            *empty |= value.is_empty();
                            text.push_str(&value);
                        }
                        None => out.push_str(&value),
                    }
                }
                c => match optional.as_mut() {
                    Some((text, _)) => text.push(c),
                    None => out.push(c),
                },
            }
        }
        if optional.is_some() {
            bail!("a [ without its ]");
        }
        parts.push(clean_part(&out));
    }
    let path = parts.join("/");
    check(&path)?;
    Ok(path)
}

/// Whether a path (typed or made) is one Aoede will write: relative, no
/// `..`, every part already clean, ending in an audio file.
pub fn check(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('/') {
        bail!("the path must be inside the library");
    }
    for part in path.split('/') {
        if part == ".." || part == "." {
            bail!("the path may not go up a folder");
        }
        if part != clean_part(part) {
            bail!("“{part}” is not a safe name (try “{}”)", clean_part(part));
        }
    }
    Ok(())
}

/// Checks a template by filling it in with sample tags.
pub fn check_template(template: &str) -> Result<()> {
    if !template.trim_end().ends_with(".{ext}") {
        bail!("a template ends with .{{ext}}");
    }
    let sample = Meta { title: Some("Title".into()), artist: Some("Artist".into()), album: Some("Album".into()), ..Meta::default() };
    render(template, &sample, "x.mp3").map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> Meta {
        Meta {
            title: Some("Derezzed".into()),
            artist: Some("Daft Punk".into()),
            album: Some("TRON: Legacy".into()),
            track_no: Some(3),
            year: Some(2010),
            ..Meta::default()
        }
    }

    #[test]
    fn templates() {
        let music = default_template("music");
        assert_eq!(render(music, &meta(), "x.MP3").unwrap(), "Daft Punk/2010 - TRON - Legacy/03 Derezzed.mp3");
        let mut two = meta();
        two.disc_no = Some(2);
        assert_eq!(render(music, &two, "x.flac").unwrap(), "Daft Punk/2010 - TRON - Legacy/2-03 Derezzed.flac");
        // Optional parts go when their field is empty; names fill in.
        let bare = Meta::default();
        assert_eq!(render(music, &bare, "In/some take.wav").unwrap(), "Unknown Artist/Unknown Album/some take.wav");
        let mixes = default_template("mixes");
        let mut mix = meta();
        mix.date = Some("2024-05-01".into());
        assert_eq!(render(mixes, &mix, "a.mp3").unwrap(), "Daft Punk/2024-05-01 - Derezzed.mp3");
        assert!(render("{nope}.{ext}", &meta(), "a.mp3").is_err());
        assert!(check_template("{artist}/{title}").is_err(), "must end with the extension");
        assert!(check_template("{artist}/[{year} - {title}.{ext}").is_err());
    }

    #[test]
    fn unsafe_names() {
        assert_eq!(clean_part("AC/DC"), "AC-DC");
        assert_eq!(clean_part("...hidden"), "hidden");
        assert_eq!(clean_part("What?  Why. "), "What_ Why");
        assert_eq!(clean_part("con"), "con_");
        assert_eq!(clean_part(""), "_");
        assert!(clean_part(&"é".repeat(200)).len() <= MAX_PART);
        assert!(check("../x.mp3").is_err());
        assert!(check("/abs.mp3").is_err());
        assert!(check("a/b?.mp3").is_err());
        assert!(check("A/B/c.mp3").is_ok());
    }
}
