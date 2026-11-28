use std::collections::BTreeMap;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, CraftoriaError>;

/// Canonical error envelope (`CRAFTORIA-API-CONTRACT.md` Section 10).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub details: serde_json::Value,
    pub request_id: String,
}

/// Alias type used by Category B Group G API error envelopes (`CRAFTORIA-API-CONTRACT.md` Section 10).
pub type ErrorDetail = ErrorBody;

/// Authoritative backend error taxonomy.
/// Internal SQL details, stack traces, and secrets are never exposed directly to API clients.
#[derive(Debug, Error)]
pub enum CraftoriaError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("validation error ({code}): {message}")]
    Validation {
        code: &'static str,
        message: String,
        details: serde_json::Value,
    },

    #[error("bad request ({code}): {message}")]
    BadRequest { code: &'static str, message: String },

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("forbidden ({code}): {message}")]
    Forbidden { code: &'static str, message: String },

    #[error("not found ({code}): {message}")]
    NotFound { code: &'static str, message: String },

    #[error("conflict ({code}): {message}")]
    Conflict { code: &'static str, message: String },

    #[error("payload too large: {0}")]
    PayloadTooLarge(String),

    #[error("rate limited: {0}")]
    RateLimited(String),

    #[error("provider unavailable ({code}): {message}")]
    ProviderUnavailable {
        code: &'static str,
        message: String,
        retryable: bool,
    },

    #[error("provider timeout: {0}")]
    ProviderTimeout(String),

    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl CraftoriaError {
    pub fn validation(code: &'static str, message: impl Into<String>) -> Self {
        Self::Validation {
            code,
            message: message.into(),
            details: serde_json::json!({}),
        }
    }

    pub fn validation_fields(
        code: &'static str,
        message: impl Into<String>,
        fields: serde_json::Value,
    ) -> Self {
        Self::Validation {
            code,
            message: message.into(),
            details: serde_json::json!({ "fields": fields }),
        }
    }

    pub fn validation_field(
        code: &'static str,
        field: impl Into<String>,
        field_message: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        let mut fields = BTreeMap::new();
        fields.insert(field.into(), field_message.into());
        Self::Validation {
            code,
            message: summary.into(),
            details: serde_json::json!({ "fields": fields }),
        }
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::BadRequest {
            code,
            message: message.into(),
        }
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::Forbidden {
            code,
            message: message.into(),
        }
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::NotFound {
            code,
            message: message.into(),
        }
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::Conflict {
            code,
            message: message.into(),
        }
    }

    pub fn status_and_code(&self) -> (StatusCode, &'static str, bool, serde_json::Value) {
        match self {
            Self::Config(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "CONFIGURATION_ERROR",
                false,
                serde_json::json!({}),
            ),
            Self::Validation { code, details, .. } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                false,
                details.clone(),
            ),
            Self::BadRequest { code, .. } => {
                (StatusCode::BAD_REQUEST, code, false, serde_json::json!({}))
            }
            Self::Unauthorized(_) => (
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                false,
                serde_json::json!({}),
            ),
            Self::Forbidden { code, .. } => {
                (StatusCode::FORBIDDEN, code, false, serde_json::json!({}))
            }
            Self::NotFound { code, .. } => {
                (StatusCode::NOT_FOUND, code, false, serde_json::json!({}))
            }
            Self::Conflict { code, .. } => {
                (StatusCode::CONFLICT, code, false, serde_json::json!({}))
            }
            Self::PayloadTooLarge(_) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                false,
                serde_json::json!({}),
            ),
            Self::RateLimited(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                true,
                serde_json::json!({}),
            ),
            Self::ProviderUnavailable {
                code, retryable, ..
            } => (
                StatusCode::BAD_GATEWAY,
                code,
                *retryable,
                serde_json::json!({}),
            ),
            Self::ProviderTimeout(_) => (
                StatusCode::GATEWAY_TIMEOUT,
                "PROVIDER_TIMEOUT",
                true,
                serde_json::json!({}),
            ),
            Self::Database(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_DATABASE_ERROR",
                false,
                serde_json::json!({}),
            ),
            Self::Storage(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "STORAGE_ERROR",
                false,
                serde_json::json!({}),
            ),
            Self::Internal(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                false,
                serde_json::json!({}),
            ),
        }
    }

    pub fn http_status(&self) -> StatusCode {
        self.status_and_code().0
    }

    pub fn error_code(&self) -> &'static str {
        self.status_and_code().1
    }

    pub fn is_retryable(&self) -> bool {
        self.status_and_code().2
    }

    /// Safe client-facing message that suppresses raw SQL or internal error details (`I4`).
    pub fn client_message(&self) -> String {
        match self {
            Self::Database(_) | Self::Storage(_) => "A persistence error occurred.".to_string(),
            Self::Internal(_) => "An internal server error occurred.".to_string(),
            Self::Config(_) => "Server configuration error.".to_string(),
            Self::Validation { message, .. }
            | Self::BadRequest { message, .. }
            | Self::Forbidden { message, .. }
            | Self::NotFound { message, .. }
            | Self::Conflict { message, .. } => message.clone(),
            other => other.to_string(),
        }
    }

    pub fn public_message(&self) -> String {
        self.client_message()
    }

    pub fn to_error_response(&self, request_id: impl Into<String>) -> (StatusCode, ErrorResponse) {
        let (status, code, retryable, details) = self.status_and_code();
        (
            status,
            ErrorResponse {
                error: ErrorBody {
                    code: code.to_string(),
                    message: self.client_message(),
                    retryable,
                    details,
                    request_id: request_id.into(),
                },
            },
        )
    }

    pub fn to_error_detail(&self, request_id: impl Into<String>) -> ErrorDetail {
        self.to_error_response(request_id).1.error
    }
}

impl IntoResponse for CraftoriaError {
    fn into_response(self) -> Response {
        let (status, body) = self.to_error_response("req_unknown");
        (status, Json(body)).into_response()
    }
}
