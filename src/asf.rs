//! Writing tags into WMA (ASF) files, which `lofty` cannot. Only the
//! header at the front is rebuilt: the Content Description object (title,
//! artist, comment) and the Extended Content Description object (the
//! `WM/…` attributes) get the new values; every other object, attribute
//! and the audio after the header stay byte for byte as they were. The
//! File Properties object's file size is set to the new length.
//!
//! Refused: protected (DRM) files, and files keeping one of the edited
//! names in the Metadata or Metadata Library objects (readers would see
//! two values).

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

const HEADER: [u8; 16] = guid(0x75B2_2630, 0x668E, 0x11CF, [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
const FILE_PROPERTIES: [u8; 16] = guid(0x8CAB_DCA1, 0xA947, 0x11CF, [0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65]);
const CONTENT: [u8; 16] = guid(0x75B2_2633, 0x668E, 0x11CF, [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
const EXTENDED: [u8; 16] = guid(0xD2D0_A440, 0xE307, 0x11D2, [0x97, 0xF0, 0x00, 0xA0, 0xC9, 0x5E, 0xA8, 0x50]);
const HEADER_EXTENSION: [u8; 16] = guid(0x5FBF_03B5, 0xA92E, 0x11CF, [0x8E, 0xE3, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65]);
const METADATA: [u8; 16] = guid(0xC5F8_CBEA, 0x5BAF, 0x4877, [0x84, 0x67, 0xAA, 0x8C, 0x44, 0xFA, 0x4C, 0xCA]);
const METADATA_LIBRARY: [u8; 16] = guid(0x4423_1C94, 0x9498, 0x49D1, [0xA1, 0x41, 0x1D, 0x13, 0x4E, 0x45, 0x70, 0x54]);
const ENCRYPTION: [u8; 16] = guid(0x2211_B3FB, 0xBD23, 0x11D2, [0xB4, 0xB7, 0x00, 0xC0, 0x4F, 0xB0, 0xD7, 0xDF]);
const EXTENDED_ENCRYPTION: [u8; 16] = guid(0x298A_E614, 0x2622, 0x4C17, [0xB9, 0x35, 0xDA, 0xE0, 0x7E, 0xE9, 0x28, 0x9C]);

/// A GUID as ASF stores it (the first three parts little-endian).
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

/// Whether the file is ASF (WMA, WMV), by its first bytes.
pub fn is_asf(path: &Path) -> bool {
    let mut head = [0u8; 16];
    std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head == HEADER
}

/// Where each edited field goes: in the Content Description object, or
/// as an extended attribute (with the older names it replaces).
enum Place {
    Content(usize),
    Attribute(&'static str, &'static [&'static str]),
}

fn place(field: &str) -> Option<Place> {
    use Place::{Attribute, Content};
    Some(match field {
        "title" => Content(0),
        "artist" => Content(1),
        "comment" => Content(3),
        "album" => Attribute("WM/AlbumTitle", &[]),
        "album_artist" => Attribute("WM/AlbumArtist", &[]),
        "composer" => Attribute("WM/Composer", &[]),
        "genre" => Attribute("WM/Genre", &["WM/GenreID"]),
        "year" => Attribute("WM/Year", &[]),
        // WM/Track is the old, counted-from-0 number.
        "track_no" => Attribute("WM/TrackNumber", &["WM/Track"]),
        "track_total" => Attribute("TotalTracks", &[]),
        "compilation" => Attribute("WM/IsCompilation", &[]),
        "mb_recording_id" => Attribute("MusicBrainz/Track Id", &[]),
        "mb_track_id" => Attribute("MusicBrainz/Release Track Id", &[]),
        "mb_album_id" => Attribute("MusicBrainz/Album Id", &[]),
        "mb_artist_id" => Attribute("MusicBrainz/Artist Id", &[]),
        "mb_album_artist_id" => Attribute("MusicBrainz/Album Artist Id", &[]),
        _ => return None,
    })
}

/// One object of the header: its GUID and body (after GUID and size).
struct Object {
    id: [u8; 16],
    body: Vec<u8>,
}

/// An extended attribute: name, type and value as stored.
struct Attr {
    name: String,
    kind: u16,
    value: Vec<u8>,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(at..at + 2).context("the header is cut short")?.try_into()?))
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).context("the header is cut short")?.try_into()?))
}
fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(b.get(at..at + 8).context("the header is cut short")?.try_into()?))
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}
fn from_utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
}

fn objects(b: &[u8]) -> Result<Vec<Object>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let id: [u8; 16] = b.get(at..at + 16).context("the header is cut short")?.try_into()?;
        let size = usize::try_from(u64_at(b, at + 16)?)?;
        ensure!(size >= 24 && at + size <= b.len(), "an object in the header has a wrong size");
        out.push(Object { id, body: b[at + 24..at + size].to_vec() });
        at += size;
    }
    Ok(out)
}

