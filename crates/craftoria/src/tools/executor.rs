use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, info_span};

use crate::agent::domain::ExecutionPlan;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain, ToolExecutionStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::observability::{
    ErrorCategory, ErrorSeverity, ErrorTracker, RecordErrorInput, RecordSpanInput, RecoveryAction,
    TraceService, TraceSpanKind, TraceSpanStatus, classify_craftoria_error,
};
use crate::security::approvals::{ApprovalDecision, ApprovalService, CreateToolApprovalInput};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::permissions::{
    PermissionDecision, PermissionEvaluator, PermissionProfileRecord,
};
use crate::security::prompt_guard::{contains_suspicious_override, wrap_untrusted_content};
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
    errors: Option<ErrorTracker>,
    traces: Option<TraceService>,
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
            errors: None,
            traces: None,
        }
    }

    pub fn with_managers(mut self, processes: ProcessManager, browser: BrowserManager) -> Self {
        self.processes = Some(processes);
        self.browser = Some(browser);
        self
    }

    pub fn with_observability(mut self, errors: ErrorTracker, traces: TraceService) -> Self {
        self.errors = Some(errors);
        self.traces = Some(traces);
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
        self.execute_with_profile(ctx, call_id, tool_name, arguments, profile.as_ref(), cancel)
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

        // 3. Dynamic argument risk escalation (`D3`/`D6`/`I6`) + Deterministic `E3` file_scope + Policy (`I1`, `I2`, `D9`)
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

        if FILE_WRITE_TOOLS.contains(&tool_name) {
            let scope_layers = self
                .resolve_effective_file_scope(&ctx.task_id, &ctx.agent_id)
                .await?;
            if let Err(err) = enforce_file_scope(
                tool_name,
                &arguments,
                ctx.workspace_root.as_deref(),
                &scope_layers,
            ) {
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
        }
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
                            .verify_and_consume_tool_approval(
                                &req.approval_id,
                                &ctx.task_id,
                                &exec_id,
                                &req.action_hash,
                            )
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

        let span_started_at =
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let started = Instant::now();
        let tool_span = info_span!(
            "tool.execute",
            task_id = %ctx.task_id,
            agent_id = %ctx.agent_id,
            correlation_id = %ctx.correlation_id,
            tool_name = %tool_name,
        );
        let effective_timeout = handler.execution_timeout().unwrap_or(self.tool_timeout);
        let exec_future = timeout(
            effective_timeout,
            handler.execute_cancellable(ctx, arguments, cancel.clone()),
        )
        .instrument(tool_span);

        let handler_res = tokio::select! {
            _ = cancel.cancelled() => {
                let elapsed = started.elapsed().as_millis() as i64;
                let ended_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                self.finish_execution_row(
                    &exec_id,
                    ToolExecutionStatus::Failed,
                    None,
                    Some("cancelled"),
                    elapsed,
                ).await?;
                self.record_tool_span(
                    ctx,
                    tool_name,
                    &exec_id,
                    TraceSpanStatus::Cancelled,
                    span_started_at,
                    ended_at,
                    elapsed.max(0) as u64,
                ).await;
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
        let span_ended_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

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
                self.record_tool_span(
                    ctx,
                    tool_name,
                    &exec_id,
                    TraceSpanStatus::Error,
                    span_started_at,
                    span_ended_at,
                    duration_ms.max(0) as u64,
                )
                .await;
                self.record_tool_error(
                    ctx,
                    tool_name,
                    ErrorCategory::Tool,
                    "timeout",
                    "TOOL_TIMEOUT",
                    ErrorSeverity::Error,
                    &msg,
                )
                .await;
                self.audit
                    .record(AuditEntry {
                        actor_type: "agent".to_string(),
                        actor_id: Some(ctx.agent_id.clone()),
                        action: "sandbox.limit_violation".to_string(),
                        target_resource: format!("tool:{tool_name}"),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({
                            "task_id": ctx.task_id,
                            "reason": "execution_timeout",
                            "timeout_ms": self.tool_timeout.as_millis() as u64,
                        }),
                        correlation_id: Some(ctx.correlation_id.clone()),
                    })
                    .await?;
                self.events.publish(EventEnvelope::new(
                    "security.sandbox_violation",
                    "security-svc",
                    SourceDomain::Security,
                    exec_id.clone(),
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "agent_id": ctx.agent_id,
                        "tool_name": tool_name,
                        "reason": msg,
                    }),
                ));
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
                self.record_tool_span(
                    ctx,
                    tool_name,
                    &exec_id,
                    TraceSpanStatus::Error,
                    span_started_at,
                    span_ended_at,
                    duration_ms.max(0) as u64,
                )
                .await;
                self.record_tool_error(
                    ctx,
                    tool_name,
                    ErrorCategory::Tool,
                    "timeout",
                    "TOOL_TIMEOUT",
                    ErrorSeverity::Error,
                    &redacted_msg,
                )
                .await;
                self.audit
                    .record(AuditEntry {
                        actor_type: "agent".to_string(),
                        actor_id: Some(ctx.agent_id.clone()),
                        action: "sandbox.limit_violation".to_string(),
                        target_resource: format!("tool:{tool_name}"),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({
                            "task_id": ctx.task_id,
                            "reason": redacted_msg,
                        }),
                        correlation_id: Some(ctx.correlation_id.clone()),
                    })
                    .await?;
                self.events.publish(EventEnvelope::new(
                    "security.sandbox_violation",
                    "security-svc",
                    SourceDomain::Security,
                    exec_id.clone(),
                    ctx.correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": ctx.task_id,
                        "agent_id": ctx.agent_id,
                        "tool_name": tool_name,
                        "reason": redacted_msg,
                    }),
                ));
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
                self.record_tool_span(
                    ctx,
                    tool_name,
                    &exec_id,
                    TraceSpanStatus::Error,
                    span_started_at,
                    span_ended_at,
                    duration_ms.max(0) as u64,
                )
                .await;
                let (cat, sub, code, sev) = if is_security_denial {
                    (
                        ErrorCategory::Permission,
                        "denied",
                        "PERMISSION_DENIED",
                        ErrorSeverity::Warning,
                    )
                } else {
                    let (c, s, code, sev) = classify_craftoria_error(&err);
                    let final_cat = if c == ErrorCategory::Internal {
                        ErrorCategory::Tool
                    } else {
                        c
                    };
                    (final_cat, s, code, sev)
                };
                self.record_tool_error(ctx, tool_name, cat, sub, code, sev, &redacted_err)
                    .await;
                if is_security_denial {
                    self.audit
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
                        .await?;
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
                self.record_tool_span(
                    ctx,
                    tool_name,
                    &exec_id,
                    TraceSpanStatus::Ok,
                    span_started_at,
                    span_ended_at,
                    duration_ms.max(0) as u64,
                )
                .await;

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

                if tool_def.is_untrusted_output && contains_suspicious_override(&redacted_output) {
                    let _ = self
                        .audit
                        .record(AuditEntry {
                            actor_type: "agent".to_string(),
                            actor_id: Some(ctx.agent_id.clone()),
                            action: "prompt_injection.suspicious_detected".to_string(),
                            target_resource: format!("tool:{tool_name}"),
                            outcome: "allow".to_string(),
                            metadata: serde_json::json!({
                                "task_id": ctx.task_id,
                                "wrapped": true,
                            }),
                            correlation_id: Some(ctx.correlation_id.clone()),
                        })
                        .await;
                }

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
        self.record_tool_error(
            ctx,
            tool_name,
            ErrorCategory::Permission,
            "denied",
            "PERMISSION_DENIED",
            ErrorSeverity::Warning,
            &redacted_reason,
        )
        .await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_tool_span(
        &self,
        ctx: &ToolContext,
        tool_name: &str,
        exec_id: &str,
        status: TraceSpanStatus,
        started_at: String,
        ended_at: String,
        duration_ms: u64,
    ) {
        if let Some(ref traces) = self.traces {
            let _ = traces
                .record_span(RecordSpanInput {
                    correlation_id: ctx.correlation_id.clone(),
                    causation_id: None,
                    parent_span_id: None,
                    task_id: Some(ctx.task_id.clone()),
                    agent_id: Some(ctx.agent_id.clone()),
                    span_name: format!("tool.execute:{tool_name}"),
                    span_kind: TraceSpanKind::ToolExecution,
                    status,
                    started_at,
                    ended_at,
                    duration_ms,
                    attributes_json: serde_json::json!({
                        "execution_id": exec_id,
                        "tool_name": tool_name,
                    }),
                })
                .await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_tool_error(
        &self,
        ctx: &ToolContext,
        tool_name: &str,
        category: ErrorCategory,
        subcategory: &str,
        error_code: &str,
        severity: ErrorSeverity,
        message: &str,
    ) {
        if let Some(ref tracker) = self.errors {
            let _ = tracker
                .record(RecordErrorInput {
                    category,
                    subcategory: subcategory.to_string(),
                    error_code: error_code.to_string(),
                    severity,
                    message: message.to_string(),
                    recovery_action: RecoveryAction::Failed,
                    task_id: Some(ctx.task_id.clone()),
                    agent_id: Some(ctx.agent_id.clone()),
                    session_id: ctx.session_id.clone(),
                    provider_id: None,
                    model_id: None,
                    tool_name: Some(tool_name.to_string()),
                    correlation_id: Some(ctx.correlation_id.clone()),
                    causation_id: None,
                    context_json: serde_json::json!({ "tool_name": tool_name }),
                })
                .await;
        }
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

    async fn resolve_effective_file_scope(
        &self,
        task_id: &str,
        agent_id: &str,
    ) -> Result<Vec<Vec<String>>> {
        let mut layers: Vec<Vec<String>> = Vec::new();
        if let Some((cfg_str,)) =
            sqlx::query_as::<_, (String,)>("SELECT config_json FROM agents WHERE id = ?")
                .bind(agent_id)
                .fetch_optional(self.db.read_pool())
                .await?
            && let Some(scope) = parse_agent_file_scope(&cfg_str)
        {
            layers.push(scope);
        }

        let mut cur_parent: Option<String> = sqlx::query_scalar::<_, Option<String>>(
            "SELECT parent_task_id FROM tasks WHERE id = ?",
        )
        .bind(task_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .flatten();

        let mut hops = 0usize;
        while let Some(pid) = cur_parent {
            hops += 1;
            if hops > 16 {
                return Err(CraftoriaError::forbidden(
                    "FILE_SCOPE_VIOLATION",
                    "delegation lineage depth exceeded while resolving file_scope",
                ));
            }
            let row: Option<(Option<String>, String)> = sqlx::query_as(
                r#"
                SELECT t.parent_task_id, a.config_json
                FROM tasks t
                INNER JOIN agents a ON a.id = t.agent_id
                WHERE t.id = ?
                "#,
            )
            .bind(&pid)
            .fetch_optional(self.db.read_pool())
            .await?;
            let Some((next_parent, cfg_str)) = row else {
                return Err(CraftoriaError::forbidden(
                    "FILE_SCOPE_VIOLATION",
                    "missing ancestor agent while resolving file_scope (fail-closed)",
                ));
            };
            if let Some(scope) = parse_agent_file_scope(&cfg_str) {
                layers.push(scope);
            }
            cur_parent = next_parent;
        }

        Ok(layers)
    }
}

const FILE_WRITE_TOOLS: &[&str] = &[
    "write_file",
    "edit_file",
    "patch_file",
    "delete_file",
    "move_file",
];

fn parse_agent_file_scope(config_json: &str) -> Option<Vec<String>> {
    let val: serde_json::Value = serde_json::from_str(config_json).ok()?;
    let arr = val.get("file_scope")?.as_array()?;
    let items: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str().map(str::trim))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if items.is_empty() { None } else { Some(items) }
}

fn extract_write_target_paths(tool_name: &str, args: &serde_json::Value) -> Result<Vec<String>> {
    match tool_name {
        "write_file" | "edit_file" | "delete_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).ok_or_else(|| {
                CraftoriaError::forbidden(
                    "FILE_SCOPE_VIOLATION",
                    format!("tool '{tool_name}' is missing required 'path' argument"),
                )
            })?;
            Ok(vec![p.to_string()])
        }
        "patch_file" => {
            let mut targets = Vec::new();
            let fallback = args
                .get("path")
                .or_else(|| args.get("file_path"))
                .or_else(|| args.get("target_path"))
                .and_then(|v| v.as_str())
                .map(str::to_string);

            if let Some(patch_str) = args.get("patch").and_then(|v| v.as_str()) {
                let parsed = crate::workspace::PatchService::extract_target_paths(
                    &crate::workspace::PatchInput::Unified {
                        patch: patch_str.to_string(),
                        fallback_path: fallback.clone(),
                    },
                )
                .map_err(|e| {
                    CraftoriaError::forbidden("FILE_SCOPE_VIOLATION", e.client_message())
                })?;
                targets.extend(parsed);
            } else if let Some(files_val) = args.get("files") {
                let files: Vec<crate::workspace::StructuredFilePatch> =
                    serde_json::from_value(files_val.clone()).map_err(|e| {
                        CraftoriaError::forbidden("FILE_SCOPE_VIOLATION", e.to_string())
                    })?;
                let parsed = crate::workspace::PatchService::extract_target_paths(
                    &crate::workspace::PatchInput::Structured { files },
                )
                .map_err(|e| {
                    CraftoriaError::forbidden("FILE_SCOPE_VIOLATION", e.client_message())
                })?;
                targets.extend(parsed);
            } else if let Some(p) = fallback {
                targets.push(p);
            }

            if targets.is_empty() {
                return Err(CraftoriaError::forbidden(
                    "FILE_SCOPE_VIOLATION",
                    "tool 'patch_file' is missing required target path argument",
                ));
            }
            Ok(targets)
        }
        "move_file" => {
            let src = args
                .get("source_path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    CraftoriaError::forbidden(
                        "FILE_SCOPE_VIOLATION",
                        "tool 'move_file' is missing required 'source_path' argument",
                    )
                })?;
            let dst = args
                .get("destination_path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    CraftoriaError::forbidden(
                        "FILE_SCOPE_VIOLATION",
                        "tool 'move_file' is missing required 'destination_path' argument",
                    )
                })?;
            Ok(vec![src.to_string(), dst.to_string()])
        }
        _ => Ok(Vec::new()),
    }
}

