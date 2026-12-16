//! Aoede: a music library and player for the browser.

pub mod api;
pub mod config;
pub mod db;
pub mod guard;
pub mod serve;
pub mod web;

use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;
use parking_lot::Mutex;
use rusqlite::Connection;

pub struct App {
    pub cfg: config::Config,
    /// The one database connection. Never held across an `.await`.
    pub db: Mutex<Connection>,
}

pub type State = Arc<App>;

impl App {
    pub fn new(cfg: config::Config, conn: Connection) -> State {
        Arc::new(Self { cfg, db: Mutex::new(conn) })
    }
}

/// Every route, wrapped in the request guard.
pub fn router(state: State) -> Router {
    Router::new()
        .nest("/api", api::routes())
        .route("/", get(web::index))
        .route("/{*path}", get(web::asset))
        .layer(middleware::from_fn_with_state(state.clone(), guard::guard))
        .with_state(state)
}
