//! Volume levelling (step 9): how much to turn each song up or down so
//! songs play equally loud, the way ReplayGain does.
//!
//! A song's own ReplayGain tags are used when it has them. Otherwise the
//! loudness the file check measured (EBU R128) is turned into a gain
//! towards ReplayGain 2's reference of -18 LUFS. An album's gain keeps the
//! loudness differences between its songs: it comes from the album's
//! tags, or, when every song of the album (in its folder) was measured,
//! from their loudness averaged by energy over their lengths.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

/// ReplayGain 2's reference loudness.
pub const REFERENCE_LUFS: f64 = -18.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Gain {
    /// Decibels to add; peaks are linear (1.0 = full scale).
    pub track: Option<f64>,
    pub track_peak: Option<f64>,
    pub album: Option<f64>,
    pub album_peak: Option<f64>,
    /// `tags` or `measured`.
    pub source: Option<&'static str>,
}

/// Loudness of songs played one after another: the energy average.
pub fn combined(parts: &[(f64, f64)]) -> Option<f64> {
    let total: f64 = parts.iter().map(|(_, len)| len).sum();
    if total <= 0.0 {
        return None;
    }
    let energy: f64 = parts.iter().map(|(lufs, len)| len * 10f64.powf(lufs / 10.0)).sum::<f64>() / total;
    (energy > 0.0).then(|| 10.0 * energy.log10())
}

pub fn of(conn: &Connection, track: i64) -> Result<Gain> {
    type Row = (Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>, i64, String, String);
    let row: Option<Row> = conn
        .query_row(
            "SELECT t.rg_track_gain, t.rg_track_peak, t.rg_album_gain, t.rg_album_peak, c.loudness, c.peak,
                    t.library_id, t.folder, coalesce(t.album_key, '')
             FROM tracks t LEFT JOIN track_checks c ON c.track_id = t.id AND c.mtime = t.mtime WHERE t.id = ?1",
            [track],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )
        .optional()?;
    let Some((tg, tp, ag, ap, loud, peak, library, folder, album)) = row else { return Ok(Gain::default()) };
    if tg.is_some() {
        return Ok(Gain { track: tg, track_peak: tp, album: ag.or(tg), album_peak: ap.or(tp), source: Some("tags") });
    }
    let Some(loud) = loud else { return Ok(Gain::default()) };
    let mut gain = Gain { track: Some(REFERENCE_LUFS - loud), track_peak: peak, album: None, album_peak: None, source: Some("measured") };
    if !album.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT c.loudness, coalesce(t.duration_ms, 0), c.peak FROM tracks t
             LEFT JOIN track_checks c ON c.track_id = t.id AND c.mtime = t.mtime
             WHERE t.library_id = ?1 AND t.folder = ?2 AND t.album_key = ?3 AND t.status = 'ok'",
        )?;
        let songs: Vec<(Option<f64>, i64, Option<f64>)> =
            stmt.query_map(rusqlite::params![library, folder, album], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        if songs.iter().all(|s| s.0.is_some()) {
            #[allow(clippy::cast_precision_loss)]
            let parts: Vec<(f64, f64)> = songs.iter().filter_map(|s| Some((s.0?, s.1 as f64))).collect();
            gain.album = combined(&parts).map(|l| REFERENCE_LUFS - l);
            gain.album_peak = songs.iter().filter_map(|s| s.2).reduce(f64::max);
        }
    }
    Ok(gain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_average() {
        // Two equal halves at the same loudness: that loudness.
        assert!((combined(&[(-14.0, 100.0), (-14.0, 100.0)]).unwrap() + 14.0).abs() < 1e-9);
        // A loud and a quiet song: nearer the loud one (energy, not decibels).
        let l = combined(&[(-10.0, 100.0), (-30.0, 100.0)]).unwrap();
        assert!(l > -14.0 && l < -12.0, "{l}");
        assert_eq!(combined(&[]), None);
    }
}
