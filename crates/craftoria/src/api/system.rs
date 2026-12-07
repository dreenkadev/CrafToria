use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::ids::new_id;
use crate::core::types::SourceDomain;
use crate::events::EventEnvelope;
use crate::extensibility::{ExportBundleInput, ImportBundleInput};
use crate::sdk::describe_sdk_contracts;

/// `GET /api/v1/system/config` — Non-secret effective config & `app_settings` (`L5`, `API-CONTRACT` A).
pub async fn get_system_config(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "config:read", "system:config", &ctx).await {
        return resp;
    }
    match state
        .config_store
        .build_public_config_snapshot(&state.config)
        .await
    {
        Ok(snapshot) => ok_json(snapshot, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct PatchSystemConfigBody {
    pub settings: BTreeMap<String, Value>,
}

/// `PATCH /api/v1/system/config` — Update validated runtime `app_settings` (`L5`, excludes secrets `I4`).
pub async fn patch_system_config(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<PatchSystemConfigBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "config:write", "system:config", &ctx).await {
        return resp;
    }
    match state
        .config_store
        .patch_many(&body.settings, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(_entries) => {
            state.events.publish(EventEnvelope::new(
                "system.config_updated",
                "config-svc",
                SourceDomain::Infra,
                format!("cfg_{}", new_id()),
                ctx.correlation_id.clone(),
                None,
                serde_json::json!({
                    "keys": body.settings.keys().collect::<Vec<_>>(),
                }),
            ));
            match state
                .config_store
                .build_public_config_snapshot(&state.config)
                .await
            {
                Ok(snapshot) => ok_json(snapshot, ctx.request_id).into_response(),
                Err(e) => api_err(&state, e, &ctx.request_id),
            }
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/export` — Export portable secret-free resource bundle (`L6`, `FR-L6-001`).
pub async fn export_bundle(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<ExportBundleInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "config:read", "export", &ctx).await {
        return resp;
    }
    let wants_all =
        body.resources.is_empty() || body.resources.iter().any(|r| r.eq_ignore_ascii_case("all"));
    let wants = |k: &str| wants_all || body.resources.iter().any(|r| r.eq_ignore_ascii_case(k));
    if wants("permission_profiles") || wants("profiles") {
        if let Err(resp) =
            require_scope(&state, &user, "permissions:read", "export:profiles", &ctx).await
        {
            return resp;
        }
    }
    if wants("agent_roles") || wants("roles") || wants("agents") {
        if let Err(resp) = require_scope(&state, &user, "agents:read", "export:agents", &ctx).await
        {
            return resp;
        }
    }
    if wants("skills") {
        if let Err(resp) = require_scope(&state, &user, "skills:read", "export:skills", &ctx).await
        {
            return resp;
        }
    }
    if wants("workflows") {
        if let Err(resp) =
            require_scope(&state, &user, "workflows:read", "export:workflows", &ctx).await
        {
            return resp;
        }
    }
    match state
        .import_export
        .export_bundle(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(bundle) => ok_json(bundle, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/import` — Validate and import portable resource bundle (`L6`, `FR-L6-002`).
pub async fn import_bundle(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<ImportBundleInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "config:write", "import", &ctx).await {
        return resp;
    }
    if !body.bundle.permission_profiles.is_empty() {
        if let Err(resp) =
            require_scope(&state, &user, "permissions:write", "import:profiles", &ctx).await
        {
            return resp;
        }
    }
    if !body.bundle.agent_roles.is_empty() || !body.bundle.agents.is_empty() {
        if let Err(resp) = require_scope(&state, &user, "agents:write", "import:agents", &ctx).await
        {
            return resp;
        }
    }
    if !body.bundle.skills.is_empty() {
        if let Err(resp) = require_scope(&state, &user, "skills:write", "import:skills", &ctx).await
        {
            return resp;
        }
    }
    if !body.bundle.workflows.is_empty() {
        if let Err(resp) =
            require_scope(&state, &user, "workflows:write", "import:workflows", &ctx).await
        {
            return resp;
        }
    }
    match state
        .import_export
        .import_bundle(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(report) => ok_json(report, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/sdk/contracts` — Extension SDK contracts, permissions & capabilities (`L7`).
pub async fn get_sdk_contracts(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "system:read", "sdk:contracts", &ctx).await {
        return resp;
    }
    ok_json(describe_sdk_contracts(), ctx.request_id).into_response()
}