/// Deterministically verify that all target paths of a file write tool fall inside every
/// active `file_scope` layer (`E2`, `E3`, `I6`).
pub fn enforce_file_scope(
    tool_name: &str,
    arguments: &serde_json::Value,
    workspace_root: Option<&Path>,
    scope_layers: &[Vec<String>],
) -> Result<()> {
    if scope_layers.is_empty() || !FILE_WRITE_TOOLS.contains(&tool_name) {
        return Ok(());
    }

    let root = workspace_root.ok_or_else(|| {
        CraftoriaError::forbidden(
            "NO_WORKSPACE_ASSIGNED",
            "file_scope enforcement requires an assigned workspace",
        )
    })?;
    let root_canon = std::fs::canonicalize(root).map_err(|e| {
        CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            format!("cannot resolve workspace root: {e}"),
        )
    })?;

    let targets = extract_write_target_paths(tool_name, arguments)?;
    for target in targets {
        let target_canon = canonicalize_in_workspace(root, &target, true)?;
        let target_rel = target_canon.strip_prefix(&root_canon).map_err(|_| {
            CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                format!("target '{target}' escapes workspace root"),
            )
        })?;

        for layer in scope_layers {
            if layer.is_empty() {
                continue;
            }
            let mut matched = false;
            for entry in layer {
                if path_matches_scope_entry(root, &root_canon, target_rel, entry)? {
                    matched = true;
                    break;
                }
            }
            if !matched {
                return Err(CraftoriaError::forbidden(
                    "FILE_SCOPE_VIOLATION",
                    format!("tool '{tool_name}' target '{target}' is outside assigned file_scope"),
                ));
            }
        }
    }

    Ok(())
}

