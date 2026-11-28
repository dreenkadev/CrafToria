use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;

use crate::agent::domain::{ExecutionPlan, PlanStep};
use crate::core::error::{CraftoriaError, Result};
use crate::tools::executor::ToolControlSignal;
use crate::tools::filesystem::register_filesystem_tools;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};

pub fn register_builtin_tools(registry: &ToolRegistry) {
    register_filesystem_tools(registry);
    registry.register_handler(Arc::new(AskUserTool));
    registry.register_handler(Arc::new(UpdatePlanTool));
}

pub struct AskUserTool;

#[derive(Deserialize)]
struct AskUserArgs {
    question: String,
    #[serde(default)]
    choices: Vec<String>,
}

#[async_trait]
impl ToolHandler for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: AskUserArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        Ok(ToolHandlerOutput {
            content: serde_json::json!({
                "status": "clarification_requested",
                "question": parsed.question,
                "choices": parsed.choices
            })
            .to_string(),
            control_signal: Some(ToolControlSignal::ClarifyRequested {
                question: parsed.question,
                choices: parsed.choices,
            }),
        })
    }
}

pub struct UpdatePlanTool;

#[derive(Deserialize)]
struct UpdatePlanArgs {
    steps: Vec<PlanStep>,
}

#[async_trait]
impl ToolHandler for UpdatePlanTool {
    fn name(&self) -> &str {
        "update_plan"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: UpdatePlanArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let plan = ExecutionPlan::new(parsed.steps)?;
        Ok(ToolHandlerOutput {
            content: serde_json::json!({
                "status": "plan_updated",
                "step_count": plan.steps.len()
            })
            .to_string(),
            control_signal: Some(ToolControlSignal::PlanUpdated { plan }),
        })
    }
}
