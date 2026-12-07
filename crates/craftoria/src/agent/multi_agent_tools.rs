use std::sync::{Arc, Weak};

use async_trait::async_trait;
use serde::Deserialize;

use crate::agent::orchestrator::{
    DelegateSubagentInput, OrchestratorInner, OrchestratorService, SendAgentMessageInput,
};
use crate::core::error::{CraftoriaError, Result};
use crate::core::types::SubagentRunStatus;
use crate::security::prompt_guard::wrap_untrusted_content;
use crate::tools::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};

/// Register built-in Category E multi-agent orchestration tools (`E1`, `E2`, `E6`, `E8`, `E9`).
/// Uses `Weak<OrchestratorInner>` so `ToolRegistry -> ToolHandler -> Orchestrator -> Runtime -> ToolRegistry`
/// never forms an `Arc` reference cycle.
pub fn register_multi_agent_tools(registry: &ToolRegistry, orchestrator: Weak<OrchestratorInner>) {
    registry.register_handler(Arc::new(DelegateTaskTool {
        orchestrator: orchestrator.clone(),
    }));
    registry.register_handler(Arc::new(DelegateParallelTool {
        orchestrator: orchestrator.clone(),
    }));
    registry.register_handler(Arc::new(SendAgentMessageTool {
        orchestrator: orchestrator.clone(),
    }));
    registry.register_handler(Arc::new(ListSubagentsTool { orchestrator }));
}

struct DelegateTaskTool {
    orchestrator: Weak<OrchestratorInner>,
}

#[derive(Deserialize)]
struct DelegateTaskArgs {
    role_id: String,
    brief: String,
    workspace_id: Option<String>,
    permission_profile_id: Option<String>,
    model_id: Option<String>,
    #[serde(default = "default_wait_true")]
    wait: bool,
    read_only: Option<bool>,
    #[serde(default)]
    file_scope: Vec<String>,
    max_iterations: Option<u32>,
}

fn default_wait_true() -> bool {
    true
}

#[async_trait]
impl ToolHandler for DelegateTaskTool {
    fn name(&self) -> &str {
        "delegate_task"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    fn execution_timeout(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(360))
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: DelegateTaskArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let orch = OrchestratorService::from_weak(&self.orchestrator)?;

        let input = DelegateSubagentInput {
            parent_task_id: ctx.task_id.clone(),
            role_id: parsed.role_id,
            brief: parsed.brief,
            workspace_id: parsed.workspace_id,
            permission_profile_id: parsed.permission_profile_id,
            explicit_model_id: parsed.model_id,
            max_iterations: parsed.max_iterations,
            correlation_id: ctx.correlation_id.clone(),
            read_only: parsed.read_only,
            file_scope: parsed.file_scope,
        };

        if parsed.wait {
            let cancel = orch.parent_cancel_token(&ctx.task_id).await;
            let (spawned, run) = orch.delegate_and_wait(input, cancel).await?;
            let safe_summary = run.result_summary.map(|s| {
                if run.is_untrusted {
                    wrap_untrusted_content("subagent", &spawned.subagent_run_id, &s)
                } else {
                    s
                }
            });
            let payload = serde_json::json!({
                "subagent_run_id": spawned.subagent_run_id,
                "child_task_id": spawned.child_task_id,
                "role_id": spawned.role_id,
                "permission_profile_id": spawned.permission_profile_id,
                "root_correlation_id": spawned.root_correlation_id,
                "depth": spawned.depth,
                "status": run.status.as_str(),
                "succeeded": run.status == SubagentRunStatus::Completed,
                "result_summary": safe_summary,
                "is_untrusted": run.is_untrusted,
            });
            Ok(ToolHandlerOutput::text(payload.to_string()))
        } else {
            let spawned = orch.delegate(input).await?;
            Ok(ToolHandlerOutput::text(
                serde_json::to_string(&spawned).unwrap_or_else(|_| "{}".to_string()),
            ))
        }
    }
}

struct DelegateParallelTool {
    orchestrator: Weak<OrchestratorInner>,
}

#[derive(Deserialize)]
struct ParallelTaskItemArgs {
    role_id: String,
    brief: String,
    workspace_id: Option<String>,
    permission_profile_id: Option<String>,
    model_id: Option<String>,
    read_only: Option<bool>,
    #[serde(default)]
    file_scope: Vec<String>,
    max_iterations: Option<u32>,
}

#[derive(Deserialize)]
struct DelegateParallelArgs {
    tasks: Vec<ParallelTaskItemArgs>,
    #[serde(default)]
    fail_fast: bool,
}

#[async_trait]
impl ToolHandler for DelegateParallelTool {
    fn name(&self) -> &str {
        "delegate_parallel"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    fn execution_timeout(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(360))
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: DelegateParallelArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let orch = OrchestratorService::from_weak(&self.orchestrator)?;

        let items = parsed
            .tasks
            .into_iter()
            .map(|t| DelegateSubagentInput {
                parent_task_id: ctx.task_id.clone(),
                role_id: t.role_id,
                brief: t.brief,
                workspace_id: t.workspace_id,
                permission_profile_id: t.permission_profile_id,
                explicit_model_id: t.model_id,
                max_iterations: t.max_iterations,
                correlation_id: ctx.correlation_id.clone(),
                read_only: t.read_only,
                file_scope: t.file_scope,
            })
            .collect();

        let cancel = orch.parent_cancel_token(&ctx.task_id).await;
        let aggregated = orch
            .delegate_parallel(
                &ctx.task_id,
                items,
                parsed.fail_fast,
                &ctx.correlation_id,
                cancel,
            )
            .await?;

        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&aggregated).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

struct SendAgentMessageTool {
    orchestrator: Weak<OrchestratorInner>,
}

#[derive(Deserialize)]
struct SendAgentMessageArgs {
    target_run_id: String,
    #[serde(default = "default_msg_type")]
    message_type: String,
    content: String,
    causation_id: Option<String>,
}

fn default_msg_type() -> String {
    "status_update".to_string()
}

#[async_trait]
impl ToolHandler for SendAgentMessageTool {
    fn name(&self) -> &str {
        "send_agent_message"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: SendAgentMessageArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let orch = OrchestratorService::from_weak(&self.orchestrator)?;

        let sent = orch
            .send_message(SendAgentMessageInput {
                caller_task_id: ctx.task_id.clone(),
                target_run_id: parsed.target_run_id,
                message_type: parsed.message_type,
                content: parsed.content,
                causation_id: parsed.causation_id,
                is_untrusted: false,
            })
            .await?;

        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&sent).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

struct ListSubagentsTool {
    orchestrator: Weak<OrchestratorInner>,
}

#[derive(Deserialize)]
struct ListSubagentsArgs {
    #[serde(default)]
    include_descendants: bool,
}

#[async_trait]
impl ToolHandler for ListSubagentsTool {
    fn name(&self) -> &str {
        "list_subagents"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ListSubagentsArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let orch = OrchestratorService::from_weak(&self.orchestrator)?;

        let (runs, usage_rollup) = orch
            .list_subagents(&ctx.task_id, parsed.include_descendants)
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "subagents": runs,
                "usage_rollup": usage_rollup,
            })
            .to_string(),
        ))
    }
}
