//! Who is signed in and what they play, for admins (Settings → Activity):
//! each signed-in device, the song it is playing now, and the plays of
//! late. What is playing now is only kept in memory: each player says so
//! every little while, and a device not heard from for a while plays
//! nothing.

use std::collections::HashMap;

use anyhow::Result;
use axum::extract::{Path, Query, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::State;
use crate::api::{failed, refuse};
use crate::auth::Session;
use crate::db;
use crate::guard::Client;
use crate::users::User;

/// How long a device's word on what it plays holds without another.
const FRESH: i64 = 90;

/// What one device is playing, as it last said.
#[derive(Debug, Clone)]
pub struct Playing {
    pub user_id: i64,
    pub track: i64,
    pub position: f64,
    pub paused: bool,
    pub at: i64,
}

/// What each session (by id) is playing.
#[derive(Default)]
pub struct NowPlaying(parking_lot::Mutex<HashMap<i64, Playing>>);

impl NowPlaying {
    fn set(&self, session: i64, playing: Option<Playing>) {
        let mut map = self.0.lock();
        let now = db::now();
        map.retain(|_, p| now - p.at < FRESH);
        match playing {
            Some(p) => map.insert(session, p),
            None => map.remove(&session),
        };
    }

    fn get(&self) -> HashMap<i64, Playing> {
        let now = db::now();
        self.0.lock().iter().filter(|(_, p)| now - p.at < FRESH).map(|(k, v)| (*k, v.clone())).collect()
    }
}

/// Anyone signed in says what they play; only admins see it all.
pub fn routes() -> Router<State> {
    Router::new().route("/now", post(now_playing)).merge(
        Router::new()
            .route("/activity", get(overview))
            .route("/activity/sessions/{id}", delete(sign_out))
            .layer(axum::middleware::from_fn(crate::account::need_admin)),
    )
}

#[derive(Deserialize)]
struct NowReport {
    /// None: nothing playing (stopped, or the page closed).
    track: Option<i64>,
    #[serde(default)]
    position: f64,
    #[serde(default)]
    paused: bool,
}

async fn now_playing(AxState(state): AxState<State>, Extension(s): Extension<Session>, Json(r): Json<NowReport>) -> Response {
    let playing = r.track.map(|track| Playing { user_id: s.user_id, track, position: r.position.max(0.0), paused: r.paused, at: db::now() });
    state.now.set(s.id, playing);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Serialize)]
pub struct Device {
    pub id: i64,
    pub user: String,
    pub user_id: i64,
    pub created: i64,
    pub last_seen: i64,
    pub ip: String,
    pub agent: String,
    pub long: bool,
    /// The asker's own device.
    pub current: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playing: Option<Song>,
}

#[derive(Serialize)]
pub struct Song {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<i64>,
    pub position: f64,
    pub paused: bool,
    /// When the device last said so.
    pub at: i64,
}

#[derive(Serialize)]
pub struct Play {
    pub at: i64,
    pub user: String,
    pub track: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds heard.
    pub heard: i64,
    pub duration_ms: Option<i64>,
    /// Reached the play rule (counts as a play).
    pub counted: bool,
}

#[derive(Deserialize)]
struct Ask {
    user: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
}

/// A song's title, artist, album and length.
type Named = (String, String, String, Option<i64>);

fn song(conn: &Connection, id: i64) -> Result<Option<Named>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT coalesce(title, guess_title, path), coalesce(artist, guess_artist, ''), coalesce(group_album, ''), duration_ms FROM tracks WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
}

/// Every signed-in device with what it plays, and the latest plays
/// (everyone's, or one person's).
fn devices_and_plays(conn: &Connection, now: &HashMap<i64, Playing>, me: i64, user: Option<i64>, limit: i64) -> Result<(Vec<Device>, Vec<Play>)> {
    let mut stmt = conn.prepare(
        "SELECT s.id, u.name, s.user_id, s.created, s.last_seen, s.ip, s.agent, s.long FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.expires > ?1 ORDER BY s.last_seen DESC",
    )?;
    let mut devices: Vec<Device> = stmt
        .query_map([db::now()], |r| {
            Ok(Device {
                id: r.get(0)?,
                user: r.get(1)?,
                user_id: r.get(2)?,
                created: r.get(3)?,
                last_seen: r.get(4)?,
                ip: r.get(5)?,
                agent: r.get(6)?,
                long: r.get(7)?,
                current: false,
                playing: None,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for d in &mut devices {
        d.current = d.id == me;
        if let Some(p) = now.get(&d.id)
            && let Some((title, artist, album, duration_ms)) = song(conn, p.track)?
        {
            d.playing = Some(Song { id: p.track, title, artist, album, duration_ms, position: p.position, paused: p.paused, at: p.at });
            // Playing is being there.
            d.last_seen = d.last_seen.max(p.at);
        }
    }
    devices.sort_by_key(|d| (d.playing.is_none(), std::cmp::Reverse(d.last_seen)));
    let mut stmt = conn.prepare(
        "SELECT p.at, u.name, p.track_id, coalesce(t.title, t.guess_title, t.path), coalesce(t.artist, t.guess_artist, ''), coalesce(t.group_album, ''),
                p.heard, t.duration_ms, p.counted
         FROM plays p JOIN users u ON u.id = p.user_id JOIN tracks t ON t.id = p.track_id
         WHERE ?1 IS NULL OR p.user_id = ?1 ORDER BY p.at DESC LIMIT ?2",
    )?;
    let plays = stmt
        .query_map(rusqlite::params![user, limit], |r| {
            Ok(Play {
                at: r.get(0)?,
                user: r.get(1)?,
                track: r.get(2)?,
                title: r.get(3)?,
                artist: r.get(4)?,
                album: r.get(5)?,
                heard: r.get(6)?,
                duration_ms: r.get(7)?,
                counted: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((devices, plays))
}

async fn overview(AxState(state): AxState<State>, Extension(s): Extension<Session>, Query(q): Query<Ask>) -> Response {
    let now = state.now.get();
    let conn = state.db.lock();
    let people = crate::users::list(&conn);
    match (devices_and_plays(&conn, &now, s.id, q.user, q.limit.unwrap_or(100).clamp(1, 1000)), people) {
        (Ok((devices, plays)), Ok(people)) => Json(json!({
            "devices": devices,
            "plays": plays,
            "people": people.iter().map(|p: &User| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>(),
        }))
        .into_response(),
        (Err(e), _) | (_, Err(e)) => failed(&e),
    }
}

/// Signs out any device (an admin's own current one with Sign out).
async fn sign_out(AxState(state): AxState<State>, Extension(client): Extension<Client>, Extension(s): Extension<Session>, Path(id): Path<i64>) -> Response {
    if id == s.id {
        return refuse(StatusCode::CONFLICT, "To sign this device out, use Sign out.");
    }
    let conn = state.db.lock();
    match crate::auth::end_session(&conn, id) {
        Ok(true) => {
            state.now.set(id, None);
            db::log_as(&conn, s.user_id, "device-signed-out", "by an admin", &client.ip, &client.agent);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, "That device is signed out already."),
        Err(e) => failed(&e),
    }
}
