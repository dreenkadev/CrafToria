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

#[derive(Deserialize)]
pub struct CreateProviderBody {
    #[serde(flatten)]
    pub base: CreateProviderInput,
    #[serde(default)]
    pub secret_ref_id: Option<String>,
    #[serde(default)]
    pub secret_ref_name: Option<String>,
}

pub async fn create_provider(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateProviderBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:write", "providers", &ctx).await {
        return resp;
    }
    if (body.secret_ref_id.is_some() || body.secret_ref_name.is_some())
        && let Err(resp) = require_scope(
            &state,
            &user,
            "secrets:read",
            "providers:secret_binding",
            &ctx,
        )
        .await
    {
        return resp;
    }
    match state
        .providers_registry
        .create_provider_linked(body.base, body.secret_ref_id, body.secret_ref_name)
        .await
    {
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
    pub supports_audio: Option<bool>,
    pub supports_image_generation: Option<bool>,
    pub supports_stt: Option<bool>,
    pub supports_tts: Option<bool>,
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
        .list_models_filtered(&crate::providers::ModelFilter {
            provider_id: q.provider_id,
            supports_vision: q.supports_vision,
            supports_tools: q.supports_tools,
            supports_audio: q.supports_audio,
            supports_image_generation: q.supports_image_generation,
            supports_stt: q.supports_stt,
            supports_tts: q.supports_tts,
        })
        .await
    {
        Ok(models) => ok_json(models, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct RegisterModelBody {
    #[serde(flatten)]
    pub base: CreateModelInput,
    #[serde(default)]
    pub supports_image_generation: bool,
    #[serde(default)]
    pub supports_stt: bool,
    #[serde(default)]
    pub supports_tts: bool,
}

pub async fn register_model(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<RegisterModelBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "providers:write", "models", &ctx).await {
        return resp;
    }
    match state
        .providers_registry
        .register_model_with_media_caps(
            body.base,
            body.supports_image_generation,
            body.supports_stt,
            body.supports_tts,
        )
        .await
    {
        Ok(model) => (StatusCode::CREATED, ok_json(model, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
