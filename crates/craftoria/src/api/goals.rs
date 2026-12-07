use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::{
    CreateGoalInput, DecomposeTaskSpec, GoalStatus, ListGoalsFilter, UpdateGoalInput,
};
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;

#[derive(Deserialize)]
pub struct ListGoalsQuery {
    pub workspace_id: Option<String>,
    pub status: Option<String>,
}

pub async fn list_goals(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListGoalsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", "goals", &ctx).await {
        return resp;
    }
    let parsed_status = match q.status {
        Some(ref s) => match GoalStatus::parse(s) {
            Some(st) => Some(st),
            None => {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "INVALID_GOAL_STATUS",
                        format!("invalid goal status '{s}'"),
                    ),
                    &ctx.request_id,
                );
            }
        },
        None => None,
    };

    match state
        .goals
        .list_goals(&ListGoalsFilter {
            workspace_id: q.workspace_id,
            status: parsed_status,
        })
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_goal(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreateGoalInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:write", "goals", &ctx).await {
        return resp;
    }
    match state
        .goals
        .create_goal(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(goal) => (StatusCode::CREATED, ok_json(goal, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_goal(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", &format!("goal:{id}"), &ctx).await
    {
        return resp;
    }
    match state.goals.get_goal(&id).await {
        Ok(goal) => ok_json(goal, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_goal(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateGoalInput>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("goal:{id}"), &ctx).await
    {
        return resp;
    }
    match state
        .goals
        .update_goal(&id, body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(goal) => ok_json(goal, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_goal(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("goal:{id}"), &ctx).await
    {
        return resp;
    }
    match state
        .goals
        .delete_goal(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct DecomposeGoalBody {
    pub tasks: Vec<DecomposeTaskSpec>,
}

pub async fn decompose_goal(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<DecomposeGoalBody>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("goal:{id}"), &ctx).await
    {
        return resp;
    }
    match state
        .goals
        .decompose_goal(&id, body.tasks, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(created) => (StatusCode::CREATED, ok_json(created, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
