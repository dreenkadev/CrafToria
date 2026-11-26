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

pub async fn create_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateAgentInput>,
) -> Response {
    match state.agents.create_agent(body).await {
        Ok(agent) => (StatusCode::CREATED, ok_json(agent, ctx.request_id)).into_response(),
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

pub async fn update_agent(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateAgentInput>,
) -> Response {
    match state.agents.update_agent(&id, body).await {
        Ok(agent) => ok_json(agent, ctx.request_id).into_response(),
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
