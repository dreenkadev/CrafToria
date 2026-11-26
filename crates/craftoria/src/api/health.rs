use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, ok_json};

/// `GET /health` — Unauthenticated liveness probe (`K8`, `AC-K8-001`).
/// Returns `200 OK` when SQLite is responsive, even with zero AI providers configured.
pub async fn health_liveness(State(state): State<Arc<AppState>>) -> Response {
    match state.db.ping().await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "ok",
                "database": "connected"
            })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "status": "unhealthy",
                "database": "disconnected"
            })),
        )
            .into_response(),
    }
}

/// `GET /api/v1/system/status` — Detailed authenticated subsystem health (`K4`, `K8`).
pub async fn system_status(
    State(state): State<Arc<AppState>>,
    AuthUser(_principal): AuthUser,
    ctx: RequestContext,
) -> Response {
    let db_ok = state.db.ping().await.is_ok();
    let active_tasks = state.runtime.steering().active_count().await;
    let providers = state
        .providers_registry
        .list_providers()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id,
                "name": p.name,
                "provider_type": p.provider_type,
                "health": p.health_status,
                "enabled": p.enabled,
            })
        })
        .collect::<Vec<_>>();

    ok_json(
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_sec": state.started_at.elapsed().as_secs(),
            "database": if db_ok { "healthy" } else { "unhealthy" },
            "write_queue_depth": state.db.write_queue_depth(),
            "active_tasks": active_tasks,
            "providers": providers,
        }),
        ctx.request_id,
    )
    .into_response()
}
