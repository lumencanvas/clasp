//! The web UI: embedded files, and `index.html` for every page route so
//! the UI's own router can take over.

use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

pub(crate) async fn serve(request: Request) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    if let Some(asset) = clasp_console_assets::get(path).filter(|_| !path.is_empty()) {
        let cache = if asset.immutable() {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(asset.content_type),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            ],
            asset.bytes,
        )
            .into_response();
    }
    // A missing file with an extension is a 404, not the page.
    let last = path.rsplit('/').next().unwrap_or("");
    if last.contains('.') {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    match clasp_console_assets::index() {
        Some(index) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(index.content_type),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            ],
            index.bytes,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "The console UI is not built").into_response(),
    }
}
