use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::providers::{CreateModelInput, CreateProviderInput, UpdateProviderInput};

pub async fn list_providers(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:read", "providers", &ctx).await {
        return resp;
    }
    match state.providers_registry.list_providers().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_provider(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateProviderInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:write", "providers", &ctx).await {
        return resp;
    }
    match state.providers_registry.create_provider(body).await {
        Ok(p) => (StatusCode::CREATED, ok_json(p, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_provider(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateProviderInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "providers:write",
        &format!("provider:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.providers_registry.update_provider(&id, body).await {
        Ok(p) => ok_json(p, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn test_provider(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "providers:write",
        &format!("provider:{id}:test"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.provider_router.test_provider_health(&id).await {
        Ok((health, latency_ms)) => ok_json(
            serde_json::json!({
                "provider_id": id,
                "health_status": health,
                "latency_ms": latency_ms,
            }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListModelsQuery {
    pub provider_id: Option<String>,
    pub supports_vision: Option<bool>,
    pub supports_tools: Option<bool>,
}

pub async fn list_models(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListModelsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:read", "models", &ctx).await {
        return resp;
    }
    match state
        .providers_registry
        .list_models(
            q.provider_id.as_deref(),
            q.supports_vision,
            q.supports_tools,
        )
        .await
    {
        Ok(models) => ok_json(models, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn register_model(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateModelInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:write", "models", &ctx).await {
        return resp;
    }
    match state.providers_registry.register_model(body).await {
        Ok(model) => (StatusCode::CREATED, ok_json(model, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
