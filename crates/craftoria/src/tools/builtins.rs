use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;

use crate::agent::domain::{ExecutionPlan, PlanStep};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;
use crate::security::path_guard::canonicalize_in_workspace;
use crate::tools::executor::ToolControlSignal;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};

pub fn register_builtin_tools(registry: &ToolRegistry) {
    registry.register_handler(Arc::new(ReadFileTool));
    registry.register_handler(Arc::new(ListDirTool));
    registry.register_handler(Arc::new(WriteFileTool));
    registry.register_handler(Arc::new(DeleteFileTool));
    registry.register_handler(Arc::new(AskUserTool));
    registry.register_handler(Arc::new(UpdatePlanTool));
}

fn require_workspace_root(ctx: &ToolContext) -> Result<&std::path::Path> {
    ctx.workspace_root.as_deref().ok_or_else(|| {
        CraftoriaError::forbidden(
            "NO_WORKSPACE_ASSIGNED",
            "filesystem tool requires an assigned workspace",
        )
    })
}

pub struct ReadFileTool;

#[derive(Deserialize)]
struct ReadFileArgs {
    path: String,
    #[serde(default = "default_read_bytes")]
    max_bytes: usize,
}

fn default_read_bytes() -> usize {
    256 * 1024
}

#[async_trait]
impl ToolHandler for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
        let parsed: ReadFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, false)?;
        let bytes = tokio::fs::read(&safe_path).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to read file '{}': {e}", parsed.path))
        })?;
        let cap = parsed.max_bytes.min(1024 * 1024);
        let slice = if bytes.len() > cap { &bytes[..cap] } else { &bytes[..] };
        Ok(ToolHandlerOutput::text(
            String::from_utf8_lossy(slice).into_owned(),
        ))
    }
}

pub struct ListDirTool;

#[derive(Deserialize)]
struct ListDirArgs {
    #[serde(default)]
    path: String,
}

#[async_trait]
impl ToolHandler for ListDirTool {
    fn name(&self) -> &str {
        "list_dir"
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
        let parsed: ListDirArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let safe_dir = canonicalize_in_workspace(root, &parsed.path, false)?;

        let mut entries = tokio::fs::read_dir(&safe_dir).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to list directory: {e}"))
        })?;

        let mut items = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to read dir entry: {e}"))
        })? {
            let meta = entry.metadata().await.ok();
            items.push(serde_json::json!({
                "name": entry.file_name().to_string_lossy(),
                "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                "size_bytes": meta.as_ref().map(|m| m.len()).unwrap_or(0),
            }));
        }

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string()),
        ))
    }
}

pub struct WriteFileTool;

#[derive(Deserialize)]
struct WriteFileArgs {
    path: String,
    content: String,
}

#[async_trait]
impl ToolHandler for WriteFileTool {
    fn name(&self) -> &str {
        "write_file"
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
        let parsed: WriteFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, true)?;

        if let Some(parent) = safe_path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| {
                CraftoriaError::Internal(format!("failed to create parent dirs: {e}"))
            })?;
        }

        // Atomic write via sibling temp file + rename inside workspace (`SECURITY-ARCHITECTURE` 16).
        let tmp_name = format!(
            ".craftoria_tmp_{}_{}",
            safe_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file"),
            new_id()
        );
        let tmp_path = safe_path.with_file_name(tmp_name);
        tokio::fs::write(&tmp_path, parsed.content.as_bytes())
            .await
            .map_err(|e| CraftoriaError::Internal(format!("failed to write temp file: {e}")))?;

        tokio::fs::rename(&tmp_path, &safe_path)
            .await
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                CraftoriaError::Internal(format!("failed to commit file write: {e}"))
            })?;

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": "written",
                "path": parsed.path,
                "bytes": parsed.content.len()
            })
            .to_string(),
        ))
    }
}

pub struct DeleteFileTool;

#[derive(Deserialize)]
struct DeleteFileArgs {
    path: String,
}

#[async_trait]
impl ToolHandler for DeleteFileTool {
    fn name(&self) -> &str {
        "delete_file"
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
        let parsed: DeleteFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, false)?;
        tokio::fs::remove_file(&safe_path).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to delete file '{}': {e}", parsed.path))
        })?;

        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "deleted", "path": parsed.path }).to_string(),
        ))
    }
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

    async fn execute(&self, _ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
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

    async fn execute(&self, _ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput> {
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
