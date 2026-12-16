//! Signing in and out, the password, sessions and the activity log
//! (`/api/session`, `/api/login`, `/api/setup`, `/api/account/…`), and the
//! two checks every other API request passes: a live session, and, for
//! anything that changes something, that it came from Aoede's own page.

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
/// then read as an `Extension<Session>`.
pub async fn require(AxState(state): AxState<State>, mut req: Request, next: Next) -> Response {
    let ip = req.extensions().get::<Client>().map(|c| c.ip.clone()).unwrap_or_default();
    let found = token(req.headers()).map(|t| auth::session_for(&state.db.lock(), &t, &ip));
    match found {
        Some(Ok(Some(s))) => {
            req.extensions_mut().insert(s);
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
    let set = match auth::password_hash(&conn) {
        Ok(h) => h.is_some(),
        Err(e) => return failed(&e),
    };
    let current = token(&headers).and_then(|t| auth::session_for(&conn, &t, &client.ip).ok().flatten());
    Json(json!({
        "password_set": set,
        "signed_in": current.is_some(),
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
    let stored = match auth::password_hash(&state.db.lock()) {
        Ok(h) => h,
        Err(e) => return failed(&e),
    };
    let none_set = stored.is_none();
    let hash = stored.unwrap_or_else(|| decoy_hash().to_string());
    let password = body.password;
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&password, &hash)).await.unwrap_or(false);
    let conn = state.db.lock();
    if none_set {
        return refuse(StatusCode::CONFLICT, "No password is set yet.");
    }
    if !ok {
        state.limiter.fail(&key, db::now());
        tracing::warn!("wrong password from {}", client.ip);
        db::log(&conn, "wrong-password", "", &client.ip, &client.agent);
        return refuse(StatusCode::UNAUTHORIZED, "That is not the password.");
    }
    state.limiter.clear(&key);
    let _ = auth::prune(&conn);
    match auth::start_session(&conn, body.keep, &client.ip, &client.agent) {
        Ok(token) => {
            db::log(&conn, "signed-in", if body.keep { "kept signed in" } else { "" }, &client.ip, &client.agent);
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
    let result = auth::store_password_hash(&conn, &hash).and_then(|()| auth::start_session(&conn, body.keep, &client.ip, &client.agent));
    match result {
        Ok(token) => {
            db::log(&conn, "password-set", "with a setup code", &client.ip, &client.agent);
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
    db::log(&conn, "signed-out", "", &client.ip, &client.agent);
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie("", Some(0), client.https));
    res
}

/// Signed-in devices and the activity log, for Settings → Account.
async fn account(AxState(state): AxState<State>, Extension(s): Extension<Session>) -> Response {
    let conn = state.db.lock();
    let sessions = match auth::sessions(&conn) {
        Ok(list) => list,
        Err(e) => return failed(&e),
    };
    let activity: rusqlite::Result<Vec<serde_json::Value>> = conn
        .prepare("SELECT at, what, detail, ip, agent FROM activity ORDER BY id DESC LIMIT 100")
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok(json!({ "at": r.get::<_, i64>(0)?, "what": r.get::<_, String>(1)?, "detail": r.get::<_, String>(2)?,
                    "ip": r.get::<_, String>(3)?, "agent": r.get::<_, String>(4)? }))
            })?
            .collect()
        });
    match activity {
        Ok(activity) => Json(json!({ "current": s.id, "sessions": sessions, "activity": activity })).into_response(),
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
    let hash = match auth::password_hash(&state.db.lock()) {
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
            db::log(&state.db.lock(), "wrong-password", "changing the password", &client.ip, &client.agent);
            return refuse(StatusCode::UNAUTHORIZED, "The current password is not right.");
        }
        Err(e) => return failed(&anyhow::anyhow!(e)),
    };
    state.limiter.clear(&key);
    let conn = state.db.lock();
    match auth::store_password_hash(&conn, &new_hash).and_then(|()| auth::start_session(&conn, s.long, &client.ip, &client.agent)) {
        Ok(token) => {
            db::log(&conn, "password-changed", "other devices signed out", &client.ip, &client.agent);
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
    match auth::end_session(&conn, id) {
        Ok(true) => {
            db::log(&conn, "device-signed-out", "", &client.ip, &client.agent);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refuse(StatusCode::NOT_FOUND, "That device is signed out already."),
        Err(e) => failed(&e),
    }
}

async fn end_others(AxState(state): AxState<State>, Extension(client): Extension<Client>, Extension(s): Extension<Session>) -> Response {
    let conn = state.db.lock();
    match conn.execute("DELETE FROM sessions WHERE id != ?1", [s.id]) {
        Ok(n) => {
            db::log(&conn, "devices-signed-out", &format!("{n} other"), &client.ip, &client.agent);
            Json(json!({ "ended": n })).into_response()
        }
        Err(e) => failed(&e.into()),
    }
}
