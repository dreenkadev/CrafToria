use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use crate::core::error::Result;
use crate::core::ids::{new_id, now_utc_iso};
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub action: String,
    pub target_resource: String,
    pub outcome: String,
    pub metadata: serde_json::Value,
    pub correlation_id: Option<String>,
}

/// Append-only `audit_logs` writer (`I7`) with automatic `I4` secret scrubbing.
#[derive(Clone)]
pub struct AuditLogger {
    db: Database,
    redactor: SecretRedactor,
}

impl AuditLogger {
    pub fn new(db: Database, redactor: SecretRedactor) -> Self {
        Self { db, redactor }
    }

    pub async fn record(&self, entry: AuditEntry) -> Result<String> {
        let mut tx = self.db.begin_write().await?;
        let id = self.record_in_tx(&mut tx, entry).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub async fn record_in_tx(
        &self,
        conn: &mut SqliteConnection,
        entry: AuditEntry,
    ) -> Result<String> {
        let id = format!("aud_{}", new_id());
        let now = now_utc_iso();
        let scrubbed_meta = self.redactor.redact_json(&entry.metadata);
        let meta_json = serde_json::to_string(&scrubbed_meta).map_err(|e| {
            crate::core::CraftoriaError::Internal(format!("serialize audit meta: {e}"))
        })?;

        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_type, actor_id, action, target_resource, outcome,
                metadata_redacted_json, correlation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&entry.actor_type)
        .bind(&entry.actor_id)
        .bind(&entry.action)
        .bind(&entry.target_resource)
        .bind(&entry.outcome)
        .bind(meta_json)
        .bind(&entry.correlation_id)
        .bind(&now)
        .execute(conn)
        .await?;

        Ok(id)
    }
}
