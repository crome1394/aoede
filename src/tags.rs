//! Reading one music file: its tags, audio details and fingerprint. Files
//! are only ever opened for reading here.
//!
//! Tags come from the `lofty` crate; formats it cannot read (WMA, odd or
//! slightly broken files) go to `ffprobe` instead. A file neither can read
//! is still recorded, as unreadable, so it shows up in library health.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use lofty::config::ParseOptions;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::Tag;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// File name endings treated as music.
pub const AUDIO: &[&str] =
    &["mp3", "flac", "m4a", "m4b", "mp4", "aac", "ogg", "oga", "opus", "wma", "wav", "aif", "aiff", "ape", "wv", "mpc"];

pub fn is_audio(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| AUDIO.iter().any(|a| a.eq_ignore_ascii_case(ext)))
}

/// Everything the scanner stores about a file besides where it is.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Meta {
    pub format: String,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub bit_depth: Option<i64>,
    pub has_art: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub track_no: Option<i64>,
    pub track_total: Option<i64>,
    pub disc_no: Option<i64>,
    pub disc_total: Option<i64>,
    pub year: Option<i64>,
    pub date: Option<String>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub compilation: bool,
    pub sort_title: Option<String>,
    pub sort_artist: Option<String>,
    pub sort_album_artist: Option<String>,
    pub sort_album: Option<String>,
    pub mb_recording_id: Option<String>,
    pub mb_track_id: Option<String>,
    pub mb_album_id: Option<String>,
    pub mb_artist_id: Option<String>,
    pub mb_album_artist_id: Option<String>,
    pub rg_track_gain: Option<f64>,
    pub rg_track_peak: Option<f64>,
    pub rg_album_gain: Option<f64>,
    pub rg_album_peak: Option<f64>,
    pub comment: Option<String>,
}

/// Reads a file's tags and audio details. `Err` holds a short reason when
/// neither reader could make sense of it.
pub fn read(path: &Path) -> Result<Meta, String> {
    match read_lofty(path) {
        Ok(meta) => Ok(meta),
        Err(lofty_err) => read_ffprobe(path).map_err(|ff_err| format!("{lofty_err}; ffprobe: {ff_err}")),
    }
}

/// A short, stable fingerprint of a file's content that ignores where it is
/// and what it is called: the size plus a hash of two 4 KiB blocks, a third
/// and two thirds of the way in, where audio is (tags sit at the ends).
/// Used to recognise a file that was moved or renamed. Reads 8 KiB, so it
/// stays cheap over a network share.
pub fn fingerprint(path: &Path, size: u64) -> std::io::Result<String> {
    const BLOCK: u64 = 4096;
    let mut f = File::open(path)?;
    let mut hash = Sha256::new();
    hash.update(size.to_le_bytes());
    if size <= 4 * BLOCK {
        let mut all = Vec::new();
        f.read_to_end(&mut all)?;
        hash.update(&all);
    } else {
        let mut buf = vec![0u8; usize::try_from(BLOCK).unwrap_or(4096)];
        for at in [size / 3, size / 3 * 2] {
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut buf)?;
            hash.update(&buf);
        }
    }
    Ok(hex::encode(&hash.finalize()[..16]))
}

