use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, ok_json, require_scope};

/// `GET /health` — Unauthenticated liveness probe (`K8`, `AC-K8-001`).
/// Returns `200 OK` when SQLite is responsive, even with zero AI providers configured,
/// and never exposes internal paths, provider URLs, or counts.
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

#[derive(Deserialize, Default)]
pub struct SystemStatusQuery {
    pub probe: Option<bool>,
}

/// `GET /api/v1/system/status` (and `/api/health/details`) — Detailed authenticated subsystem health (`K4`, `K8`).
pub async fn system_status(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Query(q): Query<SystemStatusQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "system:read", "system:status", &ctx).await
    {
        return resp;
    }

    let health = state
        .monitor
        .evaluate_health(
            &state.db,
            &state.providers_registry,
            &state.provider_router,
            &state.mcp_manager,
            &state.channels,
            &state.events,
            q.probe.unwrap_or(false),
        )
        .await;

    let metrics = state
        .monitor
        .collect_metrics(
            &state.db,
            state.runtime.steering(),
            &state.process_manager,
            &state.browser_manager,
            &state.events,
        )
        .await
        .ok();

    let active_scheduled_jobs = state
        .automation
        .scheduler
        .list_jobs(Some(crate::automation::JobStatus::Active), None, 100)
        .await
        .map(|v| v.len())
        .unwrap_or(0);

    let unread_notifications = state
        .notifications
        .list_notifications(true, None, None, None, 1)
        .await
        .map(|(_, _, cnt)| cnt)
        .unwrap_or(0);

    ok_json(
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "overall_status": health.overall_status,
            "degraded_components": health.degraded_components,
            "checked_at": health.checked_at,
            "uptime_sec": state.started_at.elapsed().as_secs(),
            "database": health.database,
            "write_queue_depth": state.db.write_queue_depth(),
            "active_tasks": metrics.as_ref().map(|m| m.active_tasks).unwrap_or(0),
            "active_subagents": metrics.as_ref().map(|m| m.active_subagents).unwrap_or(0),
            "active_processes": metrics.as_ref().map(|m| m.active_processes).unwrap_or(0),
            "active_browser_sessions": metrics.as_ref().map(|m| m.active_browser_sessions).unwrap_or(0),
            "ws_clients": metrics.as_ref().map(|m| m.ws_clients).unwrap_or(0),
            "process_memory_rss_bytes": metrics.as_ref().and_then(|m| m.process_memory_rss_bytes),
            "recent_errors_1h": metrics.as_ref().map(|m| m.recent_errors_1h).unwrap_or(0),
            "active_scheduled_jobs": active_scheduled_jobs,
            "providers": health.providers,
            "mcp_servers": health.mcp_servers,
            "channels": health.channels,
            "unread_notifications": unread_notifications,
        }),
        ctx.request_id,
    )
    .into_response()
}
