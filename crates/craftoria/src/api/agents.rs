use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::{CreateAgentInput, UpdateAgentInput};
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json};

#[derive(Deserialize)]
pub struct ListAgentsQuery {
    pub enabled: Option<bool>,
}

pub async fn list_agents(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListAgentsQuery>,
) -> Response {
    match state.agents.list_agents(q.enabled).await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct CreateAgentBody {
    pub name: String,
    pub role_id: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: String,
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
    pub heartbeat_interval_sec: Option<i64>,
}

pub async fn create_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateAgentBody>,
) -> Response {
    let hb = body.heartbeat_interval_sec;
    let input = CreateAgentInput {
        name: body.name,
        role_id: body.role_id,
        workspace_id: body.workspace_id,
        permission_profile_id: body.permission_profile_id,
        preferred_model_id: body.preferred_model_id,
        config_json: body.config_json,
    };
    match state.agents.create_agent(input).await {
        Ok(agent) => {
            let final_agent = if let Some(interval) = hb {
                match state.agents.set_heartbeat_interval(&agent.id, Some(interval)).await {
                    Ok(updated) => updated,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                }
            } else {
                agent
            };
            (StatusCode::CREATED, ok_json(final_agent, ctx.request_id)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    match state.agents.get_agent(&id).await {
        Ok(Some(agent)) => ok_json(agent, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            crate::core::CraftoriaError::not_found("AGENT_NOT_FOUND", "agent not found"),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct UpdateAgentBody {
    pub name: Option<String>,
    pub workspace_id: Option<Option<String>>,
    pub permission_profile_id: Option<String>,
    pub preferred_model_id: Option<Option<String>>,
    pub config_json: Option<serde_json::Value>,
    pub enabled: Option<bool>,
    pub heartbeat_interval_sec: Option<Option<i64>>,
}

pub async fn update_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateAgentBody>,
) -> Response {
    let hb_opt = body.heartbeat_interval_sec;
    let input = UpdateAgentInput {
        name: body.name,
        workspace_id: body.workspace_id,
        permission_profile_id: body.permission_profile_id,
        preferred_model_id: body.preferred_model_id,
        config_json: body.config_json,
        enabled: body.enabled,
    };
    match state.agents.update_agent(&id, input).await {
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
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    match state.agents.delete_agent(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