fn put(out: &mut Vec<u8>, o: &Object) {
    out.extend_from_slice(&o.id);
    out.extend_from_slice(&(o.body.len() as u64 + 24).to_le_bytes());
    out.extend_from_slice(&o.body);
}

fn read_content(body: &[u8]) -> Result<[String; 5]> {
    let mut lens = [0usize; 5];
    for (i, l) in lens.iter_mut().enumerate() {
        *l = usize::from(u16_at(body, i * 2)?);
    }
    let mut at = 10;
    let mut out: [String; 5] = Default::default();
    for (i, l) in lens.iter().enumerate() {
        out[i] = from_utf16(body.get(at..at + l).context("the description is cut short")?);
        at += l;
    }
    Ok(out)
}

fn write_content(fields: &[String; 5]) -> Result<Vec<u8>> {
    let texts: Vec<Vec<u8>> = fields.iter().map(|f| if f.is_empty() { Vec::new() } else { utf16(f) }).collect();
    let mut out = Vec::new();
    for t in &texts {
        out.extend_from_slice(&u16::try_from(t.len()).context("a value is too long")?.to_le_bytes());
    }
    for t in &texts {
        out.extend_from_slice(t);
    }
    Ok(out)
}

fn read_attrs(body: &[u8]) -> Result<Vec<Attr>> {
    let count = u16_at(body, 0)?;
    let mut at = 2;
    let mut out = Vec::new();
    for _ in 0..count {
        let name_len = usize::from(u16_at(body, at)?);
        let name = from_utf16(body.get(at + 2..at + 2 + name_len).context("an attribute is cut short")?);
        at += 2 + name_len;
        let kind = u16_at(body, at)?;
        let len = usize::from(u16_at(body, at + 2)?);
        let value = body.get(at + 4..at + 4 + len).context("an attribute is cut short")?.to_vec();
        at += 4 + len;
        out.push(Attr { name, kind, value });
    }
    Ok(out)
}

fn write_attrs(attrs: &[Attr]) -> Result<Vec<u8>> {
    let mut out = u16::try_from(attrs.len()).context("too many attributes")?.to_le_bytes().to_vec();
    for a in attrs {
        let name = utf16(&a.name);
        out.extend_from_slice(&u16::try_from(name.len())?.to_le_bytes());
        out.extend_from_slice(&name);
        out.extend_from_slice(&a.kind.to_le_bytes());
        out.extend_from_slice(&u16::try_from(a.value.len()).context("a value is too long")?.to_le_bytes());
        out.extend_from_slice(&a.value);
    }
    Ok(out)
}

/// The names kept in the Metadata and Metadata Library objects.
fn library_names(extension: &[u8]) -> Result<Vec<String>> {
    // Reserved GUID (16), reserved u16, data size u32, then objects.
    let mut names = Vec::new();
    for o in objects(extension.get(22..).context("the header extension is cut short")?)? {
        if o.id != METADATA && o.id != METADATA_LIBRARY {
            continue;
        }
        let count = u16_at(&o.body, 0)?;
        let mut at = 2;
        for _ in 0..count {
            let name_len = usize::from(u16_at(&o.body, at + 4)?);
            let data_len = usize::try_from(u32_at(&o.body, at + 8)?)?;
            names.push(from_utf16(o.body.get(at + 12..at + 12 + name_len).context("a metadata record is cut short")?));
            at += 12 + name_len + data_len;
        }
    }
    Ok(names)
}

/// Can tags be written into this file (and why not)?
pub fn writable(path: &Path) -> Result<()> {
    let (objects, _) = header(path)?;
    if objects.iter().any(|o| o.id == ENCRYPTION || o.id == EXTENDED_ENCRYPTION) {
        bail!("it is protected (DRM), so its tags cannot be written");
    }
    Ok(())
}

/// The header's objects, and where the header ends.
fn header(path: &Path) -> Result<(Vec<Object>, usize)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut top = [0u8; 30];
    f.read_exact(&mut top).context("not a WMA file")?;
    ensure!(top[..16] == HEADER, "not a WMA file");
    let size = usize::try_from(u64_at(&top, 16)?)?;
    ensure!((30..64 << 20).contains(&size), "the header has a wrong size");
    let mut rest = vec![0u8; size - 30];
    f.read_exact(&mut rest).context("the header is cut short")?;
    Ok((objects(&rest)?, size))
}

