//! Downloads, to take music to a phone or anywhere else: a playlist as one
//! zip file, or a single song.
//!
//! Only copies: the files are read, never changed, moved or removed. The
//! zip holds a folder named after the playlist with the original files,
//! numbered in the playlist's order, and an `.m3u8` playlist beside them
//! naming them by relative path, so a phone's music player lists the
//! playlist once the folder is copied over. Music is compressed already,
//! so files are stored as they are; the zip is written as it is sent.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use axum::body::{Body, Bytes};
use tokio::sync::mpsc;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::names;
use crate::playlists::Listed;

/// A file name for a song: `007 - Artist - Title.flac`.
pub fn file_name(number: Option<usize>, song: &Listed, width: usize) -> String {
    let ext = Path::new(&song.path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let title = if song.title.is_empty() { Path::new(&song.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { song.title.clone() };
    let name = if song.artist.is_empty() { title } else { format!("{} - {title}", song.artist) };
    let mut name = names::clean_part(&name);
    // Room for the number and extension within common 255-byte limits.
    if name.len() > 180 {
        let mut cut = 180;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
    }
    let name = name.trim().to_string();
    match number {
        Some(n) => format!("{n:0width$} - {name}.{ext}"),
        None => format!("{name}.{ext}"),
    }
}

/// Sends what the zip writer writes to the response, a piece at a time;
/// fails once the browser has gone, which stops the writing.
struct Sender {
    tx: mpsc::Sender<std::io::Result<Bytes>>,
    buf: Vec<u8>,
}

const PIECE: usize = 256 * 1024;

impl Write for Sender {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= PIECE {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let piece = Bytes::from(std::mem::take(&mut self.buf));
        self.tx.blocking_send(Ok(piece)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the download was stopped"))
    }
}

fn modified(path: &Path) -> DateTime {
    let secs = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let (y, m, d) = crate::backup::civil(secs.div_euclid(86_400));
    let rest = secs.rem_euclid(86_400);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let made = DateTime::from_date_and_time(y as u16, m as u8, d as u8, (rest / 3600) as u8, (rest % 3600 / 60) as u8, (rest % 60) as u8);
    made.unwrap_or_default()
}

/// The zip of a playlist, written as it is read.
pub fn playlist_zip(name: &str, songs: Vec<Listed>) -> Body {
    let (tx, rx) = mpsc::channel::<std::io::Result<Bytes>>(8);
    let folder = names::clean_part(name).trim().to_string();
    let folder = if folder.is_empty() { "Playlist".to_string() } else { folder };
    tokio::task::spawn_blocking(move || {
        let err_tx = tx.clone();
        if let Err(e) = write_zip(&folder, &songs, Sender { tx, buf: Vec::new() }) {
            tracing::info!("download of {folder:?} stopped: {e:#}");
            let _ = err_tx.blocking_send(Err(std::io::Error::other(e.to_string())));
        }
    });
    Body::from_stream(tokio_stream_of(rx))
}

fn tokio_stream_of(mut rx: mpsc::Receiver<std::io::Result<Bytes>>) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

fn write_zip(folder: &str, songs: &[Listed], out: Sender) -> Result<()> {
    let mut zip = ZipWriter::new_stream(out);
    let width = songs.len().to_string().len().max(2);
    let mut names = Vec::with_capacity(songs.len());
    for (i, song) in songs.iter().enumerate() {
        let file = file_name(Some(i + 1), song, width);
        let path = Path::new(&song.full_path);
        let mut input = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                // A song that cannot be read is left out, not the whole download.
                tracing::warn!("download: leaving out {}: {e}", path.display());
                continue;
            }
        };
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true)
            .last_modified_time(modified(path))
            .unix_permissions(0o644);
        zip.start_file(format!("{folder}/{file}"), options)?;
        std::io::copy(&mut input, &mut zip)?;
        names.push((i, file));
    }
    let listed: Vec<Listed> = names.iter().map(|(i, _)| songs[*i].clone()).collect();
    let m3u = crate::playlists::m3u(&listed, |n, _| names[n].1.clone());
    zip.start_file(format!("{folder}/{folder}.m3u8"), SimpleFileOptions::default().compression_method(CompressionMethod::Stored))?;
    zip.write_all(m3u.as_bytes())?;
    let mut out = zip.finish()?.into_inner();
    out.flush()?;
    Ok(())
}

/// `Content-Disposition` for a file name, with the UTF-8 form as well.
pub fn disposition(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            encoded.push(char::from(b));
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(artist: &str, title: &str, path: &str) -> Listed {
        Listed {
            id: 1,
            seconds: 1,
            artist: artist.into(),
            title: title.into(),
            album: String::new(),
            library: "Music".into(),
            path: path.into(),
            full_path: format!("/m/{path}"),
            size: 1,
        }
    }

    #[test]
    fn names_of_files() {
        assert_eq!(file_name(Some(7), &song("AC/DC", "Back: in Black?", "a/b.FLAC"), 3), "007 - AC-DC - Back - in Black_.flac");
        assert_eq!(file_name(None, &song("", "", "x/Some File.mp3"), 2), "Some File.mp3");
        assert!(file_name(Some(1), &song("é".repeat(200).as_str(), "t", "a.mp3"), 2).len() < 200);
    }

    #[test]
    fn dispositions() {
        assert_eq!(disposition("Run – 1.zip"), "attachment; filename=\"Run _ 1.zip\"; filename*=UTF-8''Run%20%E2%80%93%201.zip");
    }
}
