//! Signing in and out, passwords, sessions, the activity log and the
//! people (`/api/session`, `/api/login`, `/api/setup`, `/api/account/…`,
//! `/api/users`), and the checks every other API request passes: a live
//! session (which tells who is asking, `Extension<User>`), the permission
//! a route needs, and, for anything that changes something, that it came
//! from Aoede's own page.

use axum::extract::{Path, Request, State as AxState};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{self, Session};
use crate::guard::Client;
use crate::users::{self, Permission, User};
use crate::{State, db};

/// What may be asked without signing in.
pub fn public_routes() -> Router<State> {
    Router::new()
        .route("/session", get(session))
        .route("/login", post(login))
        .route("/setup", post(setup))
}

pub fn routes() -> Router<State> {
    Router::new()
        .route("/logout", post(logout))
        .route("/account", get(account))
        .route("/account/password", post(change_password))
        .route("/account/sessions/{id}", delete(end_session))
        .route("/account/sessions/others", post(end_others))
        .route("/users", get(people).post(add_person).layer(axum::middleware::from_fn(need_admin)))
        .route(
            "/users/{id}",
            axum::routing::put(change_person).delete(remove_person).layer(axum::middleware::from_fn(need_admin)),
        )
        .route("/users/{id}/password", post(set_person_password).layer(axum::middleware::from_fn(need_admin)))
}

// ---- Permissions -------------------------------------------------------------

fn need(p: Permission, req: &Request) -> Option<Response> {
    let allowed = req.extensions().get::<User>().is_some_and(|u| u.may(p));
    (!allowed).then(|| refuse(StatusCode::FORBIDDEN, "You do not have permission for that. An admin can give it on the Users page."))
}

/// Route layers: only people with the permission get through.
pub async fn need_admin(req: Request, next: Next) -> Response {
    match need(Permission::Admin, &req) {
        Some(no) => no,
        None => next.run(req).await,
    }
}

pub async fn need_add_music(req: Request, next: Next) -> Response {
    match need(Permission::AddMusic, &req) {
        Some(no) => no,
        None => next.run(req).await,
    }
}

pub async fn need_fix_library(req: Request, next: Next) -> Response {
    match need(Permission::FixLibrary, &req) {
        Some(no) => no,
        None => next.run(req).await,
    }
}

