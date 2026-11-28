use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::MessageRole;
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub session_id: String,
    pub task_id: Option<String>,
    pub seq_no: i64,
    pub role: MessageRole,
    pub content_redacted: String,
    pub attachments_json: Option<serde_json::Value>,
    pub metadata_json: Option<serde_json::Value>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct AppendMessageRow<'a> {
    pub message_id: Option<String>,
    pub session_id: &'a str,
    pub task_id: Option<&'a str>,
    pub role: MessageRole,
    pub content_redacted: &'a str,
    pub attachments_json: Option<&'a serde_json::Value>,
    pub metadata_json: Option<&'a serde_json::Value>,
}

#[derive(Clone)]
pub struct MessageRepository {
    db: Database,
}

impl MessageRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn append(&self, input: AppendMessageRow<'_>) -> Result<MessageRecord> {
        let AppendMessageRow {
            message_id,
            session_id,
            task_id,
            role,
            content_redacted,
            attachments_json,
            metadata_json,
        } = input;
        let id = message_id.unwrap_or_else(|| format!("msg_{}", new_id()));
        let now = now_utc_iso();
        let att_str = attachments_json
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::validation("INVALID_ATTACHMENTS", e.to_string()))?;
        let meta_str = metadata_json
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::validation("INVALID_METADATA", e.to_string()))?;

        let mut tx = self.db.begin_write().await?;

        let exists: Option<(String,)> =
            sqlx::query_as("SELECT id FROM sessions WHERE id = ?")
                .bind(session_id)
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_none() {
            return Err(CraftoriaError::not_found(
                "SESSION_NOT_FOUND",
                format!("session '{session_id}' not found"),
            ));
        }

        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM messages WHERE session_id = ?",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO messages (
                id, session_id, task_id, seq_no, role, content_redacted,
                attachments_json, metadata_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(session_id)
        .bind(task_id)
        .bind(next_seq.0)
        .bind(role.as_str())
        .bind(content_redacted)
        .bind(&att_str)
        .bind(&meta_str)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE sessions SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(session_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;

        Ok(MessageRecord {
            id,
            session_id: session_id.to_string(),
            task_id: task_id.map(str::to_string),
            seq_no: next_seq.0,
            role,
            content_redacted: content_redacted.to_string(),
            attachments_json: attachments_json.cloned(),
            metadata_json: metadata_json.cloned(),
            created_at: now,
        })
    }

    pub async fn list_paginated(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<MessageRecord>, Option<i64>)> {
        let session_exists: Option<(String,)> =
            sqlx::query_as("SELECT id FROM sessions WHERE id = ?")
                .bind(session_id)
                .fetch_optional(self.db.read_pool())
                .await?;
        if session_exists.is_none() {
            return Err(CraftoriaError::not_found(
                "SESSION_NOT_FOUND",
                format!("session '{session_id}' not found"),
            ));
        }

        let capped_limit = limit.clamp(1, 200) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, session_id, task_id, seq_no, role, content_redacted,
                   attachments_json, metadata_json, created_at
            FROM messages
            WHERE session_id = ?
              AND (? IS NULL OR seq_no > ?)
            ORDER BY seq_no ASC
            LIMIT ?
            "#,
        )
        .bind(session_id)
        .bind(after_seq)
        .bind(after_seq)
        .bind(capped_limit + 1)
        .fetch_all(self.db.read_pool())
        .await?;

        let mut items: Vec<MessageRecord> = rows.into_iter().map(row_to_message).collect();
        let next_cursor = if items.len() as i64 > capped_limit {
            items.pop();
            items.last().map(|m| m.seq_no)
        } else {
            None
        };

        Ok((items, next_cursor))
    }

    pub async fn list_uncompacted(
        &self,
        session_id: &str,
        compacted_until_msg_id: Option<&str>,
    ) -> Result<Vec<MessageRecord>> {
        let min_seq: Option<i64> = if let Some(msg_id) = compacted_until_msg_id {
            sqlx::query_scalar("SELECT seq_no FROM messages WHERE id = ? AND session_id = ?")
                .bind(msg_id)
                .bind(session_id)
                .fetch_optional(self.db.read_pool())
                .await?
        } else {
            None
        };

        let rows = sqlx::query(
            r#"
            SELECT id, session_id, task_id, seq_no, role, content_redacted,
                   attachments_json, metadata_json, created_at
            FROM messages
            WHERE session_id = ?
              AND (? IS NULL OR seq_no > ?)
            ORDER BY seq_no ASC
            "#,
        )
        .bind(session_id)
        .bind(min_seq)
        .bind(min_seq)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_message).collect())
    }
}

fn row_to_message(r: sqlx::sqlite::SqliteRow) -> MessageRecord {
    let role_str: String = r.get("role");
    let att_str: Option<String> = r.get("attachments_json");
    let meta_str: Option<String> = r.get("metadata_json");

    MessageRecord {
        id: r.get("id"),
        session_id: r.get("session_id"),
        task_id: r.get("task_id"),
        seq_no: r.get("seq_no"),
        role: MessageRole::from_db(&role_str).unwrap_or(MessageRole::User),
        content_redacted: r.get("content_redacted"),
        attachments_json: att_str.and_then(|s| serde_json::from_str(&s).ok()),
        metadata_json: meta_str.and_then(|s| serde_json::from_str(&s).ok()),
        created_at: r.get("created_at"),
    }
}
