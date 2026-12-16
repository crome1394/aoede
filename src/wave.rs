//! Waveforms for the seek bar.
//!
//! ffmpeg decodes the song to 4,000 samples a second of mono; every tenth
//! of a second becomes one loudness value (RMS), and those are gathered
//! into `BARS` bars, each the loudest tenth within it, scaled so the
//! loudest bar is 255. The result is cached beside the art
//! (`AOEDE_DATA/waves/{track}-{mtime}.bin`, `BARS` bytes), so a song is
//! decoded for this once; a changed file gets a new name.
//! Files are only ever opened for reading.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub const BARS: usize = 1000;
const RATE: usize = 4000;
const CHUNK: usize = RATE / 10;

/// The file behind a track and its time, read under the database lock.
pub fn locate(conn: &Connection, track: i64) -> Result<Option<(PathBuf, i64)>> {
    Ok(conn
        .query_row(
            "SELECT l.path, t.path, t.mtime FROM tracks t JOIN libraries l ON l.id = t.library_id
             WHERE t.id = ?1 AND t.status = 'ok'",
            [track],
            |r| Ok((PathBuf::from(r.get::<_, String>(0)?).join(r.get::<_, String>(1)?), r.get(2)?)),
        )
        .optional()?)
}

/// The cached waveform's file, made if need be.
pub async fn get(file: &Path, mtime: i64, cache: &Path, track: i64) -> Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let cached = cache.join(format!("{track}-{mtime}.bin"));
    if tokio::fs::try_exists(&cached).await.unwrap_or(false) {
        return Ok(cached);
    }
    let bars = measure(file).await?;
    tokio::fs::create_dir_all(cache).await?;
    // Written aside and renamed, so a half-written file is never served.
    let tmp = cache.join(format!(".{track}-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    tokio::fs::write(&tmp, &bars).await?;
    tokio::fs::rename(&tmp, &cached).await?;
    Ok(cached)
}

async fn measure(file: &Path) -> Result<Vec<u8>> {
    let mut child = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(file)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("cannot run ffmpeg")?;
    let mut out = child.stdout.take().context("no output from ffmpeg")?;
    let mut levels = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry: Option<u8> = None;
    let (mut sum, mut n) = (0f64, 0usize);
    loop {
        let read = out.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        let mut bytes = &buf[..read];
        // A sample can be split between two reads.
        if let Some(lo) = carry.take() {
            let s = f64::from(i16::from_le_bytes([lo, bytes[0]]));
            sum += s * s;
            n += 1;
            bytes = &bytes[1..];
        }
        let (pairs, rest) = bytes.as_chunks::<2>();
        for p in pairs {
            let s = f64::from(i16::from_le_bytes(*p));
            sum += s * s;
            n += 1;
            if n == CHUNK {
                levels.push((sum / CHUNK as f64).sqrt());
                (sum, n) = (0.0, 0);
            }
        }
        carry = rest.first().copied();
    }
    if n > 0 {
        levels.push((sum / n as f64).sqrt());
    }
    let status = child.wait().await?;
    if levels.is_empty() {
        bail!("no sound decoded ({status})");
    }
    Ok(bars(&levels))
}

/// `BARS` values from any number of levels, the loudest scaled to 255.
pub fn bars(levels: &[f64]) -> Vec<u8> {
    let peaks: Vec<f64> = (0..BARS)
        .map(|b| {
            let from = b * levels.len() / BARS;
            let to = ((b + 1) * levels.len() / BARS).max(from + 1).min(levels.len());
            levels[from.min(levels.len() - 1)..to].iter().copied().fold(0.0, f64::max)
        })
        .collect();
    let top = peaks.iter().copied().fold(0.0, f64::max);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    peaks.iter().map(|p| if top > 0.0 { (p / top * 255.0).round() as u8 } else { 0 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_from_few_and_many_levels() {
        let few = bars(&[1.0, 2.0, 4.0]);
        assert_eq!(few.len(), BARS);
        assert_eq!((few[0], few[BARS - 1]), (64, 255));
        let many: Vec<f64> = (0..10_000).map(f64::from).collect();
        let b = bars(&many);
        assert_eq!((b.len(), b[BARS - 1]), (BARS, 255));
        assert!(b.windows(2).all(|w| w[0] <= w[1]));
        assert!(bars(&[0.0, 0.0]).iter().all(|&x| x == 0));
    }
}