/// Adding music or fixing the library: change plans and their history
/// serve both (a plan to move files to the trash, or to add them).
pub async fn need_add_or_fix(req: Request, next: Next) -> Response {
    if need(Permission::AddMusic, &req).is_none() || need(Permission::FixLibrary, &req).is_none() {
        next.run(req).await
    } else {
        refuse(StatusCode::FORBIDDEN, "You do not have permission for that. An admin can give it on the Users page.")
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn failed(e: &anyhow::Error) -> Response {
    tracing::error!("{e:#}");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
}

fn token(req_headers: &axum::http::HeaderMap) -> Option<String> {
    let cookies = req_headers.get(header::COOKIE)?.to_str().ok()?;
    auth::cookie(cookies, auth::SESSION_COOKIE).map(str::to_string)
}

/// Lets a request through only with a live session, which the handler can
/// then read as an `Extension<Session>`, and who it is, `Extension<User>`.
pub async fn require(AxState(state): AxState<State>, mut req: Request, next: Next) -> Response {
    let ip = req.extensions().get::<Client>().map(|c| c.ip.clone()).unwrap_or_default();
    let found = token(req.headers()).map(|t| {
        let conn = state.db.lock();
        auth::session_for(&conn, &t, &ip).and_then(|s| match s {
            Some(s) => Ok(users::get(&conn, s.user_id)?.map(|u| (s, u))),
            None => Ok(None),
        })
    });
    match found {
        Some(Ok(Some((s, u)))) => {
            req.extensions_mut().insert(s);
            req.extensions_mut().insert(u);
            next.run(req).await
        }
        Some(Err(e)) => failed(&e),
        _ => refuse(StatusCode::UNAUTHORIZED, "Sign in first."),
    }
}

/// Cross-site request protection. The cookie is `SameSite=Strict` already;
/// on top of that, anything that changes something must carry a header
/// another site cannot add, and a matching `Origin` when one is sent.
pub async fn same_site(req: Request, next: Next) -> Response {
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        let h = req.headers();
        let text = |n: header::HeaderName| h.get(n).and_then(|v| v.to_str().ok());
        let origin_ok = text(header::ORIGIN).is_none_or(|origin| {
            let origin_host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
            // Same host and port, exactly: another port is another site.
            text(header::HOST).is_some_and(|host| origin_host.eq_ignore_ascii_case(host))
        });
        if !origin_ok || h.get("x-aoede").is_none() {
            return refuse(StatusCode::FORBIDDEN, "Request refused (cross-site check).");
        }
    }
    next.run(req).await
}

fn cookie(value: &str, max_age: Option<i64>, https: bool) -> HeaderValue {
    let age = max_age.map(|a| format!("; Max-Age={a}")).unwrap_or_default();
    let secure = if https { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{}={value}; Path=/; HttpOnly; SameSite=Strict{age}{secure}", auth::SESSION_COOKIE))
        .expect("cookie values are ASCII")
}

/// A response that signs this browser in.
fn signed_in(token: &str, long: bool, client: &Client) -> Response {
    let mut res = Json(json!({ "signed_in": true })).into_response();
    let age = long.then_some(auth::LONG_SESSION);
    res.headers_mut().insert(header::SET_COOKIE, cookie(token, age, client.https));
    res
}

async fn session(AxState(state): AxState<State>, Extension(client): Extension<Client>, headers: axum::http::HeaderMap) -> Response {
    let conn = state.db.lock();
    // Until the first admin has a password, the page offers the setup code.
    let set = match users::first_admin(&conn) {
        Ok(a) => a.is_some_and(|a| a.has_password),
        Err(e) => return failed(&e),
    };
    let current = token(&headers).and_then(|t| auth::session_for(&conn, &t, &client.ip).ok().flatten());
    let me = current.as_ref().and_then(|s| users::get(&conn, s.user_id).ok().flatten());
    // Whether anyone besides the first admin exists: then the name is asked.
    let people = users::list(&conn).map_or(1, |l| l.len());
    Json(json!({
        "password_set": set,
        "signed_in": me.is_some(),
        "user": me,
        "people": people,
        "https": client.https,
        "min_password": auth::MIN_PASSWORD,
    }))
    .into_response()
}

/// Checked against when no password is set yet, so that case takes as long
/// as a wrong password.
fn decoy_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| auth::hash_password("decoy password").unwrap_or_default())
}

/// `Err` with the response when this address must wait.
fn check_limit(state: &State, client: &Client) -> Result<String, Response> {
    let key = format!("ip:{}", client.ip);
    match state.limiter.check(&key, db::now()) {
        Ok(()) => Ok(key),
        Err(wait) => {
            let mins = (wait + 59) / 60;
            Err(refuse(
                StatusCode::TOO_MANY_REQUESTS,
                &format!("Too many wrong attempts. Try again in {mins} minute{}.", if mins == 1 { "" } else { "s" }),
            ))
        }
    }
}

#[derive(Deserialize)]
struct Login {
    /// Who; may be left out while only one person exists.
    #[serde(default)]
    name: String,
    password: String,
    /// "Keep me signed in" on this device.
    #[serde(default)]
    keep: bool,
}

