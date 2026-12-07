use async_trait::async_trait;
use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::multimodal::{
    AnalyzeImageInput, DocumentExtractOptions, GenerateImageInput, MediaSource, MultimodalService,
    SynthesizeSpeechInput, TranscribeAudioInput,
};
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};

pub fn register_category_j_tools(registry: &ToolRegistry, multimodal: &MultimodalService) {
    registry.register_handler(std::sync::Arc::new(AnalyzeImageTool {
        multimodal: multimodal.clone(),
    }));
    registry.register_handler(std::sync::Arc::new(GenerateImageTool {
        multimodal: multimodal.clone(),
    }));
    registry.register_handler(std::sync::Arc::new(TranscribeAudioTool {
        multimodal: multimodal.clone(),
    }));
    registry.register_handler(std::sync::Arc::new(TextToSpeechTool {
        multimodal: multimodal.clone(),
    }));
    registry.register_handler(std::sync::Arc::new(ProcessDocumentTool {
        multimodal: multimodal.clone(),
    }));
}

fn resolve_media_source(
    ctx: &ToolContext,
    workspace_path: Option<String>,
    artifact_id: Option<String>,
) -> Result<MediaSource> {
    match (workspace_path, artifact_id) {
        (Some(path), None) => {
            let ws_id = ctx.workspace_id.as_deref().ok_or_else(|| {
                CraftoriaError::forbidden(
                    "NO_WORKSPACE_ASSIGNED",
                    "workspace_path requires an assigned workspace",
                )
            })?;
            Ok(MediaSource::WorkspaceFile {
                workspace_id: ws_id.to_string(),
                path,
            })
        }
        (None, Some(id)) => Ok(MediaSource::Artifact { artifact_id: id }),
        (Some(_), Some(_)) => Err(CraftoriaError::validation(
            "INVALID_TOOL_ARGS",
            "specify either 'workspace_path' or 'artifact_id', not both",
        )),
        (None, None) => Err(CraftoriaError::validation(
            "INVALID_TOOL_ARGS",
            "specify either 'workspace_path' or 'artifact_id'",
        )),
    }
}

pub struct AnalyzeImageTool {
    pub multimodal: MultimodalService,
}

#[derive(Deserialize)]
struct AnalyzeImageArgs {
    prompt: String,
    workspace_path: Option<String>,
    artifact_id: Option<String>,
    model_id: Option<String>,
    untrusted: Option<bool>,
}

#[async_trait]
impl ToolHandler for AnalyzeImageTool {
    fn name(&self) -> &str {
        "analyze_image"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: AnalyzeImageArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let source = resolve_media_source(ctx, parsed.workspace_path, parsed.artifact_id)?;
        let out = self
            .multimodal
            .analyze_image(AnalyzeImageInput {
                source,
                prompt: parsed.prompt,
                explicit_model_id: parsed.model_id,
                task_id: Some(ctx.task_id.clone()),
                session_id: ctx.session_id.clone(),
                agent_id: Some(ctx.agent_id.clone()),
                workspace_id: ctx.workspace_id.clone(),
                untrusted: parsed.untrusted.unwrap_or(true),
                correlation_id: ctx.correlation_id.clone(),
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&out).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

pub struct GenerateImageTool {
    pub multimodal: MultimodalService,
}

#[derive(Deserialize)]
struct GenerateImageArgs {
    prompt: String,
    size: Option<String>,
    style: Option<String>,
    filename: Option<String>,
    model_id: Option<String>,
    title: Option<String>,
    description: Option<String>,
}

#[async_trait]
impl ToolHandler for GenerateImageTool {
    fn name(&self) -> &str {
        "generate_image"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: GenerateImageArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let out = self
            .multimodal
            .generate_image(GenerateImageInput {
                prompt: parsed.prompt,
                size: parsed.size,
                style: parsed.style,
                filename: parsed.filename,
                explicit_model_id: parsed.model_id,
                task_id: Some(ctx.task_id.clone()),
                session_id: ctx.session_id.clone(),
                agent_id: Some(ctx.agent_id.clone()),
                workspace_id: ctx.workspace_id.clone(),
                title: parsed.title,
                description: parsed.description,
                correlation_id: ctx.correlation_id.clone(),
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&out).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

pub struct TranscribeAudioTool {
    pub multimodal: MultimodalService,
}

#[derive(Deserialize)]
struct TranscribeAudioArgs {
    workspace_path: Option<String>,
    artifact_id: Option<String>,
    language: Option<String>,
    prompt: Option<String>,
    model_id: Option<String>,
}

#[async_trait]
impl ToolHandler for TranscribeAudioTool {
    fn name(&self) -> &str {
        "transcribe_audio"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: TranscribeAudioArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let source = resolve_media_source(ctx, parsed.workspace_path, parsed.artifact_id)?;
        let out = self
            .multimodal
            .transcribe_audio(TranscribeAudioInput {
                source,
                language: parsed.language,
                prompt: parsed.prompt,
                explicit_model_id: parsed.model_id,
                task_id: Some(ctx.task_id.clone()),
                session_id: ctx.session_id.clone(),
                agent_id: Some(ctx.agent_id.clone()),
                workspace_id: ctx.workspace_id.clone(),
                untrusted: true,
                correlation_id: ctx.correlation_id.clone(),
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&out).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

pub struct TextToSpeechTool {
    pub multimodal: MultimodalService,
}

#[derive(Deserialize)]
struct TextToSpeechArgs {
    text: String,
    voice: Option<String>,
    format: Option<String>,
    filename: Option<String>,
    model_id: Option<String>,
    title: Option<String>,
}

#[async_trait]
impl ToolHandler for TextToSpeechTool {
    fn name(&self) -> &str {
        "text_to_speech"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: TextToSpeechArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let out = self
            .multimodal
            .synthesize_speech(SynthesizeSpeechInput {
                text: parsed.text,
                voice: parsed.voice,
                format: parsed.format,
                filename: parsed.filename,
                explicit_model_id: parsed.model_id,
                task_id: Some(ctx.task_id.clone()),
                session_id: ctx.session_id.clone(),
                agent_id: Some(ctx.agent_id.clone()),
                workspace_id: ctx.workspace_id.clone(),
                title: parsed.title,
                correlation_id: ctx.correlation_id.clone(),
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&out).unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

pub struct ProcessDocumentTool {
    pub multimodal: MultimodalService,
}

#[derive(Deserialize)]
struct ProcessDocumentArgs {
    workspace_path: Option<String>,
    artifact_id: Option<String>,
    max_chars: Option<usize>,
    max_pages: Option<usize>,
}

#[async_trait]
impl ToolHandler for ProcessDocumentTool {
    fn name(&self) -> &str {
        "process_document"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessDocumentArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let source = resolve_media_source(ctx, parsed.workspace_path, parsed.artifact_id)?;
        let out = self
            .multimodal
            .extract_document(
                source,
                DocumentExtractOptions {
                    max_chars: parsed.max_chars,
                    max_pages: parsed.max_pages,
                },
                Some(&ctx.agent_id),
                &ctx.correlation_id,
            )
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&serde_json::json!({
                "format": out.format,
                "mime_type": out.mime_type,
                "source_name": out.source_name,
                "byte_length": out.byte_length,
                "sha256": out.sha256,
                "truncated": out.truncated,
                "suspicious_prompt_injection_detected": out.suspicious_prompt_injection_detected,
                "metadata": out.metadata,
                "content": out.extracted_text,
            }))
            .unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}
