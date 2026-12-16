//! The JSON API under `/api`, used by the web UI.

use axum::Json;
use axum::Router;
use axum::extract::State as AxState;
use axum::routing::get;
use serde_json::{Value, json};

use crate::{State, db};

pub fn routes() -> Router<State> {
    Router::new().route("/health", get(health))
}

/// Answers once the database is open and upgraded; the install script waits
/// for this before calling an upgrade done.
async fn health(AxState(state): AxState<State>) -> Json<Value> {
    let schema = db::schema_version(&state.db.lock()).unwrap_or(-1);
    Json(json!({ "name": "aoede", "version": env!("CARGO_PKG_VERSION"), "schema": schema }))
}
