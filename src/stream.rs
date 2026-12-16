//! Sending music to the browser.
//!
//! A file the browser can play is sent as it is, with byte ranges, so
//! seeking anywhere in a two-hour mix is instant. Anything else is
//! converted on the fly by ffmpeg: lossless sources (ALAC, APE, AIFF,
//! `WavPack`) to FLAC, so nothing is lost, and lossy ones (WMA and the like)
//! to 320 kbit/s MP3. A converted stream cannot seek by bytes; the player
//! asks for a new one starting at a time instead (`?start=`).
//!
//! A browser can also ask for every song as 128 kbit/s Opus
//! (`?quality=saver`), for listening away from home on a slow or metered
//! connection.
//! Files are only ever opened for reading.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};

use anyhow::{Context, Result};
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;

/// How a track reaches the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// The file itself.
    Direct,
    /// Converted to FLAC (the source is lossless).
    Flac,
    /// Converted to MP3 (the source is lossy).
    Mp3,
    /// Converted to 128 kbit/s Opus, to save data.
    Opus,
}

impl Delivery {
    pub fn converted(self) -> bool {
        self != Self::Direct
    }
}

/// The file behind a track, as far as playing it goes.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub format: String,
    pub duration_ms: Option<i64>,
}

pub fn locate(conn: &Connection, track: i64) -> Result<Option<Source>> {
    Ok(conn
        .query_row(
            "SELECT l.path, t.path, coalesce(t.format, ''), t.duration_ms
             FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.id = ?1 AND t.status = 'ok'",
            [track],
            |r| {
                Ok(Source {
                    path: PathBuf::from(r.get::<_, String>(0)?).join(r.get::<_, String>(1)?),
                    format: r.get(2)?,
                    duration_ms: r.get(3)?,
                })
            },
        )
        .optional()?)
}

/// Decides how a file is sent. MP4 files are looked into, since the same
/// container holds AAC (which browsers play) or ALAC (which most don't).
pub async fn delivery(src: &Source, saver: bool) -> Delivery {
    if saver {
        return Delivery::Opus;
    }
    match src.format.as_str() {
        "mpeg" | "mp3" | "flac" | "vorbis" | "opus" | "wav" | "aac" | "ogg" => Delivery::Direct,
        "mp4" | "mov" => match audio_codec(&src.path).await.as_deref() {
            Some("aac") => Delivery::Direct,
            Some("alac") => Delivery::Flac,
            _ => Delivery::Mp3,
        },
        "aiff" | "ape" | "wavpack" => Delivery::Flac,
        _ => Delivery::Mp3,
    }
}

async fn audio_codec(path: &Path) -> Option<String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .await
        .ok()?;
    let codec = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!codec.is_empty()).then_some(codec)
}