/// Writes `set` (checked fields, a null taking a field out) into the file
/// in place. Meant for the copy being edited, never the original.
pub fn write(path: &Path, set: &Map<String, Value>) -> Result<()> {
    writable(path)?;
    let (mut objs, header_len) = header(path)?;
    let data = std::fs::read(path)?;
    let tail = &data[header_len..];

    let mut content = match objs.iter().find(|o| o.id == CONTENT) {
        Some(o) => read_content(&o.body)?,
        None => Default::default(),
    };
    let mut attrs = match objs.iter().find(|o| o.id == EXTENDED) {
        Some(o) => read_attrs(&o.body)?,
        None => Vec::new(),
    };
    let elsewhere = match objs.iter().find(|o| o.id == HEADER_EXTENSION) {
        Some(o) => library_names(&o.body)?,
        None => Vec::new(),
    };

    let mut disc = None;
    for (field, value) in set {
        if field == "disc_no" || field == "disc_total" {
            disc = Some(());
            continue;
        }
        let Some(place) = place(field) else { bail!("{field} cannot be written into a WMA file") };
        match place {
            Place::Content(i) => {
                content[i] = value.as_str().map(str::to_string).unwrap_or_default();
                // Some writers (ffmpeg) keep these as attributes too.
                let alias = ["Title", "Author", "Copyright", "Description", "Rating"][i];
                attrs.retain(|a| !a.name.eq_ignore_ascii_case(alias));
            }
            Place::Attribute(name, older) => {
                if elsewhere.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    bail!("its {name} is kept where Aoede does not write");
                }
                attrs.retain(|a| !a.name.eq_ignore_ascii_case(name) && !older.iter().any(|o| a.name.eq_ignore_ascii_case(o)));
                let text = match value {
                    Value::Null | Value::Bool(false) => None,
                    Value::Bool(true) => Some("1".to_string()),
                    Value::String(s) => Some(s.clone()),
                    v => Some(v.to_string()),
                };
                if let Some(text) = text {
                    attrs.push(Attr { name: name.to_string(), kind: 0, value: utf16(&text) });
                }
            }
        }
    }
    // Disc: "n/m", one attribute for both numbers.
    if disc.is_some() {
        if elsewhere.iter().any(|n| n.eq_ignore_ascii_case("WM/PartOfSet")) {
            bail!("its WM/PartOfSet is kept where Aoede does not write");
        }
        let now = attrs.iter().find(|a| a.name.eq_ignore_ascii_case("WM/PartOfSet")).map(|a| from_utf16(&a.value)).unwrap_or_default();
        let (mut no, mut total) = match now.split_once('/') {
            Some((a, b)) => (a.trim().parse::<i64>().ok(), b.trim().parse::<i64>().ok()),
            None => (now.trim().parse::<i64>().ok(), None),
        };
        if let Some(v) = set.get("disc_no") {
            no = v.as_i64();
        }
        if let Some(v) = set.get("disc_total") {
            total = v.as_i64();
        }
        attrs.retain(|a| !a.name.eq_ignore_ascii_case("WM/PartOfSet"));
        let text = match (no, total) {
            (Some(n), Some(t)) => Some(format!("{n}/{t}")),
            (Some(n), None) => Some(n.to_string()),
            (None, Some(t)) => Some(format!("0/{t}")),
            (None, None) => None,
        };
        if let Some(text) = text {
            attrs.push(Attr { name: "WM/PartOfSet".into(), kind: 0, value: utf16(&text) });
        }
    }

    let content_body = write_content(&content)?;
    let attrs_body = write_attrs(&attrs)?;
    for (id, body) in [(CONTENT, content_body), (EXTENDED, attrs_body)] {
        match objs.iter_mut().find(|o| o.id == id) {
            Some(o) => o.body = body,
            None => objs.push(Object { id, body }),
        }
    }
    let mut inner = Vec::new();
    for o in &objs {
        put(&mut inner, o);
    }
    let new_header_len = inner.len() + 30;
    let total = (new_header_len + tail.len()) as u64;
    // The File Properties object's file size (after its file id).
    let mut at = 0;
    for o in &objs {
        if o.id == FILE_PROPERTIES {
            inner[at + 24 + 16..at + 24 + 24].copy_from_slice(&total.to_le_bytes());
        }
        at += o.body.len() + 24;
    }
    let mut out = Vec::with_capacity(new_header_len + tail.len());
    out.extend_from_slice(&HEADER);
    out.extend_from_slice(&(new_header_len as u64).to_le_bytes());
    out.extend_from_slice(&u32::try_from(objs.len())?.to_le_bytes());
    out.extend_from_slice(&data[28..30]);
    out.extend_from_slice(&inner);
    out.extend_from_slice(tail);
    std::fs::write(path, out).context("writing the tags")?;
    Ok(())
}
