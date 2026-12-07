use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use tokio::sync::{RwLock, oneshot};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso, parse_utc_timestamp};
use crate::core::types::{ApprovalStatus, RiskTier, SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::redaction::SecretRedactor;
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    Denied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub id: String,
    pub task_id: String,
    pub tool_execution_id: Option<String>,
    pub action_type: String,
    pub risk_tier: String,
    pub summary: String,
    pub payload_redacted_json: serde_json::Value,
    pub status: String,
    pub decision_note: Option<String>,
    pub decided_at: Option<String>,
    pub expires_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct PendingApprovalRequest {
    pub approval_id: String,
    pub action_hash: String,
}

#[derive(Debug, Clone)]
pub struct CreateToolApprovalInput<'a> {
    pub task_id: &'a str,
    pub agent_id: &'a str,
    pub tool_execution_id: &'a str,
    pub tool_name: &'a str,
    pub risk_tier: RiskTier,
    pub args: &'a serde_json::Value,
    pub summary: String,
    pub correlation_id: &'a str,
}

/// Manages parameter-bound `I3` human approvals.
///
/// Approvals bind to an explicit SHA-256 `action_hash` computed over
/// `(action_type, tool_name, canonical_params_json)`, are single-use (`409` on replay),
/// and always fail closed on timeout or cancellation (`SECURITY-ARCHITECTURE` Section 14).
#[derive(Clone)]
pub struct ApprovalService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    redactor: SecretRedactor,
    timeout_secs: u64,
    waiters: Arc<RwLock<HashMap<String, oneshot::Sender<ApprovalDecision>>>>,
}

