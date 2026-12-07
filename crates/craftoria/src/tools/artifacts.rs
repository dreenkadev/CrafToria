use async_trait::async_trait;
use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::workspace::{ArtifactService, CreateArtifactInput};

pub struct SaveArtifactTool {
    pub artifacts: ArtifactService,
}

#[derive(Deserialize)]
struct SaveArtifactArgs {
    filename: String,
    content: Option<String>,
    source_workspace_path: Option<String>,
    mime_type: Option<String>,
    title: Option<String>,
    description: Option<String>,
}

#[async_trait]
impl ToolHandler for SaveArtifactTool {
    fn name(&self) -> &str {
        "save_artifact"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: SaveArtifactArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let record = match (parsed.content, parsed.source_workspace_path) {
            (Some(text), None) => {
                self.artifacts
                    .create_artifact(CreateArtifactInput {
                        task_id: Some(ctx.task_id.clone()),
                        session_id: ctx.session_id.clone(),
                        workspace_id: ctx.workspace_id.clone(),
                        filename: parsed.filename,
                        mime_type: parsed.mime_type,
                        content_bytes: text.into_bytes(),
                        title: parsed.title,
                        description: parsed.description,
                        correlation_id: ctx.correlation_id.clone(),
                    })
                    .await?
            }
            (None, Some(src_rel)) => {
                let ws_id = ctx.workspace_id.as_deref().ok_or_else(|| {
                    CraftoriaError::forbidden(
                        "NO_WORKSPACE_ASSIGNED",
                        "source_workspace_path requires an assigned workspace",
                    )
                })?;
                self.artifacts
                    .create_from_workspace_file(crate::workspace::CreateWorkspaceArtifactInput {
                        workspace_id: ws_id.to_string(),
                        rel_path: src_rel,
                        filename_override: Some(parsed.filename),
                        mime_type: parsed.mime_type,
                        task_id: Some(ctx.task_id.clone()),
                        session_id: ctx.session_id.clone(),
                        title: parsed.title,
                        description: parsed.description,
                        correlation_id: ctx.correlation_id.clone(),
                    })
                    .await?
            }
            (Some(_), Some(_)) => {
                return Err(CraftoriaError::validation(
                    "INVALID_TOOL_ARGS",
                    "specify either 'content' or 'source_workspace_path', not both",
                ));
            }
            (None, None) => {
                return Err(CraftoriaError::validation(
                    "INVALID_TOOL_ARGS",
                    "save_artifact requires either 'content' or 'source_workspace_path'",
                ));
            }
        };

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&record).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}
