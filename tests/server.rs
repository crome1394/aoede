//! The whole router, driven directly (no network).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use aoede::config::{Config, Net};
use aoede::{App, db};

fn app(cfg: Config) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("aoede-server-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("aoede.db")).unwrap();
    aoede::router(App::new(Config { data: dir, ..cfg }, conn))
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
    let state = App::new(Config::for_tests(dir.clone()), conn);
    let app = aoede::router(state.clone());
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
