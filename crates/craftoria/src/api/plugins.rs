use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::plugins::{
    ActivatePluginInput, ApprovePluginInput, InstallPluginInput, UpdatePluginInput,
};

#[derive(Deserialize, Default)]
pub struct ListPluginsQuery {
    pub state: Option<String>,
}

/// `GET /api/v1/plugins` — List installed plugins (`L1`).
pub async fn list_plugins(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListPluginsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "plugins:read", "plugins", &ctx).await {
        return resp;
    }
    match state.plugins.list_plugins(q.state.as_deref()).await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/plugins` — Install plugin in untrusted `installed` state (`enabled=false`, `FR-L1-002`).
pub async fn install_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<InstallPluginInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "plugins:write", "plugins", &ctx).await {
        return resp;
    }
    if body.source_dir.is_some() {
        return api_err(
            &state,
            crate::core::error::CraftoriaError::forbidden(
                "PLUGIN_SOURCE_DIR_FORBIDDEN",
                "source_dir host copy is only permitted via local CLI installation",
            ),
            &ctx.request_id,
        );
    }
    match state
        .plugins
        .install_plugin(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(pl) => (StatusCode::CREATED, ok_json(pl, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/plugins/{id}` — Inspect single plugin state, manifest, & sandbox policy (`L1`).
pub async fn get_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "plugins:read", &format!("plugin:{id}"), &ctx).await
    {
        return resp;
    }
    match state.plugins.get_plugin(&id).await {
        Ok(Some(pl)) => ok_json(pl, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            crate::core::error::CraftoriaError::not_found(
                "PLUGIN_NOT_FOUND",
                format!("plugin '{id}' not found"),
            ),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `PATCH /api/v1/plugins/{id}` — Update plugin manifest or sandbox bounds (`L1`).
pub async fn update_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdatePluginInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "plugins:write",
        &format!("plugin:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if body.sandbox_policy.is_some()
        && let Err(resp) = require_scope(
            &state,
            &user,
            "approvals:decide",
            &format!("plugin:{id}:sandbox_policy"),
            &ctx,
        )
        .await
    {
        return resp;
    }
    match state
        .plugins
        .update_plugin(&id, body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(pl) => ok_json(pl, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize, Default)]
pub struct DeletePluginQuery {
    #[serde(default)]
    pub purge: bool,
}

/// `DELETE /api/v1/plugins/{id}` — Deactivate, unregister tools, and remove plugin (`L1`).
pub async fn delete_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<DeletePluginQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "plugins:write",
        &format!("plugin:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .plugins
        .remove_plugin(&id, q.purge, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(()) => ok_json(
            serde_json::json!({ "id": id, "removed": true, "purged": q.purge }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/plugins/{id}/validate` — Validate manifest, SDK version & permissions (`L1`, `L7`).
pub async fn validate_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "plugins:write",
        &format!("plugin:{id}:validate"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .plugins
        .validate_plugin(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(outcome) => ok_json(outcome, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/plugins/{id}/approve` — Explicitly approve or reject plugin permissions (`I3`, `L1`).
pub async fn approve_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ApprovePluginInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "approvals:decide",
        &format!("plugin:{id}:approve"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .plugins
        .approve_plugin(&id, body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(pl) => ok_json(pl, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/plugins/{id}/activate` — Activate validated & approved plugin and register `D1` tools (`L1`).
pub async fn activate_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "plugins:write",
        &format!("plugin:{id}:activate"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let confirm = if body.is_empty() {
        false
    } else {
        match serde_json::from_slice::<ActivatePluginInput>(&body) {
            Ok(parsed) => parsed.confirm_permissions,
            Err(_) => {
                return api_err(
                    &state,
                    crate::core::error::CraftoriaError::bad_request(
                        "INVALID_JSON",
                        "malformed JSON body for plugin activation",
                    ),
                    &ctx.request_id,
                );
            }
        }
    };
    if confirm
        && let Err(resp) = require_scope(
            &state,
            &user,
            "approvals:decide",
            &format!("plugin:{id}:approve"),
            &ctx,
        )
        .await
    {
        return resp;
    }
    match state
        .plugins
        .activate_plugin(&id, confirm, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(pl) => ok_json(pl, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/plugins/{id}/deactivate` — Deactivate plugin and unregister `D1` tools (`L1`).
pub async fn deactivate_plugin(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "plugins:write",
        &format!("plugin:{id}:deactivate"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .plugins
        .deactivate_plugin(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(pl) => ok_json(pl, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
