//! The JSON API under `/api`, used by the web UI.
//!
//! Sign-in arrives in step 4 of the plan; until then the API only reads,
//! or starts and stops scans (which only read the library), and the
//! server should be reachable from the home network only
//! (`AOEDE_ALLOW_FROM`).

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::browse::{self, Filter};
use crate::{State, art, db, library};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/health", get(health))
        .route("/libraries", get(libraries))
        .route("/scan", get(scan_status).post(scan_start))
        .route("/scan/stop", post(scan_stop))
        .route("/tracks", get(tracks))
        .route("/browse", get(columns))
        .route("/albums", get(albums))
        .route("/art/{track}", get(art))
}

fn failed(e: &anyhow::Error) -> Response {
    tracing::error!("{e:#}");
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": format!("{e:#}") }))).into_response()
}

/// Answers once the database is open and upgraded; the install script waits
/// for this before calling an upgrade done.
async fn health(AxState(state): AxState<State>) -> Json<Value> {
    let schema = db::schema_version(&state.db.lock()).unwrap_or(-1);
    Json(json!({ "name": "aoede", "version": env!("CARGO_PKG_VERSION"), "schema": schema }))
}

async fn libraries(AxState(state): AxState<State>) -> Response {
    match library::summaries(&state.db.lock()) {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(&e),
    }
}

async fn scan_status(AxState(state): AxState<State>) -> Json<Value> {
    Json(json!(&*state.scanner.progress.lock()))
}

#[derive(Deserialize)]
struct ScanRequest {
    /// Library ids; all libraries when absent or empty.
    #[serde(default)]
    libraries: Vec<i64>,
    #[serde(default)]
    full: bool,
}

async fn scan_start(AxState(state): AxState<State>, Json(req): Json<ScanRequest>) -> Response {
    if state.scanner.progress.lock().running {
        return (StatusCode::CONFLICT, Json(json!({ "error": "a scan is running already" }))).into_response();
    }
    let scanner = state.scanner.clone();
    let (db_path, data) = (state.cfg.db_path(), state.cfg.data.clone());
    // Marked running before answering, so the page's next look sees it.
    scanner.progress.lock().running = true;
    std::thread::spawn(move || {
        if let Err(e) = scanner.run(&db_path, &data, &req.libraries, req.full) {
            tracing::warn!("scan ended: {e:#}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

async fn scan_stop(AxState(state): AxState<State>) -> StatusCode {
    state.scanner.request_stop();
    StatusCode::NO_CONTENT
}

/// The library view's query string: a `Filter` plus sorting and paging.
#[derive(Deserialize)]
struct ListQuery {
    library: Option<i64>,
    genre: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    q: Option<String>,
    #[serde(default)]
    sort: String,
    #[serde(default)]
    desc: bool,
    #[serde(default)]
    offset: i64,
    limit: Option<i64>,
}

impl ListQuery {
    fn filter(&self) -> Filter {
        Filter {
            library: self.library,
            genre: self.genre.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            q: self.q.clone(),
        }
    }
}

async fn tracks(AxState(state): AxState<State>, Query(q): Query<ListQuery>) -> Response {
    match browse::tracks(&state.db.lock(), &q.filter(), &q.sort, q.desc, q.offset, q.limit.unwrap_or(200)) {
        Ok(page) => Json(page).into_response(),
        Err(e) => failed(&e),
    }
}

async fn columns(AxState(state): AxState<State>, Query(q): Query<ListQuery>) -> Response {
    match browse::columns(&state.db.lock(), &q.filter()) {
        Ok(c) => Json(c).into_response(),
        Err(e) => failed(&e),
    }
}

async fn albums(AxState(state): AxState<State>, Query(q): Query<ListQuery>) -> Response {
    match browse::albums(&state.db.lock(), &q.filter(), &[]) {
        Ok(a) => Json(a).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct ArtQuery {
    size: Option<u32>,
}

/// A track's album art as a small JPEG. The answer carries an `ETag`, so
/// the browser asks again cheaply instead of downloading it again.
async fn art(AxState(state): AxState<State>, Path(track): Path<i64>, Query(q): Query<ArtQuery>, headers: HeaderMap) -> Response {
    let source = match art::locate(&state.db.lock(), track) {
        Ok(Some(s)) => s,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return failed(&e),
    };
    let cache = state.cfg.art_cache();
    let size = q.size.unwrap_or(200);
    // Reading the music file and resizing are slow; keep them off the
    // threads that answer requests.
    let made = tokio::task::spawn_blocking(move || art::thumbnail(&source, &cache, track, size)).await;
    let path = match made {
        Ok(Ok(Some(p))) => p,
        Ok(Ok(None)) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(e)) => {
            tracing::warn!("art for track {track}: {e:#}");
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(e) => return failed(&anyhow::anyhow!("{e}")),
    };
    let etag = format!("\"{}\"", path.file_name().and_then(|n| n.to_str()).unwrap_or(""));
    let cache_headers = [(header::ETAG, etag.clone()), (header::CACHE_CONTROL, "private, no-cache".to_string())];
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return (StatusCode::NOT_MODIFIED, cache_headers).into_response();
    }
    match tokio::fs::read(&path).await {
        Ok(bytes) => (cache_headers, [(header::CONTENT_TYPE, "image/jpeg".to_string())], bytes).into_response(),
        Err(e) => failed(&e.into()),
    }
}
