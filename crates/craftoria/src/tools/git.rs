use async_trait::async_trait;
use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::tools::filesystem::require_workspace_root;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::workspace::GitService;

fn require_ws_id(ctx: &ToolContext, tool: &str) -> Result<String> {
    let _ = require_workspace_root(ctx)?;
    ctx.workspace_id.clone().ok_or_else(|| {
        CraftoriaError::forbidden(
            "NO_WORKSPACE_ASSIGNED",
            format!("{tool} requires an assigned workspace"),
        )
    })
}

pub struct GitStatusTool {
    pub git: GitService,
}

#[async_trait]
impl ToolHandler for GitStatusTool {
    fn name(&self) -> &str {
        "git_status"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        _args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let ws_id = require_ws_id(ctx, "git_status")?;
        let status = self.git.status(&ws_id, &ctx.task_id, &ctx.agent_id).await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&status).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

pub struct GitDiffTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitDiffArgs {
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    paths: Vec<String>,
}

#[async_trait]
impl ToolHandler for GitDiffTool {
    fn name(&self) -> &str {
        "git_diff"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitDiffArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_diff")?;
        let diff = self
            .git
            .diff(
                &ws_id,
                &ctx.task_id,
                &ctx.agent_id,
                parsed.staged,
                &parsed.paths,
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "staged": parsed.staged, "diff": diff }).to_string(),
        ))
    }
}

pub struct GitLogTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitLogArgs {
    #[serde(default = "default_log_limit")]
    limit: usize,
    branch: Option<String>,
    path: Option<String>,
}

fn default_log_limit() -> usize {
    20
}

#[async_trait]
impl ToolHandler for GitLogTool {
    fn name(&self) -> &str {
        "git_log"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitLogArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_log")?;
        let entries = self
            .git
            .log(
                &ws_id,
                &ctx.task_id,
                &ctx.agent_id,
                parsed.limit,
                parsed.branch.as_deref(),
                parsed.path.as_deref(),
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
        ))
    }
}

pub struct GitBranchTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitBranchArgs {
    action: String,
    name: Option<String>,
    start_point: Option<String>,
    #[serde(default = "default_true")]
    checkout: bool,
    #[serde(default)]
    force: bool,
}

fn default_true() -> bool {
    true
}

#[async_trait]
impl ToolHandler for GitBranchTool {
    fn name(&self) -> &str {
        "git_branch"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitBranchArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_branch")?;

        match parsed.action.as_str() {
            "list" => {
                let branches = self
                    .git
                    .list_branches(&ws_id, &ctx.task_id, &ctx.agent_id)
                    .await?;
                Ok(ToolHandlerOutput::text(
                    serde_json::to_string_pretty(&branches).unwrap_or_else(|_| "[]".to_string()),
                ))
            }
            "create" => {
                let name = parsed.name.as_deref().ok_or_else(|| {
                    CraftoriaError::validation("INVALID_TOOL_ARGS", "branch 'name' is required")
                })?;
                let created = self
                    .git
                    .create_branch(
                        &ws_id,
                        &ctx.task_id,
                        &ctx.agent_id,
                        name,
                        parsed.start_point.as_deref(),
                        parsed.checkout,
                    )
                    .await?;
                Ok(ToolHandlerOutput::text(
                    serde_json::json!({
                        "status": "branch_created",
                        "branch": created,
                        "checked_out": parsed.checkout,
                    })
                    .to_string(),
                ))
            }
            "checkout" => {
                let name = parsed.name.as_deref().ok_or_else(|| {
                    CraftoriaError::validation("INVALID_TOOL_ARGS", "branch 'name' is required")
                })?;
                let active = self
                    .git
                    .checkout_branch(&ws_id, &ctx.task_id, &ctx.agent_id, name)
                    .await?;
                Ok(ToolHandlerOutput::text(
                    serde_json::json!({ "status": "checked_out", "branch": active }).to_string(),
                ))
            }
            "delete" => {
                let name = parsed.name.as_deref().ok_or_else(|| {
                    CraftoriaError::validation("INVALID_TOOL_ARGS", "branch 'name' is required")
                })?;
                self.git
                    .delete_branch(
                        &ws_id,
                        &ctx.task_id,
                        &ctx.agent_id,
                        name,
                        parsed.force,
                        &ctx.correlation_id,
                    )
                    .await?;
                Ok(ToolHandlerOutput::text(
                    serde_json::json!({ "status": "branch_deleted", "branch": name }).to_string(),
                ))
            }
            other => Err(CraftoriaError::validation(
                "INVALID_TOOL_ARGS",
                format!("unsupported git_branch action '{other}'"),
            )),
        }
    }
}

pub struct GitStageTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitStageArgs {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    all: bool,
}

#[async_trait]
impl ToolHandler for GitStageTool {
    fn name(&self) -> &str {
        "git_stage"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitStageArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_stage")?;
        let staged = self
            .git
            .stage(
                &ws_id,
                &ctx.task_id,
                &ctx.agent_id,
                &parsed.paths,
                parsed.all,
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "staged", "paths": staged }).to_string(),
        ))
    }
}

pub struct GitCommitTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitCommitArgs {
    message: String,
    author_name: Option<String>,
    author_email: Option<String>,
}

#[async_trait]
impl ToolHandler for GitCommitTool {
    fn name(&self) -> &str {
        "git_commit"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitCommitArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_commit")?;
        let hash = self
            .git
            .commit(
                &ws_id,
                &ctx.task_id,
                &ctx.agent_id,
                &parsed.message,
                parsed.author_name.as_deref(),
                parsed.author_email.as_deref(),
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "committed", "commit_hash": hash }).to_string(),
        ))
    }
}

pub struct GitPushTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitPushArgs {
    remote: Option<String>,
    branch: Option<String>,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    set_upstream: bool,
}

#[async_trait]
impl ToolHandler for GitPushTool {
    fn name(&self) -> &str {
        "git_push"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitPushArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_push")?;
        let out = self
            .git
            .push(crate::workspace::GitPushInput {
                workspace_id: &ws_id,
                task_id: &ctx.task_id,
                agent_id: &ctx.agent_id,
                remote: parsed.remote.as_deref(),
                branch: parsed.branch.as_deref(),
                force: parsed.force,
                set_upstream: parsed.set_upstream,
                correlation_id: &ctx.correlation_id,
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "pushed", "output": out }).to_string(),
        ))
    }
}

pub struct GitResetTool {
    pub git: GitService,
}

#[derive(Deserialize)]
struct GitResetArgs {
    mode: String,
    target: Option<String>,
}

#[async_trait]
impl ToolHandler for GitResetTool {
    fn name(&self) -> &str {
        "git_reset"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GitResetArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let ws_id = require_ws_id(ctx, "git_reset")?;
        let out = self
            .git
            .reset(
                &ws_id,
                &ctx.task_id,
                &ctx.agent_id,
                &parsed.mode,
                parsed.target.as_deref(),
                &ctx.correlation_id,
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "reset", "mode": parsed.mode, "output": out })
                .to_string(),
        ))
    }
}
