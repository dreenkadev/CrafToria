use serde::Deserialize;

use crate::agent::domain::{ExecutionPlan, PlanStep, PlanStepStatus};
use crate::agent::runtime::task_repo::TaskRepository;
use crate::core::error::{CraftoriaError, Result};
use crate::core::types::MessageRole;
use crate::providers::{
    ModelFallbackExecutor, NormalizedChatRequest, ProviderMessage, RequiredCapabilities,
};

#[derive(Debug, Deserialize)]
struct PlannerJsonPayload {
    steps: Vec<PlanStep>,
}

/// Multi-Step Reasoning (`A2`) planner managing structured plan generation,
/// dependency verification, step state tracking, and re-planning on failures.
#[derive(Clone)]
pub struct PlannerService {
    tasks: TaskRepository,
    providers: ModelFallbackExecutor,
}

impl PlannerService {
    pub fn new(tasks: TaskRepository, providers: ModelFallbackExecutor) -> Self {
        Self { tasks, providers }
    }

    /// Generate and persist a structured ordered plan during `PLANNING` before execution (`AC-A2-001`).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_structured_plan(
        &self,
        task_id: &str,
        session_id: Option<&str>,
        agent_id: &str,
        workspace_id: Option<&str>,
        correlation_id: &str,
        prompt: &str,
        preferred_model_id: Option<&str>,
        role_model_id: Option<&str>,
    ) -> Result<ExecutionPlan> {
        let req = NormalizedChatRequest {
            model_name: String::new(),
            messages: vec![
                ProviderMessage {
                    role: MessageRole::System,
                    content: concat!(
                        "You are the Craftoria Task Planner. Decompose the user request into an ordered JSON execution plan.\n",
                        "Respond strictly with JSON matching: ",
                        "{\"steps\":[{\"step_id\":\"step_1\",\"description\":\"...\",\"status\":\"pending\",\"depends_on\":[]}]}"
                    )
                    .to_string(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                },
                ProviderMessage {
                    role: MessageRole::User,
                    content: prompt.to_string(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                },
            ],
            tools: Vec::new(),
            temperature: Some(0.1),
            max_tokens: Some(1024),
            stream: false,
        };

        let result = self
            .providers
            .execute_with_fallback(
                Some(task_id),
                session_id,
                Some(agent_id),
                workspace_id,
                correlation_id,
                preferred_model_id,
                preferred_model_id,
                role_model_id,
                &RequiredCapabilities::default(),
                req,
                None,
            )
            .await?;

        let plan = parse_plan_from_model(&result.response.content)?;
        self.tasks
            .save_plan(task_id, &plan, "task.plan_created", correlation_id)
            .await?;
        Ok(plan)
    }

    pub async fn persist_plan(
        &self,
        task_id: &str,
        plan: &ExecutionPlan,
        event_type: &str,
        correlation_id: &str,
    ) -> Result<()> {
        self.tasks
            .save_plan(task_id, plan, event_type, correlation_id)
            .await
    }

    pub async fn mark_step(
        &self,
        task_id: &str,
        plan: &mut ExecutionPlan,
        step_id: &str,
        status: PlanStepStatus,
        notes: Option<String>,
        correlation_id: &str,
    ) -> Result<()> {
        plan.mark_step(step_id, status, notes)?;
        self.tasks
            .save_plan(task_id, plan, "task.plan_updated", correlation_id)
            .await
    }
}

fn parse_plan_from_model(raw: &str) -> Result<ExecutionPlan> {
    let trimmed = raw.trim();
    let json_candidate = if let Some(start) = trimmed.find('{')
        && let Some(end) = trimmed.rfind('}')
    {
        &trimmed[start..=end]
    } else {
        trimmed
    };

    let parsed: PlannerJsonPayload = serde_json::from_str(json_candidate).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_PLAN_OUTPUT",
            format!("model failed to produce valid JSON execution plan: {e}"),
        )
    })?;

    ExecutionPlan::new(parsed.steps)
}
