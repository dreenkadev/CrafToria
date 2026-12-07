use async_trait::async_trait;
use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::tools::filesystem::require_workspace_root;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::workspace::{PatchInput, PatchService, StructuredFilePatch};

pub struct PatchFileTool {
    pub patches: PatchService,
}

#[derive(Deserialize)]
struct PatchFileArgs {
    path: Option<String>,
    patch: Option<String>,
    files: Option<Vec<StructuredFilePatch>>,
    #[serde(default)]
    dry_run: bool,
}

#[async_trait]
impl ToolHandler for PatchFileTool {
    fn name(&self) -> &str {
        "patch_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: PatchFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let _ = require_workspace_root(ctx)?;
        let ws_id = ctx.workspace_id.as_deref().ok_or_else(|| {
            CraftoriaError::forbidden(
                "NO_WORKSPACE_ASSIGNED",
                "patch_file requires an assigned workspace",
            )
        })?;

        let input = match (parsed.patch, parsed.files) {
            (Some(patch), None) => PatchInput::Unified {
                patch,
                fallback_path: parsed.path,
            },
            (None, Some(files)) => PatchInput::Structured { files },
            (Some(_), Some(_)) => {
                return Err(CraftoriaError::validation(
                    "INVALID_TOOL_ARGS",
                    "specify either 'patch' or 'files', not both",
                ));
            }
            (None, None) => {
                return Err(CraftoriaError::validation(
                    "INVALID_TOOL_ARGS",
                    "patch_file requires either 'patch' or 'files'",
                ));
            }
        };

        if parsed.dry_run {
            let preview = self.patches.preview_patch(ws_id, input).await?;
            return Ok(ToolHandlerOutput::text(
                serde_json::to_string_pretty(&preview).unwrap_or_else(|_| "{}".to_string()),
            ));
        }

        let outcome = self
            .patches
            .apply_patch(ws_id, Some(&ctx.task_id), input, &ctx.correlation_id)
            .await?;

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&outcome).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}
