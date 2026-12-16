//! Album art: a small JPEG made from a track's embedded front cover, or else
//! its folder's picture, cached under the data folder. Music files are
//! only read.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use image::{ImageReader, Limits};
use lofty::config::ParseOptions;
use lofty::picture::PictureType;
use lofty::prelude::*;
use lofty::probe::Probe;
use rusqlite::{Connection, OptionalExtension, params};

/// Sizes handed out; anything asked for is rounded up to one of these.
pub const SIZES: &[u32] = &[64, 200, 400, 600];

/// Largest picture file read from a folder.
const MAX_SOURCE: u64 = 30 * 1024 * 1024;

pub fn size_for(asked: u32) -> u32 {
    SIZES.iter().copied().find(|s| *s >= asked).unwrap_or(SIZES[SIZES.len() - 1])
}

pub struct Source {
    file: PathBuf,
    has_art: bool,
    folder_cover: Option<PathBuf>,
    mtime: i64,
}

/// Where a track's picture could come from; read under the database lock,
/// so the slow part (`thumbnail`) can run without it.
pub fn locate(conn: &Connection, track: i64) -> Result<Option<Source>> {
    Ok(conn
        .query_row(
            "SELECT l.path, t.path, t.folder, t.has_art, t.mtime, f.cover
             FROM tracks t JOIN libraries l ON l.id = t.library_id
             LEFT JOIN folders f ON f.library_id = t.library_id AND f.path = t.folder
             WHERE t.id = ?1 AND t.status = 'ok'",
            params![track],
            |r| {
                let root = PathBuf::from(r.get::<_, String>(0)?);
                let folder: String = r.get(2)?;
                let cover: Option<String> = r.get(5)?;
                Ok(Source {
                    file: root.join(r.get::<_, String>(1)?),
                    has_art: r.get(3)?,
                    mtime: r.get(4)?,
                    folder_cover: cover.map(|c| root.join(&folder).join(c)),
                })
            },
        )
        .optional()?)
}

/// The cached thumbnail for a track's picture, made if need be. `None`
/// when the track has no picture at all.
pub fn thumbnail(src: &Source, cache: &Path, track: i64, size: u32) -> Result<Option<PathBuf>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let size = size_for(size);
    // The file's time is part of the name: a changed file gets a new picture.
    let cached = cache.join(format!("{track}-{}-{size}.jpg", src.mtime));
    if cached.exists() {
        return Ok(Some(cached));
    }
    let Some(bytes) = picture_bytes(src)? else { return Ok(None) };
    let jpeg = shrink(&bytes, size)?;
    std::fs::create_dir_all(cache)?;
    let tmp = cache.join(format!(".{track}-{size}.{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, jpeg)?;
    std::fs::rename(&tmp, &cached)?;
    Ok(Some(cached))
}

fn picture_bytes(src: &Source) -> Result<Option<Vec<u8>>> {
    if src.has_art
        && let Ok(probe) = Probe::open(&src.file)
        && let Ok(tagged) = probe.options(ParseOptions::new().read_properties(false)).read()
    {
        let pictures: Vec<_> = tagged.tags().iter().flat_map(lofty::tag::Tag::pictures).collect();
        let best = pictures.iter().find(|p| p.pic_type() == PictureType::CoverFront).or_else(|| pictures.first());
        if let Some(p) = best {
            return Ok(Some(p.data().to_vec()));
        }
    }
    if let Some(cover) = &src.folder_cover {
        let len = std::fs::metadata(cover).with_context(|| format!("reading {}", cover.display()))?.len();
        if len > MAX_SOURCE {
            bail!("{} is too large for a cover ({len} bytes)", cover.display());
        }
        return Ok(Some(std::fs::read(cover)?));
    }
    Ok(None)
}

/// Decodes a picture (with limits, since it comes from a file anyone could
/// have made) and returns it as a JPEG no larger than `size` square.
pub fn shrink(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits);
    let img = reader.decode().context("not a picture this server can read")?;
    let small = img.thumbnail(size, size).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&small)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_round_up() {
        assert_eq!((size_for(1), size_for(64), size_for(65), size_for(5000)), (64, 64, 200, 600));
    }

    #[test]
    fn shrinks_and_refuses_junk() {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(800, 400, image::Rgb([200, 30, 90]))
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let jpeg = shrink(&png, 200).unwrap();
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (200, 100));
        assert!(shrink(b"not a picture", 200).is_err());
    }
}
