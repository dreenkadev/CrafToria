use std::collections::BTreeMap;

use http::StatusCode;
use serde::Serialize;
use thiserror::Error;

/// Canonical backend error type with explicit HTTP and retry classification.
///
/// Internal storage or infrastructure diagnostics are never exposed directly in
/// public API error messages (`I4` / API Contract Section 10).
#[derive(Debug, Error)]
pub enum CraftoriaError {
    #[error("validation failed ({code}): {message}")]
    Validation {
        code: &'static str,
        message: String,
        fields: BTreeMap<String, String>,
    },

    #[error("bad request ({code}): {message}")]
    BadRequest { code: &'static str, message: String },

    #[error("unauthorized ({code}): {message}")]
    Unauthorized { code: &'static str, message: String },

    #[error("forbidden ({code}): {message}")]
    Forbidden { code: &'static str, message: String },

    #[error("not found ({code}): {message}")]
    NotFound { code: &'static str, message: String },

    #[error("conflict ({code}): {message}")]
    Conflict { code: &'static str, message: String },

    #[error("storage error: {0}")]
    Storage(String),

    #[error("internal error: {0}")]
    Internal(String),
}

/// Public API error payload matching `CRAFTORIA-API-CONTRACT.md` Section 10.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub details: serde_json::Value,
    pub request_id: String,
}

impl CraftoriaError {
    pub fn validation(
        code: &'static str,
        message: impl Into<String>,
        fields: BTreeMap<String, String>,
    ) -> Self {
        Self::Validation {
            code,
            message: message.into(),
            fields,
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
            fields,
        }
    }

    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::Validation { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            Self::BadRequest { .. } => StatusCode::BAD_REQUEST,
            Self::Unauthorized { .. } => StatusCode::UNAUTHORIZED,
            Self::Forbidden { .. } => StatusCode::FORBIDDEN,
            Self::NotFound { .. } => StatusCode::NOT_FOUND,
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::Storage(_) | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Validation { code, .. }
            | Self::BadRequest { code, .. }
            | Self::Unauthorized { code, .. }
            | Self::Forbidden { code, .. }
            | Self::NotFound { code, .. }
            | Self::Conflict { code, .. } => code,
            Self::Storage(_) => "STORAGE_ERROR",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }

    pub fn is_retryable(&self) -> bool {
        false
    }

    /// Returns a client-safe error message without internal SQL, paths, or stack traces.
    pub fn public_message(&self) -> String {
        match self {
            Self::Validation { message, .. }
            | Self::BadRequest { message, .. }
            | Self::Unauthorized { message, .. }
            | Self::Forbidden { message, .. }
            | Self::NotFound { message, .. }
            | Self::Conflict { message, .. } => message.clone(),
            Self::Storage(_) => "A persistence error occurred while processing the request.".to_owned(),
            Self::Internal(_) => "An internal error occurred while processing the request.".to_owned(),
        }
    }

    pub fn to_error_detail(&self, request_id: impl Into<String>) -> ErrorDetail {
        let details = match self {
            Self::Validation { fields, .. } if !fields.is_empty() => {
                serde_json::json!({ "fields": fields })
            }
            _ => serde_json::json!({}),
        };

        ErrorDetail {
            code: self.error_code().to_owned(),
            message: self.public_message(),
            retryable: self.is_retryable(),
            details,
            request_id: request_id.into(),
        }
    }
}

impl From<sqlx::Error> for CraftoriaError {
    fn from(err: sqlx::Error) -> Self {
        Self::Storage(err.to_string())
    }
}
