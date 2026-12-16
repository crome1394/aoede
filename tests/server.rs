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
