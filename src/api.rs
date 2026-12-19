//! The JSON API under `/api`, used by the web UI.
//!
//! Everything but `/health` and signing in (see `account`) needs a session;
//! anything that changes something must also come from Aoede's own page.

use axum::{Extension, Json};
use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::browse::{self, Filter};
use crate::users::User;
use crate::{State, art, db, info, library, playlists, stats, stream, wave};

pub fn routes(state: State) -> Router<State> {
    use crate::account::{need_admin, need_fix_library};
    use axum::middleware::from_fn;
    Router::new()
        .route("/libraries", get(libraries).merge(post(library_add).layer(from_fn(need_admin))))
        .route("/libraries/{id}", put(library_change).delete(library_remove).layer(from_fn(need_admin)))
        .route("/libraries/{id}/skip", put(library_skip).layer(from_fn(need_admin)))
        .route("/folders", get(folders).layer(from_fn(need_admin)))
        .route("/trash", get(trash_list).layer(from_fn(need_admin)))
        .route("/trash/empty", post(trash_empty).layer(from_fn(need_admin)))
        .route("/libraries/{id}/waveforms", axum::routing::put(library_waveforms).layer(from_fn(need_admin)))
        // Anyone sees a scan's progress; starting one is fixing the library.
        .route("/scan", get(scan_status).merge(post(scan_start).layer(from_fn(need_fix_library))))
        .route("/scan/stop", post(scan_stop).layer(from_fn(need_fix_library)))
        .route("/libraries/{id}/hidden", put(library_hide))
        .route("/settings/one-copy", get(one_copy).put(one_copy_set))
        .route("/libraries/{id}/rescan", post(rescan_folder).layer(from_fn(need_fix_library)))
        .route("/libraries/{id}/counts", get(folder_counts).layer(from_fn(need_fix_library)))
        .route("/libraries/{id}/subfolders", get(library_subfolders).layer(from_fn(need_fix_library)))
        .route("/tracks", get(tracks))
        .route("/browse", get(columns))
        .route("/genres", get(genres))
        .route("/albums", get(albums))
        .route("/art/{track}", get(art))
        .route("/tracks/ids", get(track_ids))
        .route("/tracks/by-id", get(tracks_by_id))
        .route("/tracks/{track}/info", get(track_info))
        .route("/wave/{track}", get(waveform))
        .route("/play/{track}", get(play))
        .route("/stream/{track}", get(stream_track))
        .route("/queue", get(queue_get).put(queue_put))
        .route("/network", get(network).layer(from_fn(need_admin)))
        .route("/network/port", post(port_try).layer(from_fn(need_admin)))
        .route("/network/port/finish", post(port_finish).layer(from_fn(need_admin)))
        .route("/network/port/cancel", post(port_cancel).layer(from_fn(need_admin)))
        .route("/speed", get(speed))
        .route("/queue/position", axum::routing::put(queue_position))
        .route("/plays", post(plays))
        .route("/resume", put(resume))
        .route("/tracks/{id}/chapters", get(track_chapters))
        .route("/tracks/rating", axum::routing::put(rate))
        .route("/tracks/star", axum::routing::put(star))
        .route("/tracks/{track}/stats", get(track_stats))
        .route("/playlists", get(playlist_list).post(playlist_create))
        .route("/playlists/check", post(playlist_check))
        .route("/playlists/import", post(playlist_import))
        .route("/playlists/{id}", axum::routing::put(playlist_change).delete(playlist_delete))
        .route("/playlists/{id}/add", post(playlist_add))
        .route("/playlists/{id}/remove", post(playlist_remove))
        .route("/playlists/{id}/move", post(playlist_move))
        .route("/playlists/{id}/m3u", get(playlist_m3u))
        .route("/playlists/{id}/default", post(playlist_default))
        .merge(crate::adding::routes())
        .merge(crate::keeping::routes())
        .merge(crate::account::routes())
        .merge(crate::activity::routes())
        .layer(axum::middleware::from_fn_with_state(state, crate::account::require))
        .route("/health", get(health))
        .merge(crate::account::public_routes())
        .layer(axum::middleware::from_fn(crate::account::same_site))
}

// ---- Plays, ratings, loved (see `stats`) --------------------------------------

#[derive(Deserialize)]
struct PlayReport {
    track: i64,
    play: Option<i64>,
    /// Seconds actually played so far.
    heard: i64,
    /// The last report of this listen.
    #[serde(default)]
    done: bool,
    /// Moved on by hand, not by reaching the end.
    #[serde(default)]
    skipped: bool,
}

