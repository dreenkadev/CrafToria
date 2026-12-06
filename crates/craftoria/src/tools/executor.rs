use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::agent::domain::ExecutionPlan;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain, ToolExecutionStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::approvals::{ApprovalDecision, ApprovalService, CreateToolApprovalInput};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::{
    PermissionDecision, PermissionEvaluator, PermissionProfileRecord,
};
use crate::security::prompt_guard::wrap_untrusted_content;
use crate::security::redaction::SecretRedactor;
use crate::storage::{Database, insert_outbox_event};
use crate::tools::browser::BrowserManager;
use crate::tools::process::ProcessManager;
use crate::tools::registry::{ToolContext, ToolRegistry};
use crate::tools::terminal::inspect_invocation_risk;

/// Runtime control side-channel returned by built-in coordination tools (`ask_user`, `update_plan`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToolControlSignal {
    ClarifyRequested {
        question: String,
        choices: Vec<String>,
    },
    PlanUpdated {
        plan: ExecutionPlan,
    },
}

#[derive(Debug, Clone)]
pub struct ToolExecutionOutcome {
    pub call_id: String,
    pub tool_name: String,
    pub succeeded: bool,
    pub cancelled: bool,
    pub output_for_model: String,
    pub control_signal: Option<ToolControlSignal>,
}

/// Executes `A3` Tool Calling pipeline:
/// Lookup (`D1`) -> Schema Validate (`M7`) -> Policy Check (`I1`/`I2`/`D9`) ->
/// Approval Gate (`I3`) -> Execute w/ Timeout -> Cap/Redact/Wrap (`I4`/`I10`) -> Log (`D11`).
#[derive(Clone)]
pub struct ToolExecutor {
    db: Database,
    registry: ToolRegistry,
    permissions: PermissionEvaluator,
    approvals: ApprovalService,
    audit: AuditLogger,
    redactor: SecretRedactor,
    events: EventBus,
    tool_timeout: Duration,
    approval_timeout: Duration,
    output_cap_bytes: usize,
    processes: Option<ProcessManager>,
    browser: Option<BrowserManager>,
}

