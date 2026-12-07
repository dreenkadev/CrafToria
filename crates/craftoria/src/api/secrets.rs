use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::now_utc_iso;
use crate::security::audit::AuditEntry;
use crate::security::redaction::SecretReferenceSummary;

#[derive(Deserialize)]
pub struct UpsertSecretBody {
    pub name: String,
    pub value: Option<String>,
    pub env_var: Option<String>,
}

/// `GET /api/v1/secrets` — List secret reference metadata & masked previews (`FR-I4-003`).
/// Never returns plaintext secrets or raw vault keys.
pub async fn list_secrets(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "secrets:read", "secrets", &ctx).await {
        return resp;
    }
    match state.secrets.list_references().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/secrets` — Create or rotate an encrypted vault secret or `env_ref` (`FR-I4-001`, `I7`).
pub async fn upsert_secret(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<UpsertSecretBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "secrets:write", "secrets", &ctx).await {
        return resp;
    }

    let name = body.name.trim().to_string();
    if name.is_empty() || name.len() > 128 {
        return api_err(
            &state,
            CraftoriaError::validation_field(
                "INVALID_SECRET_NAME",
                "name",
                "secret name must be 1..=128 characters",
                "invalid secret name",
            ),
            &ctx.request_id,
        );
    }

    let rec = match (
        body.value.as_deref().filter(|s| !s.is_empty()),
        body.env_var.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        (Some(val), None) => state.secrets.put_secret(&name, val).await,
        (None, Some(env_var)) => state.secrets.put_env_ref(&name, env_var).await,
        (Some(_), Some(_)) => Err(CraftoriaError::validation(
            "AMBIGUOUS_SECRET_INPUT",
            "provide either 'value' or 'env_var', not both",
        )),
        (None, None) => Err(CraftoriaError::validation(
            "EMPTY_SECRET",
            "either 'value' or 'env_var' is required",
        )),
    };

    let rec = match rec {
        Ok(r) => r,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    // High-risk secret operation: fail closed if audit logging fails (`FR-I7-001`).
    if let Err(e) = state
        .audit
        .record(AuditEntry {
            actor_type: "user".to_string(),
            actor_id: Some(user.user_id),
            action: "secret.upserted".to_string(),
            target_resource: format!("secret:{}", rec.id),
            outcome: "allow".to_string(),
            metadata: serde_json::json!({
                "name": rec.name,
                "backend_type": rec.backend_type,
                "masked_preview": rec.masked_preview,
            }),
            correlation_id: Some(ctx.correlation_id),
        })
        .await
    {
        return api_err(&state, e, &ctx.request_id);
    }

    let now = now_utc_iso();
    let summary = SecretReferenceSummary {
        id: rec.id,
        name: rec.name,
        backend_type: rec.backend_type,
        masked_preview: rec.masked_preview,
        created_at: now.clone(),
        updated_at: now,
    };
    (StatusCode::CREATED, ok_json(summary, ctx.request_id)).into_response()
}

/// `DELETE /api/v1/secrets/{id}` — Revoke/delete a secret reference & remove ciphertext (`I4`, `I7`).
pub async fn delete_secret(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "secrets:write",
        &format!("secret:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    if let Err(e) = state.secrets.delete_secret(&id).await {
        return api_err(&state, e, &ctx.request_id);
    }

    if let Err(e) = state
        .audit
        .record(AuditEntry {
            actor_type: "user".to_string(),
            actor_id: Some(user.user_id),
            action: "secret.deleted".to_string(),
            target_resource: format!("secret:{id}"),
            outcome: "revoke".to_string(),
            metadata: serde_json::json!({ "secret_ref_id": id }),
            correlation_id: Some(ctx.correlation_id),
        })
        .await
    {
        return api_err(&state, e, &ctx.request_id);
    }

    StatusCode::NO_CONTENT.into_response()
}
