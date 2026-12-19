//! Aoede: a music library and player for the browser.

pub mod account;
pub mod activity;
pub mod adding;
pub mod api;
pub mod auth;
pub mod backup;
pub mod art;
pub mod asf;
pub mod browse;
pub mod changes;
pub mod chapters;
pub mod config;
pub mod db;
pub mod download;
pub mod dups;
pub mod export;
pub mod group;
pub mod guess;
pub mod health;
pub mod guard;
pub mod inbox;
pub mod keeping;
pub mod levels;
pub mod library;
pub mod lookup;
pub mod mp4fix;
pub mod retag;
pub mod names;
pub mod playlists;
pub mod scan;
pub mod stats;
pub mod serve;
pub mod info;
pub mod stream;
pub mod trash;
pub mod wave;
pub mod tags;
pub mod users;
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
    /// The scanner works on its own connection, in its own thread.
    pub scanner: Arc<scan::Scanner>,
    /// Songs being converted by ffmpeg right now (see `stream`).
    pub conversions: Arc<tokio::sync::Semaphore>,
    /// Waveforms being measured right now; one at a time, as each decodes a whole song.
    pub waves: Arc<tokio::sync::Semaphore>,
    /// The ports being listened on (see `serve::Listeners`).
    pub net: Arc<serve::Listeners>,
    /// Wrong passwords and setup codes, per address.
    pub limiter: auth::Limiter,
    /// The damage check of library health.
    pub checker: Arc<health::Checker>,
    /// What each signed-in device is playing (Settings → Activity).
    pub now: activity::NowPlaying,
}

pub type State = Arc<App>;

impl App {
    pub fn new(cfg: config::Config, conn: Connection) -> State {
        // Waveforms were once loose files here; they are in the database now.
        let _ = std::fs::remove_dir_all(cfg.data.join("waves"));
        crate::inbox::tidy(&cfg.data);
        if let Err(e) = crate::changes::recover(&conn) {
            tracing::warn!("checking for change plans cut off by a restart: {e:#}");
        }
        Arc::new(Self { cfg, db: Mutex::new(conn), scanner: Arc::default(), conversions: stream::conversion_slots(), waves: Arc::new(tokio::sync::Semaphore::new(1)), net: Arc::new(serve::Listeners::new(serve::Limits::default())), limiter: auth::Limiter::default(), checker: Arc::default(), now: activity::NowPlaying::default() })
    }
}

/// Every route, wrapped in the request guard.
pub fn router(state: State) -> Router {
    Router::new()
        .nest("/api", api::routes(state.clone()))
        .route("/", get(web::index))
        .route("/{*path}", get(web::asset))
        // The largest body sent: a play queue as long as the whole library.
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), guard::guard))
        .with_state(state)
}
