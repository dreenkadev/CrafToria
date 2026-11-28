use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::skills::model::SkillLoadScope;
use crate::skills::service::SkillService;
use crate::tools::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};

/// Register Category C skill-system coordination tools (`C2`–`C4`) into `ToolRegistry`
/// without altering Category D built-in tool handlers.
pub fn register_skill_tools(registry: &ToolRegistry, skills: SkillService) {
    registry.register_handler(Arc::new(SkillDiscoverTool {
        skills: skills.clone(),
    }));
    registry.register_handler(Arc::new(SkillLoadTool {
        skills: skills.clone(),
    }));
    registry.register_handler(Arc::new(SkillUnloadTool {
        skills: skills.clone(),
    }));
    registry.register_handler(Arc::new(SkillReadResourceTool { skills }));
}

struct SkillDiscoverTool {
    skills: SkillService,
}

#[derive(Deserialize)]
struct DiscoverArgs {
    query: Option<String>,
    category: Option<String>,
    tag: Option<String>,
    #[serde(default = "default_discover_limit")]
    limit: usize,
}

fn default_discover_limit() -> usize {
    20
}

#[async_trait]
impl ToolHandler for SkillDiscoverTool {
    fn name(&self) -> &str {
        "skill_discover"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: DiscoverArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let hits = self
            .skills
            .discover_for_agent(
                &ctx.agent_id,
                parsed.query.as_deref(),
                parsed.category.as_deref(),
                parsed.tag.as_deref(),
                parsed.limit,
            )
            .await?;

        let items: Vec<_> = hits
            .into_iter()
            .map(|h| {
                serde_json::json!({
                    "id": h.summary.id,
                    "name": h.summary.name,
                    "description": h.summary.description,
                    "version": h.summary.version,
                    "category": h.summary.category,
                    "tags": h.summary.tags,
                    "source_type": h.summary.source_type,
                })
            })
            .collect();

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string()),
        ))
    }
}

struct SkillLoadTool {
    skills: SkillService,
}

#[derive(Deserialize)]
struct LoadArgs {
    skill: String,
}

#[async_trait]
impl ToolHandler for SkillLoadTool {
    fn name(&self) -> &str {
        "skill_load"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: LoadArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let scope = SkillLoadScope::Task(ctx.task_id.clone());
        let payload = self
            .skills
            .load_skill(&scope, &ctx.agent_id, &parsed.skill, &ctx.correlation_id)
            .await?;

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

struct SkillUnloadTool {
    skills: SkillService,
}

#[derive(Deserialize)]
struct UnloadArgs {
    skill: String,
}

#[async_trait]
impl ToolHandler for SkillUnloadTool {
    fn name(&self) -> &str {
        "skill_unload"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: UnloadArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let mut unloaded = self
            .skills
            .unload_skill(
                &SkillLoadScope::Task(ctx.task_id.clone()),
                &parsed.skill,
                &ctx.correlation_id,
            )
            .await?;

        if let Some(ref sid) = ctx.session_id {
            unloaded |= self
                .skills
                .unload_skill(
                    &SkillLoadScope::Session(sid.clone()),
                    &parsed.skill,
                    &ctx.correlation_id,
                )
                .await?;
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "skill": parsed.skill,
                "unloaded": unloaded,
            })
            .to_string(),
        ))
    }
}

struct SkillReadResourceTool {
    skills: SkillService,
}

#[derive(Deserialize)]
struct ReadResourceArgs {
    skill: String,
    path: String,
    max_bytes: Option<usize>,
}

#[async_trait]
impl ToolHandler for SkillReadResourceTool {
    fn name(&self) -> &str {
        "skill_read_resource"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ReadResourceArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let resource = self
            .skills
            .read_skill_resource(
                &ctx.agent_id,
                &parsed.skill,
                &parsed.path,
                parsed.max_bytes,
                &ctx.correlation_id,
            )
            .await?;

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&resource).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}
