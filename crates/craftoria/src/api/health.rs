use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, ok_json, require_scope};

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
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "system:read", "system:status", &ctx).await
    {
        return resp;
    }
    let db_ok = state.db.ping().await.is_ok();
    let active_tasks = state.runtime.steering().active_count().await;
    let active_subagents: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subagent_runs WHERE status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL')",
    )
    .fetch_one(state.db.read_pool())
    .await
    .unwrap_or(0);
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

    let mcp_servers = state
        .mcp_manager
        .list_servers()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            serde_json::json!({
                "id": m.id,
                "name": m.name,
                "transport_type": m.transport_type,
                "trust_approved": m.trust_approved,
                "health": m.health_status,
                "enabled": m.enabled,
            })
        })
        .collect::<Vec<_>>();
    let active_processes = state.process_manager.active_count();
    let active_browser_sessions = state.browser_manager.active_session_count().await;
    let active_scheduled_jobs = state
        .automation
        .scheduler
        .list_jobs(Some(crate::automation::JobStatus::Active), None, 100)
        .await
        .map(|v| v.len())
        .unwrap_or(0);
    let channels = state
        .channels
        .list_channels()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id,
                "channel_type": c.channel_type,
                "name": c.name,
                "enabled": c.enabled,
                "health_status": c.health_status,
            })
        })
        .collect::<Vec<_>>();
    let unread_notifications = state
        .notifications
        .list_notifications(true, None, None, None, 1)
        .await
        .map(|(_, _, cnt)| cnt)
        .unwrap_or(0);

    ok_json(
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_sec": state.started_at.elapsed().as_secs(),
            "database": if db_ok { "healthy" } else { "unhealthy" },
            "write_queue_depth": state.db.write_queue_depth(),
            "active_tasks": active_tasks,
            "active_subagents": active_subagents,
            "active_processes": active_processes,
            "active_browser_sessions": active_browser_sessions,
            "active_scheduled_jobs": active_scheduled_jobs,
            "providers": providers,
            "mcp_servers": mcp_servers,
            "channels": channels,
            "unread_notifications": unread_notifications,
        }),
        ctx.request_id,
    )
    .into_response()
}