impl ApprovalService {
    pub fn new(
        db: Database,
        events: EventBus,
        audit: AuditLogger,
        redactor: SecretRedactor,
    ) -> Self {
        Self {
            db,
            events,
            audit,
            redactor,
            timeout_secs: 300,
            waiters: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs.max(1);
        self
    }

    /// Deterministic SHA-256 hash binding an approval strictly to exact tool + parameters.
    pub fn compute_action_hash(
        action_type: &str,
        tool_name: &str,
        params: &serde_json::Value,
    ) -> String {
        let canonical = canonicalize_json(params);
        let serialized = serde_json::to_string(&canonical).unwrap_or_default();
        let mut hasher = Sha256::new();
        hasher.update(action_type.as_bytes());
        hasher.update(b":");
        hasher.update(tool_name.as_bytes());
        hasher.update(b":");
        hasher.update(serialized.as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Pause task in `AWAITING_APPROVAL`, persist `approvals` row + notification, and register waiter.
    pub async fn create_tool_approval(
        &self,
        input: CreateToolApprovalInput<'_>,
    ) -> Result<(PendingApprovalRequest, oneshot::Receiver<ApprovalDecision>)> {
        let CreateToolApprovalInput {
            task_id,
            agent_id,
            tool_execution_id,
            tool_name,
            risk_tier,
            args,
            summary,
            correlation_id,
        } = input;
        let approval_id = format!("apr_{}", new_id());
        let action_hash = Self::compute_action_hash("tool_call", tool_name, args);
        let scrubbed_args = self.redactor.redact_json(args);
        let now = now_utc_iso();
        let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(self.timeout_secs as i64))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let risk_str = match risk_tier {
            RiskTier::High | RiskTier::Prohibited => "high",
            _ => "medium",
        };
        let scrubbed_summary = self.redactor.redact_str(&summary);

        let task_ctx_row: Option<(Option<String>, Option<String>, String)> =
            sqlx::query_as("SELECT workspace_id, scheduled_job_id, status FROM tasks WHERE id = ?")
                .bind(task_id)
                .fetch_optional(self.db.read_pool())
                .await?;
        let (workspace_id, scheduled_job_id) =
            task_ctx_row.map(|(w, j, _)| (w, j)).unwrap_or((None, None));
        let unattended = scheduled_job_id.is_some();

        let payload_obj = serde_json::json!({
            "tool_name": tool_name,
            "arguments": scrubbed_args,
            "action_hash": action_hash,
            "workspace_id": workspace_id,
            "unattended": unattended,
        });
        let payload_str = serde_json::to_string(&payload_obj)
            .map_err(|e| CraftoriaError::Internal(format!("serialize approval payload: {e}")))?;

        let notif_id = format!("ntf_{}", new_id());
        let approval_event = EventEnvelope::new(
            "approval.requested",
            "security-svc",
            SourceDomain::Security,
            approval_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "approval_id": approval_id,
                "task_id": task_id,
                "agent_id": agent_id,
                "workspace_id": workspace_id,
                "unattended": unattended,
                "tool_name": tool_name,
                "risk_tier": risk_str,
                "expires_at": expires_at,
                "summary": scrubbed_summary,
            }),
        );

        let (sender, receiver) = oneshot::channel();
        {
            let mut guard = self.waiters.write().await;
            guard.insert(approval_id.clone(), sender);
        }

        let mut sub_evt: Option<EventEnvelope> = None;

        let mut tx = match self.db.begin_write().await {
            Ok(tx) => tx,
            Err(e) => {
                self.waiters.write().await.remove(&approval_id);
                return Err(e);
            }
        };

        let tx_res: Result<()> = async {
            sqlx::query(
                r#"
                INSERT INTO approvals (
                    id, task_id, tool_execution_id, action_type, risk_tier, summary,
                    payload_redacted_json, status, expires_at, created_at
                ) VALUES (?, ?, ?, 'tool_call', ?, ?, ?, 'pending', ?, ?)
                "#,
            )
            .bind(&approval_id)
            .bind(task_id)
            .bind(tool_execution_id)
            .bind(risk_str)
            .bind(&scrubbed_summary)
            .bind(&payload_str)
            .bind(&expires_at)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            // Transition task to AWAITING_APPROVAL and append task_events atomically.
            let prev_status_row: (String,) =
                sqlx::query_as("SELECT status FROM tasks WHERE id = ?")
                    .bind(task_id)
                    .fetch_one(&mut *tx)
                    .await?;

            let next_seq: (i64,) = sqlx::query_as(
                "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
            )
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query("UPDATE tasks SET status = ?, updated_at = ? WHERE id = ?")
                .bind(TaskStatus::AwaitingApproval.as_str())
                .bind(&now)
                .bind(task_id)
                .execute(&mut *tx)
                .await?;

            sub_evt = sync_subagent_approval_status_in_tx(
                &mut tx,
                task_id,
                &["CREATED", "RUNNING"],
                "AWAITING_APPROVAL",
            )
            .await?;

            sqlx::query(
                "UPDATE agents SET status = 'waiting', updated_at = ? WHERE id = ? AND status = 'running'",
            )
            .bind(&now)
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"
                INSERT INTO task_events (
                    id, task_id, seq_no, event_type, from_status, to_status,
                    payload_json, correlation_id, created_at
                ) VALUES (?, ?, ?, 'approval.requested', ?, ?, ?, ?, ?)
                "#,
            )
            .bind(format!("te_{}", new_id()))
            .bind(task_id)
            .bind(next_seq.0)
            .bind(&prev_status_row.0)
            .bind(TaskStatus::AwaitingApproval.as_str())
            .bind(
                serde_json::json!({ "approval_id": approval_id, "tool_name": tool_name })
                    .to_string(),
            )
            .bind(correlation_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"
                INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
                VALUES (?, 'approval', 'warning', ?, ?, ?, ?)
                "#,
            )
            .bind(&notif_id)
            .bind(format!("Approval required: {tool_name}"))
            .bind(&scrubbed_summary)
            .bind(&approval_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "agent".to_string(),
                        actor_id: Some(agent_id.to_string()),
                        action: "approval_requested".to_string(),
                        target_resource: format!("tool:{tool_name}"),
                        outcome: "allow".to_string(),
                        metadata: serde_json::json!({
                            "approval_id": approval_id,
                            "task_id": task_id,
                            "risk_tier": risk_str,
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;

            insert_outbox_event(&mut tx, &approval_event).await?;
            tx.commit().await?;
            Ok(())
        }
        .await;

        if let Err(e) = tx_res {
            self.waiters.write().await.remove(&approval_id);
            return Err(e);
        }

        self.events.publish(approval_event);
        if let Some(ev) = sub_evt {
            self.events.publish(ev);
        }

        Ok((
            PendingApprovalRequest {
                approval_id,
                action_hash,
            },
            receiver,
        ))
    }

    /// Submit single-use decision (`approved` or `denied`) for a pending `I3` approval.
    pub async fn decide(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
        note: Option<&str>,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<ApprovalRecord> {
        let now = now_utc_iso();
        let new_status = match decision {
            ApprovalDecision::Approved => ApprovalStatus::Approved,
            ApprovalDecision::Denied => ApprovalStatus::Denied,
        };
        let audit_outcome = match decision {
            ApprovalDecision::Approved => "approve",
            ApprovalDecision::Denied => "deny",
        };
        let event_name = match decision {
            ApprovalDecision::Approved => "approval.approved",
            ApprovalDecision::Denied => "approval.rejected",
        };

        let mut tx = self.db.begin_write().await?;

        let row = sqlx::query(
            r#"
            SELECT id, task_id, tool_execution_id, action_type, risk_tier, summary,
                   payload_redacted_json, status, decision_note, decided_at, expires_at, created_at
            FROM approvals WHERE id = ?
            "#,
        )
        .bind(approval_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "APPROVAL_NOT_FOUND",
                format!("approval '{approval_id}' not found"),
            )
        })?;

        let current_status: String = row.get("status");
        if current_status != "pending" {
            return Err(CraftoriaError::conflict(
                "APPROVAL_ALREADY_DECIDED",
                format!("approval '{approval_id}' is already '{current_status}'"),
            ));
        }

        let expires_at: Option<String> = row.get("expires_at");
        if let Some(exp) = &expires_at
            && is_expired_timestamp(exp)
        {
            sqlx::query(
                "UPDATE approvals SET status = 'cancelled', decision_note = 'expired (fail-closed)', decided_at = ? WHERE id = ? AND status = 'pending'",
            )
            .bind(&now)
            .bind(approval_id)
            .execute(&mut *tx)
            .await?;
            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: "approval_expired".to_string(),
                        target_resource: format!("approval:{approval_id}"),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({
                            "approval_id": approval_id,
                            "reason": "expired_before_decision",
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;
            tx.commit().await?;
            self.waiters.write().await.remove(approval_id);
            return Err(CraftoriaError::conflict(
                "APPROVAL_EXPIRED",
                format!("approval '{approval_id}' expired and was cancelled (fail-closed)"),
            ));
        }

        let task_id: String = row.get("task_id");
        let tool_exec_id: Option<String> = row.get("tool_execution_id");
        let action_type: String = row.get("action_type");
        let payload_str: String = row.get("payload_redacted_json");
        let payload_json = serde_json::from_str(&payload_str).unwrap_or(serde_json::json!({}));
        let scrubbed_note = note.map(|n| self.redactor.redact_str(n));

        if action_type == "skill_activation"
            && let Some(skill_id) = payload_json.get("skill_id").and_then(|v| v.as_str())
        {
            match decision {
                ApprovalDecision::Approved => {
                    let skill_row =
                        sqlx::query("SELECT validation_status FROM skills WHERE id = ?")
                            .bind(skill_id)
                            .fetch_optional(&mut *tx)
                            .await?
                            .ok_or_else(|| {
                                CraftoriaError::not_found(
                                    "SKILL_NOT_FOUND",
                                    format!("skill '{skill_id}' referenced by approval not found"),
                                )
                            })?;
                    let val_status: String = skill_row.get("validation_status");
                    if val_status != "valid" {
                        return Err(CraftoriaError::validation(
                            "SKILL_NOT_VALIDATED",
                            format!(
                                "cannot approve skill '{skill_id}' while validation_status is '{val_status}'"
                            ),
                        ));
                    }
                    let auto_enable = payload_json
                        .get("auto_enable")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    sqlx::query(
                        "UPDATE skills SET approval_status = 'approved', enabled = CASE WHEN ? THEN 1 ELSE enabled END, updated_at = ? WHERE id = ?",
                    )
                    .bind(if auto_enable { 1i64 } else { 0i64 })
                    .bind(&now)
                    .bind(skill_id)
                    .execute(&mut *tx)
                    .await?;
                }
                ApprovalDecision::Denied => {
                    sqlx::query(
                        "UPDATE skills SET approval_status = 'rejected', enabled = 0, updated_at = ? WHERE id = ?",
                    )
                    .bind(&now)
                    .bind(skill_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        } else if action_type == "plugin_activation"
            && let Some(plugin_id) = payload_json.get("plugin_id").and_then(|v| v.as_str())
        {
            match decision {
                ApprovalDecision::Approved => {
                    let plugin_row = sqlx::query(
                        "SELECT lifecycle_state, manifest_json, sandbox_policy_json FROM plugins WHERE id = ?",
                    )
                    .bind(plugin_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| {
                        CraftoriaError::not_found(
                            "PLUGIN_NOT_FOUND",
                            format!("plugin '{plugin_id}' referenced by approval not found"),
                        )
                    })?;
                    let state_str: String = plugin_row.get("lifecycle_state");
                    if state_str == "removed" || state_str == "failed" {
                        return Err(CraftoriaError::validation(
                            "PLUGIN_NOT_ACTIVATABLE",
                            format!(
                                "cannot approve plugin '{plugin_id}' while lifecycle_state is '{state_str}'"
                            ),
                        ));
                    }
                    let perms_str = payload_json
                        .get("permissions")
                        .and_then(|p| serde_json::to_string(p).ok())
                        .unwrap_or_else(|| "[]".to_string());
                    sqlx::query(
                        "UPDATE plugins SET approval_status = 'approved', approved_permissions_json = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(&perms_str)
                    .bind(&now)
                    .bind(plugin_id)
                    .execute(&mut *tx)
                    .await?;
                }
                ApprovalDecision::Denied => {
                    sqlx::query(
                        "UPDATE plugins SET approval_status = 'rejected', enabled = 0, updated_at = ? WHERE id = ?",
                    )
                    .bind(&now)
                    .bind(plugin_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }

        sqlx::query(
            "UPDATE approvals SET status = ?, decision_note = ?, decided_at = ? WHERE id = ?",
        )
        .bind(new_status.as_str())
        .bind(&scrubbed_note)
        .bind(&now)
        .bind(approval_id)
        .execute(&mut *tx)
        .await?;

        if let Some(exec_id) = &tool_exec_id {
            let exec_status = match decision {
                ApprovalDecision::Approved => "approved",
                ApprovalDecision::Denied => "denied",
            };
            sqlx::query("UPDATE tool_executions SET status = ? WHERE id = ?")
                .bind(exec_status)
                .bind(exec_id)
                .execute(&mut *tx)
                .await?;
        }

        let task_meta: (String, String) =
            sqlx::query_as("SELECT status, agent_id FROM tasks WHERE id = ?")
                .bind(&task_id)
                .fetch_one(&mut *tx)
                .await?;

        let mut sub_evt: Option<EventEnvelope> = None;
        if task_meta.0 == TaskStatus::AwaitingApproval.as_str() {
            let next_seq: (i64,) = sqlx::query_as(
                "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
            )
            .bind(&task_id)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query("UPDATE tasks SET status = ?, updated_at = ? WHERE id = ?")
                .bind(TaskStatus::Running.as_str())
                .bind(&now)
                .bind(&task_id)
                .execute(&mut *tx)
                .await?;

            sqlx::query(
                "UPDATE agents SET status = 'running', updated_at = ? WHERE id = ? AND status = 'waiting'",
            )
            .bind(&now)
            .bind(&task_meta.1)
            .execute(&mut *tx)
            .await?;

            sub_evt = sync_subagent_approval_status_in_tx(
                &mut tx,
                &task_id,
                &["AWAITING_APPROVAL"],
                "RUNNING",
            )
            .await?;

            sqlx::query(
                r#"
                INSERT INTO task_events (
                    id, task_id, seq_no, event_type, from_status, to_status,
                    payload_json, correlation_id, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(format!("te_{}", new_id()))
            .bind(&task_id)
            .bind(next_seq.0)
            .bind(event_name)
            .bind(TaskStatus::AwaitingApproval.as_str())
            .bind(TaskStatus::Running.as_str())
            .bind(
                serde_json::json!({ "approval_id": approval_id, "decision": new_status.as_str() })
                    .to_string(),
            )
            .bind(correlation_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "approval_decided".to_string(),
                    target_resource: format!("approval:{approval_id}"),
                    outcome: audit_outcome.to_string(),
                    metadata: serde_json::json!({
                        "approval_id": approval_id,
                        "task_id": task_id,
                        "decision": new_status.as_str(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        let decided_evt = EventEnvelope::new(
            event_name,
            "security-svc",
            SourceDomain::Security,
            approval_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "approval_id": approval_id,
                "task_id": task_id,
                "status": new_status.as_str(),
            }),
        );
        insert_outbox_event(&mut tx, &decided_evt).await?;
        tx.commit().await?;

        if let Some(sender) = self.waiters.write().await.remove(approval_id) {
            let _ = sender.send(decision);
        }

        self.events.publish(decided_evt);
        if let Some(ev) = sub_evt {
            self.events.publish(ev);
        }

        Ok(ApprovalRecord {
            id: row.get("id"),
            task_id,
            tool_execution_id: tool_exec_id,
            action_type,
            risk_tier: row.get("risk_tier"),
            summary: row.get("summary"),
            payload_redacted_json: payload_json,
            status: new_status.as_str().to_string(),
            decision_note: scrubbed_note,
            decided_at: Some(now),
            expires_at,
            created_at: row.get("created_at"),
        })
    }

    /// Re-verify persisted approval status and exact parameter action hash before tool dispatch.
    pub async fn verify_approved_action(
        &self,
        approval_id: &str,
        expected_action_hash: &str,
    ) -> Result<()> {
        let row = sqlx::query("SELECT status, payload_redacted_json FROM approvals WHERE id = ?")
            .bind(approval_id)
            .fetch_optional(self.db.read_pool())
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "APPROVAL_NOT_FOUND",
                    format!("approval '{approval_id}' not found"),
                )
            })?;

        let status: String = row.get("status");
        if status != "approved" {
            return Err(CraftoriaError::forbidden(
                "APPROVAL_NOT_APPROVED",
                format!("approval '{approval_id}' is '{status}', not 'approved'"),
            ));
        }

        let payload_str: String = row.get("payload_redacted_json");
        let payload: serde_json::Value = serde_json::from_str(&payload_str).unwrap_or_default();
        let stored_hash = payload
            .get("action_hash")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if stored_hash != expected_action_hash {
            return Err(CraftoriaError::forbidden(
                "APPROVAL_HASH_MISMATCH",
                "approval payload hash does not match queued tool invocation",
            ));
        }

        Ok(())
    }

    /// Atomically bind and consume a single-use approved tool execution (`I3` replay & binding defense).
    pub async fn verify_and_consume_tool_approval(
        &self,
        approval_id: &str,
        expected_task_id: &str,
        expected_tool_execution_id: &str,
        expected_action_hash: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let row = sqlx::query(
            "SELECT task_id, tool_execution_id, status, payload_redacted_json FROM approvals WHERE id = ?",
        )
        .bind(approval_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "APPROVAL_NOT_FOUND",
                format!("approval '{approval_id}' not found"),
            )
        })?;

        let status: String = row.get("status");
        if status != "approved" {
            return Err(CraftoriaError::forbidden(
                "APPROVAL_NOT_APPROVED",
                format!("approval '{approval_id}' is '{status}', not 'approved'"),
            ));
        }
        let task_id: String = row.get("task_id");
        let exec_id: Option<String> = row.get("tool_execution_id");
        if task_id != expected_task_id || exec_id.as_deref() != Some(expected_tool_execution_id) {
            return Err(CraftoriaError::forbidden(
                "APPROVAL_BINDING_MISMATCH",
                "approval does not match target task or execution record",
            ));
        }
        let payload_str: String = row.get("payload_redacted_json");
        let payload: serde_json::Value = serde_json::from_str(&payload_str).unwrap_or_default();
        let stored_hash = payload
            .get("action_hash")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if stored_hash != expected_action_hash {
            return Err(CraftoriaError::forbidden(
                "APPROVAL_HASH_MISMATCH",
                "approval payload hash does not match queued tool invocation",
            ));
        }

        // Single-use transition on tool_executions (`approved` -> `running`) prevents replay.
        let consumed = sqlx::query(
            "UPDATE tool_executions SET status = 'running' WHERE id = ? AND status = 'approved'",
        )
        .bind(expected_tool_execution_id)
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(CraftoriaError::conflict(
                "APPROVAL_ALREADY_CONSUMED",
                "approved tool execution was already consumed or is no longer in 'approved' state",
            ));
        }

        tx.commit().await?;
        Ok(())
    }

    /// Mark an expired or timed-out pending approval as `cancelled` (fail closed — NEVER auto-approved).
    pub async fn expire_pending(
        &self,
        approval_id: &str,
        task_id: &str,
        tool_execution_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;

        sqlx::query(
            "UPDATE approvals SET status = 'cancelled', decision_note = 'expired (fail-closed)', decided_at = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(&now)
        .bind(approval_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE tool_executions SET status = 'denied', error_text = 'approval timed out' WHERE id = ? AND status = 'pending'",
        )
        .bind(tool_execution_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE tasks SET status = 'RUNNING', updated_at = ? WHERE id = ? AND status = 'AWAITING_APPROVAL'",
        )
        .bind(&now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE agents SET status = 'running', updated_at = ? WHERE id = (SELECT agent_id FROM tasks WHERE id = ?) AND status = 'waiting'",
        )
        .bind(&now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;

        let sub_evt = sync_subagent_approval_status_in_tx(
            &mut tx,
            task_id,
            &["AWAITING_APPROVAL"],
            "RUNNING",
        )
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "system".to_string(),
                    actor_id: None,
                    action: "approval_expired".to_string(),
                    target_resource: format!("approval:{approval_id}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "approval_id": approval_id, "task_id": task_id }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        let evt = EventEnvelope::new(
            "approval.expired",
            "security-svc",
            SourceDomain::Security,
            approval_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({ "approval_id": approval_id, "task_id": task_id }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        self.waiters.write().await.remove(approval_id);
        self.events.publish(evt);
        if let Some(ev) = sub_evt {
            self.events.publish(ev);
        }
        Ok(())
    }

    pub async fn cancel_pending_for_task_in_tx(
        &self,
        conn: &mut SqliteConnection,
        task_id: &str,
    ) -> Result<Vec<String>> {
        let rows = sqlx::query("SELECT id FROM approvals WHERE task_id = ? AND status = 'pending'")
            .bind(task_id)
            .fetch_all(&mut *conn)
            .await?;

        let ids: Vec<String> = rows.into_iter().map(|r| r.get("id")).collect();
        if !ids.is_empty() {
            let now = now_utc_iso();
            sqlx::query(
                "UPDATE approvals SET status = 'cancelled', decision_note = 'task cancelled', decided_at = ? WHERE task_id = ? AND status = 'pending'",
            )
            .bind(&now)
            .bind(task_id)
            .execute(&mut *conn)
            .await?;
        }
        Ok(ids)
    }

    pub async fn drop_waiters(&self, ids: &[String]) {
        let mut guard = self.waiters.write().await;
        for id in ids {
            guard.remove(id);
        }
    }

    /// Cancel all pending approvals for `task_id` in SQLite and release waiters (`M4`).
    pub async fn cancel_pending_for_task(&self, task_id: &str) -> Result<usize> {
        let mut tx = self.db.begin_write().await?;
        let ids = self.cancel_pending_for_task_in_tx(&mut tx, task_id).await?;
        tx.commit().await?;
        let count = ids.len();
        self.drop_waiters(&ids).await;
        Ok(count)
    }

    pub async fn list(
        &self,
        status: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<Vec<ApprovalRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, tool_execution_id, action_type, risk_tier, summary,
                   payload_redacted_json, status, decision_note, decided_at, expires_at, created_at
            FROM approvals
            WHERE (? IS NULL OR status = ?)
              AND (? IS NULL OR task_id = ?)
            ORDER BY created_at DESC
            LIMIT 100
            "#,
        )
        .bind(status)
        .bind(status)
        .bind(task_id)
        .bind(task_id)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let p_str: String = r.get("payload_redacted_json");
                let payload_json = serde_json::from_str(&p_str).unwrap_or(serde_json::json!({}));
                ApprovalRecord {
                    id: r.get("id"),
                    task_id: r.get("task_id"),
                    tool_execution_id: r.get("tool_execution_id"),
                    action_type: r.get("action_type"),
                    risk_tier: r.get("risk_tier"),
                    summary: r.get("summary"),
                    payload_redacted_json: payload_json,
                    status: r.get("status"),
                    decision_note: r.get("decision_note"),
                    decided_at: r.get("decided_at"),
                    expires_at: r.get("expires_at"),
                    created_at: r.get("created_at"),
                }
            })
            .collect())
    }
}

fn is_expired_timestamp(expires_at: &str) -> bool {
    parse_utc_timestamp(expires_at)
        .map(|exp| exp <= chrono::Utc::now())
        .unwrap_or(true)
}

fn canonicalize_json(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for k in keys {
                sorted.insert(k.clone(), canonicalize_json(&map[k]));
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(canonicalize_json).collect())
        }
        other => other.clone(),
    }
}

async fn sync_subagent_approval_status_in_tx(
    conn: &mut SqliteConnection,
    task_id: &str,
    from_statuses: &[&str],
    to_status: &str,
) -> Result<Option<EventEnvelope>> {
    let sub_info: Option<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT id, parent_task_id, child_agent_id, root_correlation_id, status FROM subagent_runs WHERE child_task_id = ?",
    )
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await?;

    let Some((run_id, parent_task_id, child_agent_id, root_corr_id, prev_status)) = sub_info else {
        return Ok(None);
    };
    if !from_statuses.contains(&prev_status.as_str()) {
        return Ok(None);
    }

    sqlx::query("UPDATE subagent_runs SET status = ? WHERE id = ?")
        .bind(to_status)
        .bind(&run_id)
        .execute(&mut *conn)
        .await?;

    let ev = EventEnvelope::new(
        "subagent.status_changed",
        "orchestrator",
        SourceDomain::Agent,
        run_id.clone(),
        root_corr_id,
        None,
        serde_json::json!({
            "subagent_run_id": run_id,
            "parent_task_id": parent_task_id,
            "child_task_id": task_id,
            "child_agent_id": child_agent_id,
            "from_status": prev_status,
            "status": to_status,
        }),
    );
    insert_outbox_event(conn, &ev).await?;
    Ok(Some(ev))
}
