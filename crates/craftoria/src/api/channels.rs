use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::channels::{
    ChannelIngressOutcome, ChannelType, CreateChannelInput, UpdateChannelInput,
    WebhookIngressContext,
};
use crate::core::error::CraftoriaError;

/// `GET /api/v1/channels` — List configured messaging channels without exposing secrets (`H5`–`H7`, `I4`).
pub async fn list_channels(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "integrations:read", "channels", &ctx).await {
        return resp;
    }
    match state.channels.list_channels().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/channels` — Create and persist a channel binding with `I4` secret protection (`H5`–`H7`).
pub async fn create_channel(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreateChannelInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "integrations:write", "channels", &ctx).await {
        return resp;
    }

    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("channels:create", idem_key)
    {
        return (status, axum::Json(cached)).into_response();
    }

    match state
        .channels
        .create_channel(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(rec) => {
            let payload = serde_json::json!({
                "data": rec,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    "channels:create",
                    idem_key,
                    StatusCode::CREATED,
                    payload.clone(),
                );
            }
            (StatusCode::CREATED, axum::Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_channel(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "integrations:read",
        &format!("channel:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.channels.get_channel(&id).await {
        Ok(Some(rec)) => ok_json(rec, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            CraftoriaError::not_found("CHANNEL_NOT_FOUND", format!("channel '{id}' not found")),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_channel(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateChannelInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "integrations:write",
        &format!("channel:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .channels
        .update_channel(&id, body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(rec) => ok_json(rec, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_channel(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "integrations:write",
        &format!("channel:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .channels
        .delete_channel(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn test_channel(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "integrations:write",
        &format!("channel:{id}:test"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.channels.test_channel(&id).await {
        Ok(report) => ok_json(report, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct SendChannelMessageBody {
    pub text: String,
}

pub async fn send_channel_message(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<SendChannelMessageBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "integrations:write",
        &format!("channel:{id}:send"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .channels
        .send_explicit_message(&id, &body.text, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(receipt) => ok_json(receipt, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET` / `POST /webhooks/channels/{channel_type}/{id}` — Public cryptographic webhook ingress (`H5`–`H7`).
pub async fn channel_webhook_ingress(
    State(state): State<Arc<AppState>>,
    Path((channel_type_raw, id)): Path<(String, String)>,
    Query(query_params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    ctx: RequestContext,
    body: Bytes,
) -> Response {
    let Some(channel_type) = ChannelType::from_db(&channel_type_raw) else {
        return api_err(
            &state,
            CraftoriaError::not_found("CHANNEL_NOT_FOUND", "unsupported channel type"),
            &ctx.request_id,
        );
    };

    let ingress_ctx = WebhookIngressContext::from_axum(query_params, &headers, body.to_vec());
    match state
        .channels
        .handle_webhook_ingress(channel_type, &id, &ingress_ctx, &ctx.correlation_id)
        .await
    {
        Ok(ChannelIngressOutcome::Challenge {
            status,
            content_type,
            body,
        }) => {
            let st = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            let mut resp = (st, body).into_response();
            if let Ok(hv) = HeaderValue::from_str(content_type) {
                resp.headers_mut().insert("content-type", hv);
            }
            resp
        }
        Ok(ChannelIngressOutcome::Processed {
            accepted,
            rejected,
            deduplicated,
            task_ids,
        }) => ok_json(
            serde_json::json!({
                "accepted": accepted,
                "rejected": rejected,
                "deduplicated": deduplicated,
                "task_ids": task_ids,
            }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
