use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{
    ApiJson, AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::channels::NotificationPreferences;

#[derive(Deserialize)]
pub struct ListNotificationsQuery {
    #[serde(default)]
    pub unread_only: bool,
    pub category: Option<String>,
    pub severity: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/v1/notifications` — Paginated persistent notification inbox (`H8`, `Group P`).
pub async fn list_notifications(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListNotificationsQuery>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "notifications:read", "notifications", &ctx).await
    {
        return resp;
    }
    match state
        .notifications
        .list_notifications(
            q.unread_only,
            q.category.as_deref(),
            q.severity.as_deref(),
            q.cursor.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
    {
        Ok((items, next_cursor, unread_count)) => {
            let mut resp = ok_paged_json(items, ctx.request_id, next_cursor).into_response();
            if let Ok(hv) = axum::http::HeaderValue::from_str(&unread_count.to_string()) {
                resp.headers_mut().insert("x-unread-count", hv);
            }
            resp
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/notifications/{id}/read` — Mark notification acknowledged (`H8`).
pub async fn mark_notification_read(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "notifications:write",
        &format!("notification:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .notifications
        .mark_read(&id, &ctx.correlation_id)
        .await
    {
        Ok(rec) => ok_json(rec, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/notifications/read-all` — Acknowledge all unread notifications (`H8`).
pub async fn mark_all_notifications_read(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "notifications:write", "notifications", &ctx).await
    {
        return resp;
    }
    match state.notifications.mark_all_read(&ctx.correlation_id).await {
        Ok(marked) => ok_json(
            serde_json::json!({ "marked_count": marked }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/notifications/preferences` — Retrieve notification filters & quiet-mode prefs (`FR-H8-002`).
pub async fn get_notification_preferences(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "notifications:read",
        "notifications:prefs",
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.notifications.get_preferences().await {
        Ok(prefs) => ok_json(prefs, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `PUT /api/v1/notifications/preferences` — Update notification filters & quiet-mode prefs (`FR-H8-002`).
pub async fn update_notification_preferences(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<NotificationPreferences>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "notifications:write",
        "notifications:prefs",
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.notifications.update_preferences(body).await {
        Ok(prefs) => ok_json(prefs, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