fn text(s: Option<impl AsRef<str>>) -> Option<String> {
    let s = s?.as_ref().trim().trim_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn number(s: Option<&str>) -> Option<i64> {
    // "3", "3/12", "03 of 12"
    let digits: String = s?.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn decibels(s: Option<&str>) -> Option<f64> {
    // "-6.48 dB", "+1.20 dB", "0.988"
    let s = s?.trim();
    let s = s.strip_suffix("dB").or_else(|| s.strip_suffix("db")).unwrap_or(s).trim();
    s.parse().ok()
}

fn yes(s: Option<&str>) -> bool {
    matches!(s.map(str::trim), Some("1" | "true" | "True" | "TRUE" | "yes"))
}

/// The year from a date in any of the usual shapes ("1985", "1985-03-01",
/// "2007-01-12T20:00", "01/12/2007").
fn year_of(date: &str) -> Option<i64> {
    let digits: Vec<i64> = date
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| p.len() == 4)
        .filter_map(|p| p.parse().ok())
        .collect();
    digits.into_iter().find(|y| (1000..=2999).contains(y))
}

fn read_lofty(path: &Path) -> Result<Meta, String> {
    let tagged = Probe::open(path)
        .map_err(|e| e.to_string())?
        .options(ParseOptions::new().read_cover_art(true))
        .read()
        .map_err(|e| e.to_string())?;
    let props = tagged.properties();
    let mut m = Meta {
        format: format!("{:?}", tagged.file_type()).to_ascii_lowercase(),
        duration_ms: i64::try_from(props.duration().as_millis()).ok().filter(|d| *d > 0),
        bitrate: props.audio_bitrate().or(props.overall_bitrate()).map(i64::from),
        sample_rate: props.sample_rate().map(i64::from),
        channels: props.channels().map(i64::from),
        bit_depth: props.bit_depth().map(i64::from),
        ..Meta::default()
    };
    // The format's main tag first (ID3v2 for MP3, Vorbis comments for FLAC),
    // then any others (ID3v1, APE) for fields the main one lacks.
    let mut tags: Vec<&Tag> = tagged.primary_tag().into_iter().collect();
    tags.extend(tagged.tags().iter().filter(|t| Some(t.tag_type()) != tagged.primary_tag().map(Tag::tag_type)));
    let s = |key: ItemKey| tags.iter().find_map(|t| text(t.get_string(key)));
    m.title = s(ItemKey::TrackTitle);
    m.artist = s(ItemKey::TrackArtist);
    m.album_artist = s(ItemKey::AlbumArtist);
    m.album = s(ItemKey::AlbumTitle);
    m.genre = s(ItemKey::Genre);
    m.composer = s(ItemKey::Composer);
    m.comment = s(ItemKey::Comment);
    m.track_no = tags.iter().find_map(|t| t.track()).map(i64::from).or_else(|| number(s(ItemKey::TrackNumber).as_deref()));
    m.track_total = tags.iter().find_map(|t| t.track_total()).map(i64::from);
    m.disc_no = tags.iter().find_map(|t| t.disk()).map(i64::from).or_else(|| number(s(ItemKey::DiscNumber).as_deref()));
    m.disc_total = tags.iter().find_map(|t| t.disk_total()).map(i64::from);
    m.date = s(ItemKey::RecordingDate).or_else(|| s(ItemKey::Year)).or_else(|| s(ItemKey::ReleaseDate));
    m.year = m.date.as_deref().and_then(year_of);
    m.compilation = yes(s(ItemKey::FlagCompilation).as_deref());
    m.sort_title = s(ItemKey::TrackTitleSortOrder);
    m.sort_artist = s(ItemKey::TrackArtistSortOrder);
    m.sort_album_artist = s(ItemKey::AlbumArtistSortOrder);
    m.sort_album = s(ItemKey::AlbumTitleSortOrder);
    m.mb_recording_id = s(ItemKey::MusicBrainzRecordingId);
    m.mb_track_id = s(ItemKey::MusicBrainzTrackId);
    m.mb_album_id = s(ItemKey::MusicBrainzReleaseId);
    m.mb_artist_id = s(ItemKey::MusicBrainzArtistId);
    m.mb_album_artist_id = s(ItemKey::MusicBrainzReleaseArtistId);
    m.rg_track_gain = decibels(s(ItemKey::ReplayGainTrackGain).as_deref());
    m.rg_track_peak = decibels(s(ItemKey::ReplayGainTrackPeak).as_deref());
    m.rg_album_gain = decibels(s(ItemKey::ReplayGainAlbumGain).as_deref());
    m.rg_album_peak = decibels(s(ItemKey::ReplayGainAlbumPeak).as_deref());
    m.has_art = tags.iter().any(|t| !t.pictures().is_empty());
    Ok(m)
}

fn read_ffprobe(path: &Path) -> Result<Meta, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().unwrap_or("failed").trim().to_string());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    from_ffprobe(&v)
}