async fn plays(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(p): Json<PlayReport>) -> Response {
    match stats::report(&state.db.lock(), me.id, p.track, p.play, p.heard, p.done, p.skipped) {
        Ok(r) => Json(r).into_response(),
        Err(e) => refuse(StatusCode::NOT_FOUND, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct Rating {
    ids: Vec<i64>,
    rating: u8,
}

async fn rate(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(r): Json<Rating>) -> Response {
    if r.rating > 5 {
        return refuse(StatusCode::BAD_REQUEST, "A rating is 0 to 5 stars.");
    }
    match stats::rate(&state.db.lock(), me.id, &r.ids, r.rating) {
        Ok(n) => Json(json!({ "changed": n })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Star {
    ids: Vec<i64>,
    on: bool,
}

async fn star(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(s): Json<Star>) -> Response {
    match stats::star(&state.db.lock(), me.id, &s.ids, s.on) {
        Ok(n) => Json(json!({ "changed": n })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Resume {
    track: i64,
    position_ms: i64,
}

/// Where a long song was stopped, so it starts there next time.
async fn resume(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(r): Json<Resume>) -> Response {
    match stats::remember(&state.db.lock(), me.id, r.track, r.position_ms) {
        Ok(kept) => Json(json!({ "resume_ms": kept })).into_response(),
        Err(e) => failed(&e),
    }
}

async fn track_chapters(AxState(state): AxState<State>, Path(track): Path<i64>) -> Response {
    match crate::chapters::of(&state.db.lock(), track) {
        Ok(c) => Json(c).into_response(),
        Err(e) => failed(&e),
    }
}

async fn track_stats(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(track): Path<i64>) -> Response {
    match stats::of(&state.db.lock(), me.id, track) {
        Ok(s) => Json(s).into_response(),
        Err(e) => failed(&e),
    }
}

pub(crate) fn failed(e: &anyhow::Error) -> Response {
    tracing::error!("{e:#}");
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": format!("{e:#}") }))).into_response()
}

/// Answers once the database is open and upgraded; the install script waits
/// for this before calling an upgrade done.
async fn health(AxState(state): AxState<State>) -> Json<Value> {
    let schema = db::schema_version(&state.db.lock()).unwrap_or(-1);
    Json(json!({ "name": "aoede", "version": env!("CARGO_PKG_VERSION"), "schema": schema }))
}

/// Every genre, once each, for the genre box when editing.
async fn genres(AxState(state): AxState<State>) -> Response {
    match browse::genres(&state.db.lock()) {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(&e),
    }
}

/// Every library, each saying whether the one asking has hidden it.
async fn libraries(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    let conn = state.db.lock();
    match library::summaries(&conn).and_then(|list| Ok((list, library::hidden(&conn, me.id)?))) {
        Ok((list, hidden)) => Json(
            list.into_iter()
                .map(|l| {
                    let mut v = json!(l);
                    v["hidden"] = json!(hidden.contains(&l.library.id));
                    v
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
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

async fn scan_start(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(mut req): Json<ScanRequest>) -> Response {
    if state.scanner.progress.lock().running {
        return (StatusCode::CONFLICT, Json(json!({ "error": "a scan is running already" }))).into_response();
    }
    // "Every library": every one this person has not hidden.
    if req.libraries.is_empty() {
        match library::shown(&state.db.lock(), me.id) {
            Ok(ids) if ids.is_empty() => return refuse(StatusCode::BAD_REQUEST, "Every library is hidden; show one to scan it."),
            Ok(ids) => req.libraries = ids,
            Err(e) => return failed(&e),
        }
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

#[derive(Deserialize)]
struct OneCopy {
    on: bool,
}

/// Whether the asker sees one copy of each song in the song list, and how
/// many songs have another copy.
async fn one_copy(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    let conn = state.db.lock();
    let copies = conn.query_row("SELECT count(*) FROM tracks WHERE status = 'ok' AND dup_key IS NOT NULL", [], |r| r.get::<_, i64>(0));
    let hidden = conn.query_row("SELECT count(*) FROM tracks WHERE status = 'ok' AND dup_rank > 0", [], |r| r.get::<_, i64>(0));
    match (crate::dups::one_copy(&conn, me.id), copies, hidden) {
        (Ok(on), Ok(copies), Ok(hidden)) => Json(json!({ "on": on, "songs_with_copies": copies, "left_out": hidden })).into_response(),
        (Err(e), _, _) => failed(&e),
        (_, Err(e), _) | (_, _, Err(e)) => failed(&e.into()),
    }
}

/// Only the asker's own list changes.
async fn one_copy_set(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(o): Json<OneCopy>) -> Response {
    match crate::dups::set_one_copy(&state.db.lock(), me.id, o.on) {
        Ok(()) => Json(json!({ "on": o.on })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Hide {
    hidden: bool,
}

/// Hides a library from the asker's All music, or shows it again; only
/// theirs, and nothing about the library itself changes.
async fn library_hide(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, Json(h): Json<Hide>) -> Response {
    let conn = state.db.lock();
    if !matches!(library::get(&conn, id), Ok(Some(_))) {
        return refuse(StatusCode::NOT_FOUND, "no such library");
    }
    match library::set_hidden(&conn, me.id, id, h.hidden) {
        Ok(ids) => Json(json!({ "hidden": ids })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct FolderRescan {
    /// The folder, relative to the library ("" for all of it).
    #[serde(default)]
    path: String,
    /// Take its songs out of Aoede first, so they come back as new.
    #[serde(default)]
    forget: bool,
}

/// Reads one folder again (see `Scanner::run_folder`); the scan's progress
/// shows on the page as any scan's.
async fn rescan_folder(AxState(state): AxState<State>, Path(id): Path<i64>, Json(req): Json<FolderRescan>) -> Response {
    if let Some(no) = busy(&state) {
        return no;
    }
    if req.path.split('/').any(|part| part == "..") {
        return refuse(StatusCode::BAD_REQUEST, "that is not a folder of the library");
    }
    if !matches!(library::get(&state.db.lock(), id), Ok(Some(_))) {
        return refuse(StatusCode::NOT_FOUND, "no such library");
    }
    let scanner = state.scanner.clone();
    let (db_path, data) = (state.cfg.db_path(), state.cfg.data.clone());
    scanner.progress.lock().running = true;
    std::thread::spawn(move || {
        if let Err(e) = scanner.run_folder(&db_path, &data, id, &req.path, req.forget) {
            tracing::warn!("folder scan ended: {e:#}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

#[derive(Deserialize)]
struct InLibrary {
    #[serde(default)]
    path: String,
}

/// How many songs a folder holds, and how many of them carry plays,
/// ratings or playlist places (what forgetting them would lose).
/// What is in the libraries' trash folders.
async fn trash_list(AxState(state): AxState<State>) -> Response {
    match tokio::task::spawn_blocking(move || crate::trash::list(&state.db)).await {
        Ok(Ok(bins)) => Json(bins).into_response(),
        Ok(Err(e)) => failed(&e),
        Err(e) => failed(&anyhow::anyhow!(e)),
    }
}

#[derive(Deserialize)]
struct EmptyTrash {
    /// The trash folder, as `/api/trash` gives it.
    path: std::path::PathBuf,
    /// One plan's folder in it; everything when left out.
    name: Option<String>,
}

/// Deletes what is in a trash folder, or one plan's folder in it.
async fn trash_empty(AxState(state): AxState<State>, Json(e): Json<EmptyTrash>) -> Response {
    match tokio::task::spawn_blocking(move || crate::trash::empty(&state.db, &e.path, e.name.as_deref())).await {
        Ok(Ok(files)) => Json(json!({ "files": files })).into_response(),
        Ok(Err(e)) => bad(&e),
        Err(e) => failed(&anyhow::anyhow!(e)),
    }
}

async fn folder_counts(AxState(state): AxState<State>, Path(id): Path<i64>, Query(q): Query<InLibrary>) -> Response {
    match crate::scan::folder_counts(&state.db.lock(), id, &q.path) {
        Ok((songs, marked, listed)) => Json(json!({ "songs": songs, "marked": marked, "listed": listed })).into_response(),
        Err(e) => failed(&e),
    }
}

/// The folders inside a folder of a library (never outside it), for
/// choosing one to scan again.
async fn library_subfolders(AxState(state): AxState<State>, Path(id): Path<i64>, Query(q): Query<InLibrary>) -> Response {
    let rel = q.path.trim_matches('/').to_string();
    if rel.split('/').any(|part| part == ".." || part == ".") {
        return refuse(StatusCode::BAD_REQUEST, "that is not a folder of the library");
    }
    let Ok(Some(lib)) = library::get(&state.db.lock(), id) else {
        return refuse(StatusCode::NOT_FOUND, "no such library");
    };
    let abs = lib.path.join(&rel);
    match tokio::task::spawn_blocking(move || library::subfolders(&abs)).await {
        Ok(Ok(folders)) => {
            let parent = (!rel.is_empty()).then(|| rel.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_string()));
            Json(json!({ "path": rel, "parent": parent, "folders": folders })).into_response()
        }
        Ok(Err(e)) => refuse(StatusCode::NOT_FOUND, &format!("{e:#}")),
        Err(e) => failed(&anyhow::anyhow!("{e}")),
    }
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
    playlist: Option<i64>,
    #[serde(default)]
    sort: String,
    #[serde(default)]
    desc: bool,
    #[serde(default)]
    offset: i64,
    limit: Option<i64>,
    /// Count the whole view too (the default); the song list asks only for
    /// its first page.
    count: Option<bool>,
    /// Only songs with names guessed from their file names.
    guessed: Option<bool>,
}

impl ListQuery {
    /// `user`: who is asking; only their own playlists can be shown.
    fn filter(&self, conn: &rusqlite::Connection, user: i64) -> anyhow::Result<Filter> {
        if let Some(id) = self.playlist {
            anyhow::ensure!(playlists::owner_of(conn, id)? == Some(user), "no such playlist");
        }
        let members = self.playlist.map(|id| playlists::members(conn, id)).transpose()?;
        let list = match self.playlist {
            Some(id) => playlists::get(conn, id)?.filter(|p| p.1 == playlists::Kind::List).map(|_| id),
            None => None,
        };
        Ok(Filter {
            library: self.library,
            genre: self.genre.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            q: self.q.clone(),
            guessed: self.guessed.unwrap_or(false),
            hidden: if self.library.is_none() && members.is_none() { library::hidden(conn, user)? } else { Vec::new() },
            one_copy: crate::dups::one_copy(conn, user)?,
            members,
            list,
            user,
        })
    }
}

/// A page of the song list. Run off the async threads: while it waits for
/// the database, other requests (the page, art, streams) go on; and one the
/// browser gave up on before its turn (scrolled past) is skipped.
async fn tracks(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<ListQuery>) -> Response {
    let gone = Gone::new();
    let flag = gone.flag();
    let work = tokio::task::spawn_blocking(move || {
        let conn = state.db.lock();
        if flag.load(std::sync::atomic::Ordering::Relaxed) {
            return StatusCode::NO_CONTENT.into_response();
        }
        if let Some(id) = q.playlist
            && let Err(no) = mine(&conn, id, &me)
        {
            return no;
        }
        let page = q.filter(&conn, me.id).and_then(|f| {
            browse::page(&conn, &f, &q.sort, q.desc, q.offset, q.limit.unwrap_or(200), q.count.unwrap_or(true))
        });
        match page {
            Ok(page) => Json(page).into_response(),
            Err(e) => failed(&e),
        }
    });
    let answer = work.await.unwrap_or_else(|e| failed(&anyhow::anyhow!("{e}")));
    drop(gone);
    answer
}

/// Set when a request's handler is dropped (the browser went away), so
/// work queued for it can be skipped.
struct Gone(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Gone {
    fn new() -> Self {
        Self(std::sync::Arc::default())
    }

    fn flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.0.clone()
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

async fn columns(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<ListQuery>) -> Response {
    let conn = state.db.lock();
    if let Some(id) = q.playlist
        && let Err(no) = mine(&conn, id, &me)
    {
        return no;
    }
    match q.filter(&conn, me.id).and_then(|f| browse::columns(&conn, &f)) {
        Ok(c) => Json(c).into_response(),
        Err(e) => failed(&e),
    }
}

async fn albums(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<ListQuery>) -> Response {
    let conn = state.db.lock();
    if let Some(id) = q.playlist
        && let Err(no) = mine(&conn, id, &me)
    {
        return no;
    }
    match q.filter(&conn, me.id).and_then(|f| browse::albums(&conn, &f, &[])) {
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

async fn track_ids(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<ListQuery>) -> Response {
    let conn = state.db.lock();
    if let Some(id) = q.playlist
        && let Err(no) = mine(&conn, id, &me)
    {
        return no;
    }
    match q.filter(&conn, me.id).and_then(|f| browse::ids(&conn, &f, &q.sort, q.desc)) {
        Ok(ids) => Json(ids).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct IdsQuery {
    /// Comma-separated.
    ids: String,
}

async fn tracks_by_id(AxState(state): AxState<State>, Extension(me): Extension<User>, Query(q): Query<IdsQuery>) -> Response {
    let ids: Vec<i64> = q.ids.split(',').filter_map(|s| s.trim().parse().ok()).take(1000).collect();
    match browse::by_ids(&state.db.lock(), me.id, &ids) {
        Ok(rows) => Json(rows).into_response(),
        Err(e) => failed(&e),
    }
}

/// What the player needs to start a track: its details, where to stream
/// it from, and whether that stream is converted (then seeking asks for a
/// new stream with `?start=` instead of jumping within it).
async fn play(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(track): Path<i64>, Query(q): Query<StreamQuery>) -> Response {
    let (row, source, chapters, resumes, resume_ms, gain) = {
        let conn = state.db.lock();
        let (row, source) = match (browse::by_ids(&conn, me.id, &[track]), stream::locate(&conn, track)) {
            (Ok(mut rows), Ok(Some(src))) if !rows.is_empty() => (rows.remove(0), src),
            (Err(e), _) | (_, Err(e)) => return failed(&e),
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        let extra = (|| -> anyhow::Result<_> {
            let resumes = stats::resumes(&conn, track)?;
            let point = if resumes { stats::resume_point(&conn, me.id, track)? } else { None };
            Ok((crate::chapters::of(&conn, track)?, resumes, point, crate::levels::of(&conn, track)?))
        })();
        match extra {
            Ok((chapters, resumes, point, gain)) => (row, source, chapters, resumes, point, gain),
            Err(e) => return failed(&e),
        }
    };
    let delivery = stream::delivery(&source, q.saver()).await;
    let url = if q.saver() { format!("api/stream/{track}?quality=saver") } else { format!("api/stream/{track}") };
    Json(json!({
        "track": row, "delivery": delivery, "converted": delivery.converted(), "url": url,
        "chapters": chapters, "resumes": resumes, "resume_ms": resume_ms, "gain": gain,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct StreamQuery {
    /// Seconds into the song, for converted streams.
    start: Option<f64>,
    /// "saver": every song as 128 kbit/s Opus.
    quality: Option<String>,
}

impl StreamQuery {
    fn saver(&self) -> bool {
        self.quality.as_deref() == Some("saver")
    }
}

async fn stream_track(AxState(state): AxState<State>, Path(track): Path<i64>, Query(q): Query<StreamQuery>, headers: HeaderMap) -> Response {
    let source = match stream::locate(&state.db.lock(), track) {
        Ok(Some(s)) => s,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return failed(&e),
    };
    let result = match stream::delivery(&source, q.saver()).await {
        stream::Delivery::Direct => stream::send_file(&source, &headers).await,
        to => stream::send_converted(&source, to, q.start.unwrap_or(0.0).max(0.0), state.conversions.clone()).await,
    };
    result.unwrap_or_else(|e| failed(&e))
}

/// The play queue, kept on the server so a reload or another browser
/// carries on from it. The track list and the place in it are stored
/// apart, so moving on to the next song does not rewrite the whole list.
#[derive(Deserialize, serde::Serialize, Default)]
struct Queue {
    #[serde(default)]
    tracks: Vec<i64>,
    #[serde(default)]
    current: i64,
    #[serde(default)]
    position_ms: i64,
}

#[derive(Deserialize, serde::Serialize, Default)]
struct Place {
    current: i64,
    position_ms: i64,
}

/// Longest queue kept: the whole of a large library.
const MAX_QUEUE: usize = 250_000;

async fn queue_get(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    let conn = state.db.lock();
    let read = || -> anyhow::Result<Queue> {
        let tracks = db::setting(&conn, &format!("queue.tracks.{}", me.id))?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let place: Place = db::setting(&conn, &format!("queue.place.{}", me.id))?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Ok(Queue { tracks, current: place.current, position_ms: place.position_ms })
    };
    match read() {
        Ok(q) => Json(q).into_response(),
        Err(e) => failed(&e),
    }
}

async fn queue_put(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(q): Json<Queue>) -> Response {
    if q.tracks.len() > MAX_QUEUE {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "error": "the queue is too long" }))).into_response();
    }
    let conn = state.db.lock();
    let write = || -> anyhow::Result<()> {
        db::atomic(&conn, || -> anyhow::Result<()> {
            db::set_setting(&conn, &format!("queue.tracks.{}", me.id), &serde_json::to_string(&q.tracks)?)?;
            db::set_setting(&conn, &format!("queue.place.{}", me.id), &serde_json::to_string(&Place { current: q.current, position_ms: q.position_ms })?)
        })
    };
    match write() {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(&e),
    }
}

async fn queue_position(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(p): Json<Place>) -> Response {
    let saved = serde_json::to_string(&p).map_err(anyhow::Error::from).and_then(|text| db::set_setting(&state.db.lock(), &format!("queue.place.{}", me.id), &text));
    match saved {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(&e),
    }
}

async fn track_info(AxState(state): AxState<State>, Path(track): Path<i64>) -> Response {
    let found = info::stored(&state.db.lock(), track);
    match found {
        Ok(Some((stored, path))) => Json(json!({ "track": stored, "file": info::file(&path).await })).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed(&e),
    }
}

/// The seek bar's waveform: `wave::BARS` bytes, 0–255.
async fn waveform(AxState(state): AxState<State>, Path(track): Path<i64>, headers: HeaderMap) -> Response {
    let stored = match wave::stored(&state.db.lock(), track) {
        Ok(Some(s)) => s,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return failed(&e),
    };
    let etag = format!("\"{track}-{}\"", stored.mtime);
    let cache_headers = [(header::ETAG, etag.clone()), (header::CACHE_CONTROL, "private, no-cache".to_string())];
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return (StatusCode::NOT_MODIFIED, cache_headers).into_response();
    }
    let bars = if let Some(bars) = stored.bars {
        bars
    } else {
        // One song is measured at a time; others wait their turn.
        let Ok(_slot) = state.waves.acquire().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
        let file = stored.file.clone();
        match tokio::task::spawn_blocking(move || wave::measure(&file, false)).await {
            Ok(Ok(bars)) => {
                if let Err(e) = wave::save(&state.db.lock(), track, stored.mtime, &bars) {
                    tracing::warn!("keeping the waveform for track {track}: {e:#}");
                }
                bars
            }
            Ok(Err(e)) => {
                tracing::warn!("waveform for track {track}: {e:#}");
                return StatusCode::NOT_FOUND.into_response();
            }
            Err(e) => return failed(&anyhow::anyhow!("{e}")),
        }
    };
    (cache_headers, [(header::CONTENT_TYPE, "application/octet-stream".to_string())], bars).into_response()
}

/// Libraries are not changed while a scan or a damage check is reading them.
fn busy(state: &State) -> Option<Response> {
    if state.scanner.progress.lock().running || state.checker.progress.lock().running {
        return Some(refuse(StatusCode::CONFLICT, "A scan or a check for damage is running; stop it or wait for it to finish."));
    }
    None
}

#[derive(Deserialize)]
struct NewLibrary {
    name: String,
    path: String,
    #[serde(default = "music")]
    kind: String,
}

fn music() -> String {
    "music".into()
}

async fn library_add(AxState(state): AxState<State>, Json(l): Json<NewLibrary>) -> Response {
    match library::add(&state.db.lock(), &l.name, std::path::Path::new(l.path.trim()), &l.kind) {
        Ok(lib) => (StatusCode::CREATED, Json(lib)).into_response(),
        Err(e) => bad(&e),
    }
}

#[derive(Deserialize)]
struct LibraryChange {
    name: Option<String>,
    path: Option<String>,
}

/// Renames a library or points it at another folder.
async fn library_change(AxState(state): AxState<State>, Path(id): Path<i64>, Json(c): Json<LibraryChange>) -> Response {
    if let Some(no) = busy(&state) {
        return no;
    }
    let conn = state.db.lock();
    let Ok(Some(mut lib)) = library::get(&conn, id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(name) = c.name.filter(|n| n.trim() != lib.name) {
        lib = match library::rename(&conn, id, &name) {
            Ok(l) => l,
            Err(e) => return bad(&e),
        };
    }
    if let Some(path) = c.path.map(|p| std::path::PathBuf::from(p.trim())).filter(|p| *p != lib.path) {
        lib = match library::set_path(&conn, id, &path) {
            Ok(l) => l,
            Err(e) => return bad(&e),
        };
    }
    Json(lib).into_response()
}

async fn library_remove(AxState(state): AxState<State>, Path(id): Path<i64>) -> Response {
    if let Some(no) = busy(&state) {
        return no;
    }
    match library::remove(&state.db.lock(), id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct SkipSwitch {
    folder: String,
    skip: bool,
}

/// Leaves a folder of a library out of scans, or takes it back in.
async fn library_skip(AxState(state): AxState<State>, Path(id): Path<i64>, Json(s): Json<SkipSwitch>) -> Response {
    let conn = state.db.lock();
    if !matches!(library::get(&conn, id), Ok(Some(_))) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match library::set_skip(&conn, id, &s.folder, s.skip) {
        Ok(lib) => Json(lib).into_response(),
        Err(e) => bad(&e),
    }
}

#[derive(Deserialize)]
struct FolderQuery {
    path: Option<String>,
}

/// The folders on the server inside one, for choosing a library's folder.
async fn folders(Query(q): Query<FolderQuery>) -> Response {
    let path = std::path::PathBuf::from(q.path.as_deref().map_or("/", str::trim));
    let path = path.canonicalize().unwrap_or(path);
    match library::subfolders(&path) {
        Ok(list) => Json(json!({
            "path": path,
            "parent": path.parent(),
            "folders": list,
        }))
        .into_response(),
        Err(e) => bad(&e),
    }
}

#[derive(Deserialize)]
struct WaveformsSwitch {
    on: bool,
}

/// Whether scans of a library work out its waveforms ahead of time.
async fn library_waveforms(AxState(state): AxState<State>, Path(id): Path<i64>, Json(w): Json<WaveformsSwitch>) -> Response {
    match library::set_waveforms(&state.db.lock(), id, w.on) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed(&e),
    }
}

// ---- Network (Settings → Network) -------------------------------------------

/// The port as set: from the page (kept in the database), else the settings file.
fn chosen_port(state: &State) -> anyhow::Result<(u16, &'static str)> {
    Ok(match db::setting(&state.db.lock(), "net.port")?.and_then(|p| p.parse().ok()) {
        Some(p) => (p, "page"),
        None => (state.cfg.addr.port(), "file"),
    })
}

/// How Aoede is reached: what is set, what is open, and how this browser
/// got here.
async fn network(
    AxState(state): AxState<State>,
    client: Option<axum::Extension<crate::guard::Client>>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let (port, from) = match chosen_port(&state) {
        Ok(p) => p,
        Err(e) => return failed(&e),
    };
    let cfg = &state.cfg;
    let peer_ip = peer.map(|p| crate::config::canonical(p.0.0.ip()));
    let you = client.map(|c| c.0);
    let via_proxy = peer_ip.is_some_and(|ip| cfg.trusted_proxies.iter().any(|n| n.contains(ip)));
    let list = |v: &[crate::config::Net]| v.iter().map(crate::config::Net::text).collect::<Vec<_>>();
    Json(json!({
        "port": port,
        "port_from": from,
        "file_port": cfg.addr.port(),
        "address": cfg.addr.ip().to_string(),
        "open": state.net.ports(),
        "allow_from": list(&cfg.allow_from),
        "trusted_proxies": list(&cfg.trusted_proxies),
        "hosts": cfg.hosts,
        "settings_file": std::env::var("AOEDE_ENV_FILE").unwrap_or_else(|_| "/etc/aoede.env".into()),
        "you": {
            "address": you.as_ref().map(|c| c.ip.clone()),
            "https": you.as_ref().is_some_and(|c| c.https),
            "via_proxy": via_proxy,
            "proxy": if via_proxy { peer_ip.map(|i| i.to_string()) } else { None },
            "host": headers.get(header::HOST).and_then(|h| h.to_str().ok()),
        },
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PortChange {
    port: u16,
    /// Finish even though nothing has connected on the new port yet.
    #[serde(default)]
    force: bool,
}

pub(crate) fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Step one of a port change: listen on the new port too. The old stays
/// open, and nothing is saved, until `port_finish`.
async fn port_try(AxState(state): AxState<State>, Json(c): Json<PortChange>) -> Response {
    if c.port < 1024 {
        return refuse(StatusCode::BAD_REQUEST, "Ports below 1024 need root, which Aoede never runs as; choose 1024–65535.");
    }
    if state.net.ports().iter().any(|p| p.port == c.port) {
        return refuse(StatusCode::CONFLICT, "Aoede is already listening on that port.");
    }
    let addr = std::net::SocketAddr::new(state.cfg.addr.ip(), c.port);
    match state.net.open(addr).await {
        Ok(()) => Json(json!({ "open": state.net.ports() })).into_response(),
        Err(e) => refuse(StatusCode::CONFLICT, &format!("Could not listen on port {}: {}", c.port, e.root_cause())),
    }
}

/// Step two: keep the new port, close the others, and remember it.
async fn port_finish(AxState(state): AxState<State>, Json(c): Json<PortChange>) -> Response {
    let Some(new) = state.net.ports().into_iter().find(|p| p.port == c.port) else {
        return refuse(StatusCode::CONFLICT, "Aoede is not listening on that port; start the change again.");
    };
    if new.arrived == 0 && !c.force {
        return refuse(
            StatusCode::CONFLICT,
            "Nothing has connected on the new port yet. Point your reverse proxy at it (and open it in any firewall) first, or you would be locked out.",
        );
    }
    let saved = {
        let conn = state.db.lock();
        if c.port == state.cfg.addr.port() {
            conn.execute("DELETE FROM settings WHERE key = 'net.port'", []).map(|_| ()).map_err(anyhow::Error::from)
        } else {
            db::set_setting(&conn, "net.port", &c.port.to_string())
        }
    };
    if let Err(e) = saved {
        return failed(&e);
    }
    state.net.close_all_but(c.port);
    Json(json!({ "open": state.net.ports() })).into_response()
}

/// Calls a change off: stop listening on the new port.
async fn port_cancel(AxState(state): AxState<State>, Json(c): Json<PortChange>) -> Response {
    match chosen_port(&state) {
        Ok((current, _)) if current == c.port => refuse(StatusCode::CONFLICT, "That is the port in use; it stays open."),
        Ok(_) => {
            state.net.close(c.port);
            Json(json!({ "open": state.net.ports() })).into_response()
        }
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct SpeedQuery {
    bytes: Option<usize>,
}

/// Bytes to time a download with, for the connection check. They are
/// pseudo-random, so nothing on the way can shrink them by compressing.
async fn speed(Query(q): Query<SpeedQuery>) -> Response {
    let n = q.bytes.unwrap_or(1 << 20).min(16 << 20);
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15 ^ n as u64;
    let mut body = Vec::with_capacity(n + 8);
    while body.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        body.extend_from_slice(&x.to_le_bytes());
    }
    body.truncate(n);
    ([(header::CONTENT_TYPE, "application/octet-stream"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

// ---- Playlists (see `playlists`) -------------------------------------------------

/// A mistake in what was asked (a bad rule, a missing playlist): 400 with
/// a sentence the page can show.
fn bad(e: &anyhow::Error) -> Response {
    refuse(StatusCode::BAD_REQUEST, &format!("{e:#}"))
}

/// `Err` with a 404 unless playlist `id` is `me`'s: other people's
/// playlists are not there for them at all.
fn mine(conn: &rusqlite::Connection, id: i64, me: &User) -> Result<(), Response> {
    match playlists::owner_of(conn, id) {
        Ok(Some(owner)) if owner == me.id => Ok(()),
        Ok(_) => Err(refuse(StatusCode::NOT_FOUND, "No such playlist.")),
        Err(e) => Err(failed(&e)),
    }
}

async fn playlist_list(AxState(state): AxState<State>, Extension(me): Extension<User>) -> Response {
    match playlists::list(&state.db.lock(), me.id) {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct NewPlaylist {
    name: String,
    kind: playlists::Kind,
    parent: Option<i64>,
    rules: Option<playlists::Rules>,
    /// Songs to start a plain playlist with.
    #[serde(default)]
    tracks: Vec<i64>,
}

async fn playlist_create(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(n): Json<NewPlaylist>) -> Response {
    let conn = state.db.lock();
    let made = db::atomic(&conn, || -> anyhow::Result<i64> {
        let id = playlists::create(&conn, me.id, &n.name, n.kind, n.parent, n.rules.as_ref())?;
        if !n.tracks.is_empty() {
            playlists::add(&conn, id, &n.tracks, None)?;
        }
        Ok(id)
    });
    match made {
        Ok(id) => (StatusCode::CREATED, Json(json!({ "id": id }))).into_response(),
        Err(e) => bad(&e),
    }
}

/// How many songs rules would pick, or what is wrong with them.
async fn playlist_check(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(rules): Json<playlists::Rules>) -> Response {
    match playlists::check_rules(&state.db.lock(), me.id, &rules) {
        Ok(n) => Json(json!({ "count": n })).into_response(),
        Err(e) => bad(&e),
    }
}

async fn playlist_change(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, Json(c): Json<playlists::Change>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::change(&conn, id, &c) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => bad(&e),
    }
}

/// A built-in smart playlist's rules again.
async fn playlist_default(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::reset(&conn, id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => bad(&e),
    }
}

async fn playlist_delete(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::delete(&conn, id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => refuse(StatusCode::NOT_FOUND, "No such playlist."),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Songs {
    ids: Vec<i64>,
    /// Add before this position, or move to it.
    at: Option<usize>,
}

async fn playlist_add(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, Json(s): Json<Songs>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::add(&conn, id, &s.ids, s.at) {
        Ok(a) => Json(a).into_response(),
        Err(e) => bad(&e),
    }
}

async fn playlist_remove(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, Json(s): Json<Songs>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::remove(&conn, id, &s.ids) {
        Ok(n) => Json(json!({ "removed": n })).into_response(),
        Err(e) => bad(&e),
    }
}

async fn playlist_move(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>, Json(s): Json<Songs>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    match playlists::reorder(&conn, id, &s.ids, s.at.unwrap_or(usize::MAX)) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => bad(&e),
    }
}

#[derive(Deserialize)]
struct Import {
    name: String,
    text: String,
    parent: Option<i64>,
}

async fn playlist_import(AxState(state): AxState<State>, Extension(me): Extension<User>, Json(i): Json<Import>) -> Response {
    match playlists::import_m3u(&state.db.lock(), me.id, &i.name, &i.text, i.parent) {
        Ok(done) => (StatusCode::CREATED, Json(done)).into_response(),
        Err(e) => bad(&e),
    }
}

async fn playlist_m3u(AxState(state): AxState<State>, Extension(me): Extension<User>, Path(id): Path<i64>) -> Response {
    let conn = state.db.lock();
    if let Err(no) = mine(&conn, id, &me) {
        return no;
    }
    let name = match playlists::get(&conn, id) {
        Ok(Some((name, _, _))) => name,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "No such playlist."),
        Err(e) => return failed(&e),
    };
    match playlists::export_m3u(&conn, id) {
        Ok(text) => {
            // A file name with nothing that could break the header.
            let file: String = name.chars().map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' }).collect();
            (
                [
                    (header::CONTENT_TYPE, "audio/x-mpegurl; charset=utf-8".to_string()),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}.m3u8\"", file.trim())),
                ],
                text,
            )
                .into_response()
        }
        Err(e) => failed(&e),
    }
}
