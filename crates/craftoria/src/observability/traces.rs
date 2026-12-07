use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::agent::SubagentRunRecord;
use crate::agent::domain::{TaskEventRecord, TaskRecord};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;
use crate::observability::errors::{ErrorFilter, ErrorRecord, ErrorTracker};
use crate::observability::logging::{LogQueryFilter, StructuredLogEntry, StructuredLogService};
use crate::observability::usage::{TaskUsageRollup, UsageTracker};
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;
use crate::tools::ToolExecutionLogEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceSpanKind {
    Gateway,
    Task,
    Planner,
    ProviderCall,
    ToolExecution,
    SubagentDelegation,
    Recovery,
    WorldEvent,
    System,
}

impl TraceSpanKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Gateway => "gateway",
            Self::Task => "task",
            Self::Planner => "planner",
            Self::ProviderCall => "provider_call",
            Self::ToolExecution => "tool_execution",
            Self::SubagentDelegation => "subagent_delegation",
            Self::Recovery => "recovery",
            Self::WorldEvent => "world_event",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceSpanStatus {
    Ok,
    Error,
    Retried,
    FellBack,
    Cancelled,
}

impl TraceSpanStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Retried => "retried",
            Self::FellBack => "fell_back",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecordSpanInput {
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub parent_span_id: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub span_name: String,
    pub span_kind: TraceSpanKind,
    pub status: TraceSpanStatus,
    pub started_at: String,
    pub ended_at: String,
    pub duration_ms: u64,
    pub attributes_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSpanRecord {
    pub id: String,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub parent_span_id: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub span_name: String,
    pub span_kind: String,
    pub status: String,
    pub started_at: String,
    pub ended_at: String,
    pub duration_ms: i64,
    pub attributes_redacted_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSystemEventRecord {
    pub event_id: String,
    pub event_type: String,
    pub source_domain: String,
    pub aggregate_id: String,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub payload_redacted_json: Value,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceUsageRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub is_estimated: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceTimelineItem {
    pub timestamp: String,
    pub source: String,
    pub kind: String,
    pub status: String,
    pub task_id: Option<String>,
    pub correlation_id: String,
    pub duration_ms: Option<i64>,
    pub summary: String,
    pub details: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTraceReport {
    pub task: TaskRecord,
    pub root_correlation_id: String,
    pub related_task_ids: Vec<String>,
    pub subagent_runs: Vec<SubagentRunRecord>,
    pub spans: Vec<TraceSpanRecord>,
    pub events: Vec<TaskEventRecord>,
    pub tool_executions: Vec<ToolExecutionLogEntry>,
    pub errors: Vec<ErrorRecord>,
    pub usage_rollup: TaskUsageRollup,
    pub usage_records: Vec<TraceUsageRecord>,
    pub system_events: Vec<TraceSystemEventRecord>,
    pub logs: Vec<StructuredLogEntry>,
    pub timeline: Vec<TraceTimelineItem>,
}

#[derive(Debug, Clone, Default)]
pub struct TraceListFilter {
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
    pub agent_id: Option<String>,
    pub status: Option<String>,
    pub cursor: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSummaryItem {
    pub task_id: String,
    pub agent_id: String,
    pub session_id: Option<String>,
    pub status: String,
    pub correlation_id: String,
    pub prompt_redacted: String,
    pub event_count: i64,
    pub span_count: i64,
    pub tool_count: i64,
    pub subagent_count: i64,
    pub error_count: i64,
    pub total_tokens: i64,
    pub total_cost_micro_usd: i64,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSummaryPage {
    pub items: Vec<TraceSummaryItem>,
    pub next_cursor: Option<String>,
}

/// Distributed tracing span persistence & unified `K1`/`K9` diagnostic trace builder.
#[derive(Clone)]
pub struct TraceService {
    db: Database,
    redactor: SecretRedactor,
    errors: ErrorTracker,
    logs: StructuredLogService,
    usage: UsageTracker,
}

impl TraceService {
    pub fn new(
        db: Database,
        redactor: SecretRedactor,
        errors: ErrorTracker,
        logs: StructuredLogService,
        usage: UsageTracker,
    ) -> Self {
        Self {
            db,
            redactor,
            errors,
            logs,
            usage,
        }
    }

    pub async fn record_span(&self, input: RecordSpanInput) -> Option<String> {
        let id = format!("spn_{}", new_id());
        let scrubbed_attrs = self.redactor.redact_json(&input.attributes_json);
        let attrs_str = serde_json::to_string(&scrubbed_attrs).unwrap_or_else(|_| "{}".into());
        let corr = if input.correlation_id.trim().is_empty() {
            id.clone()
        } else {
            self.redactor.redact_str(&input.correlation_id)
        };
        let duration_ms = input.duration_ms.min(i64::MAX as u64) as i64;

        let res = self
            .insert_span_row(
                &id,
                &corr,
                input.causation_id.as_deref(),
                input.parent_span_id.as_deref(),
                input.task_id.as_deref(),
                input.agent_id.as_deref(),
                &input.span_name,
                input.span_kind.as_str(),
                input.status.as_str(),
                &input.started_at,
                &input.ended_at,
                duration_ms,
                &attrs_str,
            )
            .await;

        if res.is_err() && input.task_id.is_some() {
            if self
                .insert_span_row(
                    &id,
                    &corr,
                    input.causation_id.as_deref(),
                    input.parent_span_id.as_deref(),
                    None,
                    input.agent_id.as_deref(),
                    &input.span_name,
                    input.span_kind.as_str(),
                    input.status.as_str(),
                    &input.started_at,
                    &input.ended_at,
                    duration_ms,
                    &attrs_str,
                )
                .await
                .is_err()
            {
                return None;
            }
            return Some(id);
        }
        res.ok().map(|()| id)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_span_row(
        &self,
        id: &str,
        correlation_id: &str,
        causation_id: Option<&str>,
        parent_span_id: Option<&str>,
        task_id: Option<&str>,
        agent_id: Option<&str>,
        span_name: &str,
        span_kind: &str,
        status: &str,
        started_at: &str,
        ended_at: &str,
        duration_ms: i64,
        attrs_str: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO trace_spans (
                id, correlation_id, causation_id, parent_span_id, task_id, agent_id,
                span_name, span_kind, status, started_at, ended_at, duration_ms,
                attributes_redacted_json
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(id)
        .bind(correlation_id)
        .bind(causation_id)
        .bind(parent_span_id)
        .bind(task_id)
        .bind(agent_id)
        .bind(span_name)
        .bind(span_kind)
        .bind(status)
        .bind(started_at)
        .bind(ended_at)
        .bind(duration_ms)
        .bind(attrs_str)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_traces(&self, filter: TraceListFilter) -> Result<TraceSummaryPage> {
        let decoded_cursor = match filter.cursor.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(c) => Some(decode_cursor(c)?),
            None => None,
        };
        let limit = filter.limit.clamp(1, 100);
        let fetch_limit = (limit + 1) as i64;

        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT t.id, t.agent_id, t.session_id, t.status, t.correlation_id, t.prompt_redacted, \
             t.created_at, t.updated_at, t.completed_at, \
             (SELECT COUNT(*) FROM task_events te WHERE te.task_id = t.id) AS event_count, \
             (SELECT COUNT(*) FROM trace_spans ts WHERE ts.task_id = t.id OR ts.correlation_id = t.correlation_id) AS span_count, \
             (SELECT COUNT(*) FROM tool_executions tx WHERE tx.task_id = t.id) AS tool_count, \
             (SELECT COUNT(*) FROM subagent_runs sr WHERE sr.parent_task_id = t.id) AS subagent_count, \
             (SELECT COUNT(*) FROM error_records er WHERE er.task_id = t.id OR er.correlation_id = t.correlation_id) AS error_count, \
             (SELECT COALESCE(SUM(u.input_tokens + u.output_tokens), 0) FROM usage_records u WHERE u.task_id = t.id) AS total_tokens, \
             (SELECT COALESCE(SUM(u.estimated_cost_micro_usd), 0) FROM usage_records u WHERE u.task_id = t.id) AS total_cost \
             FROM tasks t WHERE 1=1",
        );

        if let Some(tid) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND t.id = ");
            qb.push_bind(tid);
        }
        if let Some(cid) = filter
            .correlation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            qb.push(" AND t.correlation_id = ");
            qb.push_bind(cid);
        }
        if let Some(aid) = filter.agent_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND t.agent_id = ");
            qb.push_bind(aid);
        }
        if let Some(st) = filter.status.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND t.status = ");
            qb.push_bind(st);
        }
        if let Some((cursor_ts, cursor_id)) = decoded_cursor {
            qb.push(" AND (t.created_at < ");
            qb.push_bind(cursor_ts.clone());
            qb.push(" OR (t.created_at = ");
            qb.push_bind(cursor_ts);
            qb.push(" AND t.id < ");
            qb.push_bind(cursor_id);
            qb.push("))");
        }
        qb.push(" ORDER BY t.created_at DESC, t.id DESC LIMIT ");
        qb.push_bind(fetch_limit);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        let has_more = rows.len() > limit;
        let mut items = Vec::with_capacity(limit.min(rows.len()));
        for row in rows.into_iter().take(limit) {
            items.push(TraceSummaryItem {
                task_id: row.get("id"),
                agent_id: row.get("agent_id"),
                session_id: row.get("session_id"),
                status: row.get("status"),
                correlation_id: row.get("correlation_id"),
                prompt_redacted: self
                    .redactor
                    .redact_str(&row.get::<String, _>("prompt_redacted")),
                event_count: row.get("event_count"),
                span_count: row.get("span_count"),
                tool_count: row.get("tool_count"),
                subagent_count: row.get("subagent_count"),
                error_count: row.get("error_count"),
                total_tokens: row.get("total_tokens"),
                total_cost_micro_usd: row.get("total_cost"),
                created_at: row.get("created_at"),
                updated_at: row.get("updated_at"),
                completed_at: row.get("completed_at"),
            });
        }
        let next_cursor = if has_more {
            items
                .last()
                .map(|last| encode_cursor(&last.created_at, &last.task_id))
        } else {
            None
        };
        Ok(TraceSummaryPage { items, next_cursor })
    }

    pub async fn get_task_trace(&self, task_id: &str) -> Result<TaskTraceReport> {
        let task_row = sqlx::query(
            r#"
            SELECT id, session_id, agent_id, workspace_id, goal_id, workflow_run_id,
                   scheduled_job_id, parent_task_id, correlation_id, causation_id, hook_depth,
                   prompt_redacted, plan_json, status, iteration_count, result_summary,
                   error_json, created_at, updated_at, completed_at
            FROM tasks
            WHERE id = ?
            "#,
        )
        .bind(task_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        let root_correlation_id: String = task_row.get("correlation_id");
        let task = row_to_redacted_task(task_row, &self.redactor);

        // Gather full task subtree (root + descendant subagent tasks).
        let related_task_ids: Vec<String> = sqlx::query_scalar(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT id FROM task_tree
            "#,
        )
        .bind(task_id)
        .fetch_all(self.db.read_pool())
        .await?;

        // Subagent runs across tree
        let sub_rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT sr.id, sr.parent_task_id, sr.child_task_id, sr.parent_agent_id, sr.child_agent_id, sr.role_id,
                   sr.permission_profile_id, sr.root_correlation_id, sr.depth, sr.brief, sr.status,
                   sr.result_summary, sr.created_at, sr.completed_at,
                   (SELECT COALESCE(SUM(u.input_tokens), 0) FROM usage_records u WHERE u.task_id = sr.child_task_id) AS input_tokens,
                   (SELECT COALESCE(SUM(u.output_tokens), 0) FROM usage_records u WHERE u.task_id = sr.child_task_id) AS output_tokens,
                   (SELECT COALESCE(SUM(u.estimated_cost_micro_usd), 0) FROM usage_records u WHERE u.task_id = sr.child_task_id) AS estimated_cost_micro_usd,
                   (SELECT COUNT(*) FROM agent_messages am WHERE am.subagent_run_id = sr.id AND am.is_untrusted = 1) AS untrusted_cnt
            FROM subagent_runs sr
            WHERE sr.parent_task_id IN (SELECT id FROM task_tree)
               OR sr.child_task_id IN (SELECT id FROM task_tree)
               OR sr.root_correlation_id = ?
            ORDER BY sr.depth ASC, sr.created_at ASC
            "#,
        )
        .bind(task_id)
        .bind(&root_correlation_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let subagent_runs: Vec<SubagentRunRecord> = sub_rows
            .into_iter()
            .map(|r| SubagentRunRecord {
                id: r.get("id"),
                parent_task_id: r.get("parent_task_id"),
                child_task_id: r.get("child_task_id"),
                parent_agent_id: r.get("parent_agent_id"),
                child_agent_id: r.get("child_agent_id"),
                role_id: r.get("role_id"),
                permission_profile_id: r.get("permission_profile_id"),
                root_correlation_id: r.get("root_correlation_id"),
                depth: r.get::<i64, _>("depth") as u32,
                brief: self.redactor.redact_str(&r.get::<String, _>("brief")),
                status: crate::core::types::SubagentRunStatus::from_db(
                    &r.get::<String, _>("status"),
                )
                .unwrap_or(crate::core::types::SubagentRunStatus::Running),
                result_summary: r
                    .get::<Option<String>, _>("result_summary")
                    .as_ref()
                    .map(|s| self.redactor.redact_str(s)),
                created_at: r.get("created_at"),
                completed_at: r.get("completed_at"),
                input_tokens: r.get("input_tokens"),
                output_tokens: r.get("output_tokens"),
                estimated_cost_micro_usd: r.get("estimated_cost_micro_usd"),
                is_untrusted: r.get::<i64, _>("untrusted_cnt") > 0,
                children: Vec::new(),
            })
            .collect();

        // Task events across tree
        let ev_rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT id, task_id, seq_no, event_type, from_status, to_status,
                   payload_json, correlation_id, causation_id, created_at
            FROM task_events
            WHERE task_id IN (SELECT id FROM task_tree)
               OR correlation_id = ?
            ORDER BY created_at ASC, seq_no ASC
            LIMIT 500
            "#,
        )
        .bind(task_id)
        .bind(&root_correlation_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let events: Vec<TaskEventRecord> = ev_rows
            .into_iter()
            .map(|r| {
                let raw_p: String = r.get("payload_json");
                let payload_json = self.redactor.redact_json(
                    &serde_json::from_str(&raw_p).unwrap_or(Value::Object(Map::new())),
                );
                TaskEventRecord {
                    id: r.get("id"),
                    task_id: r.get("task_id"),
                    seq_no: r.get("seq_no"),
                    event_type: r.get("event_type"),
                    from_status: r.get("from_status"),
                    to_status: r.get("to_status"),
                    payload_json,
                    correlation_id: r.get("correlation_id"),
                    causation_id: r.get("causation_id"),
                    created_at: r.get("created_at"),
                }
            })
            .collect();

        // Trace spans across correlation_id / task_tree
        let span_rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT id, correlation_id, causation_id, parent_span_id, task_id, agent_id,
                   span_name, span_kind, status, started_at, ended_at, duration_ms,
                   attributes_redacted_json
            FROM trace_spans
            WHERE task_id IN (SELECT id FROM task_tree)
               OR correlation_id = ?
            ORDER BY started_at ASC, id ASC
            LIMIT 500
            "#,
        )
        .bind(task_id)
        .bind(&root_correlation_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let spans: Vec<TraceSpanRecord> = span_rows
            .into_iter()
            .map(|r| {
                let raw_a: String = r.get("attributes_redacted_json");
                TraceSpanRecord {
                    id: r.get("id"),
                    correlation_id: r.get("correlation_id"),
                    causation_id: r.get("causation_id"),
                    parent_span_id: r.get("parent_span_id"),
                    task_id: r.get("task_id"),
                    agent_id: r.get("agent_id"),
                    span_name: r.get("span_name"),
                    span_kind: r.get("span_kind"),
                    status: r.get("status"),
                    started_at: r.get("started_at"),
                    ended_at: r.get("ended_at"),
                    duration_ms: r.get("duration_ms"),
                    attributes_redacted_json: self.redactor.redact_json(
                        &serde_json::from_str(&raw_a).unwrap_or(Value::Object(Map::new())),
                    ),
                }
            })
            .collect();

        // Tool executions across tree
        let te_rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT te.id, te.task_id, te.agent_id, te.tool_id, t.name AS tool_name,
                   te.args_redacted_json, te.output_redacted, te.error_text, te.status,
                   te.duration_ms, te.correlation_id, te.created_at
            FROM tool_executions te
            INNER JOIN tools t ON t.id = te.tool_id
            WHERE te.task_id IN (SELECT id FROM task_tree)
               OR te.correlation_id = ?
            ORDER BY te.created_at ASC, te.id ASC
            LIMIT 500
            "#,
        )
        .bind(task_id)
        .bind(&root_correlation_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let tool_executions: Vec<ToolExecutionLogEntry> = te_rows
            .into_iter()
            .map(|r| {
                let raw_args: String = r.get("args_redacted_json");
                let args_val = serde_json::from_str(&raw_args)
                    .unwrap_or_else(|_| Value::String(raw_args.clone()));
                ToolExecutionLogEntry {
                    id: r.get("id"),
                    task_id: r.get("task_id"),
                    agent_id: r.get("agent_id"),
                    tool_id: r.get("tool_id"),
                    tool_name: r.get("tool_name"),
                    args_redacted_json: self.redactor.redact_json(&args_val),
                    output_redacted: r
                        .get::<Option<String>, _>("output_redacted")
                        .as_ref()
                        .map(|s| self.redactor.redact_str(s)),
                    error_text: r
                        .get::<Option<String>, _>("error_text")
                        .as_ref()
                        .map(|s| self.redactor.redact_str(s)),
                    status: r.get("status"),
                    duration_ms: r.get("duration_ms"),
                    correlation_id: r.get("correlation_id"),
                    created_at: r.get("created_at"),
                }
            })
            .collect();

        // Persisted errors matching correlation_id or task_id
        let errors_page = self
            .errors
            .list(ErrorFilter {
                correlation_id: Some(root_correlation_id.clone()),
                limit: 200,
                ..Default::default()
            })
            .await?;
        let mut errors = errors_page.items;
        let task_errors = self
            .errors
            .list(ErrorFilter {
                task_id: Some(task_id.to_string()),
                limit: 200,
                ..Default::default()
            })
            .await?;
        for e in task_errors.items {
            if !errors.iter().any(|existing| existing.id == e.id) {
                errors.push(e);
            }
        }
        errors.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });

        // Usage records & recursive task usage rollup
        let usage_rollup = self.usage.get_task_usage_rollup(task_id).await?;
        let usage_rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT id, task_id, agent_id, provider_id, model_id,
                   input_tokens, output_tokens, estimated_cost_micro_usd, is_estimated, created_at
            FROM usage_records
            WHERE task_id IN (SELECT id FROM task_tree)
            ORDER BY created_at ASC
            LIMIT 200
            "#,
        )
        .bind(task_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let usage_records: Vec<TraceUsageRecord> = usage_rows
            .into_iter()
            .map(|r| TraceUsageRecord {
                id: r.get("id"),
                task_id: r.get("task_id"),
                agent_id: r.get("agent_id"),
                provider_id: r.get("provider_id"),
                model_id: r.get("model_id"),
                input_tokens: r.get("input_tokens"),
                output_tokens: r.get("output_tokens"),
                estimated_cost_micro_usd: r.get("estimated_cost_micro_usd"),
                is_estimated: r.get::<i64, _>("is_estimated") != 0,
                created_at: r.get("created_at"),
            })
            .collect();

        // System/world outbox events linked by correlation_id
        let sys_rows = sqlx::query(
            r#"
            SELECT event_id, event_type, source_domain, aggregate_id,
                   correlation_id, causation_id, payload_json, created_at
            FROM system_events
            WHERE correlation_id = ?
            ORDER BY created_at ASC, event_id ASC
            LIMIT 300
            "#,
        )
        .bind(&root_correlation_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let system_events: Vec<TraceSystemEventRecord> = sys_rows
            .into_iter()
            .map(|r| {
                let raw_p: String = r.get("payload_json");
                TraceSystemEventRecord {
                    event_id: r.get("event_id"),
                    event_type: r.get("event_type"),
                    source_domain: r.get("source_domain"),
                    aggregate_id: r.get("aggregate_id"),
                    correlation_id: r.get("correlation_id"),
                    causation_id: r.get("causation_id"),
                    payload_redacted_json: self.redactor.redact_json(
                        &serde_json::from_str(&raw_p).unwrap_or(Value::Object(Map::new())),
                    ),
                    created_at: r.get("created_at"),
                }
            })
            .collect();

        // Correlated structured logs (redacted)
        let log_page = self
            .logs
            .query(LogQueryFilter {
                correlation_id: Some(root_correlation_id.clone()),
                limit: 200,
                ..Default::default()
            })
            .await?;
        let mut logs = log_page.items;
        logs.sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)));

        // Assemble unified chronological timeline
        let mut timeline = Vec::new();
        for ev in &events {
            timeline.push(TraceTimelineItem {
                timestamp: ev.created_at.clone(),
                source: "task_event".into(),
                kind: ev.event_type.clone(),
                status: ev.to_status.clone().unwrap_or_else(|| "info".into()),
                task_id: Some(ev.task_id.clone()),
                correlation_id: ev.correlation_id.clone(),
                duration_ms: None,
                summary: format!(
                    "{} ({} -> {})",
                    ev.event_type,
                    ev.from_status.as_deref().unwrap_or("-"),
                    ev.to_status.as_deref().unwrap_or("-")
                ),
                details: ev.payload_json.clone(),
            });
        }
        for sp in &spans {
            timeline.push(TraceTimelineItem {
                timestamp: sp.started_at.clone(),
                source: "span".into(),
                kind: sp.span_kind.clone(),
                status: sp.status.clone(),
                task_id: sp.task_id.clone(),
                correlation_id: sp.correlation_id.clone(),
                duration_ms: Some(sp.duration_ms),
                summary: format!("{} ({}ms)", sp.span_name, sp.duration_ms),
                details: sp.attributes_redacted_json.clone(),
            });
        }
        for te in &tool_executions {
            timeline.push(TraceTimelineItem {
                timestamp: te.created_at.clone(),
                source: "tool_execution".into(),
                kind: te.tool_name.clone(),
                status: te.status.clone(),
                task_id: Some(te.task_id.clone()),
                correlation_id: te.correlation_id.clone(),
                duration_ms: te.duration_ms,
                summary: format!("tool '{}' ({})", te.tool_name, te.status),
                details: serde_json::json!({
                    "args": te.args_redacted_json,
                    "output": te.output_redacted,
                    "error": te.error_text,
                }),
            });
        }
        for er in &errors {
            timeline.push(TraceTimelineItem {
                timestamp: er.created_at.clone(),
                source: "error".into(),
                kind: format!("{}/{}", er.category, er.subcategory),
                status: er.recovery_action.clone(),
                task_id: er.task_id.clone(),
                correlation_id: er
                    .correlation_id
                    .clone()
                    .unwrap_or_else(|| root_correlation_id.clone()),
                duration_ms: None,
                summary: format!("[{}] {}", er.error_code, er.message_redacted),
                details: er.context_redacted_json.clone(),
            });
        }
        for se in &system_events {
            timeline.push(TraceTimelineItem {
                timestamp: se.created_at.clone(),
                source: format!("event:{}", se.source_domain),
                kind: se.event_type.clone(),
                status: "emitted".into(),
                task_id: None,
                correlation_id: se.correlation_id.clone(),
                duration_ms: None,
                summary: format!("{} -> {}", se.event_type, se.aggregate_id),
                details: se.payload_redacted_json.clone(),
            });
        }
        timeline.sort_by(|a, b| {
            a.timestamp
                .cmp(&b.timestamp)
                .then_with(|| a.source.cmp(&b.source))
        });

        Ok(TaskTraceReport {
            task,
            root_correlation_id,
            related_task_ids,
            subagent_runs,
            spans,
            events,
            tool_executions,
            errors,
            usage_rollup,
            usage_records,
            system_events,
            logs,
            timeline,
        })
    }
}

