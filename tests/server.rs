//! The whole router, driven directly (no network).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use aoede::config::{Config, Net};
use aoede::db;

fn app(cfg: Config) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("aoede-server-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    signed_in(conn, Config { data: dir, ..cfg }).1
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

async fn get(app: axum::Router, path: &str, host: &str) -> (StatusCode, String, axum::http::HeaderMap) {
    let res = app.oneshot(Request::get(path).header("host", host).body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned();
    (status, body, headers)
}

#[tokio::test]
async fn health_reports_version_and_schema() {
    let (status, body, headers) = get(app(Config::for_tests("unused".into())), "/api/health", "localhost").await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["schema"], db::SCHEMA_VERSION);
    assert_eq!(headers["cache-control"], "no-store");
}

#[tokio::test]
async fn serves_the_page_with_security_headers() {
    let (status, body, headers) = get(app(Config::for_tests("unused".into())), "/", "localhost").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<title>Aoede</title>"));
    assert!(headers["content-security-policy"].to_str().unwrap().contains("media-src 'self' blob:"));
    let (status, _, _) = get(app(Config::for_tests("unused".into())), "/nope.js", "localhost").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unknown_host_names_are_refused() {
    let mut cfg = Config::for_tests("unused".into());
    cfg.hosts = vec!["music.example.com".into()];
    let (status, _, _) = get(app(cfg.clone()), "/api/health", "evil.example.net").await;
    assert_eq!(status, StatusCode::MISDIRECTED_REQUEST);
    let (status, _, _) = get(app(cfg), "/api/health", "music.example.com").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn allow_from_keeps_strangers_out_but_not_this_machine() {
    let mut cfg = Config::for_tests("unused".into());
    cfg.allow_from = vec![Net::parse("192.0.2.0/24").unwrap()];
    // Driven directly, requests come from 127.0.0.1, which is always allowed.
    let (status, _, _) = get(app(cfg), "/api/health", "localhost").await;
    assert_eq!(status, StatusCode::OK);
}

/// A raw HTTP GET over a real socket; the status code, or None if nothing listens.
async fn get_over_tcp(port: u16, path: &str) -> Option<u16> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).await.ok()?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.ok()?;
    String::from_utf8_lossy(&out).split_whitespace().nth(1)?.parse().ok()
}

async fn send(app: &axum::Router, method: &str, path: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_port_keeps_the_old_one_until_the_new_one_is_used() {
    let dir = std::env::temp_dir().join(format!("aoede-port-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    let (state, app) = signed_in(conn, Config::for_tests(dir.clone()));
    state.net.set_router(app.clone());
    state.net.open("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let old = state.net.ports()[0].port;
    assert_eq!(get_over_tcp(old, "/api/health").await, Some(200));

    // Below 1024 is refused; so is a port already open.
    assert_eq!(send(&app, "POST", "/api/network/port", serde_json::json!({ "port": 80 })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app, "POST", "/api/network/port", serde_json::json!({ "port": old })).await.0, StatusCode::CONFLICT);

    // Step one: both ports answer.
    let new = free_port();
    let (status, v) = send(&app, "POST", "/api/network/port", serde_json::json!({ "port": new })).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(get_over_tcp(old, "/api/health").await, Some(200));

    // Finishing before anything used the new port would lock people out.
    // (The connection above went to the old port.)
    let (status, v) = send(&app, "POST", "/api/network/port/finish", serde_json::json!({ "port": new })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");

    // Once something has connected on it, finishing closes the old port and remembers the new.
    assert_eq!(get_over_tcp(new, "/api/health").await, Some(200));
    let (status, v) = send(&app, "POST", "/api/network/port/finish", serde_json::json!({ "port": new })).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(get_over_tcp(old, "/api/health").await, None, "the old port is closed");
    assert_eq!(get_over_tcp(new, "/api/health").await, Some(200));
    let (_, info) = send(&app, "GET", "/api/network", serde_json::Value::Null).await;
    assert_eq!((info["port"].as_u64(), info["port_from"].as_str()), (Some(u64::from(new)), Some("page")));

    // A change can be called off; the port in use can't be.
    let third = free_port();
    send(&app, "POST", "/api/network/port", serde_json::json!({ "port": third })).await;
    assert_eq!(send(&app, "POST", "/api/network/port/cancel", serde_json::json!({ "port": new })).await.0, StatusCode::CONFLICT);
    assert_eq!(send(&app, "POST", "/api/network/port/cancel", serde_json::json!({ "port": third })).await.0, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(get_over_tcp(third, "/api/health").await, None);
    assert_eq!(get_over_tcp(new, "/api/health").await, Some(200));
    state.net.shut_down().await;
}

#[tokio::test]
async fn speed_check_bytes_are_capped() {
    let a = app(Config::for_tests("unused".into()));
    let res = a.clone().oneshot(Request::get("/api/speed?bytes=1000").header("host", "localhost").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.into_body().collect().await.unwrap().to_bytes().len(), 1000);
    let res = a.oneshot(Request::get("/api/speed?bytes=999999999").header("host", "localhost").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.into_body().collect().await.unwrap().to_bytes().len(), 16 << 20);
}

/// The whole router, with every request signed in and sent as Aoede's page
/// sends it.
fn signed_in(conn: rusqlite::Connection, cfg: aoede::config::Config) -> (aoede::State, axum::Router) {
    let token = aoede::auth::start_session(&conn, 1, false, "127.0.0.1", "test").unwrap();
    let state = aoede::App::new(cfg, conn);
    let cookie = format!("{}={token}", aoede::auth::SESSION_COOKIE);
    let app = aoede::router(state.clone()).layer(axum::middleware::map_request(move |mut req: axum::http::Request<axum::body::Body>| {
        let cookie = cookie.clone();
        async move {
            let h = req.headers_mut();
            if !h.contains_key("cookie") {
                h.insert("cookie", cookie.parse().unwrap());
            }
            h.insert("x-aoede", "1".parse().unwrap());
            req
        }
    }));
    (state, app)
}

/// A request as a stranger would send it: no session, and with or without
/// the page's own header.
async fn bare(app: &axum::Router, method: &str, path: &str, body: serde_json::Value, extra: &[(&str, &str)]) -> axum::response::Response {
    let mut req = Request::builder().method(method).uri(path).header("host", "localhost").header("content-type", "application/json");
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap()
}

#[tokio::test]
async fn nothing_without_signing_in() {
    let dir = std::env::temp_dir().join(format!("aoede-auth-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    let app = aoede::router(aoede::App::new(Config::for_tests(dir.clone()), conn));
    let page = [("x-aoede", "1")];

    // The page and health are open; the API is not.
    assert_eq!(get(app.clone(), "/", "localhost").await.0, StatusCode::OK);
    assert_eq!(get(app.clone(), "/api/health", "localhost").await.0, StatusCode::OK);
    for path in ["/api/tracks", "/api/libraries", "/api/stream/1", "/api/network", "/api/account", "/api/queue"] {
        assert_eq!(get(app.clone(), path, "localhost").await.0, StatusCode::UNAUTHORIZED, "{path}");
    }
    let s: serde_json::Value = serde_json::from_str(&get(app.clone(), "/api/session", "localhost").await.1).unwrap();
    assert_eq!((s["password_set"].as_bool(), s["signed_in"].as_bool()), (Some(false), Some(false)));

    // Without a password, signing in is impossible; a setup code sets one.
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "anything at all" }), &page).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let code = {
        let conn = db::open(&dir.join("aoede.db")).unwrap();
        aoede::auth::new_setup_code(&conn).unwrap()
    };
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": "wrong-code-here", "password": "a fine password" }), &page).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": code, "password": "short" }), &page).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // Another site's form cannot post here: no page header.
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": code, "password": "a fine password" }), &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": code, "password": "a fine password" }), &[("x-aoede", "1"), ("origin", "https://evil.example")]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": code, "password": "a fine password" }), &page).await;
    assert_eq!(res.status(), StatusCode::OK);
    let set_cookie = res.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict") && !set_cookie.contains("Max-Age"), "{set_cookie}");
    let cookie = set_cookie.split(';').next().unwrap().to_string();
    // The code is used up.
    let res = bare(&app, "POST", "/api/setup", serde_json::json!({ "code": code, "password": "another password" }), &page).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // The cookie opens the API.
    let res = bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &[("cookie", &cookie)]).await;
    assert_eq!(res.status(), StatusCode::OK);

    // Signing in: wrong, then right with "keep me signed in".
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "not it at all" }), &page).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "a fine password", "keep": true }), &page).await;
    assert_eq!(res.status(), StatusCode::OK);
    let kept = res.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(kept.contains("Max-Age=15552000"), "{kept}");
    let second = kept.split(';').next().unwrap().to_string();

    // The first device sees both, signs the second out, and the log has it all.
    let res = bare(&app, "GET", "/api/account", serde_json::Value::Null, &[("cookie", &cookie)]).await;
    let v: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["sessions"].as_array().unwrap().len(), 2);
    let whats: Vec<&str> = v["activity"].as_array().unwrap().iter().map(|a| a["what"].as_str().unwrap()).collect();
    // Newest first. (The setup code was made directly, not by the command, which logs it.)
    assert_eq!(whats, ["signed-in", "wrong-password", "wrong-setup-code", "password-set", "wrong-setup-code"]);
    let other = v["sessions"].as_array().unwrap().iter().find(|s| s["id"] != v["current"]).unwrap()["id"].as_i64().unwrap();
    let res = bare(&app, "DELETE", &format!("/api/account/sessions/{other}"), serde_json::Value::Null, &[("cookie", &cookie), ("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &[("cookie", &second)]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Changing the password keeps this device in, with a new cookie.
    let res = bare(&app, "POST", "/api/account/password", serde_json::json!({ "current": "a fine password", "new": "a better password" }), &[("cookie", &cookie), ("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::OK);
    let renewed = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &[("cookie", &cookie)]).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &[("cookie", &renewed)]).await.status(), StatusCode::OK);

    // Signing out ends it.
    let res = bare(&app, "POST", "/api/logout", serde_json::Value::Null, &[("cookie", &renewed), ("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &[("cookie", &renewed)]).await.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn wrong_passwords_are_slowed_down() {
    let dir = std::env::temp_dir().join(format!("aoede-limit-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    aoede::auth::set_password(&conn, 1, "the right password").unwrap();
    let app = aoede::router(aoede::App::new(Config::for_tests(dir), conn));
    for _ in 0..6 {
        let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "guess guess guess" }), &[("x-aoede", "1")]).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }
    // Even the right password waits now.
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "the right password" }), &[("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
}

async fn json_of(res: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap_or(serde_json::Value::Null)
}

/// Signs in by name and returns the cookie.
async fn sign_in(app: &axum::Router, name: &str, password: &str) -> String {
    let res = bare(app, "POST", "/api/login", serde_json::json!({ "name": name, "password": password }), &[("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::OK, "signing in as {name}");
    res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn people_have_their_own_playlists_and_only_the_permissions_given() {
    let dir = std::env::temp_dir().join(format!("aoede-people-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    aoede::auth::set_password(&conn, 1, "the admin's password").unwrap();
    let app = aoede::router(aoede::App::new(Config::for_tests(dir.clone()), conn));

    // With one person, the name may be left out.
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "the admin's password" }), &[("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::OK);
    let admin = sign_in(&app, "admin", "the admin's password").await;
    let as_admin = [("cookie", admin.as_str()), ("x-aoede", "1")];

    // The admin adds someone who may only listen.
    let res = bare(&app, "POST", "/api/users", serde_json::json!({ "name": "Daughter", "password": "her own password" }), &as_admin).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let her_id = json_of(res).await["id"].as_i64().unwrap();
    let res = bare(&app, "POST", "/api/users", serde_json::json!({ "name": "daughter", "password": "another password" }), &as_admin).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST, "names differ by more than case");

    // Now the name is needed, and a wrong one says no more than a wrong password.
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "password": "her own password" }), &[("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = bare(&app, "POST", "/api/login", serde_json::json!({ "name": "Nobody", "password": "her own password" }), &[("x-aoede", "1")]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let her = sign_in(&app, "daughter", "her own password").await;
    let as_her = [("cookie", her.as_str()), ("x-aoede", "1")];

    let session = json_of(bare(&app, "GET", "/api/session", serde_json::Value::Null, &as_her).await).await;
    assert_eq!(session["user"]["name"], "Daughter");
    assert_eq!(session["user"]["admin"], false);

    // Nothing that changes the whole library, or other people.
    for (method, path) in [
        ("GET", "/api/inbox"),
        ("POST", "/api/plans"),
        ("POST", "/api/scan"),
        ("POST", "/api/libraries/1/rescan"),
        ("GET", "/api/libraries/1/counts"),
        ("GET", "/api/libraries/1/subfolders"),
        ("POST", "/api/tags/summary"),
        ("GET", "/api/lookup/start?track=1"),
        ("GET", "/api/health/report"),
        ("POST", "/api/health/trash"),
        ("GET", "/api/health/mp4"),
        ("POST", "/api/health/repair"),
        ("GET", "/api/activity"),
        ("DELETE", "/api/activity/sessions/1"),
        ("POST", "/api/health/check"),
        ("GET", "/api/changes"),
        ("GET", "/api/backups"),
        ("POST", "/api/backups"),
        ("GET", "/api/network"),
        ("PUT", "/api/libraries/1/template"),
        ("POST", "/api/tags"),
        ("POST", "/api/lookup/album"),
        ("POST", "/api/plans/1/undo"),
        ("GET", "/api/settings/tags"),
        ("PUT", "/api/settings/tags"),
        ("POST", "/api/libraries"),
        ("PUT", "/api/libraries/1"),
        ("DELETE", "/api/libraries/1"),
        ("PUT", "/api/libraries/1/skip"),
        ("GET", "/api/folders?path=/"),
        ("GET", "/api/trash"),
        ("POST", "/api/trash/empty"),
        ("GET", "/api/users"),
        ("POST", "/api/users"),
        ("DELETE", "/api/users/1"),
        ("POST", "/api/users/1/password"),
    ] {
        let res = bare(&app, method, path, serde_json::json!({}), &as_her).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{method} {path}");
    }
    // But listening is fine.
    for path in ["/api/libraries", "/api/tracks", "/api/queue", "/api/scan", "/api/account"] {
        assert_eq!(bare(&app, "GET", path, serde_json::Value::Null, &as_her).await.status(), StatusCode::OK, "{path}");
    }

    // Each has their own playlists: she makes, renames and deletes hers,
    // and cannot see or touch the admin's.
    let res = bare(&app, "POST", "/api/playlists", serde_json::json!({ "name": "Dad's", "kind": "list" }), &as_admin).await;
    let his = json_of(res).await["id"].as_i64().unwrap();
    let res = bare(&app, "POST", "/api/playlists", serde_json::json!({ "name": "Mine", "kind": "list" }), &as_her).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let mine = json_of(res).await["id"].as_i64().unwrap();
    let names = |v: serde_json::Value| v.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let hers = names(json_of(bare(&app, "GET", "/api/playlists", serde_json::Value::Null, &as_her).await).await);
    assert!(hers.contains(&"Mine".to_string()) && hers.contains(&"Recently added".to_string()), "{hers:?}");
    assert!(!hers.contains(&"Dad's".to_string()), "{hers:?}");
    let res = bare(&app, "PUT", &format!("/api/playlists/{mine}"), serde_json::json!({ "name": "Still mine" }), &as_her).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    for (method, path) in [("PUT", format!("/api/playlists/{his}")), ("DELETE", format!("/api/playlists/{his}")), ("POST", format!("/api/playlists/{his}/add"))] {
        let res = bare(&app, method, &path, serde_json::json!({ "name": "Taken", "ids": [] }), &as_her).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{method} {path}");
    }
    for path in [format!("/api/tracks?playlist={his}"), format!("/api/playlists/{his}/m3u"), format!("/api/playlists/{his}/download/size")] {
        assert_eq!(bare(&app, "GET", &path, serde_json::Value::Null, &as_her).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let res = bare(&app, "DELETE", &format!("/api/playlists/{mine}"), serde_json::Value::Null, &as_her).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let admins = names(json_of(bare(&app, "GET", "/api/playlists", serde_json::Value::Null, &as_admin).await).await);
    assert!(admins.contains(&"Dad's".to_string()), "{admins:?}");

    // Her queue is her own.
    let res = bare(&app, "PUT", "/api/queue", serde_json::json!({ "tracks": [7, 8], "current": 0, "position_ms": 0 }), &as_her).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let q = json_of(bare(&app, "GET", "/api/queue", serde_json::Value::Null, &as_admin).await).await;
    assert_eq!(q["tracks"], serde_json::json!([]));

    // She sees her own activity only; the admin sees everyone's, with names.
    let a = json_of(bare(&app, "GET", "/api/account", serde_json::Value::Null, &as_her).await).await;
    assert!(a["activity"].as_array().unwrap().iter().all(|e| e["who"] == "Daughter"), "{a}");
    let a = json_of(bare(&app, "GET", "/api/account", serde_json::Value::Null, &as_admin).await).await;
    assert!(a["activity"].as_array().unwrap().iter().any(|e| e["who"] == "Daughter"));

    // Anyone says what they play; the admin sees every device, and can sign hers out.
    let res = bare(&app, "POST", "/api/now", serde_json::json!({ "track": null }), &as_her).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let a = json_of(bare(&app, "GET", "/api/activity", serde_json::Value::Null, &as_admin).await).await;
    let devices = a["devices"].as_array().unwrap();
    let hers = devices.iter().find(|d| d["user"] == "Daughter").expect("her device is listed");
    assert!(devices.iter().any(|d| d["user"] == "admin" && d["current"] == true), "{a}");
    assert_eq!(a["people"].as_array().unwrap().len(), 2);
    let res = bare(&app, "DELETE", &format!("/api/activity/sessions/{}", hers["id"]), serde_json::Value::Null, &as_admin).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &as_her).await.status(), StatusCode::UNAUTHORIZED, "signed out");
    let her = sign_in(&app, "daughter", "her own password").await;
    let as_her = [("cookie", her.as_str()), ("x-aoede", "1")];

    // The admin lets her add music; then the inbox opens, and the health page still does not.
    let res = bare(&app, "PUT", &format!("/api/users/{her_id}"), serde_json::json!({ "add_music": true }), &as_admin).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(bare(&app, "GET", "/api/inbox", serde_json::Value::Null, &as_her).await.status(), StatusCode::OK);
    assert_eq!(bare(&app, "GET", "/api/health/report", serde_json::Value::Null, &as_her).await.status(), StatusCode::FORBIDDEN);

    // The last admin cannot be demoted or removed; removing her signs her out.
    let res = bare(&app, "PUT", "/api/users/1", serde_json::json!({ "admin": false }), &as_admin).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = bare(&app, "DELETE", "/api/users/1", serde_json::Value::Null, &as_admin).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let res = bare(&app, "DELETE", &format!("/api/users/{her_id}"), serde_json::Value::Null, &as_admin).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(bare(&app, "GET", "/api/libraries", serde_json::Value::Null, &as_her).await.status(), StatusCode::UNAUTHORIZED);
}
