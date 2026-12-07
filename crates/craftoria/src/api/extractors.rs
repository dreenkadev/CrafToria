use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::AppState;
use crate::core::error::CraftoriaError;
use crate::core::ids::{new_id, now_utc_iso};
use crate::security::audit::AuditEntry;
use crate::security::auth::AuthPrincipal;

#[derive(Debug, Clone)]
pub struct RequestContext {
    pub request_id: String,
    pub correlation_id: String,
    pub idempotency_key: Option<String>,
}

impl<S> FromRequestParts<S> for RequestContext
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, Json<crate::core::ErrorResponse>);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let request_id = header_str(&parts.headers, "x-request-id")
            .unwrap_or_else(|| format!("req_{}", new_id()));
        let correlation_id = header_str(&parts.headers, "x-correlation-id")
            .unwrap_or_else(|| format!("cor_{}", new_id()));
        let idempotency_key = header_str(&parts.headers, "idempotency-key");
        Ok(Self {
            request_id,
            correlation_id,
            idempotency_key,
        })
    }
}

pub struct AuthUser(pub AuthPrincipal);

impl FromRequestParts<Arc<AppState>> for AuthUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let req_id = header_str(&parts.headers, "x-request-id")
            .unwrap_or_else(|| format!("req_{}", new_id()));
        let corr_id = header_str(&parts.headers, "x-correlation-id");

        let token = extract_token_from_headers(&parts.headers);
        match token {
            Some(tok) => match state.auth.verify_bearer_token(&tok).await {
                Ok(principal) => Ok(AuthUser(principal)),
                Err(err) => {
                    state
                        .auth
                        .audit_auth_failure(parts.uri.path(), "invalid_token", corr_id.as_deref())
                        .await;
                    Err(api_err(state, err, &req_id))
                }
            },
            None => {
                if !state.config.server.require_auth {
                    Ok(AuthUser(AuthPrincipal {
                        user_id: "local_owner".to_string(),
                        device_id: None,
                        auth_session_id: None,
                        scopes: vec!["*".to_string()],
                    }))
                } else {
                    state
                        .auth
                        .audit_auth_failure(parts.uri.path(), "missing_token", corr_id.as_deref())
                        .await;
                    Err(api_err(
                        state,
                        CraftoriaError::Unauthorized("missing authentication credentials".into()),
                        &req_id,
                    ))
                }
            }
        }
    }
}

pub fn extract_token_from_headers(headers: &HeaderMap) -> Option<String> {
    if let Some(auth_val) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth_val
            .strip_prefix("Bearer ")
            .or_else(|| auth_val.strip_prefix("bearer "))
    {
        let trimmed = bearer.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    if let Some(cookie_hdr) = headers.get(COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let kv = part.trim();
            if let Some(val) = kv.strip_prefix("craftoria_session=")
                && !val.trim().is_empty()
            {
                return Some(val.trim().to_string());
            }
        }
    }
    None
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Extract normalized client address for rate-limiting / audit (`F-14`).
/// Only trusts `X-Forwarded-For` / `X-Real-IP` when `trusted_proxies` is explicitly configured.
pub fn client_key_from_headers(headers: &HeaderMap, trusted_proxies: &[String]) -> String {
    if !trusted_proxies.is_empty() {
        if let Some(xff) = header_str(headers, "x-forwarded-for")
            && let Some(first) = xff.split(',').next().map(str::trim)
            && !first.is_empty()
        {
            return first.chars().take(64).collect();
        }
        if let Some(real_ip) = header_str(headers, "x-real-ip") {
            return real_ip.chars().take(64).collect();
        }
    }
    "local".to_string()
}

pub fn user_agent_from_headers(headers: &HeaderMap) -> Option<String> {
    header_str(headers, "user-agent")
}

/// Only trust `X-Forwarded-Proto: https` when `trusted_proxies` is explicitly configured (`F-35`).
pub fn is_https_headers(headers: &HeaderMap, trusted_proxies: &[String]) -> bool {
    !trusted_proxies.is_empty()
        && header_str(headers, "x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"))
}

/// JSON body extractor that converts malformed JSON/UTF-8 into Craftoria's `ErrorResponse` (`400 INVALID_JSON`).
pub struct ApiJson<T>(pub T);

