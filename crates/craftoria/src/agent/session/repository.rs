use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SessionStatus;
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub title: Option<String>,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub compaction_summary: Option<String>,
    pub compacted_until_msg_id: Option<String>,
    pub status: SessionStatus,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone)]
pub struct SessionRepository {
    db: Database,
}

impl SessionRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn insert(
        &self,
        agent_id: &str,
        workspace_id: Option<&str>,
        title: Option<&str>,
    ) -> Result<SessionRecord> {
        let id = format!("sess_{}", new_id());
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO sessions (
                id, title, agent_id, workspace_id, status, created_at, updated_at
            ) VALUES (?, ?, ?, ?, 'active', ?, ?)
            "#,
        )
        .bind(&id)
        .bind(title)
        .bind(agent_id)
        .bind(workspace_id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("FOREIGN KEY")
        {
            return Err(CraftoriaError::validation(
                "INVALID_SESSION_REFERENCE",
                "referenced agent_id or workspace_id does not exist",
            ));
        }
        res?;
        tx.commit().await?;

        Ok(SessionRecord {
            id,
            title: title.map(str::to_string),
            agent_id: agent_id.to_string(),
            workspace_id: workspace_id.map(str::to_string),
            compaction_summary: None,
            compacted_until_msg_id: None,
            status: SessionStatus::Active,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn get(&self, session_id: &str) -> Result<Option<SessionRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, title, agent_id, workspace_id, compaction_summary,
                   compacted_until_msg_id, status, created_at, updated_at
            FROM sessions WHERE id = ?
            "#,
        )
        .bind(session_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_session))
    }

    pub async fn list(
        &self,
        workspace_id: Option<&str>,
        status: Option<SessionStatus>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<SessionRecord>, Option<String>)> {
        let capped_limit = limit.clamp(1, 100) as i64;
        let status_str = status.map(|s| s.as_str().to_string());

        // Composite keyset cursor `"{created_at}|{id}"` prevents skipping/duplicating sessions
        // sharing the exact same millisecond timestamp (`F-33`); plain timestamps still accepted.
        let (cursor_ts, cursor_id): (Option<&str>, Option<&str>) = match cursor {
            Some(raw) => match raw.split_once('|') {
                Some((ts, id)) => (Some(ts), Some(id)),
                None => (Some(raw), None),
            },
            None => (None, None),
        };

        let rows = sqlx::query(
            r#"
            SELECT id, title, agent_id, workspace_id, compaction_summary,
                   compacted_until_msg_id, status, created_at, updated_at
            FROM sessions
            WHERE (? IS NULL OR workspace_id = ?)
              AND (? IS NULL OR status = ?)
              AND (
                  ? IS NULL
                  OR created_at < ?
                  OR (? IS NOT NULL AND created_at = ? AND id < ?)
              )
              AND NOT EXISTS (
                  SELECT 1 FROM agents a
                  WHERE a.id = sessions.agent_id
                    AND COALESCE(json_extract(a.config_json, '$.is_subagent'), 0) = 1
              )
            ORDER BY created_at DESC, id DESC
            LIMIT ?
            "#,
        )
        .bind(workspace_id)
        .bind(workspace_id)
        .bind(&status_str)
        .bind(&status_str)
        .bind(cursor_ts)
        .bind(cursor_ts)
        .bind(cursor_id)
        .bind(cursor_ts)
        .bind(cursor_id)
        .bind(capped_limit + 1)
        .fetch_all(self.db.read_pool())
        .await?;

        let mut items: Vec<SessionRecord> = rows.into_iter().map(row_to_session).collect();
        let next_cursor = if items.len() as i64 > capped_limit {
            items.pop();
            items.last().map(|s| format!("{}|{}", s.created_at, s.id))
        } else {
            None
        };

        Ok((items, next_cursor))
    }

    pub async fn update(
        &self,
        session_id: &str,
        title: Option<Option<String>>,
        workspace_id: Option<Option<String>>,
        status: Option<SessionStatus>,
    ) -> Result<SessionRecord> {
        let existing = self.get(session_id).await?.ok_or_else(|| {
            CraftoriaError::not_found(
                "SESSION_NOT_FOUND",
                format!("session '{session_id}' not found"),
            )
        })?;

        let new_title = title.unwrap_or(existing.title);
        let new_ws = workspace_id.unwrap_or(existing.workspace_id);
        let new_status = status.unwrap_or(existing.status);
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "UPDATE sessions SET title = ?, workspace_id = ?, status = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&new_title)
        .bind(&new_ws)
        .bind(new_status.as_str())
        .bind(&now)
        .bind(session_id)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("FOREIGN KEY")
        {
            return Err(CraftoriaError::validation(
                "INVALID_WORKSPACE",
                "referenced workspace_id does not exist",
            ));
        }
        res?;
        tx.commit().await?;

        self.get(session_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("SESSION_NOT_FOUND", "session disappeared"))
    }

    /// Persist `A5` compaction summary without altering raw `messages` (`FR-A5-002`).
    pub async fn update_compaction_summary(
        &self,
        session_id: &str,
        summary: &str,
        compacted_until_msg_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE sessions SET compaction_summary = ?, compacted_until_msg_id = ?, updated_at = ? WHERE id = ?",
        )
        .bind(summary)
        .bind(compacted_until_msg_id)
        .bind(&now)
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete(&self, session_id: &str) -> Result<()> {
        let active: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tasks WHERE session_id = ? AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
        )
        .bind(session_id)
        .fetch_one(self.db.read_pool())
        .await?;

        if active.0 > 0 {
            return Err(CraftoriaError::conflict(
                "SESSION_HAS_ACTIVE_TASKS",
                "cannot delete session while tasks are active; cancel tasks first",
            ));
        }

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "SESSION_NOT_FOUND",
                format!("session '{session_id}' not found"),
            ));
        }
        tx.commit().await?;
        Ok(())
    }
}

fn row_to_session(r: sqlx::sqlite::SqliteRow) -> SessionRecord {
    let status_str: String = r.get("status");
    SessionRecord {
        id: r.get("id"),
        title: r.get("title"),
        agent_id: r.get("agent_id"),
        workspace_id: r.get("workspace_id"),
        compaction_summary: r.get("compaction_summary"),
        compacted_until_msg_id: r.get("compacted_until_msg_id"),
        status: SessionStatus::from_db(&status_str).unwrap_or(SessionStatus::Active),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}