fn row_to_redacted_task(r: sqlx::sqlite::SqliteRow, redactor: &SecretRedactor) -> TaskRecord {
    let plan_str: Option<String> = r.get("plan_json");
    let err_str: Option<String> = r.get("error_json");
    let status_str: String = r.get("status");

    TaskRecord {
        id: r.get("id"),
        session_id: r.get("session_id"),
        agent_id: r.get("agent_id"),
        workspace_id: r.get("workspace_id"),
        goal_id: r.get("goal_id"),
        workflow_run_id: r.get("workflow_run_id"),
        scheduled_job_id: r.get("scheduled_job_id"),
        parent_task_id: r.get("parent_task_id"),
        correlation_id: r.get("correlation_id"),
        causation_id: r.get("causation_id"),
        hook_depth: r.get::<i64, _>("hook_depth").max(0) as u32,
        prompt_redacted: redactor.redact_str(&r.get::<String, _>("prompt_redacted")),
        plan_json: plan_str
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(|p| redactor.redact_json(&p))
            .and_then(|v| serde_json::from_value(v).ok()),
        status: crate::core::types::TaskStatus::from_db(&status_str)
            .unwrap_or(crate::core::types::TaskStatus::Failed),
        iteration_count: r.get::<i64, _>("iteration_count").max(0) as u32,
        result_summary: r
            .get::<Option<String>, _>("result_summary")
            .as_ref()
            .map(|s| redactor.redact_str(s)),
        error_json: err_str
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(|v| redactor.redact_json(&v)),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        completed_at: r.get("completed_at"),
    }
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