async fn login(AxState(state): AxState<State>, Extension(client): Extension<Client>, Json(body): Json<Login>) -> Response {
    let key = match check_limit(&state, &client) {
        Ok(k) => k,
        Err(res) => return res,
    };
    let found = {
        let conn = state.db.lock();
        let who = if body.name.trim().is_empty() {
            // No name given: fine while there is only one person.
            users::list(&conn).map(|l| if l.len() == 1 { l.into_iter().next() } else { None })
        } else {
            users::by_name(&conn, &body.name)
        };
        who.and_then(|u| match u {
            Some(u) => Ok(Some((users::password_hash(&conn, u.id)?, u))),
            None => Ok(None),
        })
    };
    let (stored, user) = match found {
        Ok(Some((hash, u))) => (hash, Some(u)),
        Ok(None) => (None, None),
        Err(e) => return failed(&e),
    };
    // A wrong name takes as long as a wrong password, and says the same.
    let hash = stored.clone().unwrap_or_else(|| decoy_hash().to_string());
    let password = body.password;
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&password, &hash)).await.unwrap_or(false);
    let conn = state.db.lock();
    // A new install: the first admin has no password yet (use a setup code).
    if users::first_admin(&conn).is_ok_and(|a| a.is_some_and(|a| !a.has_password)) && stored.is_none() {
        return refuse(StatusCode::CONFLICT, "No password is set yet.");
    }
    let user = match user {
        Some(u) if ok && stored.is_some() => u,
        _ => {
            state.limiter.fail(&key, db::now());
            tracing::warn!("wrong name or password from {}", client.ip);
            db::log(&conn, "wrong-password", body.name.trim(), &client.ip, &client.agent);
            let ask_name = users::list(&conn).map_or(true, |l| l.len() > 1);
            return refuse(StatusCode::UNAUTHORIZED, if ask_name { "That name and password do not match." } else { "That is not the password." });
        }
    };
    state.limiter.clear(&key);
    let _ = auth::prune(&conn);
    match auth::start_session(&conn, user.id, body.keep, &client.ip, &client.agent) {
        Ok(token) => {
            db::log_as(&conn, user.id, "signed-in", if body.keep { "kept signed in" } else { "" }, &client.ip, &client.agent);
            signed_in(&token, body.keep, &client)
        }
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct Setup {
    code: String,
    password: String,
    #[serde(default)]
    keep: bool,
}

/// Sets the password with a setup code from the server (`aoede setup-code`):
/// the first time, or when it is forgotten.
async fn setup(AxState(state): AxState<State>, Extension(client): Extension<Client>, Json(body): Json<Setup>) -> Response {
    let key = match check_limit(&state, &client) {
        Ok(k) => k,
        Err(res) => return res,
    };
    if body.password.chars().count() < auth::MIN_PASSWORD {
        return refuse(StatusCode::BAD_REQUEST, &format!("Use at least {} characters.", auth::MIN_PASSWORD));
    }
    let code_ok = match auth::setup_code_ok(&state.db.lock(), &body.code) {
        Ok(ok) => ok,
        Err(e) => return failed(&e),
    };
    if !code_ok {
        state.limiter.fail(&key, db::now());
        db::log(&state.db.lock(), "wrong-setup-code", "", &client.ip, &client.agent);
        return refuse(StatusCode::UNAUTHORIZED, "That setup code is wrong or has run out. Make a new one on the server: aoede setup-code");
    }
    let password = body.password;
    let hash = match tokio::task::spawn_blocking(move || auth::hash_password(&password)).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return failed(&e),
        Err(e) => return failed(&anyhow::anyhow!(e)),
    };
    state.limiter.clear(&key);
    let conn = state.db.lock();
    // A setup code is for the first admin (see `users::first_admin`).
    let result = users::first_admin(&conn).and_then(|admin| {
        let admin = admin.ok_or_else(|| anyhow::anyhow!("there is no admin"))?;
        users::set_password_hash(&conn, admin.id, &hash)?;
        conn.execute("DELETE FROM settings WHERE key = 'auth.setup'", [])?;
        Ok((admin.id, auth::start_session(&conn, admin.id, body.keep, &client.ip, &client.agent)?))
    });
    match result {
        Ok((admin, token)) => {
            db::log_as(&conn, admin, "password-set", "with a setup code", &client.ip, &client.agent);
            signed_in(&token, body.keep, &client)
        }
        Err(e) => failed(&e),
    }
}

async fn logout(AxState(state): AxState<State>, Extension(client): Extension<Client>, Extension(s): Extension<Session>) -> Response {
    let conn = state.db.lock();
    if let Err(e) = auth::end_session(&conn, s.id) {
        return failed(&e);
    }
    db::log_as(&conn, s.user_id, "signed-out", "", &client.ip, &client.agent);
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie("", Some(0), client.https));
    res
}

