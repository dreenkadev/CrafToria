use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::runtime::{PlanningMode, SteerAction, SubmitSessionMessageInput};
use crate::agent::session::{CreateSessionInput, UpdateSessionInput};
use crate::api::extractors::{
    AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::api::multimodal::{MediaSourceFields, resolve_api_media_source};
use crate::contracts::format_file_reference_spec;
use crate::core::error::CraftoriaError;
use crate::core::types::SessionStatus;
use crate::multimodal::{DocumentExtractOptions, TranscribeAudioInput};
use crate::providers::RequiredCapabilities;

#[derive(Deserialize)]
pub struct ListSessionsQuery {
    pub workspace_id: Option<String>,
    pub status: Option<SessionStatus>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_sessions(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListSessionsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "sessions:read", "sessions", &ctx).await {
        return resp;
    }
    match state
        .sessions
        .list(
            q.workspace_id.as_deref(),
            q.status,
            q.cursor.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
    {
        Ok((items, next_cursor)) => {
            ok_paged_json(items, ctx.request_id, next_cursor).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateSessionInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "sessions:write", "sessions", &ctx).await {
        return resp;
    }
    match state.sessions.create(body, &ctx.correlation_id).await {
        Ok(session) => (StatusCode::CREATED, ok_json(session, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:read",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.get(&id).await {
        Ok(session) => ok_json(session, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateSessionInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.update(&id, body).await {
        Ok(session) => ok_json(session, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListMessagesQuery {
    pub cursor: Option<i64>,
    pub limit: Option<usize>,
}

pub async fn list_messages(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ListMessagesQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:read",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .history
        .list_messages(&id, q.cursor, q.limit.unwrap_or(50))
        .await
    {
        Ok((items, next_cursor)) => {
            ok_paged_json(items, ctx.request_id, next_cursor.map(|c| c.to_string())).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct AttachmentInput {
    #[serde(rename = "type")]
    pub kind: String,
    pub path: Option<String>,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub mime_type: Option<String>,
    pub url: Option<String>,
    pub data_base64: Option<String>,
    pub artifact_id: Option<String>,
    pub filename: Option<String>,
    pub duration_secs: Option<u64>,
    pub transcribe: Option<bool>,
    pub language: Option<String>,
    pub max_chars: Option<usize>,
    pub max_pages: Option<usize>,
}

#[derive(Deserialize)]
pub struct PostMessageBody {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub planning_mode: PlanningMode,
    #[serde(default)]
    pub tts: bool,
    pub tts_voice: Option<String>,
    pub tts_format: Option<String>,
    pub tts_model_id: Option<String>,
}

pub async fn post_message(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<PostMessageBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get(&format!("msg:{id}"), idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let session = match state.sessions.get(&id).await {
        Ok(s) => s,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    let agent_info = state
        .agents
        .get_agent(&session.agent_id)
        .await
        .ok()
        .flatten();
    let role_info = match &agent_info {
        Some(ag) => state.agents.get_role(&ag.role_id).await.ok().flatten(),
        None => None,
    };

    let mut file_refs = Vec::new();
    let mut media = Vec::new();
    let mut media_meta: Vec<serde_json::Value> = Vec::new();
    let mut extra_prompt_blocks: Vec<String> = Vec::new();
    let mut has_image_input = false;
    let mut has_audio_input = false;

    for att in body.attachments {
        let kind = att.kind.clone();
        match kind.as_str() {
            "file_ref" => {
                if let Some(p) = att.path {
                    match format_file_reference_spec(&p, att.start_line, att.end_line) {
                        Ok(spec) => file_refs.push(spec),
                        Err(e) => return api_err(&state, e, &ctx.request_id),
                    }
                } else {
                    return api_err(
                        &state,
                        CraftoriaError::validation("INVALID_ATTACHMENT", "file_ref missing path"),
                        &ctx.request_id,
                    );
                }
            }
            "image" => {
                let src = match resolve_api_media_source(
                    MediaSourceFields {
                        workspace_id: session.workspace_id.clone(),
                        workspace_path: att.path,
                        artifact_id: att.artifact_id,
                        data_or_url: att.url,
                        data_base64: att.data_base64,
                        mime_type: att.mime_type,
                        filename: att.filename,
                        duration_secs: None,
                    },
                    session.workspace_id.as_deref(),
                ) {
                    Ok(s) => s,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                };
                match state.multimodal.prepare_image(src).await {
                    Ok(prep) => {
                        has_image_input = true;
                        media_meta.push(serde_json::json!({
                            "type": "image",
                            "source_name": prep.source_name,
                            "mime_type": prep.mime_type,
                            "width": prep.width,
                            "height": prep.height,
                            "byte_length": prep.byte_length,
                            "sha256": prep.sha256,
                        }));
                        media.push(prep.attachment);
                    }
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                }
            }
            "audio" => {
                let src = match resolve_api_media_source(
                    MediaSourceFields {
                        workspace_id: session.workspace_id.clone(),
                        workspace_path: att.path,
                        artifact_id: att.artifact_id,
                        data_or_url: att.url,
                        data_base64: att.data_base64,
                        mime_type: att.mime_type,
                        filename: att.filename,
                        duration_secs: att.duration_secs,
                    },
                    session.workspace_id.as_deref(),
                ) {
                    Ok(s) => s,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                };
                let prep = match state.multimodal.prepare_audio(src).await {
                    Ok(p) => p,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                };

                let agent_pref = agent_info
                    .as_ref()
                    .and_then(|a| a.preferred_model_id.as_deref());
                let role_def = role_info
                    .as_ref()
                    .and_then(|r| r.default_model_id.as_deref());
                let target_model_id = body.model_id.as_deref().or(agent_pref).or(role_def);
                let target_supports_audio = match target_model_id {
                    Some(mid) => state
                        .providers_registry
                        .get_model(mid)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|m| m.enabled && m.supports_audio),
                    None => false,
                };
                let any_audio_model = state
                    .multimodal
                    .has_capable_model(
                        body.model_id.as_deref(),
                        agent_pref,
                        role_def,
                        &RequiredCapabilities {
                            audio: true,
                            ..Default::default()
                        },
                    )
                    .await;
                let any_stt_model = state
                    .multimodal
                    .has_capable_model(
                        None,
                        None,
                        None,
                        &RequiredCapabilities {
                            stt: true,
                            ..Default::default()
                        },
                    )
                    .await;

                // Route through J5 STT whenever requested, target LLM isn't audio-capable and STT exists,
                // or no native audio model exists cleanly (`FR-J4-002`, `J5` §2).
                let should_transcribe =
                    att.transcribe == Some(true) || (any_stt_model && !target_supports_audio);
                if should_transcribe {
                    let stt_res = state
                        .multimodal
                        .transcribe_audio(TranscribeAudioInput {
                            source: crate::multimodal::MediaSource::RawBytes {
                                bytes: prep.bytes,
                                mime_type: Some(prep.mime_type.clone()),
                                filename: Some(prep.source_name.clone()),
                                duration_secs: prep.duration_secs,
                            },
                            language: att.language,
                            prompt: None,
                            explicit_model_id: None,
                            task_id: None,
                            session_id: Some(id.clone()),
                            agent_id: Some(session.agent_id.clone()),
                            workspace_id: session.workspace_id.clone(),
                            untrusted: false,
                            correlation_id: ctx.correlation_id.clone(),
                        })
                        .await;
                    match stt_res {
                        Ok(tr) => {
                            media_meta.push(serde_json::json!({
                                "type": "audio",
                                "transcribed": true,
                                "transcript": tr.text,
                                "language": tr.language,
                                "mime_type": prep.mime_type,
                                "byte_length": prep.byte_length,
                                "sha256": prep.sha256,
                            }));
                            extra_prompt_blocks.push(format!(
                                "[Audio Transcript ({})]\n{}",
                                prep.source_name, tr.untrusted_wrapped_text
                            ));
                        }
                        Err(e) => return api_err(&state, e, &ctx.request_id),
                    }
                } else if any_audio_model {
                    has_audio_input = true;
                    media_meta.push(serde_json::json!({
                        "type": "audio",
                        "transcribed": false,
                        "mime_type": prep.mime_type,
                        "duration_secs": prep.duration_secs,
                        "byte_length": prep.byte_length,
                        "sha256": prep.sha256,
                    }));
                    media.push(prep.attachment);
                } else {
                    return api_err(
                        &state,
                        CraftoriaError::validation(
                            "CAPABILITY_MISMATCH",
                            "no audio-capable LLM or STT provider is configured for audio input",
                        ),
                        &ctx.request_id,
                    );
                }
            }
            "document" => {
                let src = match resolve_api_media_source(
                    MediaSourceFields {
                        workspace_id: session.workspace_id.clone(),
                        workspace_path: att.path,
                        artifact_id: att.artifact_id,
                        data_or_url: att.url,
                        data_base64: att.data_base64,
                        mime_type: att.mime_type,
                        filename: att.filename,
                        duration_secs: None,
                    },
                    session.workspace_id.as_deref(),
                ) {
                    Ok(s) => s,
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                };
                match state
                    .multimodal
                    .extract_document(
                        src,
                        DocumentExtractOptions {
                            max_chars: att.max_chars,
                            max_pages: att.max_pages,
                        },
                        Some(&session.agent_id),
                        &ctx.correlation_id,
                    )
                    .await
                {
                    Ok(doc) => {
                        media_meta.push(serde_json::json!({
                            "type": "document",
                            "format": doc.format,
                            "mime_type": doc.mime_type,
                            "source_name": doc.source_name,
                            "byte_length": doc.byte_length,
                            "sha256": doc.sha256,
                            "truncated": doc.truncated,
                            "metadata": doc.metadata,
                        }));
                        extra_prompt_blocks.push(format!(
                            "[Attached Document: {}]\n{}",
                            doc.source_name, doc.untrusted_wrapped_text
                        ));
                    }
                    Err(e) => return api_err(&state, e, &ctx.request_id),
                }
            }
            other => {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "UNSUPPORTED_ATTACHMENT",
                        format!("unsupported attachment type '{other}'"),
                    ),
                    &ctx.request_id,
                );
            }
        }
    }

    if has_image_input {
        let agent_pref = agent_info
            .as_ref()
            .and_then(|a| a.preferred_model_id.as_deref());
        let role_def = role_info
            .as_ref()
            .and_then(|r| r.default_model_id.as_deref());
        if !state
            .multimodal
            .has_capable_model(
                body.model_id.as_deref(),
                agent_pref,
                role_def,
                &RequiredCapabilities {
                    vision: true,
                    ..Default::default()
                },
            )
            .await
        {
            return api_err(
                &state,
                CraftoriaError::validation(
                    "CAPABILITY_MISMATCH",
                    "no enabled model supports vision/image inputs",
                ),
                &ctx.request_id,
            );
        }
    }
    let _ = has_audio_input;

    let display_content = if body.content.trim().is_empty() && !extra_prompt_blocks.is_empty() {
        extra_prompt_blocks.join("\n\n")
    } else {
        body.content.clone()
    };
    let task_prompt_override = if extra_prompt_blocks.is_empty() {
        None
    } else if body.content.trim().is_empty() {
        Some(extra_prompt_blocks.join("\n\n"))
    } else {
        Some(format!(
            "{}\n\n{}",
            body.content.trim(),
            extra_prompt_blocks.join("\n\n")
        ))
    };
    let user_metadata = if body.tts {
        Some(serde_json::json!({
            "tts": {
                "enabled": true,
                "voice": body.tts_voice,
                "format": body.tts_format,
                "model_id": body.tts_model_id,
            }
        }))
    } else {
        None
    };

    match state
        .runtime
        .submit_session_message_with_multimodal(
            SubmitSessionMessageInput {
                session_id: id.clone(),
                content: display_content,
                file_refs,
                attachments: media,
                explicit_model_id: body.model_id,
                planning_mode: body.planning_mode,
                correlation_id: ctx.correlation_id.clone(),
            },
            task_prompt_override,
            if media_meta.is_empty() {
                None
            } else {
                Some(media_meta)
            },
            user_metadata,
        )
        .await
    {
        Ok((message_id, task)) => {
            let payload = serde_json::json!({
                "data": {
                    "message_id": message_id,
                    "task_id": task.id,
                    "status": task.status.as_str(),
                },
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    &format!("msg:{id}"),
                    idem_key,
                    StatusCode::ACCEPTED,
                    payload.clone(),
                );
            }
            (StatusCode::ACCEPTED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct SteerBody {
    pub action: SteerAction,
    pub content: Option<String>,
}

pub async fn steer_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<SteerBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .runtime
        .steer_session(&id, body.action, body.content, &ctx.correlation_id)
        .await
    {
        Ok(task) => ok_json(
            serde_json::json!({
                "session_id": id,
                "task_id": task.id,
                "status": task.status.as_str(),
            }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
