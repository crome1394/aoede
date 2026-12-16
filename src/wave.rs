//! Waveforms for the seek bar.
//!
//! ffmpeg decodes the song to 4,000 samples a second of mono; every tenth
//! of a second becomes one loudness value (RMS), and those are gathered
//! into `BARS` bars, each the loudest tenth within it, scaled so the
//! loudest bar is 255. Kept in the `waves` table with the file's time, so
//! a song is decoded for this once; a changed file is measured again.
//!
//! Made when first asked for, or ahead of time by a scan of a library
//! with waveforms switched on (`scan`), at the lowest CPU priority.
//! Files are only ever opened for reading.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

pub const BARS: usize = 1000;
const RATE: usize = 4000;
const CHUNK: usize = RATE / 10;

/// A track's file, its time, and its waveform if one is kept for that time.
pub struct Stored {
    pub file: PathBuf,
    pub mtime: i64,
    pub bars: Option<Vec<u8>>,
}

pub fn stored(conn: &Connection, track: i64) -> Result<Option<Stored>> {
    Ok(conn
        .query_row(
            "SELECT l.path, t.path, t.mtime, w.bars FROM tracks t JOIN libraries l ON l.id = t.library_id
             LEFT JOIN waves w ON w.track_id = t.id AND w.mtime = t.mtime
             WHERE t.id = ?1 AND t.status = 'ok'",
            [track],
            |r| {
                Ok(Stored {
                    file: PathBuf::from(r.get::<_, String>(0)?).join(r.get::<_, String>(1)?),
                    mtime: r.get(2)?,
                    bars: r.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn save(conn: &Connection, track: i64, mtime: i64, bars: &[u8]) -> Result<()> {
    conn.execute(
        "INSERT INTO waves (track_id, mtime, bars) VALUES (?1, ?2, ?3)
         ON CONFLICT (track_id) DO UPDATE SET mtime = excluded.mtime, bars = excluded.bars",
        params![track, mtime, bars],
    )?;
    Ok(())
}

/// Tracks of a library without a current waveform, for a scan to fill in.
pub fn missing(conn: &Connection, library: i64) -> Result<Vec<(i64, PathBuf, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, l.path, t.path, t.mtime FROM tracks t JOIN libraries l ON l.id = t.library_id
         LEFT JOIN waves w ON w.track_id = t.id AND w.mtime = t.mtime
         WHERE t.library_id = ?1 AND t.status = 'ok' AND w.track_id IS NULL ORDER BY t.id",
    )?;
    let rows = stmt
        .query_map([library], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?).join(r.get::<_, String>(2)?), r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Decodes the file and measures it. Blocking: call from a blocking thread.
/// `gently` runs ffmpeg at the lowest CPU priority, for scans.
pub fn measure(file: &Path, gently: bool) -> Result<Vec<u8>> {
    let mut cmd = if gently {
        let mut c = Command::new("nice");
        c.args(["-n", "19", "ffmpeg"]);
        c
    } else {
        Command::new("ffmpeg")
    };
    let mut child = cmd
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(file)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot run ffmpeg")?;
    let mut out = child.stdout.take().context("no output from ffmpeg")?;
    let mut levels = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry: Option<u8> = None;
    let (mut sum, mut n) = (0f64, 0usize);
    loop {
        let read = match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        };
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
    let status = child.wait()?;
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