pub(crate) fn path_matches_scope_entry(
    workspace_root: &Path,
    canonical_root: &Path,
    target_rel: &Path,
    scope_entry: &str,
) -> Result<bool> {
    let trimmed = scope_entry.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let scope_canon = canonicalize_in_workspace(workspace_root, trimmed, true)?;
    let scope_rel = scope_canon.strip_prefix(canonical_root).map_err(|_| {
        CraftoriaError::forbidden(
            "FILE_SCOPE_VIOLATION",
            format!("file_scope entry '{trimmed}' escapes workspace root"),
        )
    })?;

    if scope_rel.as_os_str().is_empty() {
        return Ok(true);
    }
    if trimmed.ends_with('/') || trimmed.ends_with('\\') {
        Ok(target_rel != scope_rel && target_rel.starts_with(scope_rel))
    } else {
        Ok(target_rel.starts_with(scope_rel))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn unit_enforce_file_scope_blocks_out_of_scope_prefix_traversal_and_symlink() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path().join("ws");
        let outside_ws = tmp.path().join("outside");
        std::fs::create_dir_all(ws.join("src/sub")).unwrap();
        std::fs::create_dir_all(ws.join("src_extra")).unwrap();
        std::fs::create_dir_all(&outside_ws).unwrap();
        std::fs::write(ws.join("other.txt"), "secret").unwrap();
        std::fs::write(outside_ws.join("leak.txt"), "leak").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(ws.join("other.txt"), ws.join("src/sym_other.txt")).unwrap();
            std::os::unix::fs::symlink(outside_ws.join("leak.txt"), ws.join("src/sym_outside.txt"))
                .unwrap();
        }

        let layers = vec![vec!["src/a.rs".into(), "src/sub/".into()]];

        // Allowed writes inside scope
        assert!(
            enforce_file_scope(
                "write_file",
                &json!({ "path": "./src/a.rs", "content": "ok" }),
                Some(&ws),
                &layers,
            )
            .is_ok()
        );
        assert!(
            enforce_file_scope(
                "edit_file",
                &json!({ "path": "src/sub/mod.rs", "target": "a", "replacement": "b" }),
                Some(&ws),
                &layers,
            )
            .is_ok()
        );
        assert!(
            enforce_file_scope(
                "move_file",
                &json!({ "source_path": "src/a.rs", "destination_path": "src/sub/a_moved.rs" }),
                Some(&ws),
                &layers,
            )
            .is_ok()
        );

        // Out-of-scope writes must be rejected deterministically
        for (tool, args) in [
            ("write_file", json!({ "path": "other.txt", "content": "x" })),
            (
                "write_file",
                json!({ "path": "src_extra/a.rs", "content": "x" }),
            ),
            (
                "edit_file",
                json!({ "path": "src/../other.txt", "target": "a", "replacement": "b" }),
            ),
            ("delete_file", json!({ "path": "other.txt" })),
            ("patch_file", json!({ "path": "other.txt" })),
            (
                "move_file",
                json!({ "source_path": "src/a.rs", "destination_path": "other.txt" }),
            ),
            (
                "move_file",
                json!({ "source_path": "other.txt", "destination_path": "src/sub/stolen.txt" }),
            ),
            (
                "write_file",
                json!({ "path": "../outside/leak.txt", "content": "x" }),
            ),
        ] {
            assert!(
                enforce_file_scope(tool, &args, Some(&ws), &layers).is_err(),
                "expected {tool} with {args} to be denied"
            );
        }

        // Symlink inside scoped dir pointing outside file_scope / workspace is blocked
        #[cfg(unix)]
        {
            assert!(
                enforce_file_scope(
                    "write_file",
                    &json!({ "path": "src/sym_other.txt", "content": "x" }),
                    Some(&ws),
                    &layers,
                )
                .is_err()
            );
            assert!(
                enforce_file_scope(
                    "write_file",
                    &json!({ "path": "src/sym_outside.txt", "content": "x" }),
                    Some(&ws),
                    &layers,
                )
                .is_err()
            );
        }

        // Multi-layer ancestor scope intersection enforces both layers
        let multi_layers = vec![vec!["src/a.rs".into()], vec!["src/".into()]];
        assert!(
            enforce_file_scope(
                "write_file",
                &json!({ "path": "src/a.rs", "content": "ok" }),
                Some(&ws),
                &multi_layers,
            )
            .is_ok()
        );
        assert!(
            enforce_file_scope(
                "write_file",
                &json!({ "path": "src/b.rs", "content": "no" }),
                Some(&ws),
                &multi_layers,
            )
            .is_err()
        );

        // Non-write tools are unaffected
        assert!(
            enforce_file_scope(
                "read_file",
                &json!({ "path": "other.txt" }),
                Some(&ws),
                &layers,
            )
            .is_ok()
        );
    }
}