/// Your signed-in devices and the activity log, for Settings → Account.
/// An admin sees everyone's activity, with names; others see their own.
async fn account(AxState(state): AxState<State>, Extension(s): Extension<Session>, Extension(me): Extension<User>) -> Response {
    let conn = state.db.lock();
    let sessions = match auth::sessions(&conn, me.id) {
        Ok(list) => list,
        Err(e) => return failed(&e),
    };
    let activity: rusqlite::Result<Vec<serde_json::Value>> = conn
        .prepare(
            "SELECT a.at, a.what, a.detail, a.ip, a.agent, u.name FROM activity a LEFT JOIN users u ON u.id = a.user_id
             WHERE ?1 OR a.user_id = ?2 ORDER BY a.id DESC LIMIT 100",
        )
        .and_then(|mut stmt| {
            stmt.query_map(rusqlite::params![me.admin, me.id], |r| {
                Ok(json!({ "at": r.get::<_, i64>(0)?, "what": r.get::<_, String>(1)?, "detail": r.get::<_, String>(2)?,
                    "ip": r.get::<_, String>(3)?, "agent": r.get::<_, String>(4)?, "who": r.get::<_, Option<String>>(5)? }))
            })?
            .collect()
        });
    match activity {
        Ok(activity) => Json(json!({ "current": s.id, "user": me, "sessions": sessions, "activity": activity })).into_response(),
        Err(e) => failed(&e.into()),
    }
}

#[derive(Deserialize)]
struct NewPassword {
    current: String,
    new: String,
}

/// Changes the password. Every other device is signed out; this one stays in.
async fn change_password(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(s): Extension<Session>,
    Json(body): Json<NewPassword>,
) -> Response {
    let key = match check_limit(&state, &client) {
        Ok(k) => k,
        Err(res) => return res,
    };
    if body.new.chars().count() < auth::MIN_PASSWORD {
        return refuse(StatusCode::BAD_REQUEST, &format!("Use at least {} characters.", auth::MIN_PASSWORD));
    }
    let hash = match users::password_hash(&state.db.lock(), s.user_id) {
        Ok(Some(h)) => h,
        Ok(None) => return refuse(StatusCode::CONFLICT, "No password is set yet."),
        Err(e) => return failed(&e),
    };
    let (current, new) = (body.current, body.new);
    let work = tokio::task::spawn_blocking(move || auth::verify_password(&current, &hash).then(|| auth::hash_password(&new))).await;
    let new_hash = match work {
        Ok(Some(Ok(h))) => h,
        Ok(Some(Err(e))) => return failed(&e),
        Ok(None) => {
            state.limiter.fail(&key, db::now());
            db::log_as(&state.db.lock(), s.user_id, "wrong-password", "changing the password", &client.ip, &client.agent);
            return refuse(StatusCode::UNAUTHORIZED, "The current password is not right.");
        }
        Err(e) => return failed(&anyhow::anyhow!(e)),
    };
    state.limiter.clear(&key);
    let conn = state.db.lock();
    match users::set_password_hash(&conn, s.user_id, &new_hash).and_then(|()| auth::start_session(&conn, s.user_id, s.long, &client.ip, &client.agent)) {
        Ok(token) => {
            db::log_as(&conn, s.user_id, "password-changed", "other devices signed out", &client.ip, &client.agent);
            signed_in(&token, s.long, &client)
        }
        Err(e) => failed(&e),
    }
}

async fn end_session(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(s): Extension<Session>,
    Path(id): Path<i64>,
) -> Response {
    if id == s.id {
        return refuse(StatusCode::CONFLICT, "To sign this device out, use Sign out.");
    }
    let conn = state.db.lock();
    // Only your own devices.
    let yours = auth::sessions(&conn, s.user_id).map(|l| l.iter().any(|x| x.id == id));
    match yours.and_then(|yours| if yours { auth::end_session(&conn, id) } else { Ok(false) }) {
        Ok(true) => {
            db::log_as(&conn, s.user_id, "device-signed-out", "", &client.ip, &client.agent);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, "That device is signed out already."),
        Err(e) => failed(&e),
    }
}