impl ToolExecutor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        registry: ToolRegistry,
        permissions: PermissionEvaluator,
        approvals: ApprovalService,
        audit: AuditLogger,
        redactor: SecretRedactor,
        events: EventBus,
        tool_timeout: Duration,
        approval_timeout: Duration,
        output_cap_bytes: usize,
    ) -> Self {
        Self {
            db,
            registry,
            permissions,
            approvals,
            audit,
            redactor,
            events,
            tool_timeout,
            approval_timeout,
            output_cap_bytes,
            processes: None,
            browser: None,
        }
    }

    pub fn with_managers(mut self, processes: ProcessManager, browser: BrowserManager) -> Self {
        self.processes = Some(processes);
        self.browser = Some(browser);
        self
    }

    /// Clean up live `D4` processes and `D6` browser sessions owned by a cancelled/finished task (`M4`).
    pub async fn cleanup_for_task(&self, task_id: &str) {
        if let Some(pm) = &self.processes {
            let _ = pm.kill_for_task(task_id).await;
        }
        if let Some(bm) = &self.browser {
            let _ = bm.close_for_task(task_id).await;
        }
    }

    pub async fn execute(
        &self,
        ctx: &ToolContext,
        call_id: &str,
        tool_name: &str,
        arguments: serde_json::Value,
        permission_profile_id: &str,
        cancel: CancellationToken,
    ) -> Result<ToolExecutionOutcome> {
        let profile = self.permissions.load_profile(permission_profile_id).await?;
        self.execute_with_profile(
            ctx,
            call_id,
            tool_name,
            arguments,
            profile.as_ref(),
            cancel,
        )
        .await
    }

    pub async fn execute_with_profile(
        &self,
        ctx: &ToolContext,
        call_id: &str,
        tool_name: &str,
        arguments: serde_json::Value,
        profile: Option<&PermissionProfileRecord>,
        cancel: CancellationToken,
    ) -> Result<ToolExecutionOutcome> {
        let scrubbed_args = self.redactor.redact_json(&arguments);
        let scrubbed_args_str =
            serde_json::to_string(&scrubbed_args).unwrap_or_else(|_| "{}".to_string());

        // 1. Registry lookup (`D1`)
        let Some(tool_def) = self.registry.get_by_name(tool_name).await? else {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "agent".to_string(),
                    actor_id: Some(ctx.agent_id.clone()),
                    action: "tool_call".to_string(),
                    target_resource: format!("tool:{tool_name}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "task_id": ctx.task_id,
                        "reason": "unknown_tool",
                    }),
                    correlation_id: Some(ctx.correlation_id.clone()),
                })
                .await;
            return Ok(ToolExecutionOutcome {
                call_id: call_id.to_string(),
                tool_name: tool_name.to_string(),
                succeeded: false,
                cancelled: false,
                output_for_model: serde_json::json!({
                    "error": "unknown_tool",
                    "tool_name": tool_name,
                    "retryable": false
                })
                .to_string(),
                control_signal: None,
            });
        };

        if !tool_def.enabled {
            self.record_denied_execution(
                ctx,
                &tool_def.id,
                tool_name,
                &scrubbed_args_str,
                "tool is disabled",
            )
            .await?;
            return Ok(ToolExecutionOutcome {
                call_id: call_id.to_string(),
                tool_name: tool_name.to_string(),
                succeeded: false,
                cancelled: false,
                output_for_model: serde_json::json!({
                    "error": "tool_disabled",
                    "tool_name": tool_name,
                    "retryable": false
                })
                .to_string(),
                control_signal: None,
            });
        }

        // 2. JSON Schema validation (`M7`, `FR-A3-001`, `AC-A3-003`)
        if let Err(errors) = self.registry.validate_arguments(&tool_def, &arguments) {
            let err_summary = self.redactor.redact_str(&format!(
                "argument schema validation failed: {}",
                errors.join("; ")
            ));
            let redacted_errors: Vec<String> =
                errors.iter().map(|e| self.redactor.redact_str(e)).collect();
            let exec_id = format!("tx_{}", new_id());
            self.insert_execution_row(
                &exec_id,
                ctx,
                &tool_def.id,
                &scrubbed_args_str,
                None,
                Some(&err_summary),
                ToolExecutionStatus::Failed,
                Some(0),
            )
            .await?;

            return Ok(ToolExecutionOutcome {
                call_id: call_id.to_string(),
                tool_name: tool_name.to_string(),
                succeeded: false,
                cancelled: false,
                output_for_model: serde_json::json!({
                    "error": "invalid_arguments",
                    "validation_errors": redacted_errors,
                    "retryable": false
                })
                .to_string(),
                control_signal: None,
            });
        }

        // 3. Dynamic argument risk escalation (`D3`/`D6`/`I6`) + Deterministic policy (`I1`, `I2`, `D9`)
        let dynamic_risk =
            match inspect_invocation_risk(tool_name, &arguments, ctx.workspace_root.as_deref()) {
                Ok(r) => r,
                Err(err) => {
                    let reason = err.client_message();
                    self.record_denied_execution(
                        ctx,
                        &tool_def.id,
                        tool_name,
                        &scrubbed_args_str,
                        &reason,
                    )
                    .await?;
                    return Ok(ToolExecutionOutcome {
                        call_id: call_id.to_string(),
                        tool_name: tool_name.to_string(),
                        succeeded: false,
                        cancelled: false,
                        output_for_model: serde_json::json!({
                            "error": "permission_denied",
                            "reason": self.redactor.redact_str(&reason),
                            "retryable": false
                        })
                        .to_string(),
                        control_signal: None,
                    });
                }
            };
        let effective_risk_tier = dynamic_risk
            .map(|dyn_t| max_risk_tier(tool_def.risk_tier, dyn_t))
            .unwrap_or(tool_def.risk_tier);

        let decision = self.permissions.evaluate(
            profile,
            tool_name,
            effective_risk_tier,
            tool_def.is_read_only,
        );

        let exec_id = format!("tx_{}", new_id());

        match decision {
            PermissionDecision::Deny { reason } => {
                self.record_denied_execution(
                    ctx,
                    &tool_def.id,
                    tool_name,
                    &scrubbed_args_str,
                    &reason,
                )
                .await?;
                return Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: false,
                    cancelled: false,
                    output_for_model: serde_json::json!({
                        "error": "permission_denied",
                        "reason": reason,
                        "retryable": false
                    })
                    .to_string(),
                    control_signal: None,
                });
            }
            PermissionDecision::RequireApproval { risk_tier, reason } => {
                self.insert_execution_row(
                    &exec_id,
                    ctx,
                    &tool_def.id,
                    &scrubbed_args_str,
                    None,
                    None,
                    ToolExecutionStatus::Pending,
                    None,
                )
                .await?;

                let summary = format!("{reason} (args: {scrubbed_args_str})");
                let (req, rx) = self
                    .approvals
                    .create_tool_approval(CreateToolApprovalInput {
                        task_id: &ctx.task_id,
                        agent_id: &ctx.agent_id,
                        tool_execution_id: &exec_id,
                        tool_name,
                        risk_tier,
                        args: &arguments,
                        summary,
                        correlation_id: &ctx.correlation_id,
                    })
                    .await?;

                self.events.publish(EventEnvelope::new(
                    "tool.approval_required",
                    "tool-svc",
                    SourceDomain::Security,
                    exec_id.clone(),
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "tool_name": tool_name,
                        "approval_id": req.approval_id,
                    }),
                ));

                let decision_res = tokio::select! {
                    _ = cancel.cancelled() => {
                        let _ = self.finish_execution_row(
                            &exec_id,
                            ToolExecutionStatus::Denied,
                            None,
                            Some("cancelled while awaiting approval"),
                            0,
                        )
                        .await;
                        return Ok(ToolExecutionOutcome {
                            call_id: call_id.to_string(),
                            tool_name: tool_name.to_string(),
                            succeeded: false,
                            cancelled: true,
                            output_for_model: serde_json::json!({
                                "error": "cancelled",
                                "retryable": false
                            }).to_string(),
                            control_signal: None,
                        });
                    }
                    _ = tokio::time::sleep(self.approval_timeout) => {
                        // Fail closed on timeout (`I3` #6)
                        self.approvals
                            .expire_pending(&req.approval_id, &ctx.task_id, &exec_id, &ctx.correlation_id)
                            .await?;
                        return Ok(ToolExecutionOutcome {
                            call_id: call_id.to_string(),
                            tool_name: tool_name.to_string(),
                            succeeded: false,
                            cancelled: false,
                            output_for_model: serde_json::json!({
                                "error": "approval_timed_out",
                                "approved": false,
                                "retryable": false
                            }).to_string(),
                            control_signal: None,
                        });
                    }
                    res = rx => res,
                };

                match decision_res {
                    Ok(ApprovalDecision::Approved) => {
                        self.approvals
                            .verify_approved_action(&req.approval_id, &req.action_hash)
                            .await?;
                    }
                    Ok(ApprovalDecision::Denied) | Err(_) => {
                        self.finish_execution_row(
                            &exec_id,
                            ToolExecutionStatus::Denied,
                            None,
                            Some("approval denied"),
                            0,
                        )
                        .await?;
                        return Ok(ToolExecutionOutcome {
                            call_id: call_id.to_string(),
                            tool_name: tool_name.to_string(),
                            succeeded: false,
                            cancelled: false,
                            output_for_model: serde_json::json!({
                                "error": "approval_denied",
                                "approved": false,
                                "retryable": false
                            })
                            .to_string(),
                            control_signal: None,
                        });
                    }
                }
            }
            PermissionDecision::Allow => {
                self.insert_execution_row(
                    &exec_id,
                    ctx,
                    &tool_def.id,
                    &scrubbed_args_str,
                    None,
                    None,
                    ToolExecutionStatus::Running,
                    None,
                )
                .await?;
            }
        }

        // 4. Resolve runtime handler
        let Some(handler) = self.registry.get_handler(tool_name) else {
            let err_msg = format!("tool '{tool_name}' has no registered runtime handler");
            self.finish_execution_row(
                &exec_id,
                ToolExecutionStatus::Failed,
                None,
                Some(&err_msg),
                0,
            )
            .await?;
            return Ok(ToolExecutionOutcome {
                call_id: call_id.to_string(),
                tool_name: tool_name.to_string(),
                succeeded: false,
                cancelled: false,
                output_for_model: serde_json::json!({
                    "error": "handler_unavailable",
                    "message": err_msg,
                    "retryable": false
                })
                .to_string(),
                control_signal: None,
            });
        };

        self.update_execution_status(&exec_id, ToolExecutionStatus::Running)
            .await?;
        self.events.publish(EventEnvelope::new(
            "tool.execution_started",
            "tool-svc",
            SourceDomain::Agent,
            exec_id.clone(),
            ctx.correlation_id.clone(),
            None,
            serde_json::json!({
                "task_id": ctx.task_id,
                "agent_id": ctx.agent_id,
                "tool_name": tool_name,
            }),
        ));

        let started = Instant::now();
        let exec_future = timeout(self.tool_timeout, handler.execute(ctx, arguments));

        let handler_res = tokio::select! {
            _ = cancel.cancelled() => {
                let elapsed = started.elapsed().as_millis() as i64;
                self.finish_execution_row(
                    &exec_id,
                    ToolExecutionStatus::Failed,
                    None,
                    Some("cancelled"),
                    elapsed,
                ).await?;
                return Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: false,
                    cancelled: true,
                    output_for_model: serde_json::json!({ "error": "cancelled" }).to_string(),
                    control_signal: None,
                });
            }
            res = exec_future => res,
        };

        let duration_ms = started.elapsed().as_millis() as i64;

        match handler_res {
            Err(_) => {
                let msg = format!("tool '{tool_name}' timed out after {:?}", self.tool_timeout);
                self.finish_execution_row(
                    &exec_id,
                    ToolExecutionStatus::TimedOut,
                    None,
                    Some(&msg),
                    duration_ms,
                )
                .await?;
                self.events.publish(EventEnvelope::new(
                    "tool.execution_failed",
                    "tool-svc",
                    SourceDomain::Agent,
                    exec_id,
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "tool_name": tool_name,
                        "status": "timed_out",
                    }),
                ));
                Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: false,
                    cancelled: false,
                    output_for_model: serde_json::json!({
                        "error": "tool_timed_out",
                        "message": msg,
                        "retryable": false
                    })
                    .to_string(),
                    control_signal: None,
                })
            }
            Ok(Err(CraftoriaError::ProviderTimeout(msg))) => {
                let redacted_msg = self.redactor.redact_str(&msg);
                self.finish_execution_row(
                    &exec_id,
                    ToolExecutionStatus::TimedOut,
                    None,
                    Some(&redacted_msg),
                    duration_ms,
                )
                .await?;
                self.events.publish(EventEnvelope::new(
                    "tool.execution_failed",
                    "tool-svc",
                    SourceDomain::Agent,
                    exec_id,
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "tool_name": tool_name,
                        "status": "timed_out",
                    }),
                ));
                Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: false,
                    cancelled: false,
                    output_for_model: serde_json::json!({
                        "error": "tool_timed_out",
                        "message": redacted_msg,
                        "retryable": false
                    })
                    .to_string(),
                    control_signal: None,
                })
            }
            Ok(Err(err)) => {
                let is_security_denial = matches!(err, CraftoriaError::Forbidden { .. });
                let redacted_err = self.redactor.redact_str(&err.client_message());
                let final_status = if is_security_denial {
                    ToolExecutionStatus::Denied
                } else {
                    ToolExecutionStatus::Failed
                };
                self.finish_execution_row(
                    &exec_id,
                    final_status,
                    None,
                    Some(&redacted_err),
                    duration_ms,
                )
                .await?;
                if is_security_denial {
                    let _ = self
                        .audit
                        .record(AuditEntry {
                            actor_type: "agent".to_string(),
                            actor_id: Some(ctx.agent_id.clone()),
                            action: "security_policy_violation".to_string(),
                            target_resource: format!("tool:{tool_name}"),
                            outcome: "deny".to_string(),
                            metadata: serde_json::json!({
                                "task_id": ctx.task_id,
                                "reason": redacted_err,
                            }),
                            correlation_id: Some(ctx.correlation_id.clone()),
                        })
                        .await;
                    self.events.publish(EventEnvelope::new(
                        "security.policy_denied",
                        "security-svc",
                        SourceDomain::Security,
                        exec_id.clone(),
                        ctx.correlation_id.clone(),
                        None,
                        serde_json::json!({
                            "task_id": ctx.task_id,
                            "agent_id": ctx.agent_id,
                            "tool_name": tool_name,
                            "reason": redacted_err,
                        }),
                    ));
                }
                self.events.publish(EventEnvelope::new(
                    "tool.execution_failed",
                    "tool-svc",
                    SourceDomain::Agent,
                    exec_id,
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "tool_name": tool_name,
                        "status": final_status.as_str(),
                    }),
                ));
                Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: false,
                    cancelled: false,
                    output_for_model: serde_json::json!({
                        "error": if is_security_denial { "permission_denied" } else { "tool_execution_failed" },
                        "message": redacted_err,
                        "retryable": false
                    })
                    .to_string(),
                    control_signal: None,
                })
            }
            Ok(Ok(out)) => {
                // Redact BEFORE capping so secrets straddling `output_cap_bytes` cannot leak partial prefixes (`AC-D11-001`).
                let redacted_full = self.redactor.redact_str(&out.content);
                let redacted_output = cap_utf8(&redacted_full, self.output_cap_bytes);
                self.finish_execution_row(
                    &exec_id,
                    ToolExecutionStatus::Succeeded,
                    Some(&redacted_output),
                    None,
                    duration_ms,
                )
                .await?;

                self.events.publish(EventEnvelope::new(
                    "tool.execution_completed",
                    "tool-svc",
                    SourceDomain::Agent,
                    exec_id,
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "agent_id": ctx.agent_id,
                        "tool_name": tool_name,
                        "duration_ms": duration_ms,
                    }),
                ));

                let output_for_model = if tool_def.is_untrusted_output {
                    wrap_untrusted_content("tool", tool_name, &redacted_output)
                } else {
                    redacted_output
                };

                Ok(ToolExecutionOutcome {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    succeeded: true,
                    cancelled: false,
                    output_for_model,
                    control_signal: out.control_signal,
                })
            }
        }
    }

    async fn record_denied_execution(
        &self,
        ctx: &ToolContext,
        tool_id: &str,
        tool_name: &str,
        scrubbed_args_str: &str,
        reason: &str,
    ) -> Result<()> {
        let exec_id = format!("tx_{}", new_id());
        let now = now_utc_iso();
        let redacted_reason = self.redactor.redact_str(reason);

        let deny_evt = EventEnvelope::new(
            "security.policy_denied",
            "security-svc",
            SourceDomain::Security,
            exec_id.clone(),
            ctx.correlation_id.clone(),
            None,
            serde_json::json!({
                "task_id": ctx.task_id,
                "agent_id": ctx.agent_id,
                "tool_name": tool_name,
                "reason": redacted_reason,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO tool_executions (
                id, task_id, agent_id, tool_id, args_redacted_json, error_text,
                status, duration_ms, correlation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, 'denied', 0, ?, ?)
            "#,
        )
        .bind(&exec_id)
        .bind(&ctx.task_id)
        .bind(&ctx.agent_id)
        .bind(tool_id)
        .bind(scrubbed_args_str)
        .bind(&redacted_reason)
        .bind(&ctx.correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "agent".to_string(),
                    actor_id: Some(ctx.agent_id.clone()),
                    action: "tool_call".to_string(),
                    target_resource: format!("tool:{tool_name}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "task_id": ctx.task_id,
                        "reason": redacted_reason,
                    }),
                    correlation_id: Some(ctx.correlation_id.clone()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &deny_evt).await?;
        tx.commit().await?;

        self.events.publish(deny_evt);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_execution_row(
        &self,
        exec_id: &str,
        ctx: &ToolContext,
        tool_id: &str,
        scrubbed_args_str: &str,
        output_redacted: Option<&str>,
        error_text: Option<&str>,
        status: ToolExecutionStatus,
        duration_ms: Option<i64>,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO tool_executions (
                id, task_id, agent_id, tool_id, args_redacted_json, output_redacted, error_text,
                status, duration_ms, correlation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(exec_id)
        .bind(&ctx.task_id)
        .bind(&ctx.agent_id)
        .bind(tool_id)
        .bind(scrubbed_args_str)
        .bind(output_redacted)
        .bind(error_text)
        .bind(status.as_str())
        .bind(duration_ms)
        .bind(&ctx.correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn update_execution_status(
        &self,
        exec_id: &str,
        status: ToolExecutionStatus,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE tool_executions SET status = ? WHERE id = ?")
            .bind(status.as_str())
            .bind(exec_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn finish_execution_row(
        &self,
        exec_id: &str,
        status: ToolExecutionStatus,
        output_redacted: Option<&str>,
        error_text: Option<&str>,
        duration_ms: i64,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE tool_executions SET status = ?, output_redacted = ?, error_text = ?, duration_ms = ? WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(output_redacted)
        .bind(error_text)
        .bind(duration_ms)
        .bind(exec_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn max_risk_tier(a: RiskTier, b: RiskTier) -> RiskTier {
    let rank = |t: RiskTier| match t {
        RiskTier::Low => 0,
        RiskTier::Medium => 1,
        RiskTier::High => 2,
        RiskTier::Prohibited => 3,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn cap_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[TRUNCATED: output exceeded {} bytes (total {} bytes)]",
        &s[..end],
        max_bytes,
        s.len()
    )
}
