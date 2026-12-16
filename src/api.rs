//! The JSON API under `/api`, used by the web UI.
//!
//! Sign-in arrives in step 4 of the plan; until then the API only reads,
//! or starts and stops scans (which only read the library), and the
//! server should be reachable from the home network only
//! (`AOEDE_ALLOW_FROM`).

use axum::Json;
use axum::Router;
use axum::extract::State as AxState;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{State, db, library};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/health", get(health))
        .route("/libraries", get(libraries))
        .route("/scan", get(scan_status).post(scan_start))
        .route("/scan/stop", post(scan_stop))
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
