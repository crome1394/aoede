//! The API for managing files: adding music (step 7: uploads into the
//! inbox, placing them, change plans, the history of changes) and library
//! health (step 8: the report, the damage check, forgetting and trashing). Nested under `/api` with the
//! rest, so it needs a session and Aoede's own page.

use axum::{Extension, Json};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State as AxState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;

use crate::users::{Permission, User};
use crate::{State, changes, health, inbox, library};

pub fn routes() -> Router<State> {
    use crate::account::{need_add_music, need_add_or_fix, need_fix_library};
    use axum::middleware::from_fn;
    // Adding music: the inbox and plans to add its files.
    let adding = Router::new()
        .route("/inbox", get(list).post(upload).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/inbox/place", put(place))
        .route("/inbox/remove", post(remove))
        .route("/plans", post(make_plan))
        .layer(from_fn(need_add_music));
    // Fixing the library: the health page and plans to move files to the trash.
    let fixing = Router::new()
        .route("/health/report", get(health_report))
        .route("/health/check", get(check_status).post(check_start))
        .route("/health/check/stop", post(check_stop))
        .route("/health/forget", post(forget))
        .route("/health/trash", post(trash))
        .route("/health/mp4", get(mp4_damaged))
        .route("/health/repair", post(repair))
        .route("/health/shown", post(shown))
        .route("/tags", post(edit_tags))
        .route("/lookup/album", post(lookup_album))
        .route("/lookup/start", get(lookup_start))
        .route("/tags/summary", post(tag_summary))
        .route("/plans/{id}/undo", post(undo))
        .route("/settings/tags", get(tag_settings).merge(put(tag_settings_set).layer(from_fn(crate::account::need_admin))))
        .layer(from_fn(need_fix_library));
    // Either; applying a plan checks which kind it is (see `apply`).
    let either = Router::new()
        .route("/plans/{id}", get(plan).delete(cancel))
        .route("/plans/{id}/apply", post(apply))
        .route("/changes", get(history))
        .layer(from_fn(need_add_or_fix));
    Router::new()
        .merge(adding)
        .merge(fixing)
        .merge(either)
        // Naming templates decide where added files go: part of adding music.
        .route("/libraries/{id}/template", put(template).layer(from_fn(need_add_music)))
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn failed(e: &anyhow::Error) -> Response {
    tracing::error!("{e:#}");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
}

async fn list(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    let free = inbox::free_space(&state.cfg.data).ok();
    let conn = state.db.lock();
    let result = (|| -> anyhow::Result<_> {
        let hidden = library::hidden(&conn, me.id)?;
        let libraries: Vec<_> = library::list(&conn)?
            .into_iter()
            .map(|l| {
                let w = library::writable(&l);
                json!({ "id": l.id, "name": l.name, "kind": l.kind, "template": l.template, "custom_template": l.custom_template, "writable": w, "hidden": hidden.contains(&l.id) })
            })
            .collect();
        Ok(json!({ "items": inbox::list(&conn)?, "libraries": libraries, "free_bytes": free, "max_file": inbox::MAX_FILE, "keep_free": inbox::KEEP_FREE }))
    })();
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
    batch: String,
}

/// One file, as the raw request body (`Content-Length` required).
async fn upload(AxState(state): AxState<State>, Query(q): Query<UploadQuery>, headers: HeaderMap, body: Body) -> Response {
    let Ok(name) = inbox::clean_name(&q.name) else {
        return refuse(StatusCode::BAD_REQUEST, "That file name cannot be used.");
    };
    if inbox::kind_of(&name).is_none() {
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Only music files, cue sheets and pictures can be added.");
    }
    if q.batch.is_empty() || q.batch.len() > 64 {
        return refuse(StatusCode::BAD_REQUEST, "batch missing");
    }
    let Some(expected) = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()) else {
        return refuse(StatusCode::LENGTH_REQUIRED, "The upload must say how long it is.");
    };
    let data = state.cfg.data.clone();
    let mut up = match tokio::task::spawn_blocking(move || inbox::Upload::start(&data, expected)).await {
        Ok(Ok(u)) => u,
        Ok(Err(e)) => return refuse(StatusCode::INSUFFICIENT_STORAGE, &format!("{e:#}")),
        Err(e) => return failed(&e.into()),
    };
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            // The browser went away; dropping `up` deletes the partial file.
            return refuse(StatusCode::BAD_REQUEST, "The upload was cut off.");
        };
        up = match tokio::task::spawn_blocking(move || up.write(&chunk).map(|()| up)).await {
            Ok(Ok(u)) => u,
            Ok(Err(e)) => return refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
            Err(e) => return failed(&e.into()),
        };
    }
    let audio = inbox::kind_of(&name) == Some("audio");
    let finished = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let (part, size, sha) = up.finish()?;
        let found = inbox::examine(&part, size, audio);
        Ok((part, size, sha, found))
    })
    .await;
    let (part, size, sha, found) = match finished {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => return refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
        Err(e) => return failed(&e.into()),
    };
    let conn = state.db.lock();
    match inbox::add(&conn, &state.cfg.data, &q.batch, &name, &part, size, &sha, &found) {
        Ok(item) => (StatusCode::CREATED, Json(item)).into_response(),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            failed(&e)
        }
    }
}

