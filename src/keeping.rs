//! The API for keeping things safe and taking them along: backups, export
//! and import, and downloads (see `backup`, `export`, `download`).

use axum::{Extension, Json};
use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;

use crate::users::User;
use crate::{State, backup, browse, db, download, export, playlists, stream};

pub fn routes() -> Router<State> {
    Router::new()
        // A backup holds everyone's data: admins only.
        .route("/backups", get(backups).post(back_up).layer(axum::middleware::from_fn(crate::account::need_admin)))
        .route("/backups/{name}", get(fetch_backup).delete(remove_backup).layer(axum::middleware::from_fn(crate::account::need_admin)))
        .route("/export", get(export_data))
        .route("/import", post(import_data).layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024)))
        .route("/playlists/{id}/download", get(download_playlist))
        .route("/playlists/{id}/download/size", get(download_size))
        .route("/tracks/{id}/download", get(download_track))
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn failed(e: &anyhow::Error) -> Response {
    tracing::error!("{e:#}");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
}

fn attachment(mut res: Response, name: &str) -> Response {
    if let Ok(v) = HeaderValue::from_str(&download::disposition(name)) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

// ---- Backups ----------------------------------------------------------------

async fn backups(AxState(state): AxState<State>) -> Response {
    match backup::list(&state.cfg.data) {
        Ok(list) => Json(json!({ "backups": list, "folder": backup::dir(&state.cfg.data) })).into_response(),
        Err(e) => failed(&e),
    }
}

async fn back_up(AxState(state): AxState<State>) -> Response {
    let (db_path, data) = (state.cfg.db_path(), state.cfg.data.clone());
    // On its own connection: copying a large database takes a moment.
    let made = tokio::task::spawn_blocking(move || backup::make(&db::open(&db_path)?, &data, "manual")).await;
    match made {
        Ok(Ok(b)) => {
            db::log(&state.db.lock(), "backup-made", &b.name, "", "");
            (StatusCode::CREATED, Json(b)).into_response()
        }
        Ok(Err(e)) => failed(&e),
        Err(e) => failed(&e.into()),
    }
}

async fn fetch_backup(AxState(state): AxState<State>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    let path = match backup::find(&state.cfg.data, &name) {
        Ok(Some(p)) => p,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "There is no such backup."),
        Err(e) => return failed(&e),
    };
    let src = stream::Source { path, format: "sqlite".into(), duration_ms: None };
    match stream::send_file(&src, &headers).await {
        Ok(mut res) => {
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.sqlite3"));
            attachment(res, &name)
        }
        Err(e) => failed(&e),
    }
}

async fn remove_backup(AxState(state): AxState<State>, Path(name): Path<String>) -> Response {
    match backup::remove(&state.cfg.data, &name) {
        Ok(true) => {
            db::log(&state.db.lock(), "backup-removed", &name, "", "");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, "There is no such backup."),
        Err(e) => failed(&e),
    }
}

// ---- Export and import ------------------------------------------------------

/// Your own ratings, plays and playlists.
async fn export_data(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    let made = export::export(&state.db.lock(), me.id);
    match made.and_then(|ex| Ok(serde_json::to_vec_pretty(&ex)?)) {
        Ok(bytes) => {
            let stamp = crate::backup::civil(db::now().div_euclid(86_400));
            let name = format!("aoede-export-{:04}-{:02}-{:02}.json", stamp.0, stamp.1, stamp.2);
            attachment(([(header::CONTENT_TYPE, "application/json")], bytes).into_response(), &name)
        }
        Err(e) => failed(&e),
    }
}

async fn import_data(AxState(state): AxState<State>, Extension(me): Extension<User>, body: axum::body::Bytes) -> Response {
    let ex: export::Export = match serde_json::from_slice(&body) {
        Ok(ex) => ex,
        Err(e) => return refuse(StatusCode::BAD_REQUEST, &format!("That is not an Aoede export: {e}")),
    };
    let conn = state.db.lock();
    match export::import(&conn, me.id, &ex) {
        Ok(done) => {
            db::log_as(&conn, me.id, "imported", &format!("{} songs, {} playlists", done.songs_changed, done.playlists_made), "", "");
            Json(done).into_response()
        }
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

// ---- Downloads --------------------------------------------------------------

/// One of `me`'s playlists and its songs; `None` for anyone else's.
fn playlist_songs(state: &State, me: &User, id: i64) -> Result<Option<(String, Vec<playlists::Listed>)>, Response> {
    let conn = state.db.lock();
    match playlists::owner_of(&conn, id) {
        Ok(Some(owner)) if owner == me.id => {}
        Ok(_) => return Ok(None),
        Err(e) => return Err(failed(&e)),
    }
    let name = match playlists::get(&conn, id) {
        Ok(Some((name, playlists::Kind::Folder, _))) => return Err(refuse(StatusCode::BAD_REQUEST, &format!("“{name}” is a folder."))),
        Ok(Some((name, _, _))) => name,
        Ok(None) => return Ok(None),
        Err(e) => return Err(failed(&e)),
    };
    match playlists::in_order(&conn, id) {
        Ok(songs) => Ok(Some((name, songs))),
        Err(e) => Err(failed(&e)),
    }
}

async fn download_size(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    match playlist_songs(&state, &me, id) {
        Ok(Some((name, songs))) => {
            let bytes: i64 = songs.iter().map(|s| s.size).sum();
            Json(json!({ "name": name, "songs": songs.len(), "bytes": bytes })).into_response()
        }
        Ok(None) => refuse(StatusCode::NOT_FOUND, "There is no such playlist."),
        Err(res) => res,
    }
}

async fn download_playlist(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    match playlist_songs(&state, &me, id) {
        Ok(Some((name, songs))) => {
            let file = format!("{}.zip", crate::names::clean_part(&name).trim());
            let res = ([(header::CONTENT_TYPE, "application/zip"), (header::CACHE_CONTROL, "private, no-cache")], download::playlist_zip(&name, songs)).into_response();
            attachment(res, &file)
        }
        Ok(None) => refuse(StatusCode::NOT_FOUND, "There is no such playlist."),
        Err(res) => res,
    }
}

async fn download_track(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, headers: HeaderMap) -> Response {
    let found = {
        let conn = state.db.lock();
        stream::locate(&conn, id).and_then(|src| Ok((src, browse::by_ids(&conn, me.id, &[id])?)))
    };
    let (src, mut rows) = match found {
        Ok((Some(src), rows)) if !rows.is_empty() => (src, rows),
        Ok(_) => return refuse(StatusCode::NOT_FOUND, "There is no such song."),
        Err(e) => return failed(&e),
    };
    let row = rows.remove(0);
    let listed = playlists::Listed {
        id,
        seconds: 0,
        artist: row.artist.clone(),
        title: row.title.clone(),
        album: String::new(),
        library: String::new(),
        path: src.path.to_string_lossy().into_owned(),
        full_path: String::new(),
        size: 0,
    };
    match stream::send_file(&src, &headers).await {
        Ok(res) => attachment(res, &download::file_name(None, &listed, 0)),
        Err(e) => failed(&e),
    }
}
