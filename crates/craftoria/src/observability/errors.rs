use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Row, Sqlite};
use tracing::{error, warn};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::providers::ProviderError;
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Provider,
    Tool,
    Permission,
    Validation,
    Storage,
    Network,
    Internal,
}

impl ErrorCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Tool => "tool",
            Self::Permission => "permission",
            Self::Validation => "validation",
            Self::Storage => "storage",
            Self::Network => "network",
            Self::Internal => "internal",
        }
    }

    pub fn parse_filter(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "provider" => Ok(Self::Provider),
            "tool" => Ok(Self::Tool),
            "permission" => Ok(Self::Permission),
            "validation" => Ok(Self::Validation),
            "storage" => Ok(Self::Storage),
            "network" => Ok(Self::Network),
            "internal" => Ok(Self::Internal),
            _ => Err(CraftoriaError::bad_request(
                "INVALID_ERROR_CATEGORY",
                format!(
                    "category '{raw}' must be one of provider, tool, permission, validation, storage, network, internal"
                ),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    None,
    Retried,
    FellBack,
    Failed,
    Degraded,
    Paused,
}

impl RecoveryAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Retried => "retried",
            Self::FellBack => "fell_back",
            Self::Failed => "failed",
            Self::Degraded => "degraded",
            Self::Paused => "paused",
        }
    }

    pub fn parse_filter(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "retried" => Ok(Self::Retried),
            "fell_back" => Ok(Self::FellBack),
            "failed" => Ok(Self::Failed),
            "degraded" => Ok(Self::Degraded),
            "paused" => Ok(Self::Paused),
            _ => Err(CraftoriaError::bad_request(
                "INVALID_RECOVERY_ACTION",
                format!(
                    "recovery_action '{raw}' must be one of none, retried, fell_back, failed, degraded, paused"
                ),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorSeverity {
    Warning,
    Error,
    Critical,
}

impl ErrorSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecordErrorInput {
    pub category: ErrorCategory,
    pub subcategory: String,
    pub error_code: String,
    pub severity: ErrorSeverity,
    pub message: String,
    pub recovery_action: RecoveryAction,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub tool_name: Option<String>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<String>,
    pub context_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorRecord {
    pub id: String,
    pub fingerprint: String,
    pub category: String,
    pub subcategory: String,
    pub error_code: String,
    pub severity: String,
    pub message_redacted: String,
    pub recovery_action: String,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub tool_name: Option<String>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<String>,
    pub context_redacted_json: Value,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorGroupSummary {
    pub fingerprint: String,
    pub category: String,
    pub subcategory: String,
    pub error_code: String,
    pub severity: String,
    pub recovery_action: String,
    pub occurrences: i64,
    pub latest_message_redacted: String,
    pub last_seen_at: String,
    pub sample_task_id: Option<String>,
    pub sample_correlation_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ErrorFilter {
    pub category: Option<String>,
    pub error_code: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub correlation_id: Option<String>,
    pub recovery_action: Option<String>,
    pub cursor: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorPage {
    pub items: Vec<ErrorRecord>,
    pub next_cursor: Option<String>,
}

pub fn classify_craftoria_error(
    err: &CraftoriaError,
) -> (ErrorCategory, &'static str, &'static str, ErrorSeverity) {
    match err {
        CraftoriaError::ProviderTimeout(_) => (
            ErrorCategory::Provider,
            "timeout",
            "PROVIDER_TIMEOUT",
            ErrorSeverity::Error,
        ),
        CraftoriaError::ProviderUnavailable { code, .. } => {
            if *code == "CAPABILITY_MISMATCH" {
                (
                    ErrorCategory::Validation,
                    "capability_mismatch",
                    *code,
                    ErrorSeverity::Warning,
                )
            } else if code.starts_with("COMPUTE_BUDGET_EXCEEDED") {
                (
                    ErrorCategory::Validation,
                    "budget_exceeded",
                    *code,
                    ErrorSeverity::Warning,
                )
            } else {
                (
                    ErrorCategory::Provider,
                    "unavailable",
                    *code,
                    ErrorSeverity::Error,
                )
            }
        }
        CraftoriaError::RateLimited(_) => (
            ErrorCategory::Provider,
            "rate_limited",
            "RATE_LIMITED",
            ErrorSeverity::Warning,
        ),
        CraftoriaError::Database(_) => (
            ErrorCategory::Storage,
            "database",
            "DATABASE_ERROR",
            ErrorSeverity::Error,
        ),
        CraftoriaError::Storage(_) => (
            ErrorCategory::Storage,
            "storage",
            "STORAGE_ERROR",
            ErrorSeverity::Error,
        ),
        CraftoriaError::Forbidden { code, .. } => (
            ErrorCategory::Permission,
            "denied",
            *code,
            ErrorSeverity::Warning,
        ),
        CraftoriaError::Unauthorized(_) => (
            ErrorCategory::Permission,
            "unauthorized",
            "UNAUTHORIZED",
            ErrorSeverity::Warning,
        ),
        CraftoriaError::Validation { code, .. }
        | CraftoriaError::BadRequest { code, .. }
        | CraftoriaError::Conflict { code, .. }
        | CraftoriaError::NotFound { code, .. } => (
            ErrorCategory::Validation,
            "validation",
            *code,
            ErrorSeverity::Warning,
        ),
        CraftoriaError::PayloadTooLarge(_) => (
            ErrorCategory::Validation,
            "payload_too_large",
            "PAYLOAD_TOO_LARGE",
            ErrorSeverity::Warning,
        ),
        CraftoriaError::Config(_) => (
            ErrorCategory::Internal,
            "configuration",
            "CONFIGURATION_ERROR",
            ErrorSeverity::Critical,
        ),
        CraftoriaError::Internal(_) => (
            ErrorCategory::Internal,
            "internal",
            "INTERNAL_ERROR",
            ErrorSeverity::Error,
        ),
    }
}

pub fn classify_provider_error(
    err: &ProviderError,
) -> (ErrorCategory, &'static str, &'static str, ErrorSeverity) {
    match err {
        ProviderError::Timeout(_) => (
            ErrorCategory::Provider,
            "timeout",
            "PROVIDER_TIMEOUT",
            ErrorSeverity::Error,
        ),
        ProviderError::RateLimited { .. } => (
            ErrorCategory::Provider,
            "rate_limited",
            "PROVIDER_RATE_LIMITED",
            ErrorSeverity::Warning,
        ),
        ProviderError::ServerError { .. } => (
            ErrorCategory::Provider,
            "server_error",
            "PROVIDER_SERVER_ERROR",
            ErrorSeverity::Error,
        ),
        ProviderError::TransportError(_) => (
            ErrorCategory::Network,
            "transport",
            "PROVIDER_TRANSPORT_ERROR",
            ErrorSeverity::Error,
        ),
        ProviderError::AuthInvalid(_) => (
            ErrorCategory::Provider,
            "auth",
            "PROVIDER_AUTH_INVALID",
            ErrorSeverity::Error,
        ),
        ProviderError::InvalidRequest(_) => (
            ErrorCategory::Validation,
            "invalid_request",
            "PROVIDER_INVALID_REQUEST",
            ErrorSeverity::Warning,
        ),
        ProviderError::ContextExceeded(_) => (
            ErrorCategory::Validation,
            "context_exceeded",
            "CONTEXT_WINDOW_EXCEEDED",
            ErrorSeverity::Warning,
        ),
        ProviderError::CapabilityMismatch(_) => (
            ErrorCategory::Validation,
            "capability_mismatch",
            "CAPABILITY_MISMATCH",
            ErrorSeverity::Warning,
        ),
        ProviderError::Unavailable(_) => (
            ErrorCategory::Provider,
            "unavailable",
            "PROVIDER_UNAVAILABLE",
            ErrorSeverity::Error,
        ),
    }
}

pub fn classify_error_code(code: &str, msg: &str) -> (ErrorCategory, &'static str, ErrorSeverity) {
    let cu = code.to_ascii_uppercase();
    let ml = msg.to_ascii_lowercase();
    if cu.contains("TIMEOUT") || ml.contains("timed out") || ml.contains("timeout") {
        if cu.starts_with("TOOL") {
            return (ErrorCategory::Tool, "timeout", ErrorSeverity::Error);
        }
        return (ErrorCategory::Provider, "timeout", ErrorSeverity::Error);
    }
    if cu.contains("RATE_LIMIT") || cu.contains("429") {
        return (
            ErrorCategory::Provider,
            "rate_limited",
            ErrorSeverity::Warning,
        );
    }
    if cu.contains("PROVIDER") || cu == "ALL_PROVIDERS_FAILED" {
        return (
            ErrorCategory::Provider,
            "provider_failure",
            ErrorSeverity::Error,
        );
    }
    if cu.contains("TOOL") || cu.contains("MCP") || cu.contains("BROWSER") {
        return (ErrorCategory::Tool, "tool_failure", ErrorSeverity::Error);
    }
    if cu.contains("PERMISSION")
        || cu.contains("DENIED")
        || cu.contains("FORBIDDEN")
        || cu.contains("SCOPE")
    {
        return (ErrorCategory::Permission, "denied", ErrorSeverity::Warning);
    }
    if cu.contains("CAPABILITY")
        || cu.contains("BUDGET")
        || cu.contains("INVALID")
        || cu.contains("VALIDATION")
    {
        return (
            ErrorCategory::Validation,
            "validation",
            ErrorSeverity::Warning,
        );
    }
    if cu.contains("DB") || cu.contains("SQL") || cu.contains("STORAGE") || cu.contains("ARTIFACT")
    {
        return (ErrorCategory::Storage, "storage", ErrorSeverity::Error);
    }
    if cu.contains("SSRF")
        || cu.contains("NETWORK")
        || cu.contains("HTTP")
        || cu.contains("CONNECT")
    {
        return (ErrorCategory::Network, "network", ErrorSeverity::Error);
    }
    (
        ErrorCategory::Internal,
        "runtime_error",
        ErrorSeverity::Error,
    )
}

/// Centralized categorized error tracking and persistence service (`K3`).
#[derive(Clone)]
pub struct ErrorTracker {
    db: Database,
    redactor: SecretRedactor,
    events: EventBus,
}

impl ErrorTracker {
    pub fn new(db: Database, redactor: SecretRedactor, events: EventBus) -> Self {
        Self {
            db,
            redactor,
            events,
        }
    }

    /// Persist a classified, secret-redacted runtime error record and publish `error.recorded` (`K3`).
    pub async fn record(&self, input: RecordErrorInput) -> Option<ErrorRecord> {
        let id = format!("err_{}", new_id());
        let now = now_utc_iso();
        let cat_str = input.category.as_str().to_string();
        let sub_str = if input.subcategory.trim().is_empty() {
            "unknown".to_string()
        } else {
            input.subcategory.trim().to_ascii_lowercase()
        };
        let rec_str = input.recovery_action.as_str().to_string();
        let sev_str = input.severity.as_str().to_string();
        let msg_redacted = self.redactor.redact_str(input.message.trim());
        let mut ctx_val = self.redactor.redact_json(&input.context_json);
        let scope_key = input
            .tool_name
            .as_deref()
            .or(input.model_id.as_deref())
            .or(input.provider_id.as_deref())
            .unwrap_or("runtime");
        let fp = compute_fingerprint(&cat_str, &sub_str, &input.error_code, scope_key);

        if input.severity == ErrorSeverity::Warning {
            warn!(
                target: "craftoria::observability::errors",
                task_id = ?input.task_id,
                correlation_id = ?input.correlation_id,
                category = %cat_str,
                subcategory = %sub_str,
                error_code = %input.error_code,
                recovery_action = %rec_str,
                "{msg_redacted}"
            );
        } else {
            error!(
                target: "craftoria::observability::errors",
                task_id = ?input.task_id,
                correlation_id = ?input.correlation_id,
                category = %cat_str,
                subcategory = %sub_str,
                error_code = %input.error_code,
                recovery_action = %rec_str,
                "{msg_redacted}"
            );
        }

        let ctx_str = serde_json::to_string(&ctx_val).unwrap_or_else(|_| "{}".to_string());
        let insert_res = self
            .insert_row(
                &id,
                &fp,
                &cat_str,
                &sub_str,
                &input.error_code,
                &sev_str,
                &msg_redacted,
                &rec_str,
                input.task_id.as_deref(),
                input.agent_id.as_deref(),
                input.session_id.as_deref(),
                input.provider_id.as_deref(),
                input.model_id.as_deref(),
                input.tool_name.as_deref(),
                input.correlation_id.as_deref(),
                input.causation_id.as_deref(),
                &ctx_str,
                &now,
            )
            .await;

        let persisted_task_id = match insert_res {
            Ok(()) => input.task_id.clone(),
            Err(_) if input.task_id.is_some() => {
                // Retry once without FK task_id if task was never committed or concurrently removed,
                // keeping the original task_id inside context_redacted_json so no error is dropped.
                if let Value::Object(ref mut m) = ctx_val
                    && let Some(ref tid) = input.task_id
                {
                    m.insert("orphaned_task_id".to_string(), Value::String(tid.clone()));
                }
                let fallback_ctx =
                    serde_json::to_string(&ctx_val).unwrap_or_else(|_| "{}".to_string());
                if self
                    .insert_row(
                        &id,
                        &fp,
                        &cat_str,
                        &sub_str,
                        &input.error_code,
                        &sev_str,
                        &msg_redacted,
                        &rec_str,
                        None,
                        input.agent_id.as_deref(),
                        input.session_id.as_deref(),
                        input.provider_id.as_deref(),
                        input.model_id.as_deref(),
                        input.tool_name.as_deref(),
                        input.correlation_id.as_deref(),
                        input.causation_id.as_deref(),
                        &fallback_ctx,
                        &now,
                    )
                    .await
                    .is_err()
                {
                    return None;
                }
                None
            }
            Err(_) => return None,
        };

        let record = ErrorRecord {
            id: id.clone(),
            fingerprint: fp.clone(),
            category: cat_str.clone(),
            subcategory: sub_str.clone(),
            error_code: input.error_code.clone(),
            severity: sev_str.clone(),
            message_redacted: msg_redacted.clone(),
            recovery_action: rec_str.clone(),
            task_id: persisted_task_id.clone(),
            agent_id: input.agent_id,
            session_id: input.session_id,
            provider_id: input.provider_id,
            model_id: input.model_id,
            tool_name: input.tool_name,
            correlation_id: input.correlation_id.clone(),
            causation_id: input.causation_id.clone(),
            context_redacted_json: ctx_val,
            created_at: now,
        };

        self.events.publish(EventEnvelope::new(
            "error.recorded",
            "observability",
            SourceDomain::Infra,
            persisted_task_id.unwrap_or_else(|| id.clone()),
            input.correlation_id.unwrap_or_else(|| id.clone()),
            input.causation_id,
            serde_json::json!({
                "error_id": record.id,
                "fingerprint": record.fingerprint,
                "category": record.category,
                "subcategory": record.subcategory,
                "error_code": record.error_code,
                "severity": record.severity,
                "recovery_action": record.recovery_action,
                "message": record.message_redacted,
                "task_id": record.task_id,
                "session_id": record.session_id,
            }),
        ));

        Some(record)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_row(
        &self,
        id: &str,
        fingerprint: &str,
        category: &str,
        subcategory: &str,
        error_code: &str,
        severity: &str,
        message_redacted: &str,
        recovery_action: &str,
        task_id: Option<&str>,
        agent_id: Option<&str>,
        session_id: Option<&str>,
        provider_id: Option<&str>,
        model_id: Option<&str>,
        tool_name: Option<&str>,
        correlation_id: Option<&str>,
        causation_id: Option<&str>,
        context_redacted_json: &str,
        created_at: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO error_records (
                id, fingerprint, category, subcategory, error_code, severity,
                message_redacted, recovery_action, task_id, agent_id, session_id,
                provider_id, model_id, tool_name, correlation_id, causation_id,
                context_redacted_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(id)
        .bind(fingerprint)
        .bind(category)
        .bind(subcategory)
        .bind(error_code)
        .bind(severity)
        .bind(message_redacted)
        .bind(recovery_action)
        .bind(task_id)
        .bind(agent_id)
        .bind(session_id)
        .bind(provider_id)
        .bind(model_id)
        .bind(tool_name)
        .bind(correlation_id)
        .bind(causation_id)
        .bind(context_redacted_json)
        .bind(created_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list(&self, filter: ErrorFilter) -> Result<ErrorPage> {
        let cat = match filter.category.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(c) => Some(ErrorCategory::parse_filter(c)?.as_str().to_string()),
            None => None,
        };
        let rec = match filter
            .recovery_action
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(r) => Some(RecoveryAction::parse_filter(r)?.as_str().to_string()),
            None => None,
        };
        let decoded_cursor = match filter.cursor.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(raw) => Some(decode_cursor(raw)?),
            None => None,
        };
        let limit = filter.limit.clamp(1, 200);
        let fetch_limit = (limit + 1) as i64;

        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT id, fingerprint, category, subcategory, error_code, severity, \
             message_redacted, recovery_action, task_id, agent_id, session_id, \
             provider_id, model_id, tool_name, correlation_id, causation_id, \
             context_redacted_json, created_at \
             FROM error_records WHERE 1=1",
        );
        if let Some(ref c) = cat {
            qb.push(" AND category = ");
            qb.push_bind(c);
        }
        if let Some(ref code) = filter
            .error_code
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            qb.push(" AND error_code = ");
            qb.push_bind(*code);
        }
        if let Some(ref tid) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND task_id = ");
            qb.push_bind(*tid);
        }
        if let Some(ref aid) = filter.agent_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND agent_id = ");
            qb.push_bind(*aid);
        }
        if let Some(ref cid) = filter
            .correlation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            qb.push(" AND correlation_id = ");
            qb.push_bind(*cid);
        }
        if let Some(ref r) = rec {
            qb.push(" AND recovery_action = ");
            qb.push_bind(r);
        }
        if let Some((cursor_ts, cursor_id)) = decoded_cursor {
            qb.push(" AND (created_at < ");
            qb.push_bind(cursor_ts.clone());
            qb.push(" OR (created_at = ");
            qb.push_bind(cursor_ts);
            qb.push(" AND id < ");
            qb.push_bind(cursor_id);
            qb.push("))");
        }
        qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        qb.push_bind(fetch_limit);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        let has_more = rows.len() > limit;
        let mut items = Vec::with_capacity(limit.min(rows.len()));
        for row in rows.into_iter().take(limit) {
            let raw_ctx: String = row.get("context_redacted_json");
            let ctx_json = self
                .redactor
                .redact_json(&serde_json::from_str(&raw_ctx).unwrap_or(Value::Object(Map::new())));
            items.push(ErrorRecord {
                id: row.get("id"),
                fingerprint: row.get("fingerprint"),
                category: row.get("category"),
                subcategory: row.get("subcategory"),
                error_code: row.get("error_code"),
                severity: row.get("severity"),
                message_redacted: self
                    .redactor
                    .redact_str(&row.get::<String, _>("message_redacted")),
                recovery_action: row.get("recovery_action"),
                task_id: row.get("task_id"),
                agent_id: row.get("agent_id"),
                session_id: row.get("session_id"),
                provider_id: row.get("provider_id"),
                model_id: row.get("model_id"),
                tool_name: row.get("tool_name"),
                correlation_id: row.get("correlation_id"),
                causation_id: row.get("causation_id"),
                context_redacted_json: ctx_json,
                created_at: row.get("created_at"),
            });
        }
        let next_cursor = if has_more {
            items
                .last()
                .map(|last| encode_cursor(&last.created_at, &last.id))
        } else {
            None
        };
        Ok(ErrorPage { items, next_cursor })
    }

    pub async fn list_grouped(&self, filter: ErrorFilter) -> Result<Vec<ErrorGroupSummary>> {
        let cat = match filter.category.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(c) => Some(ErrorCategory::parse_filter(c)?.as_str().to_string()),
            None => None,
        };
        let limit = filter.limit.clamp(1, 100) as i64;
        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT e.fingerprint, e.category, e.subcategory, e.error_code, e.severity, \
             e.recovery_action, COUNT(*) AS occurrences, \
             MAX(e.created_at) AS last_seen_at, \
             (SELECT message_redacted FROM error_records e2 WHERE e2.fingerprint = e.fingerprint ORDER BY e2.created_at DESC, e2.id DESC LIMIT 1) AS latest_msg, \
             (SELECT task_id FROM error_records e2 WHERE e2.fingerprint = e.fingerprint ORDER BY e2.created_at DESC, e2.id DESC LIMIT 1) AS sample_task_id, \
             (SELECT correlation_id FROM error_records e2 WHERE e2.fingerprint = e.fingerprint ORDER BY e2.created_at DESC, e2.id DESC LIMIT 1) AS sample_corr_id \
             FROM error_records e WHERE 1=1",
        );
        if let Some(ref c) = cat {
            qb.push(" AND e.category = ");
            qb.push_bind(c);
        }
        if let Some(ref tid) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND e.task_id = ");
            qb.push_bind(*tid);
        }
        if let Some(ref cid) = filter
            .correlation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            qb.push(" AND e.correlation_id = ");
            qb.push_bind(*cid);
        }
        qb.push(" GROUP BY e.fingerprint ORDER BY last_seen_at DESC LIMIT ");
        qb.push_bind(limit);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        Ok(rows
            .into_iter()
            .map(|r| ErrorGroupSummary {
                fingerprint: r.get("fingerprint"),
                category: r.get("category"),
                subcategory: r.get("subcategory"),
                error_code: r.get("error_code"),
                severity: r.get("severity"),
                recovery_action: r.get("recovery_action"),
                occurrences: r.get("occurrences"),
                latest_message_redacted: self
                    .redactor
                    .redact_str(&r.get::<Option<String>, _>("latest_msg").unwrap_or_default()),
                last_seen_at: r.get("last_seen_at"),
                sample_task_id: r.get("sample_task_id"),
                sample_correlation_id: r.get("sample_corr_id"),
            })
            .collect())
    }
}

fn compute_fingerprint(cat: &str, sub: &str, code: &str, target: &str) -> String {
    let mut h = Sha256::new();
    h.update(cat.as_bytes());
    h.update(b":");
    h.update(sub.as_bytes());
    h.update(b":");
    h.update(code.as_bytes());
    h.update(b":");
    h.update(target.as_bytes());
    let digest = hex::encode(h.finalize());
    digest.chars().take(16).collect()
}

fn encode_cursor(ts: &str, id: &str) -> String {
    hex::encode(format!("{ts}\n{id}"))
}

fn decode_cursor(token: &str) -> Result<(String, String)> {
    let bytes = hex::decode(token.trim())
        .map_err(|_| CraftoriaError::bad_request("INVALID_CURSOR", "cursor must be valid hex"))?;
    let raw = String::from_utf8(bytes)
        .map_err(|_| CraftoriaError::bad_request("INVALID_CURSOR", "cursor is not valid UTF-8"))?;
    let (ts, id) = raw.split_once('\n').ok_or_else(|| {
        CraftoriaError::bad_request("INVALID_CURSOR", "malformed pagination cursor")
    })?;
    Ok((ts.to_string(), id.to_string()))
}
