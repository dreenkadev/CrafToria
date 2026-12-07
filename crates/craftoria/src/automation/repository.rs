use serde_json::Value;
use sqlx::{Row, SqliteConnection};

use crate::automation::models::{
    EventHookRecord, HookActionType, HookExecutionRecord, JobStatus, JobTargetType, JobType,
    MisfirePolicy, ScheduledJobRecord, WebhookRecord, WebhookTargetType,
};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::EventEnvelope;
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Copy)]
pub struct InsertNotificationInput<'a> {
    pub category: &'a str,
    pub severity: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub target_ref: Option<&'a str>,
    pub correlation_id: &'a str,
    pub causation_id: Option<&'a str>,
    pub hook_depth: u32,
}

#[derive(Clone)]
pub struct AutomationRepository {
    db: Database,
}

impl AutomationRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    // ========================================================================
    // Idempotency store (restart-safe for Group J & Group P POST endpoints)
    // ========================================================================

    pub async fn check_idempotency(
        &self,
        scope: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<(u16, Value)>> {
        let row = sqlx::query(
            "SELECT request_hash, status_code, response_json FROM automation_idempotency_records WHERE scope = ? AND idempotency_key = ?",
        )
        .bind(scope)
        .bind(key)
        .fetch_optional(self.db.read_pool())
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let existing_hash: String = row.get("request_hash");
        if existing_hash != request_hash {
            return Err(CraftoriaError::conflict(
                "IDEMPOTENCY_KEY_REUSED",
                "Idempotency-Key was already used with a different request payload",
            ));
        }
        let status_code = row.get::<i64, _>("status_code") as u16;
        let resp_str: String = row.get("response_json");
        let resp_val = serde_json::from_str(&resp_str).unwrap_or(Value::Null);
        Ok(Some((status_code, resp_val)))
    }

    pub async fn check_idempotency_in_tx(
        &self,
        conn: &mut SqliteConnection,
        scope: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<(u16, Value)>> {
        let row = sqlx::query(
            "SELECT request_hash, status_code, response_json FROM automation_idempotency_records WHERE scope = ? AND idempotency_key = ?",
        )
        .bind(scope)
        .bind(key)
        .fetch_optional(conn)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let existing_hash: String = row.get("request_hash");
        if existing_hash != request_hash {
            return Err(CraftoriaError::conflict(
                "IDEMPOTENCY_KEY_REUSED",
                "Idempotency-Key was already used with a different request payload",
            ));
        }
        let status_code = row.get::<i64, _>("status_code") as u16;
        let resp_str: String = row.get("response_json");
        let resp_val = serde_json::from_str(&resp_str).unwrap_or(Value::Null);
        Ok(Some((status_code, resp_val)))
    }

    pub async fn store_idempotency_in_tx(
        &self,
        conn: &mut SqliteConnection,
        scope: &str,
        key: &str,
        request_hash: &str,
        status_code: u16,
        response: &Value,
    ) -> Result<()> {
        let resp_str = serde_json::to_string(response).map_err(|e| {
            CraftoriaError::Internal(format!("serialize idempotency response: {e}"))
        })?;
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO automation_idempotency_records (
                scope, idempotency_key, request_hash, status_code, response_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(scope)
        .bind(key)
        .bind(request_hash)
        .bind(status_code as i64)
        .bind(resp_str)
        .bind(now_utc_iso())
        .execute(conn)
        .await?;
        Ok(())
    }

    // ========================================================================
    // Scheduled Jobs (`F1`, `F2`, `F7`)
    // ========================================================================

    pub async fn insert_job_in_tx(
        &self,
        conn: &mut SqliteConnection,
        job: &ScheduledJobRecord,
    ) -> Result<()> {
        let payload_str = serde_json::to_string(&job.payload_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize job payload: {e}")))?;

        let res = sqlx::query(
            r#"
            INSERT INTO scheduled_jobs (
                id, name, job_type, cron_expr, timezone, target_type, target_id,
                payload_json, misfire_policy, status, next_run_at, last_run_at,
                retry_count, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&job.id)
        .bind(&job.name)
        .bind(job.job_type.as_str())
        .bind(&job.cron_expr)
        .bind(&job.timezone)
        .bind(job.target_type.as_str())
        .bind(&job.target_id)
        .bind(payload_str)
        .bind(job.misfire_policy.as_str())
        .bind(job.status.as_str())
        .bind(&job.next_run_at)
        .bind(&job.last_run_at)
        .bind(job.retry_count as i64)
        .bind(&job.created_at)
        .bind(&job.updated_at)
        .execute(conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "JOB_NAME_CONFLICT",
                format!("scheduled job '{}' already exists", job.name),
            ));
        }
        res?;
        Ok(())
    }

    pub async fn get_job(&self, job_id: &str) -> Result<Option<ScheduledJobRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, job_type, cron_expr, timezone, target_type, target_id,
                   payload_json, misfire_policy, status, next_run_at, last_run_at,
                   retry_count, created_at, updated_at
            FROM scheduled_jobs WHERE id = ?
            "#,
        )
        .bind(job_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.and_then(row_to_job))
    }

    pub async fn get_job_in_tx(
        &self,
        conn: &mut SqliteConnection,
        job_id: &str,
    ) -> Result<Option<ScheduledJobRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, job_type, cron_expr, timezone, target_type, target_id,
                   payload_json, misfire_policy, status, next_run_at, last_run_at,
                   retry_count, created_at, updated_at
            FROM scheduled_jobs WHERE id = ?
            "#,
        )
        .bind(job_id)
        .fetch_optional(conn)
        .await?;

        Ok(row.and_then(row_to_job))
    }

    pub async fn list_jobs(
        &self,
        status: Option<JobStatus>,
        job_type: Option<JobType>,
        limit: usize,
    ) -> Result<Vec<ScheduledJobRecord>> {
        let status_str = status.map(|s| s.as_str().to_string());
        let type_str = job_type.map(|t| t.as_str().to_string());
        let capped = limit.clamp(1, 100) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, name, job_type, cron_expr, timezone, target_type, target_id,
                   payload_json, misfire_policy, status, next_run_at, last_run_at,
                   retry_count, created_at, updated_at
            FROM scheduled_jobs
            WHERE (? IS NULL OR status = ?)
              AND (? IS NULL OR job_type = ?)
            ORDER BY created_at DESC
            LIMIT ?
            "#,
        )
        .bind(&status_str)
        .bind(&status_str)
        .bind(&type_str)
        .bind(&type_str)
        .bind(capped)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().filter_map(row_to_job).collect())
    }

    pub async fn list_due_job_ids(&self, now_iso: &str, limit: usize) -> Result<Vec<String>> {
        let rows = sqlx::query(
            r#"
            SELECT id
            FROM scheduled_jobs
            WHERE status = 'active'
              AND next_run_at IS NOT NULL
              AND next_run_at <= ?
            ORDER BY next_run_at ASC
            LIMIT ?
            "#,
        )
        .bind(now_iso)
        .bind(limit.clamp(1, 100) as i64)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(|r| r.get("id")).collect())
    }

    /// Returns ALL active scheduled jobs (no 100-row cap) so F7 startup reconciliation covers every job (`F-21`).
    pub async fn list_active_jobs(&self) -> Result<Vec<ScheduledJobRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, job_type, cron_expr, timezone, target_type, target_id,
                   payload_json, misfire_policy, status, next_run_at, last_run_at,
                   retry_count, created_at, updated_at
            FROM scheduled_jobs
            WHERE status = 'active'
            ORDER BY created_at ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().filter_map(row_to_job).collect())
    }

    pub async fn update_job_in_tx(
        &self,
        conn: &mut SqliteConnection,
        job: &ScheduledJobRecord,
    ) -> Result<()> {
        let payload_str = serde_json::to_string(&job.payload_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize job payload: {e}")))?;

        let res = sqlx::query(
            r#"
            UPDATE scheduled_jobs
            SET name = ?, cron_expr = ?, timezone = ?, payload_json = ?,
                misfire_policy = ?, status = ?, next_run_at = ?, last_run_at = ?,
                retry_count = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&job.name)
        .bind(&job.cron_expr)
        .bind(&job.timezone)
        .bind(payload_str)
        .bind(job.misfire_policy.as_str())
        .bind(job.status.as_str())
        .bind(&job.next_run_at)
        .bind(&job.last_run_at)
        .bind(job.retry_count as i64)
        .bind(&job.updated_at)
        .bind(&job.id)
        .execute(conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "JOB_NAME_CONFLICT",
                format!("scheduled job '{}' already exists", job.name),
            ));
        }
        res?;
        Ok(())
    }

    pub async fn delete_job(&self, job_id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM scheduled_jobs WHERE id = ?")
            .bind(job_id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "JOB_NOT_FOUND",
                format!("scheduled job '{job_id}' not found"),
            ));
        }
        tx.commit().await?;
        Ok(())
    }

    // ========================================================================
    // Event Hooks (`F4`)
    // ========================================================================

    pub async fn insert_hook_in_tx(
        &self,
        conn: &mut SqliteConnection,
        hook: &EventHookRecord,
    ) -> Result<()> {
        let filter_str = serde_json::to_string(&hook.filter_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize hook filter: {e}")))?;
        let res = sqlx::query(
            r#"
            INSERT INTO event_hooks (
                id, name, event_type, filter_json, action_type, target_id,
                max_depth, enabled, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&hook.id)
        .bind(&hook.name)
        .bind(&hook.event_type)
        .bind(filter_str)
        .bind(hook.action_type.as_str())
        .bind(&hook.target_id)
        .bind(hook.max_depth as i64)
        .bind(if hook.enabled { 1i64 } else { 0i64 })
        .bind(&hook.created_at)
        .execute(conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "HOOK_NAME_CONFLICT",
                format!("event hook '{}' already exists", hook.name),
            ));
        }
        res?;
        Ok(())
    }

    pub async fn get_hook(&self, hook_id: &str) -> Result<Option<EventHookRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, event_type, filter_json, action_type, target_id,
                   max_depth, enabled, created_at
            FROM event_hooks WHERE id = ?
            "#,
        )
        .bind(hook_id)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.and_then(row_to_hook))
    }

    pub async fn list_hooks(&self, event_type: Option<&str>) -> Result<Vec<EventHookRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, event_type, filter_json, action_type, target_id,
                   max_depth, enabled, created_at
            FROM event_hooks
            WHERE (? IS NULL OR event_type = ?)
            ORDER BY created_at DESC
            LIMIT 200
            "#,
        )
        .bind(event_type)
        .bind(event_type)
        .fetch_all(self.db.read_pool())
        .await?;
        Ok(rows.into_iter().filter_map(row_to_hook).collect())
    }

    pub async fn list_enabled_hooks_for_event(
        &self,
        event_type: &str,
    ) -> Result<Vec<EventHookRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, event_type, filter_json, action_type, target_id,
                   max_depth, enabled, created_at
            FROM event_hooks
            WHERE enabled = 1 AND (event_type = ? OR event_type = '*')
            ORDER BY created_at ASC
            "#,
        )
        .bind(event_type)
        .fetch_all(self.db.read_pool())
        .await?;
        Ok(rows.into_iter().filter_map(row_to_hook).collect())
    }

    pub async fn update_hook(&self, hook: &EventHookRecord) -> Result<()> {
        let filter_str = serde_json::to_string(&hook.filter_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize hook filter: {e}")))?;
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE event_hooks SET event_type = ?, filter_json = ?, max_depth = ?, enabled = ? WHERE id = ?",
        )
        .bind(&hook.event_type)
        .bind(filter_str)
        .bind(hook.max_depth as i64)
        .bind(if hook.enabled { 1i64 } else { 0i64 })
        .bind(&hook.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_hook(&self, hook_id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM event_hooks WHERE id = ?")
            .bind(hook_id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "HOOK_NOT_FOUND",
                format!("event hook '{hook_id}' not found"),
            ));
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn try_claim_hook_execution_in_tx(
        &self,
        conn: &mut SqliteConnection,
        exec: &HookExecutionRecord,
    ) -> Result<bool> {
        let res = sqlx::query(
            r#"
            INSERT OR IGNORE INTO hook_executions (
                id, hook_id, trigger_event_id, causation_id, depth, status,
                target_task_id, target_workflow_run_id, error_text, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&exec.id)
        .bind(&exec.hook_id)
        .bind(&exec.trigger_event_id)
        .bind(&exec.causation_id)
        .bind(exec.depth as i64)
        .bind(&exec.status)
        .bind(&exec.target_task_id)
        .bind(&exec.target_workflow_run_id)
        .bind(&exec.error_text)
        .bind(&exec.created_at)
        .execute(conn)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn update_hook_execution_result(
        &self,
        exec_id: &str,
        status: &str,
        target_task_id: Option<&str>,
        target_workflow_run_id: Option<&str>,
        error_text: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE hook_executions
            SET status = ?, target_task_id = ?, target_workflow_run_id = ?, error_text = ?
            WHERE id = ?
            "#,
        )
        .bind(status)
        .bind(target_task_id)
        .bind(target_workflow_run_id)
        .bind(error_text)
        .bind(exec_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_hook_executions(
        &self,
        hook_id: Option<&str>,
    ) -> Result<Vec<HookExecutionRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, hook_id, trigger_event_id, causation_id, depth, status,
                   target_task_id, target_workflow_run_id, error_text, created_at
            FROM hook_executions
            WHERE (? IS NULL OR hook_id = ?)
            ORDER BY created_at DESC
            LIMIT 200
            "#,
        )
        .bind(hook_id)
        .bind(hook_id)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| HookExecutionRecord {
                id: r.get("id"),
                hook_id: r.get("hook_id"),
                trigger_event_id: r.get("trigger_event_id"),
                causation_id: r.get("causation_id"),
                depth: r.get::<i64, _>("depth") as u32,
                status: r.get("status"),
                target_task_id: r.get("target_task_id"),
                target_workflow_run_id: r.get("target_workflow_run_id"),
                error_text: r.get("error_text"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    // ========================================================================
    // Webhooks (`F5`)
    // ========================================================================

    pub async fn insert_webhook_in_tx(
        &self,
        conn: &mut SqliteConnection,
        webhook: &WebhookRecord,
    ) -> Result<()> {
        let res = sqlx::query(
            r#"
            INSERT INTO webhooks (
                id, name, route_token, secret_ref_id, target_type, target_id, enabled, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&webhook.id)
        .bind(&webhook.name)
        .bind(&webhook.route_token)
        .bind(&webhook.secret_ref_id)
        .bind(webhook.target_type.as_str())
        .bind(&webhook.target_id)
        .bind(if webhook.enabled { 1i64 } else { 0i64 })
        .bind(&webhook.created_at)
        .execute(conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "WEBHOOK_NAME_CONFLICT",
                format!("webhook '{}' already exists", webhook.name),
            ));
        }
        res?;
        Ok(())
    }

    pub async fn list_webhooks(&self) -> Result<Vec<WebhookRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT w.id, w.name, w.route_token, w.secret_ref_id, sr.masked_preview,
                   w.target_type, w.target_id, w.enabled, w.created_at
            FROM webhooks w
            LEFT JOIN secret_references sr ON sr.id = w.secret_ref_id
            ORDER BY w.created_at DESC
            LIMIT 200
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().filter_map(row_to_webhook).collect())
    }

    pub async fn get_webhook(&self, webhook_id: &str) -> Result<Option<WebhookRecord>> {
        let row = sqlx::query(
            r#"
            SELECT w.id, w.name, w.route_token, w.secret_ref_id, sr.masked_preview,
                   w.target_type, w.target_id, w.enabled, w.created_at
            FROM webhooks w
            LEFT JOIN secret_references sr ON sr.id = w.secret_ref_id
            WHERE w.id = ?
            "#,
        )
        .bind(webhook_id)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.and_then(row_to_webhook))
    }

    pub async fn get_webhook_by_route_token(
        &self,
        route_token: &str,
    ) -> Result<Option<WebhookRecord>> {
        let row = sqlx::query(
            r#"
            SELECT w.id, w.name, w.route_token, w.secret_ref_id, sr.masked_preview,
                   w.target_type, w.target_id, w.enabled, w.created_at
            FROM webhooks w
            LEFT JOIN secret_references sr ON sr.id = w.secret_ref_id
            WHERE w.route_token = ?
            "#,
        )
        .bind(route_token)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.and_then(row_to_webhook))
    }

    pub async fn update_webhook_enabled(&self, webhook_id: &str, enabled: bool) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE webhooks SET enabled = ? WHERE id = ?")
            .bind(if enabled { 1i64 } else { 0i64 })
            .bind(webhook_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_webhook(&self, webhook_id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM webhooks WHERE id = ?")
            .bind(webhook_id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "WEBHOOK_NOT_FOUND",
                format!("webhook '{webhook_id}' not found"),
            ));
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_webhook_delivery(
        &self,
        webhook_id: &str,
        delivery_id: &str,
    ) -> Result<Option<Value>> {
        let key = format!("{webhook_id}:{delivery_id}");
        let row =
            sqlx::query("SELECT response_json FROM webhook_deliveries WHERE delivery_key = ?")
                .bind(key)
                .fetch_optional(self.db.read_pool())
                .await?;
        Ok(row.and_then(|r| {
            let s: String = r.get("response_json");
            serde_json::from_str(&s).ok()
        }))
    }

    pub async fn get_webhook_delivery_in_tx(
        &self,
        conn: &mut SqliteConnection,
        webhook_id: &str,
        delivery_id: &str,
    ) -> Result<Option<Value>> {
        let key = format!("{webhook_id}:{delivery_id}");
        let row =
            sqlx::query("SELECT response_json FROM webhook_deliveries WHERE delivery_key = ?")
                .bind(key)
                .fetch_optional(conn)
                .await?;
        Ok(row.and_then(|r| {
            let s: String = r.get("response_json");
            serde_json::from_str(&s).ok()
        }))
    }

    pub async fn store_webhook_delivery_in_tx(
        &self,
        conn: &mut SqliteConnection,
        webhook_id: &str,
        delivery_id: &str,
        task_id: Option<&str>,
        workflow_run_id: Option<&str>,
        response: &Value,
    ) -> Result<()> {
        let key = format!("{webhook_id}:{delivery_id}");
        let resp_str = serde_json::to_string(response)
            .map_err(|e| CraftoriaError::Internal(format!("serialize delivery response: {e}")))?;
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO webhook_deliveries (
                delivery_key, webhook_id, delivery_id, task_id, workflow_run_id, response_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(key)
        .bind(webhook_id)
        .bind(delivery_id)
        .bind(task_id)
        .bind(workflow_run_id)
        .bind(resp_str)
        .bind(now_utc_iso())
        .execute(conn)
        .await?;
        Ok(())
    }

    // ========================================================================
    // Shared Target Validation, Workflow Run Enqueue & Notifications
    // ========================================================================

    pub async fn verify_agent_exists(&self, agent_id: &str) -> Result<()> {
        let row = sqlx::query("SELECT id FROM agents WHERE id = ?")
            .bind(agent_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if row.is_none() {
            return Err(CraftoriaError::validation_field(
                "AGENT_NOT_FOUND",
                "target_id",
                format!("agent '{agent_id}' does not exist"),
                format!("target agent '{agent_id}' does not exist"),
            ));
        }
        Ok(())
    }

    pub async fn verify_workflow_enabled(&self, workflow_id: &str) -> Result<Value> {
        let row = sqlx::query("SELECT definition_json, enabled FROM workflows WHERE id = ?")
            .bind(workflow_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        let Some(row) = row else {
            return Err(CraftoriaError::validation_field(
                "WORKFLOW_NOT_FOUND",
                "target_id",
                format!("workflow '{workflow_id}' does not exist"),
                format!("target workflow '{workflow_id}' does not exist"),
            ));
        };
        let enabled: i64 = row.get("enabled");
        if enabled != 1 {
            return Err(CraftoriaError::validation_field(
                "WORKFLOW_DISABLED",
                "target_id",
                format!("workflow '{workflow_id}' is disabled"),
                format!("target workflow '{workflow_id}' is disabled"),
            ));
        }
        let def_str: String = row.get("definition_json");
        serde_json::from_str(&def_str)
            .map_err(|e| CraftoriaError::Internal(format!("invalid workflow definition_json: {e}")))
    }

    pub async fn create_workflow_run_in_tx(
        &self,
        conn: &mut SqliteConnection,
        workflow_id: &str,
        trigger_source: &str,
        step_states: &Value,
        correlation_id: &str,
        causation_id: Option<&str>,
    ) -> Result<(String, EventEnvelope)> {
        let run_id = format!("wfr_{}", new_id());
        let now = now_utc_iso();
        let states_str = serde_json::to_string(step_states)
            .map_err(|e| CraftoriaError::Internal(format!("serialize workflow state: {e}")))?;

        sqlx::query(
            r#"
            INSERT INTO workflow_runs (
                id, workflow_id, trigger_source, status, step_states_json, correlation_id, started_at
            ) VALUES (?, ?, ?, 'running', ?, ?, ?)
            "#,
        )
        .bind(&run_id)
        .bind(workflow_id)
        .bind(trigger_source)
        .bind(states_str)
        .bind(correlation_id)
        .bind(&now)
        .execute(&mut *conn)
        .await?;

        let evt = EventEnvelope::new(
            "workflow.started",
            "workflow-eng",
            SourceDomain::Agent,
            run_id.clone(),
            correlation_id.to_string(),
            causation_id.map(str::to_string),
            serde_json::json!({
                "workflow_run_id": run_id,
                "workflow_id": workflow_id,
                "trigger_source": trigger_source,
                "status": "running",
            }),
        );
        insert_outbox_event(conn, &evt).await?;

        Ok((run_id, evt))
    }

    pub async fn insert_notification_in_tx(
        &self,
        conn: &mut SqliteConnection,
        input: InsertNotificationInput<'_>,
    ) -> Result<EventEnvelope> {
        let valid_cat = match input.category {
            "task" | "approval" | "input" | "system" | "budget" => input.category,
            _ => "system",
        };
        let valid_sev = match input.severity {
            "info" | "warning" | "error" => input.severity,
            _ => "info",
        };
        let notif_id = format!("ntf_{}", new_id());
        let now = now_utc_iso();

        sqlx::query(
            r#"
            INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&notif_id)
        .bind(valid_cat)
        .bind(valid_sev)
        .bind(input.title)
        .bind(input.body)
        .bind(input.target_ref)
        .bind(&now)
        .execute(&mut *conn)
        .await?;

        let evt = EventEnvelope::new(
            "notification.created",
            "notify-svc",
            SourceDomain::Infra,
            notif_id.clone(),
            input.correlation_id.to_string(),
            input.causation_id.map(str::to_string),
            serde_json::json!({
                "notification_id": notif_id,
                "category": valid_cat,
                "severity": valid_sev,
                "title": input.title,
                "body": input.body,
                "target_ref": input.target_ref,
                "hook_depth": input.hook_depth,
            }),
        );
        insert_outbox_event(conn, &evt).await?;
        Ok(evt)
    }
}

fn row_to_job(r: sqlx::sqlite::SqliteRow) -> Option<ScheduledJobRecord> {
    let job_type = JobType::from_db(&r.get::<String, _>("job_type"))?;
    let target_type = JobTargetType::from_db(&r.get::<String, _>("target_type"))?;
    let misfire_policy = MisfirePolicy::from_db(&r.get::<String, _>("misfire_policy"))?;
    let status = JobStatus::from_db(&r.get::<String, _>("status"))?;
    let payload_str: String = r.get("payload_json");
    let payload_json = serde_json::from_str(&payload_str).unwrap_or_else(|_| serde_json::json!({}));

    Some(ScheduledJobRecord {
        id: r.get("id"),
        name: r.get("name"),
        job_type,
        cron_expr: r.get("cron_expr"),
        timezone: r.get("timezone"),
        target_type,
        target_id: r.get("target_id"),
        payload_json,
        misfire_policy,
        status,
        next_run_at: r.get("next_run_at"),
        last_run_at: r.get("last_run_at"),
        retry_count: r.get::<i64, _>("retry_count") as u32,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

fn row_to_hook(r: sqlx::sqlite::SqliteRow) -> Option<EventHookRecord> {
    let action_type = HookActionType::from_db(&r.get::<String, _>("action_type"))?;
    let filter_str: String = r.get("filter_json");
    let filter_json = serde_json::from_str(&filter_str).unwrap_or_else(|_| serde_json::json!({}));

    Some(EventHookRecord {
        id: r.get("id"),
        name: r.get("name"),
        event_type: r.get("event_type"),
        filter_json,
        action_type,
        target_id: r.get("target_id"),
        max_depth: r.get::<i64, _>("max_depth") as u32,
        enabled: r.get::<i64, _>("enabled") == 1,
        created_at: r.get("created_at"),
    })
}

fn row_to_webhook(r: sqlx::sqlite::SqliteRow) -> Option<WebhookRecord> {
    let target_type = WebhookTargetType::from_db(&r.get::<String, _>("target_type"))?;
    let route_token: String = r.get("route_token");
    Some(WebhookRecord {
        id: r.get("id"),
        name: r.get("name"),
        ingress_path: format!("/webhooks/{route_token}"),
        route_token,
        secret_ref_id: r.get("secret_ref_id"),
        masked_secret_preview: r.get("masked_preview"),
        target_type,
        target_id: r.get("target_id"),
        enabled: r.get::<i64, _>("enabled") == 1,
        created_at: r.get("created_at"),
    })
}
