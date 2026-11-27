use serde::{Deserialize, Serialize};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::core::error::{CraftoriaError, Result};
use crate::storage::sqlite::Database;

const VALID_EXECUTION_STATUSES: &[&str] = &[
    "pending",
    "approved",
    "denied",
    "running",
    "succeeded",
    "failed",
    "timed_out",
];

#[derive(Debug, Clone, Default)]
pub struct ToolExecutionFilter {
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub tool_id: Option<String>,
    pub status: Option<String>,
    pub cursor: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionLogEntry {
    pub id: String,
    pub task_id: String,
    pub agent_id: String,
    pub tool_id: String,
    pub tool_name: String,
    pub args_redacted_json: serde_json::Value,
    pub output_redacted: Option<String>,
    pub error_text: Option<String>,
    pub status: String,
    pub duration_ms: Option<i64>,
    pub correlation_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionPage {
    pub items: Vec<ToolExecutionLogEntry>,
    pub next_cursor: Option<String>,
}

/// Cursor-paginated read service over immutable `D11` `tool_executions` records.
#[derive(Clone)]
pub struct ExecutionLogService {
    db: Database,
}

impl ExecutionLogService {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn list(&self, filter: ToolExecutionFilter) -> Result<ToolExecutionPage> {
        if let Some(st) = filter.status.as_deref()
            && !VALID_EXECUTION_STATUSES.contains(&st)
        {
            return Err(CraftoriaError::bad_request(
                "INVALID_STATUS_FILTER",
                format!(
                    "status '{st}' must be one of: {}",
                    VALID_EXECUTION_STATUSES.join(", ")
                ),
            ));
        }

        let decoded_cursor = match filter.cursor.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(raw) => Some(decode_cursor(raw)?),
            None => None,
        };

        let limit = filter.limit.clamp(1, 200);
        let fetch_limit = (limit + 1) as i64;

        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT te.id, te.task_id, te.agent_id, te.tool_id, t.name AS tool_name, \
             te.args_redacted_json, te.output_redacted, te.error_text, te.status, \
             te.duration_ms, te.correlation_id, te.created_at \
             FROM tool_executions te \
             INNER JOIN tools t ON t.id = te.tool_id \
             WHERE 1=1",
        );

        if let Some(task_id) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND te.task_id = ");
            qb.push_bind(task_id);
        }
        if let Some(agent_id) = filter.agent_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND te.agent_id = ");
            qb.push_bind(agent_id);
        }
        if let Some(tool_id) = filter.tool_id.as_deref().filter(|s| !s.trim().is_empty()) {
            qb.push(" AND te.tool_id = ");
            qb.push_bind(tool_id);
        }
        if let Some(status) = filter.status.as_deref() {
            qb.push(" AND te.status = ");
            qb.push_bind(status);
        }
        if let Some((cursor_ts, cursor_id)) = decoded_cursor {
            qb.push(" AND (te.created_at < ");
            qb.push_bind(cursor_ts.clone());
            qb.push(" OR (te.created_at = ");
            qb.push_bind(cursor_ts);
            qb.push(" AND te.id < ");
            qb.push_bind(cursor_id);
            qb.push("))");
        }

        qb.push(" ORDER BY te.created_at DESC, te.id DESC LIMIT ");
        qb.push_bind(fetch_limit);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;

        let mut items = Vec::with_capacity(limit.min(rows.len()));
        let has_more = rows.len() > limit;
        for row in rows.into_iter().take(limit) {
            let raw_args: String = row.get("args_redacted_json");
            let args_redacted_json = serde_json::from_str(&raw_args)
                .unwrap_or_else(|_| serde_json::json!({ "_raw": raw_args }));
            items.push(ToolExecutionLogEntry {
                id: row.get("id"),
                task_id: row.get("task_id"),
                agent_id: row.get("agent_id"),
                tool_id: row.get("tool_id"),
                tool_name: row.get("tool_name"),
                args_redacted_json,
                output_redacted: row.get("output_redacted"),
                error_text: row.get("error_text"),
                status: row.get("status"),
                duration_ms: row.get("duration_ms"),
                correlation_id: row.get("correlation_id"),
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

        Ok(ToolExecutionPage { items, next_cursor })
    }
}

fn encode_cursor(created_at: &str, id: &str) -> String {
    hex::encode(format!("{created_at}\n{id}"))
}

fn decode_cursor(token: &str) -> Result<(String, String)> {
    let bytes = hex::decode(token.trim()).map_err(|_| {
        CraftoriaError::bad_request("INVALID_CURSOR", "malformed execution log cursor")
    })?;
    let s = String::from_utf8(bytes).map_err(|_| {
        CraftoriaError::bad_request("INVALID_CURSOR", "malformed execution log cursor")
    })?;
    let Some((ts, id)) = s.split_once('\n') else {
        return Err(CraftoriaError::bad_request(
            "INVALID_CURSOR",
            "malformed execution log cursor",
        ));
    };
    if ts.is_empty() || id.is_empty() {
        return Err(CraftoriaError::bad_request(
            "INVALID_CURSOR",
            "malformed execution log cursor",
        ));
    }
    Ok((ts.to_string(), id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_roundtrips_cleanly() {
        let tok = encode_cursor("2026-11-27T12:00:00.000Z", "tx_abc123");
        let (ts, id) = decode_cursor(&tok).unwrap();
        assert_eq!(ts, "2026-11-27T12:00:00.000Z");
        assert_eq!(id, "tx_abc123");
        assert!(decode_cursor("not-valid-hex").is_err());
    }
}
