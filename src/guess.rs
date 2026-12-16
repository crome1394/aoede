//! Names guessed from a file's name, for files whose tags say nothing.
//!
//! Only shown and used for sorting and grouping in Aoede; never written to
//! the file. The page marks them so they can be told from real tags.
//!
//! What is understood, in this order:
//! - `_-_` as `" - "`, then underscores as spaces; dots as spaces when the
//!   name has no spaces at all (`DJ.Name.Mix`);
//! - a download site at the end (`… - choons.net`) becomes the album;
//! - a leading track number (`01 - `, `01. `, `01-`);
//! - a trailing length (`… 6.17`, `… 4:54`);
//! - `Artist - Title` split at the first `" - "`. Without one, no artist is
//!   guessed: "Unknown" is better than a wrong name.

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Guess {
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
}

pub fn from_path(path: &str) -> Guess {
    let stem = crate::group::file_stem(path);
    let mut s = stem.replace("_-_", " - ").replace(" – ", " - ").replace(" — ", " - ");

    let mut album = None;
    if let Some((rest, last)) = s.rsplit_once(" - ")
        && looks_like_site(last.trim())
        && !rest.trim().is_empty()
    {
        album = Some(last.trim().to_string());
        s = rest.to_string();
    }

    s = s.replace('_', " ");
    if !s.contains(' ') && s.contains('.') {
        s = s.replace('.', " ");
    }
    s = strip_track_number(&s);
    s = strip_length(&s);
    s = space_before_brackets(&s);
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| c == '-' || c.is_whitespace()).to_string();

    let (artist, title) = match s.split_once(" - ") {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => (Some(a.trim().to_string()), t.trim().to_string()),
        _ => (None, s.clone()),
    };
    let title = if title.is_empty() { stem } else { title };
    Guess { artist, title, album }
}

/// `choons.net`, `example.co.uk`: no spaces, a dot, letters after the last dot.
fn looks_like_site(s: &str) -> bool {
    let Some((name, tld)) = s.rsplit_once('.') else { return false };
    !s.contains(' ')
        && !name.is_empty()
        && (2..=6).contains(&tld.len())
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// `01 - Title`, `01. Title`, `1-Title`; not `50 Cent` or `311`.
fn strip_track_number(s: &str) -> String {
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if !(1..=2).contains(&digits) {
        return s.to_string();
    }
    let rest = &s[digits..];
    for sep in [" - ", ". ", "-", " "] {
        if let Some(after) = rest.strip_prefix(sep)
            && (sep != " " || after.starts_with("- "))
            && after.chars().any(char::is_alphabetic)
        {
            return after.trim_start_matches(['-', ' ']).to_string();
        }
    }
    s.to_string()
}

/// `restless heart 6.17` → `restless heart`.
fn strip_length(s: &str) -> String {
    let Some((rest, last)) = s.rsplit_once(' ') else { return s.to_string() };
    let is_length = last.split_once(['.', ':']).is_some_and(|(m, sec)| {
        (1..=2).contains(&m.len()) && sec.len() == 2 && m.chars().chain(sec.chars()).all(|c| c.is_ascii_digit())
    });
    if is_length && !rest.trim().is_empty() { rest.to_string() } else { s.to_string() }
}

/// `heart(extended version)` → `heart (extended version)`.
fn space_before_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if matches!(c, '(' | '[') && prev.is_some_and(char::is_alphanumeric) {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(path: &str) -> (Option<&'static str>, String, Option<String>) {
        let r = from_path(path);
        (None, format!("{} | {}", r.artist.unwrap_or_else(|| "?".into()), r.title), r.album)
    }

    #[test]
    fn real_names() {
        let cases = [
            ("Robert Tepper - No Easy Way Out.flac", "Robert Tepper | No Easy Way Out", None),
            ("Twisted Sister - We're Not Gonna To Take It.flac", "Twisted Sister | We're Not Gonna To Take It", None),
            ("DJ_Viper_-_Raver_Raver_Raver - choons.net.mp3", "DJ Viper | Raver Raver Raver", Some("choons.net")),
            (
                "DJ_Astral_SoniK_-_DJ_z3K_vs_DJ_Astral_SoniK_Sensational_Hardcore - choons.net.mp3",
                "DJ Astral SoniK | DJ z3K vs DJ Astral SoniK Sensational Hardcore",
                Some("choons.net"),
            ),
            ("Dj-TiM_-_Dj_Tim_Drop_The_Bass - choons.net.mp3", "Dj-TiM | Dj Tim Drop The Bass", Some("choons.net")),
            ("Denzo_-_Wheres_The_Love - choons.net.mp3", "Denzo | Wheres The Love", Some("choons.net")),
            ("Jonh Parr - restless heart(extended version) 6.17.mp3", "Jonh Parr | restless heart (extended version)", None),
            ("DJ.Undertakers.Infected.Mushroom.Mix.mp3", "? | DJ Undertakers Infected Mushroom Mix", None),
            ("Some Folder/01 - Song Title.mp3", "? | Song Title", None),
            ("02. Artist - Song.ogg", "Artist | Song", None),
            ("50 Cent - In Da Club.mp3", "50 Cent | In Da Club", None),
            ("311 - Amber.mp3", "311 | Amber", None),
            ("JustOneWord.mp3", "? | JustOneWord", None),
        ];
        for (path, want, album) in cases {
            let (_, got, got_album) = g(path);
            assert_eq!(got, want, "{path}");
            assert_eq!(got_album.as_deref(), album, "{path}");
        }
    }

    #[test]
    fn odd_names_still_give_a_title() {
        assert_eq!(from_path("---.mp3").title, "---");
        assert_eq!(from_path("12.mp3").title, "12");
        assert_eq!(from_path(" - choons.net.mp3").album, None);
    }
}
