use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::now_utc_iso;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

const DEFAULT_CHUNK_SIZE: usize = 250;
const MAX_ROWS_PER_ENTITY: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Json,
    Csv,
    Markdown,
}

impl ExportFormat {
    pub fn content_type(&self) -> &'static str {
        match self {
            Self::Json => "application/json; charset=utf-8",
            Self::Csv => "text/csv; charset=utf-8",
            Self::Markdown => "text/markdown; charset=utf-8",
        }
    }

    pub fn file_extension(&self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Markdown => "md",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataExportEntity {
    Messages,
    Tasks,
    TaskEvents,
    ToolExecutions,
    Memories,
    UsageRecords,
    AuditLogs,
}

impl DataExportEntity {
    pub fn all() -> Vec<Self> {
        vec![
            Self::Messages,
            Self::Tasks,
            Self::TaskEvents,
            Self::ToolExecutions,
            Self::Memories,
            Self::UsageRecords,
            Self::AuditLogs,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Tasks => "tasks",
            Self::TaskEvents => "task_events",
            Self::ToolExecutions => "tool_executions",
            Self::Memories => "memories",
            Self::UsageRecords => "usage_records",
            Self::AuditLogs => "audit_logs",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "messages" => Some(Self::Messages),
            "tasks" => Some(Self::Tasks),
            "task_events" => Some(Self::TaskEvents),
            "tool_executions" => Some(Self::ToolExecutions),
            "memories" => Some(Self::Memories),
            "usage_records" | "usage" => Some(Self::UsageRecords),
            "audit_logs" | "audit" => Some(Self::AuditLogs),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DataExportRequest {
    #[serde(default = "default_entities")]
    pub entities: Vec<String>,
    #[serde(default = "default_format")]
    pub format: ExportFormat,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub limit_per_entity: Option<usize>,
}

fn default_entities() -> Vec<String> {
    vec!["all".to_string()]
}

fn default_format() -> ExportFormat {
    ExportFormat::Json
}

#[derive(Debug, Clone, Serialize)]
pub struct DataExportOutcome {
    pub format: ExportFormat,
    pub entities: Vec<String>,
    pub row_counts: Map<String, Value>,
    pub total_rows: usize,
    pub body: String,
    pub generated_at: String,
}

/// Scoped, bounded operational data exporter (`M8`) covering `messages`, `tasks`,
/// `task_events`, `tool_executions`, `memories`, `usage_records`, and `audit_logs`.
/// Strictly passes all output through `I4` `SecretRedactor` and records `I7` audit events.
#[derive(Clone)]
pub struct DataExportService {
    db: Database,
    redactor: SecretRedactor,
    audit: AuditLogger,
}

impl DataExportService {
    pub fn new(db: Database, redactor: SecretRedactor, audit: AuditLogger) -> Self {
        Self {
            db,
            redactor,
            audit,
        }
    }

    pub fn resolve_entities(raw: &[String]) -> Result<Vec<DataExportEntity>> {
        if raw.is_empty()
            || raw
                .iter()
                .any(|s| s.trim().eq_ignore_ascii_case("all") || s.trim() == "*")
        {
            return Ok(DataExportEntity::all());
        }
        let mut out = Vec::new();
        for item in raw {
            let parsed = DataExportEntity::parse(item).ok_or_else(|| {
                CraftoriaError::validation(
                    "INVALID_EXPORT_ENTITY",
                    format!(
                        "unsupported export entity '{item}' (valid: messages, tasks, task_events, tool_executions, memories, usage_records, audit_logs, all)"
                    ),
                )
            })?;
            if !out.contains(&parsed) {
                out.push(parsed);
            }
        }
        Ok(out)
    }

    /// Fetch entities in bounded streaming SQL chunks (`DEFAULT_CHUNK_SIZE`) and render
    /// redacted JSON, CSV, or Markdown.
    pub async fn export_data(
        &self,
        req: &DataExportRequest,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<DataExportOutcome> {
        let entities = Self::resolve_entities(&req.entities)?;
        let max_per_entity = req
            .limit_per_entity
            .unwrap_or(MAX_ROWS_PER_ENTITY)
            .clamp(1, MAX_ROWS_PER_ENTITY);

        let mut sections: Vec<(DataExportEntity, Vec<Map<String, Value>>)> =
            Vec::with_capacity(entities.len());
        let mut row_counts = Map::new();
        let mut total_rows = 0usize;

        for entity in &entities {
            let rows = self
                .fetch_entity_chunked(*entity, req, max_per_entity)
                .await?;
            let count = rows.len();
            total_rows += count;
            row_counts.insert(entity.as_str().to_string(), Value::from(count as u64));
            sections.push((*entity, rows));
        }

        let generated_at = now_utc_iso();
        let body = match req.format {
            ExportFormat::Json => render_json(&sections, &row_counts, &generated_at),
            ExportFormat::Csv => render_csv(&sections),
            ExportFormat::Markdown => render_markdown(&sections, &generated_at),
        };
        let redacted_body = self.redactor.redact_str(&body);

        let entity_names: Vec<String> = entities.iter().map(|e| e.as_str().to_string()).collect();
        self.audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "data.exported".to_string(),
                target_resource: entity_names.join(","),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({
                    "format": req.format,
                    "entities": entity_names,
                    "total_rows": total_rows,
                    "from": req.from,
                    "to": req.to,
                    "session_id": req.session_id,
                    "agent_id": req.agent_id,
                    "workspace_id": req.workspace_id,
                    "task_id": req.task_id,
                }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await?;

        Ok(DataExportOutcome {
            format: req.format,
            entities: entity_names,
            row_counts,
            total_rows,
            body: redacted_body,
            generated_at,
        })
    }

    async fn fetch_entity_chunked(
        &self,
        entity: DataExportEntity,
        req: &DataExportRequest,
        max_rows: usize,
    ) -> Result<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        let mut cursor: Option<(String, String)> = None;

        while out.len() < max_rows {
            let chunk_limit = DEFAULT_CHUNK_SIZE.min(max_rows - out.len());
            let batch = self
                .fetch_entity_page(entity, req, chunk_limit, cursor.as_ref())
                .await?;
            let fetched = batch.len();
            if let Some(last) = batch.last() {
                let last_ts = last
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let last_id = last
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                cursor = Some((last_ts, last_id));
            }
            out.extend(batch);
            if fetched < chunk_limit {
                break;
            }
        }
        Ok(out)
    }

    async fn fetch_entity_page(
        &self,
        entity: DataExportEntity,
        req: &DataExportRequest,
        limit: usize,
        cursor: Option<&(String, String)>,
    ) -> Result<Vec<Map<String, Value>>> {
        let mut qb = sqlx::QueryBuilder::new("");
        match entity {
            DataExportEntity::Messages => {
                qb.push("SELECT id, session_id, task_id, role, content_redacted, created_at FROM messages WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref sid) = req.session_id {
                    qb.push(" AND session_id = ");
                    qb.push_bind(sid);
                }
                if let Some(ref tid) = req.task_id {
                    qb.push(" AND task_id = ");
                    qb.push_bind(tid);
                }
            }
            DataExportEntity::Tasks => {
                qb.push("SELECT id, session_id, agent_id, workspace_id, goal_id, workflow_run_id, batch_id, status, prompt_redacted, result_summary, created_at, updated_at, completed_at FROM tasks WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref sid) = req.session_id {
                    qb.push(" AND session_id = ");
                    qb.push_bind(sid);
                }
                if let Some(ref aid) = req.agent_id {
                    qb.push(" AND agent_id = ");
                    qb.push_bind(aid);
                }
                if let Some(ref wid) = req.workspace_id {
                    qb.push(" AND workspace_id = ");
                    qb.push_bind(wid);
                }
                if let Some(ref tid) = req.task_id {
                    qb.push(" AND id = ");
                    qb.push_bind(tid);
                }
            }
            DataExportEntity::TaskEvents => {
                qb.push("SELECT id, task_id, seq_no, event_type, from_status, to_status, payload_json, correlation_id, created_at FROM task_events WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref tid) = req.task_id {
                    qb.push(" AND task_id = ");
                    qb.push_bind(tid);
                }
            }
            DataExportEntity::ToolExecutions => {
                qb.push("SELECT id, task_id, agent_id, tool_id, args_redacted_json, output_redacted, error_text, status, duration_ms, correlation_id, created_at FROM tool_executions WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref tid) = req.task_id {
                    qb.push(" AND task_id = ");
                    qb.push_bind(tid);
                }
                if let Some(ref aid) = req.agent_id {
                    qb.push(" AND agent_id = ");
                    qb.push_bind(aid);
                }
            }
            DataExportEntity::Memories => {
                qb.push("SELECT id, scope_type, scope_id, content_redacted, tags_json, source_session_id, trust_level, superseded_by, expires_at, created_at, updated_at FROM memories WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref sid) = req.session_id {
                    qb.push(" AND scope_type = 'session' AND scope_id = ");
                    qb.push_bind(sid);
                } else if let Some(ref aid) = req.agent_id {
                    qb.push(" AND scope_type = 'agent' AND scope_id = ");
                    qb.push_bind(aid);
                }
            }
            DataExportEntity::UsageRecords => {
                qb.push("SELECT id, task_id, session_id, agent_id, provider_id, model_id, input_tokens, output_tokens, estimated_cost_micro_usd, is_estimated, created_at FROM usage_records WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref sid) = req.session_id {
                    qb.push(" AND session_id = ");
                    qb.push_bind(sid);
                }
                if let Some(ref aid) = req.agent_id {
                    qb.push(" AND agent_id = ");
                    qb.push_bind(aid);
                }
                if let Some(ref tid) = req.task_id {
                    qb.push(" AND task_id = ");
                    qb.push_bind(tid);
                }
            }
            DataExportEntity::AuditLogs => {
                qb.push("SELECT id, actor_type, actor_id, action, target_resource, outcome, metadata_redacted_json, correlation_id, created_at FROM audit_logs WHERE 1=1");
                push_range_filters(
                    &mut qb,
                    "created_at",
                    req.from.as_deref(),
                    req.to.as_deref(),
                );
                if let Some(ref aid) = req.agent_id {
                    qb.push(" AND actor_id = ");
                    qb.push_bind(aid);
                }
            }
        }
        // Keyset pagination `(created_at, id)` avoids O(N^2) OFFSET scans (`F-31`).
        if let Some((last_ts, last_id)) = cursor {
            qb.push(" AND (created_at > ");
            qb.push_bind(last_ts);
            qb.push(" OR (created_at = ");
            qb.push_bind(last_ts);
            qb.push(" AND id > ");
            qb.push_bind(last_id);
            qb.push("))");
        }
        qb.push(" ORDER BY created_at ASC, id ASC LIMIT ");
        qb.push_bind(limit as i64);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        let cols: &[&str] = match entity {
            DataExportEntity::Messages => &[
                "id",
                "session_id",
                "task_id",
                "role",
                "content_redacted",
                "created_at",
            ],
            DataExportEntity::Tasks => &[
                "id",
                "session_id",
                "agent_id",
                "workspace_id",
                "goal_id",
                "workflow_run_id",
                "batch_id",
                "status",
                "prompt_redacted",
                "result_summary",
                "created_at",
                "updated_at",
                "completed_at",
            ],
            DataExportEntity::TaskEvents => &[
                "id",
                "task_id",
                "seq_no",
                "event_type",
                "from_status",
                "to_status",
                "payload_json",
                "correlation_id",
                "created_at",
            ],
            DataExportEntity::ToolExecutions => &[
                "id",
                "task_id",
                "agent_id",
                "tool_id",
                "args_redacted_json",
                "output_redacted",
                "error_text",
                "status",
                "duration_ms",
                "correlation_id",
                "created_at",
            ],
            DataExportEntity::Memories => &[
                "id",
                "scope_type",
                "scope_id",
                "content_redacted",
                "tags_json",
                "source_session_id",
                "trust_level",
                "superseded_by",
                "expires_at",
                "created_at",
                "updated_at",
            ],
            DataExportEntity::UsageRecords => &[
                "id",
                "task_id",
                "session_id",
                "agent_id",
                "provider_id",
                "model_id",
                "input_tokens",
                "output_tokens",
                "estimated_cost_micro_usd",
                "is_estimated",
                "created_at",
            ],
            DataExportEntity::AuditLogs => &[
                "id",
                "actor_type",
                "actor_id",
                "action",
                "target_resource",
                "outcome",
                "metadata_redacted_json",
                "correlation_id",
                "created_at",
            ],
        };

        let mut mapped = Vec::with_capacity(rows.len());
        for row in rows {
            let mut obj = Map::new();
            for &col in cols {
                let val = extract_column_value(&row, col, &self.redactor);
                obj.insert(col.to_string(), val);
            }
            mapped.push(obj);
        }
        Ok(mapped)
    }
}

fn push_range_filters<'a>(
    qb: &mut sqlx::QueryBuilder<'a, sqlx::Sqlite>,
    ts_col: &str,
    from: Option<&'a str>,
    to: Option<&'a str>,
) {
    if let Some(f) = from.filter(|s| !s.trim().is_empty()) {
        qb.push(" AND ");
        qb.push(ts_col);
        qb.push(" >= ");
        qb.push_bind(f);
    }
    if let Some(t) = to.filter(|s| !s.trim().is_empty()) {
        qb.push(" AND ");
        qb.push(ts_col);
        qb.push(" <= ");
        qb.push_bind(t);
    }
}

fn extract_column_value(
    row: &sqlx::sqlite::SqliteRow,
    col: &str,
    redactor: &SecretRedactor,
) -> Value {
    if let Ok(opt_str) = row.try_get::<Option<String>, _>(col) {
        return match opt_str {
            Some(s) => {
                if (col.ends_with("_json") || col == "payload_json")
                    && let Ok(parsed) = serde_json::from_str::<Value>(&s)
                {
                    return redactor.redact_json(&parsed);
                }
                Value::String(redactor.redact_str(&s))
            }
            None => Value::Null,
        };
    }
    if let Ok(opt_int) = row.try_get::<Option<i64>, _>(col) {
        return opt_int.map(Value::from).unwrap_or(Value::Null);
    }
    if let Ok(opt_float) = row.try_get::<Option<f64>, _>(col) {
        return opt_float.map(Value::from).unwrap_or(Value::Null);
    }
    Value::Null
}

fn render_json(
    sections: &[(DataExportEntity, Vec<Map<String, Value>>)],
    row_counts: &Map<String, Value>,
    generated_at: &str,
) -> String {
    let mut data = Map::new();
    for (entity, rows) in sections {
        data.insert(
            entity.as_str().to_string(),
            Value::Array(rows.iter().cloned().map(Value::Object).collect()),
        );
    }
    let root = serde_json::json!({
        "kind": "craftoria.data_export",
        "version": "1.0",
        "generated_at": generated_at,
        "row_counts": Value::Object(row_counts.clone()),
        "data": Value::Object(data),
    });
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
}

fn render_csv(sections: &[(DataExportEntity, Vec<Map<String, Value>>)]) -> String {
    let mut out = String::from("entity,id,timestamp,record_json\n");
    for (entity, rows) in sections {
        for row in rows {
            let id = row.get("id").and_then(Value::as_str).unwrap_or("");
            let ts = row
                .get("created_at")
                .or_else(|| row.get("started_at"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let json = serde_json::to_string(row).unwrap_or_else(|_| "{}".to_string());
            out.push_str(&csv_escape(entity.as_str()));
            out.push(',');
            out.push_str(&csv_escape(id));
            out.push(',');
            out.push_str(&csv_escape(ts));
            out.push(',');
            out.push_str(&csv_escape(&json));
            out.push('\n');
        }
    }
    out
}

fn csv_escape(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_string()
    }
}

fn render_markdown(
    sections: &[(DataExportEntity, Vec<Map<String, Value>>)],
    generated_at: &str,
) -> String {
    let mut out = format!("# Craftoria Data Export\n\nGenerated: {generated_at}\n");
    for (entity, rows) in sections {
        out.push_str(&format!(
            "\n## {} ({} rows)\n\n",
            entity.as_str(),
            rows.len()
        ));
        if rows.is_empty() {
            out.push_str("_No records matching filter._\n");
            continue;
        }
        let headers: Vec<String> = rows[0].keys().cloned().collect();
        out.push('|');
        for h in &headers {
            out.push_str(&format!(" {h} |"));
        }
        out.push('\n');
        out.push('|');
        for _ in &headers {
            out.push_str(" --- |");
        }
        out.push('\n');
        for row in rows {
            out.push('|');
            for h in &headers {
                let val_str = match row.get(h) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(v) => v.to_string(),
                };
                let sanitized = val_str.replace('|', "\\|").replace(['\n', '\r'], " ");
                out.push_str(&format!(" {sanitized} |"));
            }
            out.push('\n');
        }
    }
    out
}
