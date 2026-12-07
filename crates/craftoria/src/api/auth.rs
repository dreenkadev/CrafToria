use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header::SET_COOKIE};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{
    ApiJson, AuthUser, RequestContext, api_err, client_key_from_headers, is_https_headers, ok_json,
    require_scope, user_agent_from_headers,
};
use crate::core::error::CraftoriaError;
use crate::security::audit::AuditEntry;
use crate::security::{IssueDeviceInput, LoginInput};

#[derive(Deserialize)]
pub struct LoginBody {
    pub username: String,
    pub password: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "default_device_type")]
    pub device_type: String,
}

fn default_device_name() -> String {
    "Web Browser".to_string()
}

fn default_device_type() -> String {
    "browser".to_string()
}

/// `GET /api/v1/auth/status` — Public metadata so Web UI knows whether login is required (`H1`, `I8`).
pub async fn auth_status(State(state): State<Arc<AppState>>, ctx: RequestContext) -> Response {
    let owner_initialized = state.auth.owner_initialized().await.unwrap_or(false);
    ok_json(
        serde_json::json!({
            "require_auth": state.config.server.require_auth,
            "deployment_mode": state.config.server.deployment_mode,
            "owner_initialized": owner_initialized,
        }),
        ctx.request_id,
    )
    .into_response()
}