/// `Some(None)` for a present `null`, to tell "no library" from "unchanged".
#[allow(clippy::option_option)]
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Option::<i64>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[allow(clippy::option_option)]
struct Place {
    ids: Vec<i64>,
    #[serde(default, deserialize_with = "present")]
    library_id: Option<Option<i64>>,
    target: Option<String>,
}

async fn place(AxState(state): AxState<State>, Json(p): Json<Place>) -> Response {
    match inbox::place(&state.db.lock(), &p.ids, p.library_id, p.target.as_deref()) {
        Ok(n) => Json(json!({ "changed": n })).into_response(),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<i64>,
}

async fn remove(AxState(state): AxState<State>, Json(p): Json<Ids>) -> Response {
    match inbox::remove(&state.db.lock(), &state.cfg.data, &p.ids) {
        Ok(n) => Json(json!({ "removed": n })).into_response(),
        Err(e) => failed(&e),
    }
}

async fn make_plan(AxState(state): AxState<State>, Json(p): Json<Ids>) -> Response {
    match changes::plan(&state.db.lock(), &p.ids) {
        Ok(Ok(plan)) => (StatusCode::CREATED, Json(plan)).into_response(),
        Ok(Err(problems)) => (StatusCode::CONFLICT, Json(json!({ "error": "Some files cannot be added yet.", "problems": problems }))).into_response(),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

async fn plan(AxState(state): AxState<State>, Path(id): Path<i64>) -> Response {
    match changes::get(&state.db.lock(), id) {
        Ok(Some(p)) => Json(p).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed(&e),
    }
}

async fn cancel(AxState(state): AxState<State>, Path(id): Path<i64>) -> Response {
    match changes::cancel(&state.db.lock(), id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => refuse(StatusCode::CONFLICT, "Only a plan not yet applied can be dropped."),
        Err(e) => failed(&e),
    }
}

/// Starts applying a plan; the page follows it with `GET /plans/{id}`.
/// A plan that moves files to the trash needs "fix the library"; one that
/// only adds files needs "add music".
async fn apply(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    // Moving files to the trash or editing their tags is fixing the library.
    let trashes = match changes::get(&state.db.lock(), id) {
        Ok(Some(p)) => p.steps.iter().any(|s| s.op != "add" && s.op != "folder"),
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return failed(&e),
    };
    let allowed = if trashes { me.may(Permission::FixLibrary) } else { me.may(Permission::AddMusic) };
    if !allowed {
        return refuse(StatusCode::FORBIDDEN, "You do not have permission for that. An admin can give it on the Users page.");
    }
    match changes::claim(&state.db.lock(), id) {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::CONFLICT, "This plan is not waiting to be applied."),
        Err(e) => return failed(&e),
    }
    let (db_path, data) = (state.cfg.db_path(), state.cfg.data.clone());
    tokio::task::spawn_blocking(move || {
        if let Err(e) = changes::apply(&db_path, &data, id) {
            tracing::warn!("change plan {id}: {e:#}");
        }
    });
    StatusCode::ACCEPTED.into_response()
}

async fn history(AxState(state): AxState<State>) -> Response {
    match changes::history(&state.db.lock(), 500) {
        Ok(h) => Json(h).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Template {
    template: String,
}

async fn template(AxState(state): AxState<State>, Path(id): Path<i64>, Json(t): Json<Template>) -> Response {
    match library::set_template(&state.db.lock(), id, &t.template) {
        Ok(l) => Json(l).into_response(),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct LibraryQuery {
    library: Option<i64>,
}

/// The report reads every song (most of a second on 150,000), so it runs
/// on its own connection, off the shared one that playback uses.
/// Libraries this person hid are left out unless one is asked for.
async fn health_report(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<LibraryQuery>) -> Response {
    let db_path = state.cfg.db_path();
    let made = tokio::task::spawn_blocking(move || {
        let conn = crate::db::open(&db_path)?;
        let hidden = crate::library::hidden(&conn, me.id)?;
        health::report(&conn, q.library, &hidden)
    })
    .await;
    match made {
        Ok(Ok(r)) => Json(r).into_response(),
        Ok(Err(e)) => failed(&e),
        Err(e) => failed(&e.into()),
    }
}

/// M4A files whose boxes are not sound (reads each one's box headers).
async fn mp4_damaged(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<LibraryQuery>) -> Response {
    let db_path = state.cfg.db_path();
    let found = tokio::task::spawn_blocking(move || {
        let conn = crate::db::open(&db_path)?;
        let hidden = crate::library::hidden(&conn, me.id)?;
        crate::mp4fix::damaged(&conn, q.library, &hidden)
    })
    .await;
    match found {
        Ok(Ok(r)) => Json(r).into_response(),
        Ok(Err(e)) => failed(&e),
        Err(e) => failed(&e.into()),
    }
}

#[derive(Deserialize)]
struct Shown {
    track: i64,
}

/// Makes this copy of a song the one shown under "Show one copy of each
/// song", for everyone; nothing changes on disk.
async fn shown(AxState(state): AxState<State>, Json(s): Json<Shown>) -> Response {
    match crate::dups::choose(&state.db.lock(), s.track) {
        Ok(true) => Json(json!({ "shown": s.track })).into_response(),
        Ok(false) => refuse(StatusCode::CONFLICT, "That song has no other copy."),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct RepairRequest {
    tracks: Vec<i64>,
}

/// Plans repairing damaged M4A files; nothing is written until applied.
async fn repair(AxState(state): AxState<State>, Json(r): Json<RepairRequest>) -> Response {
    let db_path = state.cfg.db_path();
    let planned = tokio::task::spawn_blocking(move || crate::mp4fix::plan(&crate::db::open(&db_path)?, &r.tracks)).await;
    match planned {
        Ok(Ok(Ok(plan))) => (StatusCode::CREATED, Json(plan)).into_response(),
        Ok(Ok(Err(problems))) => (StatusCode::CONFLICT, Json(json!({ "error": "These cannot be repaired.", "problems": problems }))).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
        Err(e) => failed(&e.into()),
    }
}

async fn check_status(AxState(state): AxState<State>) -> Response {
    Json(state.checker.progress.lock().clone()).into_response()
}

#[derive(Deserialize)]
struct CheckRequest {
    #[serde(default)]
    libraries: Vec<i64>,
    /// Check every file again, not only new and changed ones.
    #[serde(default)]
    again: bool,
}

async fn check_start(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(mut req): Json<CheckRequest>) -> Response {
    // "Every library": every one this person has not hidden.
    if req.libraries.is_empty() {
        match crate::library::shown(&state.db.lock(), me.id) {
            Ok(ids) if ids.is_empty() => return refuse(StatusCode::BAD_REQUEST, "Every library is hidden; show one to check it."),
            Ok(ids) => req.libraries = ids,
            Err(e) => return failed(&e),
        }
    }
    if !state.checker.claim() {
        return refuse(StatusCode::CONFLICT, "A check is running already.");
    }
    let (checker, db_path) = (state.checker.clone(), state.cfg.db_path());
    std::thread::spawn(move || checker.run(&db_path, &req.libraries, req.again));
    StatusCode::ACCEPTED.into_response()
}

async fn check_stop(AxState(state): AxState<State>) -> Response {
    state.checker.request_stop();
    StatusCode::NO_CONTENT.into_response()
}

async fn forget(AxState(state): AxState<State>, Json(p): Json<Ids>) -> Response {
    match health::forget_missing(&state.db.lock(), &p.ids) {
        Ok(n) => Json(json!({ "forgotten": n })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct TrashTrack {
    id: i64,
    keep: Option<i64>,
}

#[derive(Deserialize)]
struct TrashLeftover {
    library_id: i64,
    path: String,
}

#[derive(Deserialize)]
struct TrashRequest {
    #[serde(default)]
    tracks: Vec<TrashTrack>,
    #[serde(default)]
    leftovers: Vec<TrashLeftover>,
}

/// Plans moving duplicates and leftovers to the trash (applied like any plan).
async fn trash(AxState(state): AxState<State>, Json(t): Json<TrashRequest>) -> Response {
    let tracks: Vec<(i64, Option<i64>)> = t.tracks.iter().map(|x| (x.id, x.keep)).collect();
    let leftovers: Vec<(i64, String)> = t.leftovers.into_iter().map(|x| (x.library_id, x.path)).collect();
    match changes::plan_trash(&state.db.lock(), &tracks, &leftovers) {
        Ok(Ok(plan)) => (StatusCode::CREATED, Json(plan)).into_response(),
        Ok(Err(problems)) => (StatusCode::CONFLICT, Json(json!({ "error": "These cannot be moved.", "problems": problems }))).into_response(),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct TagEdit {
    tracks: Vec<i64>,
    set: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct TagEdits {
    /// Groups of songs, each with what to set in them (one song's own
    /// fields, and its whole album's, say); a song in more than one group
    /// gets all of them.
    edits: Vec<TagEdit>,
}

/// Plans writing tags into files (Get Info); nothing is written until the
/// plan is applied.
/// Most songs edited at once.
const MOST_EDITED: usize = 5000;

async fn edit_tags(AxState(state): AxState<State>, Json(t): Json<TagEdits>) -> Response {
    let mut per_track: Vec<(i64, serde_json::Map<String, serde_json::Value>)> = Vec::new();
    let mut at: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for e in t.edits {
        for track in e.tracks {
            if let Some(&i) = at.get(&track) {
                per_track[i].1.extend(e.set.clone());
            } else if per_track.len() >= MOST_EDITED {
                return refuse(StatusCode::BAD_REQUEST, &format!("at most {MOST_EDITED} songs can be edited at once"));
            } else {
                at.insert(track, per_track.len());
                per_track.push((track, e.set.clone()));
            }
        }
    }
    let state2 = state.clone();
    // Reading every file's tags over the network: off the async threads.
    let planned = tokio::task::spawn_blocking(move || crate::retag::plan_shared(&state2.db, &per_track)).await;
    match planned {
        Ok(Ok(Ok(plan))) => (StatusCode::CREATED, Json(plan)).into_response(),
        Ok(Ok(Err(problems))) => (StatusCode::CONFLICT, Json(json!({ "error": "These cannot be edited.", "problems": problems }))).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
        Err(e) => failed(&anyhow::anyhow!("{e}")),
    }
}

#[derive(Deserialize)]
struct StartQuery {
    track: i64,
}

/// Which songs a lookup from this one covers, and the names to look for.
async fn lookup_start(AxState(state): AxState<State>, Query(q): Query<StartQuery>) -> Response {
    match crate::lookup::start(&state.db.lock(), q.track) {
        Ok(start) => Json(start).into_response(),
        Err(e) => refuse(StatusCode::NOT_FOUND, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct AlbumLookup {
    tracks: Vec<i64>,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,
    /// A song's title, to find the releases it is on.
    #[serde(default)]
    title: String,
}

/// The releases on MusicBrainz that could be this album, closest first,
/// each with the songs matched to its tracks. Nothing is written.
async fn lookup_album(AxState(state): AxState<State>, Json(q): Json<AlbumLookup>) -> Response {
    if [&q.album, &q.artist, &q.title].iter().all(|s| s.trim().is_empty()) || q.tracks.is_empty() {
        return refuse(StatusCode::BAD_REQUEST, "give a song's title, the album's name or its artist, and the songs");
    }
    let found = tokio::task::spawn_blocking(move || {
        let songs = {
            let conn = state.db.lock();
            crate::lookup::tidy(&conn)?;
            crate::lookup::songs(&conn, &q.tracks.iter().copied().take(500).collect::<Vec<_>>())?
        };
        let src = crate::lookup::Source { base: &state.cfg.musicbrainz, db: &state.db };
        crate::lookup::album(&src, &songs, &q.artist, &q.album, &q.title)
    })
    .await;
    match found {
        Ok(Ok(candidates)) => Json(json!({ "candidates": candidates })).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_GATEWAY, &format!("{e:#}")),
        Err(e) => failed(&anyhow::anyhow!("{e}")),
    }
}

#[derive(Deserialize)]
struct Songs {
    tracks: Vec<i64>,
}

/// What songs edited together have in common.
async fn tag_summary(AxState(state): AxState<State>, Json(q): Json<Songs>) -> Response {
    if q.tracks.len() > MOST_EDITED {
        return refuse(StatusCode::BAD_REQUEST, &format!("at most {MOST_EDITED} songs can be edited at once"));
    }
    match crate::retag::summary(&state.db.lock(), &q.tracks) {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

/// Plans putting back what a tag edit changed.
async fn undo(AxState(state): AxState<State>, Path(id): Path<i64>) -> Response {
    let planned = tokio::task::spawn_blocking(move || crate::retag::plan_undo_shared(&state.db, id)).await;
    match planned {
        Ok(Ok(Ok(plan))) => (StatusCode::CREATED, Json(plan)).into_response(),
        Ok(Ok(Err(problems))) => (StatusCode::CONFLICT, Json(json!({ "error": "These cannot be put back.", "problems": problems }))).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
        Err(e) => failed(&anyhow::anyhow!("{e}")),
    }
}

async fn tag_settings(AxState(state): AxState<State>) -> Response {
    match crate::retag::keep_originals(&state.db.lock()) {
        Ok(keep) => Json(json!({ "keep_originals": keep })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct TagSettings {
    keep_originals: bool,
}

/// Whether editing tags keeps each original in the trash (admins).
async fn tag_settings_set(AxState(state): AxState<State>, Json(t): Json<TagSettings>) -> Response {
    match crate::retag::set_keep_originals(&state.db.lock(), t.keep_originals) {
        Ok(()) => Json(json!({ "keep_originals": t.keep_originals })).into_response(),
        Err(e) => failed(&e),
    }
}