async fn end_others(AxState(state): AxState<State>, Extension(client): Extension<Client>, Extension(s): Extension<Session>) -> Response {
    let conn = state.db.lock();
    match conn.execute("DELETE FROM sessions WHERE id != ?1 AND user_id = ?2", [s.id, s.user_id]) {
        Ok(n) => {
            db::log_as(&conn, s.user_id, "devices-signed-out", &format!("{n} other"), &client.ip, &client.agent);
            Json(json!({ "ended": n })).into_response()
        }
        Err(e) => failed(&e.into()),
    }
}

// ---- People (admins only) ----------------------------------------------------

async fn people(AxState(state): AxState<State>) -> Response {
    match users::list(&state.db.lock()) {
        Ok(list) => Json(json!({ "users": list })).into_response(),
        Err(e) => failed(&e),
    }
}

#[derive(Deserialize)]
struct NewPerson {
    name: String,
    password: String,
    #[serde(default)]
    admin: bool,
    #[serde(default)]
    add_music: bool,
    #[serde(default)]
    fix_library: bool,
}

async fn hashed(password: String) -> Result<String, Response> {
    if password.chars().count() < auth::MIN_PASSWORD {
        return Err(refuse(StatusCode::BAD_REQUEST, &format!("Use at least {} characters for the password.", auth::MIN_PASSWORD)));
    }
    match tokio::task::spawn_blocking(move || auth::hash_password(&password)).await {
        Ok(Ok(h)) => Ok(h),
        Ok(Err(e)) => Err(failed(&e)),
        Err(e) => Err(failed(&anyhow::anyhow!(e))),
    }
}

async fn add_person(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(me): Extension<User>,
    Json(body): Json<NewPerson>,
) -> Response {
    let hash = match hashed(body.password).await {
        Ok(h) => h,
        Err(res) => return res,
    };
    let conn = state.db.lock();
    match users::create(&conn, &body.name, Some(&hash), body.admin, body.add_music, body.fix_library) {
        Ok(u) => {
            db::log_as(&conn, me.id, "user-added", &u.name, &client.ip, &client.agent);
            (StatusCode::CREATED, Json(u)).into_response()
        }
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

async fn change_person(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(me): Extension<User>,
    Path(id): Path<i64>,
    Json(body): Json<users::Change>,
) -> Response {
    let conn = state.db.lock();
    match users::change(&conn, id, &body) {
        Ok(u) => {
            let what = format!("{}: admin {}, add music {}, fix library {}", u.name, u.admin, u.add_music, u.fix_library);
            db::log_as(&conn, me.id, "user-changed", &what, &client.ip, &client.agent);
            Json(u).into_response()
        }
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

async fn remove_person(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(me): Extension<User>,
    Path(id): Path<i64>,
) -> Response {
    if id == me.id {
        return refuse(StatusCode::CONFLICT, "You cannot remove yourself.");
    }
    let conn = state.db.lock();
    let name = users::get(&conn, id).ok().flatten().map(|u| u.name).unwrap_or_default();
    match users::remove(&conn, id) {
        Ok(true) => {
            db::log_as(&conn, me.id, "user-removed", &name, &client.ip, &client.agent);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, "There is no such person."),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct PersonPassword {
    password: String,
}

/// An admin sets someone's password (signing them out everywhere).
async fn set_person_password(
    AxState(state): AxState<State>,
    Extension(client): Extension<Client>,
    Extension(me): Extension<User>,
    Path(id): Path<i64>,
    Json(body): Json<PersonPassword>,
) -> Response {
    let hash = match hashed(body.password).await {
        Ok(h) => h,
        Err(res) => return res,
    };
    let conn = state.db.lock();
    let name = users::get(&conn, id).ok().flatten().map(|u| u.name).unwrap_or_default();
    match users::set_password_hash(&conn, id, &hash) {
        Ok(()) => {
            db::log_as(&conn, me.id, "password-set", &format!("for {name}"), &client.ip, &client.agent);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => refuse(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}