fn mime(format: &str, path: &Path) -> &'static str {
    match format {
        "mpeg" | "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "vorbis" | "opus" | "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "mp4" | "mov" => "audio/mp4",
        _ => mime_guess::from_path(path).first_raw().unwrap_or("application/octet-stream"),
    }
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` → the inclusive range within `len`.
pub fn parse_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    // Only one range; browsers never ask for more when playing.
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (len.saturating_sub(n), len - 1)
        }
        (a, "") => (a.parse().ok()?, len - 1),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(len - 1)),
    };
    (start <= end && start < len).then_some((start, end))
}

/// The file itself, honouring a `Range` header.
pub async fn send_file(src: &Source, headers: &HeaderMap) -> Result<Response> {
    let mut file = tokio::fs::File::open(&src.path).await.with_context(|| format!("opening {}", src.path.display()))?;
    let len = file.metadata().await?.len();
    let mime = mime(&src.format, &src.path);
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let (status, start, end) = match range {
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(r) => match parse_range(r, len) {
            Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
            None => {
                return Ok((StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{len}"))]).into_response());
            }
        },
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    file.seek(SeekFrom::Start(start)).await?;
    let body = Body::from_stream(ReaderStream::with_capacity(file.take(count), 64 * 1024));
    let mut res = (
        status,
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_LENGTH, count.to_string()),
            (header::CACHE_CONTROL, "private, no-cache".to_string()),
        ],
        body,
    )
        .into_response();
    if status == StatusCode::PARTIAL_CONTENT {
        res.headers_mut().insert(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}").parse()?);
    }
    Ok(res)
}

/// At most this many conversions run at once, so a few browser tabs
/// cannot load the container's processors fully.
pub fn conversion_slots() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(3))
}

/// ffmpeg's output while it runs. Dropping it (the browser stopped
/// listening) ends ffmpeg and frees the slot.
struct Converting {
    child: Option<Child>,
    out: ChildStdout,
    _slot: OwnedSemaphorePermit,
}

impl Drop for Converting {
    fn drop(&mut self) {
        // Ends ffmpeg and waits for it, so it does not linger as a zombie
        // process (tokio's kill_on_drop kills but reaps only eventually).
        if let Some(mut child) = self.child.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                let _ = child.kill().await;
            });
        }
    }
}

impl AsyncRead for Converting {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.out).poll_read(cx, buf)
    }
}

/// The ffmpeg arguments for a conversion starting at `start` seconds.
pub fn ffmpeg_args(path: &Path, to: Delivery, start: f64) -> Vec<String> {
    let mut args: Vec<String> = ["-nostdin", "-v", "error"].iter().map(ToString::to_string).collect();
    if start > 0.0 {
        args.extend(["-ss".into(), format!("{start:.3}")]);
    }
    args.extend(["-i".into(), path.to_string_lossy().into_owned()]);
    args.extend(["-map", "0:a:0", "-vn", "-map_metadata", "-1"].iter().map(ToString::to_string));
    match to {
        Delivery::Flac => args.extend(["-c:a", "flac", "-f", "flac"].iter().map(ToString::to_string)),
        Delivery::Opus => args.extend(["-c:a", "libopus", "-b:a", "128k", "-f", "webm"].iter().map(ToString::to_string)),
        _ => args.extend(["-c:a", "libmp3lame", "-b:a", "320k", "-f", "mp3"].iter().map(ToString::to_string)),
    }
    args.push("pipe:1".into());
    args
}

/// A converted stream from `start` seconds.
pub async fn send_converted(src: &Source, to: Delivery, start: f64, slots: Arc<Semaphore>) -> Result<Response> {
    let Ok(slot) = slots.try_acquire_owned() else {
        return Ok((StatusCode::SERVICE_UNAVAILABLE, "Too many songs are being converted at once; try again shortly").into_response());
    };
    let mut child = Command::new("ffmpeg")
        .args(ffmpeg_args(&src.path, to, start))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("cannot run ffmpeg")?;
    let out = child.stdout.take().context("no output from ffmpeg")?;
    let mime = match to {
        Delivery::Flac => "audio/flac",
        Delivery::Opus => "audio/webm",
        _ => "audio/mpeg",
    };
    let body = Body::from_stream(ReaderStream::with_capacity(Converting { child: Some(child), out, _slot: slot }, 64 * 1024));
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-store")], body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=5-1", 100), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 100), None);
        assert_eq!(parse_range("items=0-1", 100), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
    }

    #[test]
    fn conversion_arguments() {
        let a = ffmpeg_args(Path::new("/m/a b.wma"), Delivery::Mp3, 12.5);
        assert_eq!(&a[3..6], ["-ss", "12.500", "-i"]);
        assert!(a.contains(&"/m/a b.wma".to_string()) && a.contains(&"libmp3lame".to_string()));
        let f = ffmpeg_args(Path::new("/m/x.m4a"), Delivery::Flac, 0.0);
        assert!(!f.contains(&"-ss".to_string()) && f.contains(&"flac".to_string()));
        assert_eq!(f.last().map(String::as_str), Some("pipe:1"));
        let o = ffmpeg_args(Path::new("/m/x.flac"), Delivery::Opus, 0.0);
        assert!(o.contains(&"libopus".to_string()) && o.contains(&"webm".to_string()));
    }
}
