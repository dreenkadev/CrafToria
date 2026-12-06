use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::AppState;
use crate::agent::{CreateAgentInput, CreateRoleInput, UpdateAgentExtendedInput, UpdateRoleInput};
use crate::api::extractors::{
    AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::core::error::CraftoriaError;
use crate::core::ids::now_utc_iso;
use crate::core::types::AgentStatus;

#[derive(Deserialize)]
pub struct ListAgentsQuery {
    pub enabled: Option<bool>,
    pub status: Option<AgentStatus>,
    pub include_subagents: Option<bool>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

fn default_role_main() -> String {
    "role_main".to_string()
}

#[derive(Deserialize)]
pub struct CreateAgentBody {
    pub name: String,
    #[serde(default = "default_role_main")]
    pub role_id: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: Option<String>,
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
    pub heartbeat_interval_sec: Option<i64>,
}

fn deserialize_field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<T>, CraftoriaError> {
    match map.get(key) {
        None => Ok(None),
        Some(v) => serde_json::from_value::<T>(v.clone())
            .map(Some)
            .map_err(|e| CraftoriaError::validation("INVALID_FIELD", format!("{key}: {e}"))),
    }
}

fn deserialize_nullable_field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<Option<T>>, CraftoriaError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => serde_json::from_value::<T>(v.clone())
            .map(|parsed| Some(Some(parsed)))
            .map_err(|e| CraftoriaError::validation("INVALID_FIELD", format!("{key}: {e}"))),
    }
}

pub async fn list_agents(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListAgentsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "agents:read", "agents", &ctx).await {
        return resp;
    }
    match state
        .agents
        .list_agents_page(
            q.enabled,
            q.status,
            q.include_subagents.unwrap_or(false),
            q.cursor.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
    {
        Ok((items, next_cursor)) => {
            ok_paged_json(items, ctx.request_id, next_cursor).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateAgentBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "agents:write", "agents", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("agents", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let hb = body.heartbeat_interval_sec;
    let role = match state.agents.get_role(&body.role_id).await {
        Ok(r) => r,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    let permission_profile_id = body
        .permission_profile_id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| role.as_ref().and_then(|r| r.default_profile_id.clone()))
        .unwrap_or_else(|| "prof_standard".to_string());
    let preferred_model_id = body
        .preferred_model_id
        .or_else(|| role.as_ref().and_then(|r| r.default_model_id.clone()));

    let input = CreateAgentInput {
        name: body.name,
        role_id: body.role_id,
        workspace_id: body.workspace_id,
        permission_profile_id,
        preferred_model_id,
        config_json: body.config_json,
    };

    match state
        .agents
        .create_agent_with_correlation(input, Some(&ctx.correlation_id))
        .await
    {
        Ok(agent) => {
            let final_agent = if let Some(interval) = hb {
                match state
                    .agents
                    .set_heartbeat_interval(&agent.id, Some(interval))
                    .await
                {
                    Ok(updated) => updated,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                }
            } else {
                agent
            };
            let payload = serde_json::json!({
                "data": final_agent,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state
                    .idempotency
                    .insert("agents", idem_key, StatusCode::CREATED, payload.clone());
            }
            (StatusCode::CREATED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "agents:read", &format!("agent:{id}"), &ctx).await
    {
        return resp;
    }
    match state
        .agents
        .get_agent_details(&id, &state.permissions, &state.tools_registry)
        .await
    {
        Ok(Some(details)) => ok_json(details, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            CraftoriaError::not_found("AGENT_NOT_FOUND", "agent not found"),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(raw): Json<Map<String, Value>>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "agents:write", &format!("agent:{id}"), &ctx).await
    {
        return resp;
    }
    if raw.is_empty() {
        return api_err(
            &state,
            CraftoriaError::bad_request(
                "EMPTY_UPDATE",
                "request body must contain at least one field",
            ),
            &ctx.request_id,
        );
    }

    let (input, hb_opt) = match (|| -> std::result::Result<(UpdateAgentExtendedInput, Option<Option<i64>>), CraftoriaError> {
        let input = UpdateAgentExtendedInput {
            name: deserialize_field(&raw, "name")?,
            role_id: deserialize_field(&raw, "role_id")?,
            workspace_id: deserialize_nullable_field(&raw, "workspace_id")?,
            permission_profile_id: deserialize_field(&raw, "permission_profile_id")?,
            preferred_model_id: deserialize_nullable_field(&raw, "preferred_model_id")?,
            config_json: deserialize_field(&raw, "config_json")?,
            enabled: deserialize_field(&raw, "enabled")?,
        };
        let hb_opt = deserialize_nullable_field(&raw, "heartbeat_interval_sec")?;
        Ok((input, hb_opt))
    })() {
        Ok(v) => v,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    match state
        .agents
        .update_agent_extended(&id, input, &user.user_id, Some(&ctx.correlation_id))
        .await
    {
        Ok(agent) => {
            if let Some(hb_val) = hb_opt {
                match state.agents.set_heartbeat_interval(&id, hb_val).await {
                    Ok(updated) => ok_json(updated, ctx.request_id).into_response(),
                    Err(e) => api_err(&state, e, &ctx.request_id),
                }
            } else {
                ok_json(agent, ctx.request_id).into_response()
            }
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "agents:write", &format!("agent:{id}"), &ctx).await
    {
        return resp;
    }
    match state.agents.delete_agent(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn list_agent_roles(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "agents:read", "agent_roles", &ctx).await {
        return resp;
    }
    match state.agents.list_roles().await {
        Ok(roles) => ok_json(roles, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_agent_role(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateRoleInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "agents:write", "agent_roles", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("agent_roles", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    match state.agents.create_role(body).await {
        Ok(role) => {
            let payload = serde_json::json!({
                "data": role,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    "agent_roles",
                    idem_key,
                    StatusCode::CREATED,
                    payload.clone(),
                );
            }
            (StatusCode::CREATED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_agent_role(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "agents:read",
        &format!("agent_role:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.agents.get_role(&id).await {
        Ok(Some(role)) => ok_json(role, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            CraftoriaError::not_found("ROLE_NOT_FOUND", format!("role '{id}' not found")),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_agent_role(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(raw): Json<Map<String, Value>>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "agents:write",
        &format!("agent_role:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if raw.is_empty() {
        return api_err(
            &state,
            CraftoriaError::bad_request(
                "EMPTY_UPDATE",
                "request body must contain at least one field",
            ),
            &ctx.request_id,
        );
    }

    let input = match (|| -> std::result::Result<UpdateRoleInput, CraftoriaError> {
        Ok(UpdateRoleInput {
            name: deserialize_field(&raw, "name")?,
            description: deserialize_nullable_field(&raw, "description")?,
            system_prompt: deserialize_field(&raw, "system_prompt")?,
            default_model_id: deserialize_nullable_field(&raw, "default_model_id")?,
            default_profile_id: deserialize_nullable_field(&raw, "default_profile_id")?,
            allowed_tools: deserialize_nullable_field(&raw, "allowed_tools")?,
        })
    })() {
        Ok(v) => v,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    match state.agents.update_role(&id, input).await {
        Ok(role) => ok_json(role, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_agent_role(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "agents:write",
        &format!("agent_role:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.agents.delete_role(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