/// `POST /api/v1/auth/login` — Authenticate owner credentials, enforce brute-force backoff,
/// create `devices` + `auth_sessions`, and emit Bearer token + `HttpOnly` cookie (`Group U`, `I8`, `H10`).
pub async fn login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ctx: RequestContext,
    ApiJson(body): ApiJson<LoginBody>,
) -> Response {
    let client_ip = client_key_from_headers(&headers, &state.config.server.trusted_proxies);
    let normalized_user = body.username.trim().to_ascii_lowercase();
    let rate_key = format!("login:{client_ip}:{normalized_user}");
    let user_lock_key = format!("login_user:{normalized_user}");

    if let Some(wait_secs) = state
        .rate_limiter
        .check_login_lockout(&rate_key)
        .await
        .or(state.rate_limiter.check_login_lockout(&user_lock_key).await)
    {
        state
            .auth
            .audit_auth_failure(
                "/api/v1/auth/login",
                "login_lockout_active",
                Some(&ctx.correlation_id),
            )
            .await;
        let mut resp = api_err(
            &state,
            CraftoriaError::RateLimited("too many failed login attempts; retry later".into()),
            &ctx.request_id,
        );
        if let Ok(hv) = HeaderValue::from_str(&wait_secs.to_string()) {
            resp.headers_mut().insert("retry-after", hv);
        }
        return resp;
    }

    let (allowed, wait_secs) = state
        .rate_limiter
        .allow(
            &format!("login_ip:{client_ip}"),
            state.config.server.login_rate_limit_per_min,
            state.config.server.login_rate_limit_burst,
        )
        .await;
    if !allowed {
        state
            .auth
            .audit_auth_failure(
                "/api/v1/auth/login",
                "login_rate_limited",
                Some(&ctx.correlation_id),
            )
            .await;
        let mut resp = api_err(
            &state,
            CraftoriaError::RateLimited("login rate limit exceeded".into()),
            &ctx.request_id,
        );
        if let Ok(hv) = HeaderValue::from_str(&wait_secs.to_string()) {
            resp.headers_mut().insert("retry-after", hv);
        }
        return resp;
    }

    let ua = user_agent_from_headers(&headers);
    match state
        .auth
        .login_with_password(LoginInput {
            username: &body.username,
            password: &body.password,
            device_name: &body.device_name,
            device_type: &body.device_type,
            user_agent: ua.as_deref(),
            ttl_hours: state.config.server.session_ttl_hours,
            correlation_id: &ctx.correlation_id,
        })
        .await
    {
        Ok(issued) => {
            state.rate_limiter.clear_login_failures(&rate_key).await;
            state
                .rate_limiter
                .clear_login_failures(&user_lock_key)
                .await;
            let cookie = build_session_cookie(
                &issued.token,
                (state.config.server.session_ttl_hours * 3600).max(3600),
                is_https_headers(&headers, &state.config.server.trusted_proxies),
            );
            let mut resp = if body.device_type == "browser" {
                ok_json(
                    serde_json::json!({
                        "token_type": issued.token_type,
                        "expires_at": issued.expires_at,
                        "device": issued.device,
                        "auth_session_id": issued.auth_session_id,
                    }),
                    ctx.request_id,
                )
                .into_response()
            } else {
                ok_json(issued, ctx.request_id).into_response()
            };
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(SET_COOKIE, hv);
            }
            resp
        }
        Err(CraftoriaError::Unauthorized(msg)) => {
            state
                .rate_limiter
                .record_login_failure(&rate_key, state.config.server.login_rate_limit_burst)
                .await;
            state
                .rate_limiter
                .record_login_failure(&user_lock_key, state.config.server.login_rate_limit_burst)
                .await;
            api_err(&state, CraftoriaError::Unauthorized(msg), &ctx.request_id)
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/auth/logout` — Revoke active session token and clear browser cookie (`Group U`).
pub async fn logout(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    headers: HeaderMap,
    ctx: RequestContext,
) -> Response {
    if let Some(sid) = &user.auth_session_id
        && let Err(e) = state
            .auth
            .logout_session(sid, &user.user_id, &ctx.correlation_id)
            .await
    {
        return api_err(&state, e, &ctx.request_id);
    }

    let clear_cookie = build_session_cookie(
        "",
        0,
        is_https_headers(&headers, &state.config.server.trusted_proxies),
    );
    let mut resp = StatusCode::NO_CONTENT.into_response();
    if let Ok(hv) = HeaderValue::from_str(&clear_cookie) {
        resp.headers_mut().insert(SET_COOKIE, hv);
    }
    resp
}

/// `GET /api/v1/auth/me` — Inspect authenticated user + device metadata (no secret material).
pub async fn auth_me(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    match state.auth.get_principal_details(&user).await {
        Ok(details) => ok_json(details, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListDevicesQuery {
    #[serde(default)]
    pub include_revoked: bool,
}

/// `GET /api/v1/devices` — List paired devices for the authenticated user (`H10`).
pub async fn list_devices(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListDevicesQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "devices:read", "devices", &ctx).await {
        return resp;
    }
    match state
        .auth
        .list_devices(&user.user_id, q.include_revoked)
        .await
    {
        Ok(devices) => ok_json(devices, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct CreateDeviceBody {
    pub name: String,
    #[serde(default = "default_api_device_type")]
    pub device_type: String,
    #[serde(default = "default_wildcard_scopes")]
    pub scopes: Vec<String>,
    pub ttl_hours: Option<i64>,
}

fn default_api_device_type() -> String {
    "api_client".to_string()
}

fn default_wildcard_scopes() -> Vec<String> {
    vec!["*".to_string()]
}

/// `POST /api/v1/devices` — Explicitly issue a scoped per-device bearer credential (`H10`).
pub async fn create_device(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    headers: HeaderMap,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreateDeviceBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "devices:write", "devices", &ctx).await {
        return resp;
    }
    if !user.allows_requested_scopes(&body.scopes) {
        let _ = state
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(user.user_id.clone()),
                action: "api.scope_escalation_denied".to_string(),
                target_resource: "devices".to_string(),
                outcome: "deny".to_string(),
                metadata: serde_json::json!({
                    "requested_scopes": body.scopes,
                    "caller_scopes": user.scopes,
                }),
                correlation_id: Some(ctx.correlation_id.clone()),
            })
            .await;
        return api_err(
            &state,
            CraftoriaError::forbidden(
                "INSUFFICIENT_SCOPE",
                "cannot issue device token with scopes broader than caller privileges",
            ),
            &ctx.request_id,
        );
    }
    let ua = user_agent_from_headers(&headers);
    match state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &user.user_id,
                device_name: &body.name,
                device_type: &body.device_type,
                scopes: body.scopes,
                user_agent: ua.as_deref(),
                ttl_hours: body
                    .ttl_hours
                    .unwrap_or(state.config.server.session_ttl_hours),
            },
            Some(&ctx.correlation_id),
            "device.paired",
        )
        .await
    {
        Ok(issued) => (StatusCode::CREATED, ok_json(issued, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct CreatePairingCodeBody {
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "default_device_type")]
    pub device_type: String,
    #[serde(default = "default_wildcard_scopes")]
    pub scopes: Vec<String>,
    pub ttl_secs: Option<u64>,
}

/// `POST /api/v1/devices/pairing-codes` — Issue a short-lived single-use pairing code (`H10`).
pub async fn create_pairing_code(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreatePairingCodeBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "devices:write", "devices:pairing", &ctx).await
    {
        return resp;
    }
    if !user.allows_requested_scopes(&body.scopes) {
        let _ = state
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(user.user_id.clone()),
                action: "api.scope_escalation_denied".to_string(),
                target_resource: "devices:pairing".to_string(),
                outcome: "deny".to_string(),
                metadata: serde_json::json!({
                    "requested_scopes": body.scopes,
                    "caller_scopes": user.scopes,
                }),
                correlation_id: Some(ctx.correlation_id.clone()),
            })
            .await;
        return api_err(
            &state,
            CraftoriaError::forbidden(
                "INSUFFICIENT_SCOPE",
                "cannot issue pairing code with scopes broader than caller privileges",
            ),
            &ctx.request_id,
        );
    }
    match state
        .auth
        .create_pairing_code(
            &user.user_id,
            &body.device_name,
            &body.device_type,
            body.scopes,
            body.ttl_secs
                .unwrap_or(state.config.server.pairing_code_ttl_secs),
            &ctx.correlation_id,
        )
        .await
    {
        Ok(pair) => (StatusCode::CREATED, ok_json(pair, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct RedeemPairingCodeBody {
    pub code: String,
    pub device_name: Option<String>,
    pub device_type: Option<String>,
}

/// `POST /api/v1/devices/pair` — Redeem a pairing code under strict rate limit to mint device credentials.
pub async fn redeem_pairing_code(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ctx: RequestContext,
    ApiJson(body): ApiJson<RedeemPairingCodeBody>,
) -> Response {
    let client_ip = client_key_from_headers(&headers, &state.config.server.trusted_proxies);
    let (allowed, wait_secs) = state
        .rate_limiter
        .allow(
            &format!("pair_ip:{client_ip}"),
            state.config.server.login_rate_limit_per_min,
            state.config.server.login_rate_limit_burst,
        )
        .await;
    if !allowed {
        state
            .auth
            .audit_auth_failure(
                "/api/v1/devices/pair",
                "pairing_rate_limited",
                Some(&ctx.correlation_id),
            )
            .await;
        let mut resp = api_err(
            &state,
            CraftoriaError::RateLimited("pairing rate limit exceeded".into()),
            &ctx.request_id,
        );
        if let Ok(hv) = HeaderValue::from_str(&wait_secs.to_string()) {
            resp.headers_mut().insert("retry-after", hv);
        }
        return resp;
    }

    let ua = user_agent_from_headers(&headers);
    match state
        .auth
        .redeem_pairing_code(
            &body.code,
            body.device_name.as_deref(),
            body.device_type.as_deref(),
            ua.as_deref(),
            state.config.server.session_ttl_hours,
            &ctx.correlation_id,
        )
        .await
    {
        Ok(issued) => {
            let cookie = build_session_cookie(
                &issued.token,
                (state.config.server.session_ttl_hours * 3600).max(3600),
                is_https_headers(&headers, &state.config.server.trusted_proxies),
            );
            let mut resp = if issued.device.device_type == "browser" {
                ok_json(
                    serde_json::json!({
                        "token_type": issued.token_type,
                        "expires_at": issued.expires_at,
                        "device": issued.device,
                        "auth_session_id": issued.auth_session_id,
                    }),
                    ctx.request_id,
                )
                .into_response()
            } else {
                ok_json(issued, ctx.request_id).into_response()
            };
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(SET_COOKIE, hv);
            }
            resp
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/devices/{id}/revoke` — Immediately revoke device, sessions, and active WebSockets (`H10`, `AC-H10-001`).
pub async fn revoke_device(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "devices:write",
        &format!("device:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .auth
        .revoke_device(&user.user_id, &id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(dev) => ok_json(dev, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let mut parts = format!(
        "craftoria_session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}"
    );
    if secure {
        parts.push_str("; Secure");
    }
    parts
}