/// The ffprobe JSON (`-show_format -show_streams`) as a `Meta`.
pub fn from_ffprobe(v: &Value) -> Result<Meta, String> {
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let Some(audio) = streams.iter().find(|s| s["codec_type"] == "audio") else {
        return Err("no audio stream".into());
    };
    // Tag names differ in case between formats; look them up ignoring it.
    let mut tags: Vec<(String, String)> = Vec::new();
    for source in [&v["format"]["tags"], &audio["tags"]] {
        if let Some(map) = source.as_object() {
            for (k, val) in map {
                if let Some(val) = val.as_str() {
                    tags.push((k.to_ascii_lowercase(), val.to_string()));
                }
            }
        }
    }
    let tag = |names: &[&str]| names.iter().find_map(|n| text(tags.iter().find(|(k, _)| k == n).map(|(_, v)| v)));
    let num = |x: &Value| x.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| x.as_f64());
    let int = |x: &Value| x.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| x.as_i64());
    #[allow(clippy::cast_possible_truncation)]
    let duration_ms = num(&v["format"]["duration"]).or_else(|| num(&audio["duration"])).map(|d| (d * 1000.0).round() as i64);
    let date = tag(&["date", "year", "wm/year", "originaldate"]);
    let track = tag(&["track", "tracknumber", "wm/tracknumber"]);
    let disc = tag(&["disc", "discnumber", "wm/partofset"]);
    let total = |s: &Option<String>| s.as_deref().and_then(|s| s.split_once('/')).and_then(|(_, t)| number(Some(t)));
    Ok(Meta {
        format: v["format"]["format_name"].as_str().unwrap_or("").split(',').next().unwrap_or("").to_string(),
        duration_ms: duration_ms.filter(|d| *d > 0),
        bitrate: int(&audio["bit_rate"]).or_else(|| int(&v["format"]["bit_rate"])).map(|b| b / 1000),
        sample_rate: int(&audio["sample_rate"]),
        channels: int(&audio["channels"]),
        bit_depth: int(&audio["bits_per_raw_sample"]).filter(|b| *b > 0),
        has_art: streams.iter().any(|s| s["disposition"]["attached_pic"] == 1),
        title: tag(&["title"]),
        artist: tag(&["artist", "author"]),
        album_artist: tag(&["album_artist", "albumartist", "album artist", "wm/albumartist"]),
        album: tag(&["album", "wm/albumtitle"]),
        track_no: number(track.as_deref()),
        track_total: tag(&["tracktotal", "totaltracks"]).and_then(|t| number(Some(&t))).or_else(|| total(&track)),
        disc_no: number(disc.as_deref()),
        disc_total: tag(&["disctotal", "totaldiscs"]).and_then(|t| number(Some(&t))).or_else(|| total(&disc)),
        year: date.as_deref().and_then(year_of),
        date,
        genre: tag(&["genre", "wm/genre"]),
        composer: tag(&["composer", "wm/composer"]),
        // The WM/… and MusicBrainz/… names are WMA's.
        compilation: yes(tag(&["compilation", "itunescompilation", "wm/iscompilation"]).as_deref()),
        sort_title: tag(&["title-sort", "titlesort", "wm/titlesortorder"]),
        sort_artist: tag(&["artist-sort", "artistsort", "wm/artistsortorder"]),
        sort_album_artist: tag(&["album_artist-sort", "albumartistsort", "wm/albumartistsortorder"]),
        sort_album: tag(&["album-sort", "albumsort", "wm/albumsortorder"]),
        mb_recording_id: tag(&["musicbrainz_trackid", "musicbrainz track id", "musicbrainz/track id"]),
        mb_track_id: tag(&["musicbrainz_releasetrackid", "musicbrainz release track id", "musicbrainz/release track id"]),
        mb_album_id: tag(&["musicbrainz_albumid", "musicbrainz album id", "musicbrainz/album id"]),
        mb_artist_id: tag(&["musicbrainz_artistid", "musicbrainz artist id", "musicbrainz/artist id"]),
        mb_album_artist_id: tag(&["musicbrainz_albumartistid", "musicbrainz album artist id", "musicbrainz/album artist id"]),
        rg_track_gain: decibels(tag(&["replaygain_track_gain"]).as_deref()),
        rg_track_peak: decibels(tag(&["replaygain_track_peak"]).as_deref()),
        rg_album_gain: decibels(tag(&["replaygain_album_gain"]).as_deref()),
        rg_album_peak: decibels(tag(&["replaygain_album_peak"]).as_deref()),
        comment: tag(&["comment", "description"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_names() {
        assert!(is_audio("a.MP3") && is_audio("x.y.flac") && is_audio("b.wma"));
        assert!(!is_audio("cover.jpg") && !is_audio("mp3") && !is_audio("list.m3u"));
    }

    #[test]
    fn small_parsers() {
        assert_eq!(number(Some("3/12")), Some(3));
        assert_eq!(number(Some(" 07")), Some(7));
        assert_eq!(number(Some("x")), None);
        assert_eq!(decibels(Some("-6.48 dB")), Some(-6.48));
        assert_eq!(decibels(Some("+1.20 dB")), Some(1.2));
        assert_eq!(year_of("1985-03-01"), Some(1985));
        assert_eq!(year_of("01/12/2007"), Some(2007));
        assert_eq!(year_of("Jan-07"), None);
        assert_eq!(text(Some("  \0")), None);
    }

    #[test]
    fn ffprobe_json() {
        let v: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"audio","sample_rate":"44100","channels":2,"bit_rate":"192000"},
                           {"codec_type":"video","disposition":{"attached_pic":1}}],
                "format":{"format_name":"asf","duration":"245.5",
                          "tags":{"Title":"Song","WM/AlbumArtist":"Band","WM/TrackNumber":"4","WM/Year":"1999","genre":"Rock"}}}"#,
        )
        .unwrap();
        let m = from_ffprobe(&v).unwrap();
        assert_eq!(m.format, "asf");
        assert_eq!(m.duration_ms, Some(245_500));
        assert_eq!(m.bitrate, Some(192));
        assert_eq!(m.title.as_deref(), Some("Song"));
        assert_eq!(m.album_artist.as_deref(), Some("Band"));
        assert_eq!((m.track_no, m.year), (Some(4), Some(1999)));
        assert!(m.has_art);
    }
}
