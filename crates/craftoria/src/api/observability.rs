use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{
    AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::observability::{ErrorFilter, LogQueryFilter, TraceListFilter, UsageQueryFilter};

#[derive(Deserialize)]
pub struct UsageQuery {
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/v1/usage` — Token consumption and micro-USD cost breakdown (`K5`, `AC-K5-001`).
pub async fn get_usage(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<UsageQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "observability:read", "usage", &ctx).await {
        return resp;
    }

    let filter = UsageQueryFilter {
        task_id: q.task_id,
        session_id: q.session_id,
        agent_id: q.agent_id,
        provider_id: q.provider_id,
        model_id: q.model_id,
        from: q.from,
        to: q.to,
        limit: q.limit,
    };

    match state.usage_tracker.query_usage(filter).await {
        Ok(report) => ok_json(report, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/metrics` — Live runtime operational metrics snapshot (`K4`, `AC-K4-001`).
pub async fn get_metrics(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "observability:read", "metrics", &ctx).await {
        return resp;
    }

    match state
        .monitor
        .collect_metrics(
            &state.db,
            state.runtime.steering(),
            &state.process_manager,
            &state.browser_manager,
            &state.events,
        )
        .await
    {
        Ok(snap) => ok_json(snap, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct LogsQuery {
    pub level: Option<String>,
    pub target: Option<String>,
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
    pub q: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/v1/logs` — Secret-redacted structured log query (`K2`, `K9`, `AC-K2-001`).
pub async fn list_logs(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<LogsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "observability:read", "logs", &ctx).await {
        return resp;
    }

    let filter = LogQueryFilter {
        level: q.level,
        target: q.target,
        task_id: q.task_id,
        correlation_id: q.correlation_id,
        query: q.q,
        cursor: q.cursor,
        limit: q.limit.unwrap_or(50),
    };

    match state.logs.query(filter).await {
        Ok(page) => ok_paged_json(page.items, ctx.request_id, page.next_cursor).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ErrorsQuery {
    pub category: Option<String>,
    pub error_code: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub correlation_id: Option<String>,
    pub recovery_action: Option<String>,
    pub grouped: Option<bool>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/v1/errors` — Categorized runtime errors (`K3`, `K9`, `AC-K3-001`).
pub async fn list_errors(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ErrorsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "observability:read", "errors", &ctx).await {
        return resp;
    }

    let filter = ErrorFilter {
        category: q.category,
        error_code: q.error_code,
        task_id: q.task_id,
        agent_id: q.agent_id,
        correlation_id: q.correlation_id,
        recovery_action: q.recovery_action,
        cursor: q.cursor,
        limit: q.limit.unwrap_or(50),
    };

    if q.grouped.unwrap_or(false) {
        match state.errors.list_grouped(filter).await {
            Ok(groups) => ok_json(groups, ctx.request_id).into_response(),
            Err(e) => api_err(&state, e, &ctx.request_id),
        }
    } else {
        match state.errors.list(filter).await {
            Ok(page) => ok_paged_json(page.items, ctx.request_id, page.next_cursor).into_response(),
            Err(e) => api_err(&state, e, &ctx.request_id),
        }
    }
}

#[derive(Deserialize)]
pub struct TracesQuery {
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
    pub agent_id: Option<String>,
    pub status: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/v1/traces` — Filterable root task trace index (`K1`, `K9`).
pub async fn list_traces(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<TracesQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "observability:read", "traces", &ctx).await {
        return resp;
    }

    let filter = TraceListFilter {
        task_id: q.task_id,
        correlation_id: q.correlation_id,
        agent_id: q.agent_id,
        status: q.status,
        cursor: q.cursor,
        limit: q.limit.unwrap_or(30),
    };

    match state.traces.list_traces(filter).await {
        Ok(page) => ok_paged_json(page.items, ctx.request_id, page.next_cursor).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/tasks/{id}/trace` — Full end-to-end correlated trace timeline (`K1`, `K9`, `AC-K1-001`, `AC-K9-001`).
pub async fn get_task_trace(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "observability:read",
        &format!("task:{id}:trace"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    match state.traces.get_task_trace(&id).await {
        Ok(report) => ok_json(report, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
