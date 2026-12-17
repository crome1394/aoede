//! Everything known about one track, for the info window: every stored
//! column, where the file is, what the file system says about it now, and
//! what ffprobe finds in it (codec, container, encoder).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};
use tokio::process::Command;

/// The stored columns and the file's full path, read under the database lock.
pub fn stored(conn: &Connection, track: i64) -> Result<Option<(Map<String, Value>, PathBuf)>> {
    let mut stmt = conn.prepare(
        "SELECT t.*, l.name AS library_name, l.path AS library_path
         FROM tracks t JOIN libraries l ON l.id = t.library_id WHERE t.id = ?1",
    )?;
    let names: Vec<String> = stmt.column_names().map(ToString::to_string).collect();
    let mut rows = stmt.query([track])?;
    let Some(row) = rows.next()? else { return Ok(None) };
    let mut map = Map::new();
    for (i, name) in names.iter().enumerate() {
        let v = match row.get_ref(i)? {
            rusqlite::types::ValueRef::Null | rusqlite::types::ValueRef::Blob(_) => Value::Null,
            rusqlite::types::ValueRef::Integer(n) => json!(n),
            rusqlite::types::ValueRef::Real(f) => json!(f),
            rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        };
        map.insert(name.clone(), v);
    }
    drop(rows);
    // The gain volume levelling uses, and the damage check's verdict.
    map.insert("level".into(), json!(crate::levels::of(conn, track)?));
    let check: Option<(bool, Option<String>)> = conn
        .query_row(
            "SELECT c.ok, c.problem FROM track_checks c JOIN tracks t ON t.id = c.track_id AND t.mtime = c.mtime WHERE c.track_id = ?1",
            [track],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    map.insert("check".into(), check.map_or(Value::Null, |(ok, problem)| json!({ "ok": ok, "problem": problem })));
    let root = PathBuf::from(map["library_path"].as_str().unwrap_or_default());
    let full = root.join(map["path"].as_str().unwrap_or_default());
    Ok(Some((map, full)))
}

/// What the file looks like right now, and inside.
pub async fn file(path: &Path) -> Value {
    let meta = tokio::fs::metadata(path).await.ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    json!({
        "full_path": path.to_string_lossy(),
        "file_name": path.file_name().map(|n| n.to_string_lossy()),
        "folder": path.parent().map(|n| n.to_string_lossy()),
        "exists": meta.is_some(),
        "size_now": meta.as_ref().map(std::fs::Metadata::len),
        "modified_now": modified,
        "probe": probe(path).await,
    })
}

/// The useful part of ffprobe's report: the container and each stream.
async fn probe(path: &Path) -> Value {
    let Ok(out) = Command::new("ffprobe")
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .await
    else {
        return Value::Null;
    };
    let Ok(all) = serde_json::from_slice::<Value>(&out.stdout) else { return Value::Null };
    let pick = |v: &Value, keys: &[&str]| -> Value {
        Value::Object(keys.iter().filter_map(|k| v.get(*k).map(|x| ((*k).to_string(), x.clone()))).collect())
    };
    let f = &all["format"];
    let tags = &f["tags"];
    let encoder = ["encoder", "ENCODER", "encoded_by", "ENCODEDBY", "TENC", "TSSE"].iter().find_map(|k| tags.get(*k).cloned());
    let streams: Vec<Value> = all["streams"]
        .as_array()
        .map(|s| {
            s.iter()
                .map(|st| {
                    let mut p = pick(st, &[
                        "codec_type", "codec_name", "codec_long_name", "profile", "sample_fmt", "sample_rate", "channels",
                        "channel_layout", "bits_per_raw_sample", "bits_per_sample", "bit_rate", "width", "height",
                    ]);
                    if st["disposition"]["attached_pic"] == 1 {
                        p["attached_picture"] = json!(true);
                    }
                    p
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "format_name": f["format_name"],
        "format_long_name": f["format_long_name"],
        "duration": f["duration"],
        "bit_rate": f["bit_rate"],
        "tag_count": tags.as_object().map_or(0, Map::len),
        "encoder": encoder,
        "streams": streams,
    })
}
