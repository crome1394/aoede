//! Serves the web UI. A release build carries the files inside the binary;
//! a debug build reads them from `web/`, so a browser refresh shows edits.

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

#[derive(rust_embed::RustEmbed)]
#[folder = "web/"]
struct Files;

fn file(path: &str) -> Response {
    let Some(f) = Files::get(path) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Files are small and change with each release; always revalidate.
    (
        [(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, "no-cache".to_string())],
        f.data.into_owned(),
    )
        .into_response()
}

pub async fn index() -> Response {
    file("index.html")
}

pub async fn asset(Path(path): Path<String>) -> Response {
    file(&path)
}