impl<S, T> axum::extract::FromRequest<S> for ApiJson<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(
        req: axum::extract::Request,
        state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let req_id = header_str(req.headers(), "x-request-id")
            .unwrap_or_else(|| format!("req_{}", new_id()));
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(v)) => Ok(Self(v)),
            Err(rejection) => {
                let status = rejection.status();
                let (code, err) = if status == StatusCode::PAYLOAD_TOO_LARGE {
                    (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        CraftoriaError::PayloadTooLarge(
                            "request payload exceeds maximum limit".into(),
                        ),
                    )
                } else {
                    (
                        StatusCode::BAD_REQUEST,
                        CraftoriaError::bad_request(
                            "INVALID_JSON",
                            "malformed or invalid JSON request body",
                        ),
                    )
                };
                let (_st, body) = err.to_error_response(&req_id);
                Err((code, Json(body)).into_response())
            }
        }
    }
}

#[derive(Serialize)]
pub struct ApiMeta {
    pub request_id: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ApiEnvelope<T: Serialize> {
    pub data: T,
    pub meta: ApiMeta,
}

pub fn ok_json<T: Serialize>(data: T, request_id: impl Into<String>) -> Json<ApiEnvelope<T>> {
    Json(ApiEnvelope {
        data,
        meta: ApiMeta {
            request_id: request_id.into(),
            timestamp: now_utc_iso(),
            next_cursor: None,
        },
    })
}

pub fn ok_paged_json<T: Serialize>(
    data: T,
    request_id: impl Into<String>,
    next_cursor: Option<String>,
) -> Json<ApiEnvelope<T>> {
    Json(ApiEnvelope {
        data,
        meta: ApiMeta {
            request_id: request_id.into(),
            timestamp: now_utc_iso(),
            next_cursor,
        },
    })
}

pub fn api_err(state: &AppState, err: CraftoriaError, request_id: &str) -> Response {
    let (status, mut body) = err.to_error_response(request_id);
    body.error.message = state.redactor.redact_str(&body.error.message);
    body.error.details = state.redactor.redact_json(&body.error.details);
    (status, Json(body)).into_response()
}

/// Shared `I9` authorization scope check on the authenticated principal, recording an
/// audit entry on denial (`I7`).
pub async fn require_scope(
    state: &AppState,
    principal: &AuthPrincipal,
    scope: &str,
    target: &str,
    ctx: &RequestContext,
) -> std::result::Result<(), Response> {
    if principal.has_scope(scope) {
        return Ok(());
    }
    let _ = state
        .audit
        .record(AuditEntry {
            actor_type: "user".to_string(),
            actor_id: Some(principal.user_id.clone()),
            action: "api.scope_denied".to_string(),
            target_resource: target.to_string(),
            outcome: "deny".to_string(),
            metadata: serde_json::json!({
                "required_scope": scope,
                "request_id": ctx.request_id,
            }),
            correlation_id: Some(ctx.correlation_id.clone()),
        })
        .await;
    Err(api_err(
        state,
        CraftoriaError::forbidden(
            "INSUFFICIENT_SCOPE",
            format!("caller lacks required scope '{scope}'"),
        ),
        &ctx.request_id,
    ))
}

/// Bounded in-memory `Idempotency-Key` response cache with FIFO eviction (`F-30`).
#[derive(Clone, Default)]
pub struct IdempotencyCache {
    inner: Arc<
        Mutex<(
            HashMap<String, (StatusCode, serde_json::Value)>,
            std::collections::VecDeque<String>,
        )>,
    >,
}

impl IdempotencyCache {
    pub fn get(&self, scope: &str, key: &str) -> Option<(StatusCode, serde_json::Value)> {
        let full = format!("{scope}:{key}");
        self.inner.lock().expect("idem lock").0.get(&full).cloned()
    }

    pub fn insert(&self, scope: &str, key: &str, status: StatusCode, body: serde_json::Value) {
        let full = format!("{scope}:{key}");
        let mut guard = self.inner.lock().expect("idem lock");
        let (map, order) = &mut *guard;
        if !map.contains_key(&full) {
            while map.len() >= 1024 {
                if let Some(oldest) = order.pop_front() {
                    map.remove(&oldest);
                } else {
                    break;
                }
            }
            order.push_back(full.clone());
        }
        map.insert(full, (status, body));
    }
}
