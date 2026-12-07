use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::automation::{
    CreateEventHookInput, CreateScheduledJobInput, CreateWebhookInput, JobStatus, JobType,
    UpdateEventHookInput, UpdateScheduledJobInput, UpdateWebhookInput,
};
use crate::core::error::{CraftoriaError, ErrorBody, ErrorResponse};
use crate::core::ids::now_utc_iso;

// ============================================================================
// Group J: Automation & Scheduling (`/api/v1/jobs`, `/api/v1/hooks`)
// ============================================================================

#[derive(Deserialize)]
pub struct ListJobsQuery {
    pub status: Option<JobStatus>,
    pub job_type: Option<JobType>,
    pub limit: Option<usize>,
}

pub async fn list_jobs(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListJobsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "automation:read", "jobs", &ctx).await {
        return resp;
    }
    match state
        .automation
        .scheduler
        .list_jobs(q.status, q.job_type, q.limit.unwrap_or(50))
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_job(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateScheduledJobInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "automation:write", "jobs", &ctx).await {
        return resp;
    }
    match state
        .automation
        .scheduler
        .create_job(body, ctx.idempotency_key.as_deref(), &ctx.correlation_id)
        .await
    {
        Ok(job) => (StatusCode::CREATED, ok_json(job, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_job(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateScheduledJobInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "automation:write",
        &format!("job:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .automation
        .scheduler
        .update_job(&id, body, &ctx.correlation_id)
        .await
    {
        Ok(job) => ok_json(job, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn trigger_job(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "automation:write",
        &format!("job:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .automation
        .scheduler
        .trigger_job_now(&id, ctx.idempotency_key.as_deref(), &ctx.correlation_id)
        .await
    {
        Ok(outcome) => (StatusCode::ACCEPTED, ok_json(outcome, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_job(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "automation:write",
        &format!("job:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.automation.scheduler.delete_job(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListHooksQuery {
    pub event_type: Option<String>,
}

pub async fn list_hooks(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListHooksQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "automation:read", "hooks", &ctx).await {
        return resp;
    }
    match state
        .automation
        .hooks
        .list_hooks(q.event_type.as_deref())
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_hook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateEventHookInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "automation:write", "hooks", &ctx).await {
        return resp;
    }
    match body.action_type {
        crate::automation::models::HookActionType::AgentTask => {
            if let Err(resp) =
                require_scope(&state, &principal, "tasks:write", "hooks:agent_task", &ctx).await
            {
                return resp;
            }
        }
        crate::automation::models::HookActionType::Workflow => {
            if let Err(resp) = require_scope(
                &state,
                &principal,
                "workflows:write",
                "hooks:workflow",
                &ctx,
            )
            .await
            {
                return resp;
            }
        }
        crate::automation::models::HookActionType::Notification => {}
    }
    match state
        .automation
        .hooks
        .create_hook(body, ctx.idempotency_key.as_deref(), &ctx.correlation_id)
        .await
    {
        Ok(hook) => (StatusCode::CREATED, ok_json(hook, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_hook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateEventHookInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "automation:write",
        &format!("hook:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.automation.hooks.update_hook(&id, body).await {
        Ok(hook) => ok_json(hook, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_hook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "automation:write",
        &format!("hook:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.automation.hooks.delete_hook(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

// ============================================================================
// Group P & Group U: Webhooks (`/api/v1/webhooks`, `/webhooks/{route_token}`)
// ============================================================================

pub async fn list_webhooks(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &principal, "integrations:read", "webhooks", &ctx).await
    {
        return resp;
    }
    match state.automation.webhooks.list_webhooks().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_webhook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateWebhookInput>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &principal, "integrations:write", "webhooks", &ctx).await
    {
        return resp;
    }
    match body.target_type {
        crate::automation::models::WebhookTargetType::AgentTask => {
            if let Err(resp) = require_scope(
                &state,
                &principal,
                "tasks:write",
                "webhooks:agent_task",
                &ctx,
            )
            .await
            {
                return resp;
            }
        }
        crate::automation::models::WebhookTargetType::Workflow => {
            if let Err(resp) = require_scope(
                &state,
                &principal,
                "workflows:write",
                "webhooks:workflow",
                &ctx,
            )
            .await
            {
                return resp;
            }
        }
    }
    match state
        .automation
        .webhooks
        .create_webhook(
            body,
            ctx.idempotency_key.as_deref(),
            &principal.user_id,
            &ctx.correlation_id,
        )
        .await
    {
        Ok(wh) => (StatusCode::CREATED, ok_json(wh, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_webhook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateWebhookInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "integrations:write",
        &format!("webhook:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .automation
        .webhooks
        .update_webhook(&id, body, &principal.user_id, &ctx.correlation_id)
        .await
    {
        Ok(wh) => ok_json(wh, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_webhook(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "integrations:write",
        &format!("webhook:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.automation.webhooks.delete_webhook(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /webhooks/{route_token}` — External Webhook Ingress (`F5`, `I4`, `I8`, `I10`).
pub async fn webhook_ingress(
    State(state): State<Arc<AppState>>,
    ctx: RequestContext,
    Path(route_token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match state
        .automation
        .webhooks
        .handle_ingress(&route_token, &headers, &body, &ctx.correlation_id)
        .await
    {
        Ok(outcome) => {
            let payload = serde_json::json!({
                "data": outcome,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": now_utc_iso(),
                }
            });
            (StatusCode::ACCEPTED, Json(payload)).into_response()
        }
        Err(CraftoriaError::Unauthorized(msg)) if msg == "INVALID_WEBHOOK_SIGNATURE" => {
            let err_body = ErrorResponse {
                error: ErrorBody {
                    code: "INVALID_WEBHOOK_SIGNATURE".to_string(),
                    message: "Missing or invalid webhook signature or token.".to_string(),
                    retryable: false,
                    details: serde_json::json!({}),
                    request_id: ctx.request_id,
                },
            };
            (StatusCode::UNAUTHORIZED, Json(err_body)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
