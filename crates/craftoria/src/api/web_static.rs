use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header::CONTENT_TYPE};
use axum::response::{IntoResponse, Response};

use crate::AppState;

/// Serve static compiled `H1` Svelte 5 UI assets with path-traversal confinement and SPA fallback.
/// API prefixes (`/api/*`, `/v1/*`, `/webhooks/*`, `/health`) never fall back to HTML.
pub async fn serve_web_spa(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let raw_path = uri.path();
    if raw_path.starts_with("/api/")
        || raw_path == "/api"
        || raw_path.starts_with("/v1/")
        || raw_path == "/v1"
        || raw_path.starts_with("/webhooks/")
    {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "error": {
                    "code": "NOT_FOUND",
                    "message": "API endpoint not found",
                    "retryable": false,
                    "details": {},
                    "request_id": "req_not_found",
                }
            })),
        )
            .into_response();
    }

    let Some(web_dir) = state.config.effective_web_dir() else {
        return (
            StatusCode::NOT_FOUND,
            "Craftoria Web UI bundle is not built or configured.",
        )
            .into_response();
    };
    let Ok(canon_root) = std::fs::canonicalize(&web_dir) else {
        return (
            StatusCode::NOT_FOUND,
            "Craftoria Web UI directory does not exist.",
        )
            .into_response();
    };

    let rel_str = raw_path.trim_start_matches('/');
    if rel_str.contains('\0') {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }
    let rel_path = Path::new(rel_str);
    for comp in rel_path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return (StatusCode::FORBIDDEN, "Path traversal blocked").into_response();
        }
    }

    let candidate = if rel_str.is_empty() {
        canon_root.join("index.html")
    } else {
        canon_root.join(rel_path)
    };

    if let Some(resp) = try_read_confined_file(&canon_root, &candidate).await {
        return resp;
    }

    // Only serve SPA index.html for navigation routes (not missing static assets with extensions).
    let looks_like_asset = rel_str
        .rsplit('/')
        .next()
        .is_some_and(|leaf| leaf.contains('.'));
    if looks_like_asset {
        return (StatusCode::NOT_FOUND, "Static asset not found").into_response();
    }

    let index_path = canon_root.join("index.html");
    match try_read_confined_file(&canon_root, &index_path).await {
        Some(resp) => resp,
        None => (StatusCode::NOT_FOUND, "index.html missing").into_response(),
    }
}

async fn try_read_confined_file(canon_root: &Path, candidate: &Path) -> Option<Response> {
    let canon_target: PathBuf = std::fs::canonicalize(candidate).ok()?;
    if !canon_target.starts_with(canon_root) {
        return None;
    }
    let meta = tokio::fs::metadata(&canon_target).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = tokio::fs::read(&canon_target).await.ok()?;
    let mime = guess_mime(&canon_target);
    let mut resp = (StatusCode::OK, bytes).into_response();
    if let Ok(hv) = HeaderValue::from_str(mime) {
        resp.headers_mut().insert(CONTENT_TYPE, hv);
    }
    Some(resp)
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}
