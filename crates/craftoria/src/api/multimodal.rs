use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::{CraftoriaError, Result};
use crate::multimodal::{
    AnalyzeImageInput, DocumentExtractOptions, GenerateImageInput, MediaSource,
    SynthesizeSpeechInput, TranscribeAudioInput,
};

#[derive(Deserialize)]
pub struct MediaSourceFields {
    pub workspace_id: Option<String>,
    pub workspace_path: Option<String>,
    pub artifact_id: Option<String>,
    pub data_or_url: Option<String>,
    pub data_base64: Option<String>,
    pub mime_type: Option<String>,
    pub filename: Option<String>,
    pub duration_secs: Option<u64>,
}

pub(crate) fn resolve_api_media_source(
    fields: MediaSourceFields,
    fallback_workspace_id: Option<&str>,
) -> Result<MediaSource> {
    if let Some(artifact_id) = fields.artifact_id.filter(|s| !s.trim().is_empty()) {
        return Ok(MediaSource::Artifact { artifact_id });
    }
    if let Some(path) = fields.workspace_path.filter(|s| !s.trim().is_empty()) {
        let ws_id = fields
            .workspace_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(fallback_workspace_id)
            .ok_or_else(|| {
                CraftoriaError::validation(
                    "MISSING_WORKSPACE_ID",
                    "workspace_id is required when referencing workspace_path",
                )
            })?;
        return Ok(MediaSource::WorkspaceFile {
            workspace_id: ws_id.to_string(),
            path,
        });
    }
    if let Some(inline) = fields
        .data_base64
        .or(fields.data_or_url)
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(MediaSource::Inline {
            data_or_url: inline,
            mime_type: fields.mime_type,
            filename: fields.filename,
            duration_secs: fields.duration_secs,
        });
    }
    Err(CraftoriaError::bad_request(
        "INVALID_MEDIA_SOURCE",
        "provide one of 'artifact_id', 'workspace_path', 'data_base64', or 'data_or_url'",
    ))
}

#[derive(Deserialize)]
pub struct VisionAnalyzeBody {
    pub prompt: String,
    pub model_id: Option<String>,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
    pub untrusted: Option<bool>,
    #[serde(flatten)]
    pub source: MediaSourceFields,
}

#[derive(Deserialize)]
pub struct GenerateImageBody {
    pub prompt: String,
    pub size: Option<String>,
    pub style: Option<String>,
    pub filename: Option<String>,
    pub model_id: Option<String>,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
pub struct TranscribeAudioBody {
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub model_id: Option<String>,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
    pub untrusted: Option<bool>,
    #[serde(flatten)]
    pub source: MediaSourceFields,
}

#[derive(Deserialize)]
pub struct SpeechSynthesizeBody {
    pub text: String,
    pub voice: Option<String>,
    pub format: Option<String>,
    pub filename: Option<String>,
    pub model_id: Option<String>,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
    pub title: Option<String>,
}

#[derive(Deserialize)]
pub struct ExtractDocumentBody {
    pub max_chars: Option<usize>,
    pub max_pages: Option<usize>,
    #[serde(flatten)]
    pub source: MediaSourceFields,
}

/// `POST /api/v1/media/vision/analyze` (`J1`, `J2`)
pub async fn analyze_vision(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<VisionAnalyzeBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:write", "media:vision", &ctx).await {
        return resp;
    }
    let ws_id = body.source.workspace_id.clone();
    let source = match resolve_api_media_source(body.source, ws_id.as_deref()) {
        Ok(s) => s,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    match state
        .multimodal
        .analyze_image(AnalyzeImageInput {
            source,
            prompt: body.prompt,
            explicit_model_id: body.model_id,
            task_id: body.task_id,
            session_id: body.session_id,
            agent_id: None,
            workspace_id: ws_id,
            untrusted: body.untrusted.unwrap_or(true),
            correlation_id: ctx.correlation_id,
        })
        .await
    {
        Ok(out) => ok_json(out, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/media/images/generate` (`J3`, `G5`, `K5`)
pub async fn generate_image(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<GenerateImageBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "artifacts:write", "media:images", &ctx).await {
        return resp;
    }
    match state
        .multimodal
        .generate_image(GenerateImageInput {
            prompt: body.prompt,
            size: body.size,
            style: body.style,
            filename: body.filename,
            explicit_model_id: body.model_id,
            task_id: body.task_id,
            session_id: body.session_id,
            agent_id: None,
            workspace_id: body.workspace_id,
            title: body.title,
            description: body.description,
            correlation_id: ctx.correlation_id,
        })
        .await
    {
        Ok(out) => (StatusCode::CREATED, ok_json(out, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/media/audio/transcribe` (`J4`, `J5`)
pub async fn transcribe_audio(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<TranscribeAudioBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:write", "media:stt", &ctx).await {
        return resp;
    }
    let ws_id = body.source.workspace_id.clone();
    let source = match resolve_api_media_source(body.source, ws_id.as_deref()) {
        Ok(s) => s,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    match state
        .multimodal
        .transcribe_audio(TranscribeAudioInput {
            source,
            language: body.language,
            prompt: body.prompt,
            explicit_model_id: body.model_id,
            task_id: body.task_id,
            session_id: body.session_id,
            agent_id: None,
            workspace_id: ws_id,
            untrusted: body.untrusted.unwrap_or(true),
            correlation_id: ctx.correlation_id,
        })
        .await
    {
        Ok(out) => ok_json(out, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/media/audio/speech` (`J6`, `G5`, `K5`)
pub async fn synthesize_speech(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<SpeechSynthesizeBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "artifacts:write", "media:tts", &ctx).await {
        return resp;
    }
    match state
        .multimodal
        .synthesize_speech(SynthesizeSpeechInput {
            text: body.text,
            voice: body.voice,
            format: body.format,
            filename: body.filename,
            explicit_model_id: body.model_id,
            task_id: body.task_id,
            session_id: body.session_id,
            agent_id: None,
            workspace_id: body.workspace_id,
            title: body.title,
            correlation_id: ctx.correlation_id,
        })
        .await
    {
        Ok(out) => (StatusCode::CREATED, ok_json(out, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/media/documents/extract` (`J7`, `I6`, `I10`)
pub async fn extract_document(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<ExtractDocumentBody>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "workspaces:read", "media:documents", &ctx).await
    {
        return resp;
    }
    let source = match resolve_api_media_source(body.source, None) {
        Ok(s) => s,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    match state
        .multimodal
        .extract_document(
            source,
            DocumentExtractOptions {
                max_chars: body.max_chars,
                max_pages: body.max_pages,
            },
            None,
            &ctx.correlation_id,
        )
        .await
    {
        Ok(out) => ok_json(out, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
