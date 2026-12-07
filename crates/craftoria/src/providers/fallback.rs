use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, info, info_span, warn};

use crate::core::config::ProvidersConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::types::ProviderHealth;
use crate::observability::{
    BudgetCheckOutcome, ComputeBudgetChecker, ErrorTracker, RecordErrorInput, RecordSpanInput,
    RecordUsageInput, RecoveryAction, TraceService, TraceSpanKind, TraceSpanStatus, UsageTracker,
    classify_provider_error,
};
use crate::providers::capabilities::RequiredCapabilities;
use crate::providers::retry::RetryPolicy;
use crate::providers::router::{ProviderRouter, ResolvedRouteCandidate};
use crate::providers::types::{
    AudioTranscriptionRequest, AudioTranscriptionResponse, ImageGenerationRequest,
    ImageGenerationResponse, NormalizedChatRequest, NormalizedChatResponse, ProviderError,
    SpeechSynthesisRequest, SpeechSynthesisResponse, StreamChunk, TokenUsage,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionAttemptReport {
    pub provider_id: String,
    pub model_id: String,
    pub model_name: String,
    pub attempt: u32,
    pub succeeded: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FallbackSwitchNotice {
    pub from_model_id: String,
    pub to_model_id: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct RoutedCompletionResult {
    pub provider_id: String,
    pub model_id: String,
    pub model_name: String,
    pub response: NormalizedChatResponse,
    pub attempts: Vec<ExecutionAttemptReport>,
    pub fallback_switches: Vec<FallbackSwitchNotice>,
}

#[derive(Debug, Clone)]
pub struct RoutedMediaResult<T> {
    pub provider_id: String,
    pub model_id: String,
    pub model_name: String,
    pub response: T,
}

/// Executes model calls with `F8` bounded retry, `A7` capability-compatible fallback,
/// `W42` pre-call Compute Budget enforcement, and `K5` usage persistence.
#[derive(Clone)]
pub struct ModelFallbackExecutor {
    router: ProviderRouter,
    retry_policy: RetryPolicy,
    usage_tracker: UsageTracker,
    budget_checker: ComputeBudgetChecker,
    errors: Option<ErrorTracker>,
    traces: Option<TraceService>,
}

impl ModelFallbackExecutor {
    pub fn new(
        router: ProviderRouter,
        providers_config: &ProvidersConfig,
        usage_tracker: UsageTracker,
        budget_checker: ComputeBudgetChecker,
    ) -> Self {
        Self {
            router,
            retry_policy: RetryPolicy::from(providers_config),
            usage_tracker,
            budget_checker,
            errors: None,
            traces: None,
        }
    }

    pub fn with_observability(mut self, errors: ErrorTracker, traces: TraceService) -> Self {
        self.errors = Some(errors);
        self.traces = Some(traces);
        self
    }

    pub fn router(&self) -> &ProviderRouter {
        &self.router
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute_with_fallback(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        agent_preferred_model_id: Option<&str>,
        role_default_model_id: Option<&str>,
        required: &RequiredCapabilities,
        request: NormalizedChatRequest,
        stream_tx: Option<mpsc::Sender<StreamChunk>>,
    ) -> Result<RoutedCompletionResult> {
        self.execute_with_fallback_cancellable(
            task_id,
            session_id,
            agent_id,
            workspace_id,
            correlation_id,
            explicit_model_id,
            agent_preferred_model_id,
            role_default_model_id,
            required,
            request,
            stream_tx,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute_with_fallback_cancellable(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        agent_preferred_model_id: Option<&str>,
        role_default_model_id: Option<&str>,
        required: &RequiredCapabilities,
        mut request: NormalizedChatRequest,
        stream_tx: Option<mpsc::Sender<StreamChunk>>,
        cancel: Option<CancellationToken>,
    ) -> Result<RoutedCompletionResult> {
        let mut candidates = self
            .router
            .resolve_route(
                explicit_model_id,
                agent_preferred_model_id,
                role_default_model_id,
                required,
            )
            .await?;

        let mut attempts = Vec::new();
        let mut fallback_switches = Vec::new();
        let mut last_failed_model: Option<String> = None;
        let mut last_fail_reason: Option<String> = None;

        let total_candidates = candidates.len();
        for (cand_idx, candidate) in candidates.iter_mut().enumerate() {
            if let (Some(from_id), Some(reason)) = (&last_failed_model, &last_fail_reason) {
                warn!(
                    correlation_id = %correlation_id,
                    from_model = %from_id,
                    to_model = %candidate.model.id,
                    reason = %reason,
                    "A7 model fallback triggered"
                );
                fallback_switches.push(FallbackSwitchNotice {
                    from_model_id: from_id.clone(),
                    to_model_id: candidate.model.id.clone(),
                    reason: reason.clone(),
                });
            }

            // Lazy secret resolution only for the candidate actually attempted (`F-33`).
            if candidate.call_context.api_key.is_none()
                && candidate.provider.secret_ref_id.is_some()
            {
                candidate.call_context =
                    self.router.build_call_context(&candidate.provider).await?;
            }

            let max_tries = self.retry_policy.max_retries + 1;
            for try_idx in 0..max_tries {
                // W42 Compute Budget check before every model attempt (`FR-W42-001`, `L3`).
                if let BudgetCheckOutcome::Exceeded {
                    action_on_exceed,
                    reason,
                    ..
                } = self
                    .budget_checker
                    .check(task_id.unwrap_or(""), agent_id.unwrap_or(""), workspace_id)
                    .await?
                {
                    return Err(CraftoriaError::ProviderUnavailable {
                        code: match action_on_exceed {
                            crate::observability::BudgetActionOnExceed::Pause => {
                                "COMPUTE_BUDGET_EXCEEDED_PAUSE"
                            }
                            crate::observability::BudgetActionOnExceed::Fail => {
                                "COMPUTE_BUDGET_EXCEEDED_FAIL"
                            }
                        },
                        message: reason,
                        retryable: false,
                    });
                }

                request.model_name = candidate.model.model_name.clone();
                let use_stream = request.stream && candidate.model.supports_streaming;
                let span_started_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let span_timer = Instant::now();
                let call_span = info_span!(
                    "provider.call",
                    correlation_id = %correlation_id,
                    task_id = ?task_id,
                    agent_id = ?agent_id,
                    provider_id = %candidate.provider.id,
                    model_id = %candidate.model.id,
                    model_name = %candidate.model.model_name,
                    attempt = try_idx + 1,
                );

                let emitted_any_delta =
                    std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let call_res = async {
                    match (&stream_tx, use_stream) {
                        (Some(tx), true) => {
                            let (proxy_tx, mut proxy_rx) = mpsc::channel::<StreamChunk>(64);
                            let out_tx = tx.clone();
                            let emitted_flag = emitted_any_delta.clone();
                            let fwd = tokio::spawn(async move {
                                while let Some(chunk) = proxy_rx.recv().await {
                                    if matches!(
                                        chunk,
                                        StreamChunk::TextDelta(_)
                                            | StreamChunk::ToolCallStarted { .. }
                                            | StreamChunk::ToolCallDelta { .. }
                                    ) {
                                        emitted_flag
                                            .store(true, std::sync::atomic::Ordering::SeqCst);
                                    }
                                    let _ = out_tx.send(chunk).await;
                                }
                            });
                            let res = candidate
                                .adapter
                                .stream_completion(
                                    &candidate.call_context,
                                    request.clone(),
                                    proxy_tx,
                                )
                                .await;
                            let _ = fwd.await;
                            res
                        }
                        (Some(tx), false) => {
                            // Graceful non-streaming degradation (`A8` Error Handling).
                            let res = candidate
                                .adapter
                                .chat_completion(&candidate.call_context, request.clone())
                                .await;
                            if let Ok(ref resp) = res {
                                if !resp.content.is_empty() {
                                    let _ =
                                        tx.send(StreamChunk::TextDelta(resp.content.clone())).await;
                                }
                                for tc in &resp.tool_calls {
                                    let _ = tx
                                        .send(StreamChunk::ToolCallStarted {
                                            id: tc.id.clone(),
                                            name: tc.name.clone(),
                                        })
                                        .await;
                                }
                                let _ = tx.send(StreamChunk::Usage(resp.usage)).await;
                                let _ = tx
                                    .send(StreamChunk::Done {
                                        finish_reason: resp.finish_reason.clone(),
                                    })
                                    .await;
                            }
                            res
                        }
                        (None, _) => {
                            request.stream = false;
                            candidate
                                .adapter
                                .chat_completion(&candidate.call_context, request.clone())
                                .await
                        }
                    }
                }
                .instrument(call_span)
                .await;

                let span_duration_ms = span_timer.elapsed().as_millis() as u64;
                let span_ended_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

                match call_res {
                    Ok(resp) => {
                        attempts.push(ExecutionAttemptReport {
                            provider_id: candidate.provider.id.clone(),
                            model_id: candidate.model.id.clone(),
                            model_name: candidate.model.model_name.clone(),
                            attempt: try_idx + 1,
                            succeeded: true,
                            error: None,
                        });

                        let _ = self
                            .router
                            .registry()
                            .update_health(&candidate.provider.id, ProviderHealth::Healthy)
                            .await;

                        self.record_provider_span(
                            candidate,
                            correlation_id,
                            task_id,
                            agent_id,
                            TraceSpanStatus::Ok,
                            span_started_at,
                            span_ended_at,
                            span_duration_ms,
                            try_idx + 1,
                            Some(resp.usage),
                            None,
                        )
                        .await;

                        self.usage_tracker
                            .record_usage(RecordUsageInput {
                                task_id: task_id.map(str::to_string),
                                session_id: session_id.map(str::to_string),
                                agent_id: agent_id.map(str::to_string),
                                provider_id: candidate.provider.id.clone(),
                                model_id: candidate.model.id.clone(),
                                input_tokens: resp.usage.input_tokens,
                                output_tokens: resp.usage.output_tokens,
                                is_estimated: resp.usage.is_estimated,
                                correlation_id: correlation_id.to_string(),
                            })
                            .await?;

                        info!(
                            correlation_id = %correlation_id,
                            task_id = ?task_id,
                            provider = %candidate.provider.name,
                            model = %candidate.model.model_name,
                            input_tokens = resp.usage.input_tokens,
                            output_tokens = resp.usage.output_tokens,
                            "provider call succeeded"
                        );

                        return Ok(RoutedCompletionResult {
                            provider_id: candidate.provider.id.clone(),
                            model_id: candidate.model.id.clone(),
                            model_name: candidate.model.model_name.clone(),
                            response: resp,
                            attempts,
                            fallback_switches,
                        });
                    }
                    Err(err) => {
                        let err_msg = err.to_string();
                        attempts.push(ExecutionAttemptReport {
                            provider_id: candidate.provider.id.clone(),
                            model_id: candidate.model.id.clone(),
                            model_name: candidate.model.model_name.clone(),
                            attempt: try_idx + 1,
                            succeeded: false,
                            error: Some(err_msg.clone()),
                        });

                        self.mark_provider_degraded(candidate, &err).await;
                        // Never retry or fall back to another model once partial stream tokens
                        // have already been emitted onto the live stream (`F-20`).
                        let stream_committed =
                            emitted_any_delta.load(std::sync::atomic::Ordering::SeqCst);
                        let will_retry = !stream_committed
                            && err.is_retryable()
                            && try_idx + 1 < max_tries
                            && err.is_fallback_eligible();
                        let will_fallback = !stream_committed
                            && !will_retry
                            && err.is_fallback_eligible()
                            && cand_idx + 1 < total_candidates;
                        let (rec_action, span_status) = if will_retry {
                            (RecoveryAction::Retried, TraceSpanStatus::Retried)
                        } else if will_fallback {
                            (RecoveryAction::FellBack, TraceSpanStatus::FellBack)
                        } else {
                            (RecoveryAction::Failed, TraceSpanStatus::Error)
                        };
                        self.record_provider_error_and_span(
                            candidate,
                            &err,
                            rec_action,
                            span_status,
                            task_id,
                            session_id,
                            agent_id,
                            correlation_id,
                            span_started_at,
                            span_ended_at,
                            span_duration_ms,
                            try_idx + 1,
                        )
                        .await;

                        if matches!(err, ProviderError::ContextExceeded(_)) {
                            return Err(CraftoriaError::Validation {
                                code: "CONTEXT_WINDOW_EXCEEDED",
                                message: err_msg,
                                details: serde_json::json!({ "model_id": candidate.model.id }),
                            });
                        }

                        if stream_committed {
                            return Err(CraftoriaError::ProviderUnavailable {
                                code: "STREAM_INTERRUPTED_MID_RESPONSE",
                                message: format!(
                                    "provider stream interrupted after partial output was emitted: {err_msg}"
                                ),
                                retryable: false,
                            });
                        }

                        if !err.is_fallback_eligible() {
                            return Err(CraftoriaError::ProviderUnavailable {
                                code: "PROVIDER_REQUEST_FAILED",
                                message: err_msg,
                                retryable: false,
                            });
                        }

                        if err.is_retryable() && try_idx + 1 < max_tries {
                            if !self
                                .retry_policy
                                .sleep_backoff(try_idx, err.retry_after_ms(), cancel.as_ref())
                                .await
                            {
                                return Err(CraftoriaError::ProviderUnavailable {
                                    code: "PROVIDER_RETRY_CANCELLED",
                                    message: "provider retry cancelled".into(),
                                    retryable: false,
                                });
                            }
                            continue;
                        }

                        last_failed_model = Some(candidate.model.id.clone());
                        last_fail_reason = Some(err_msg);
                        break;
                    }
                }
            }
        }

        let summary = attempts
            .iter()
            .filter_map(|a| a.error.as_ref().map(|e| format!("{}: {}", a.model_name, e)))
            .collect::<Vec<_>>()
            .join(" | ");

        Err(CraftoriaError::ProviderUnavailable {
            code: "ALL_PROVIDERS_FAILED",
            message: format!("all configured models failed: {summary}"),
            retryable: true,
        })
    }

    async fn mark_provider_degraded(
        &self,
        candidate: &ResolvedRouteCandidate,
        err: &ProviderError,
    ) {
        let health = match err {
            ProviderError::Timeout(_) | ProviderError::TransportError(_) => {
                ProviderHealth::Unreachable
            }
            _ => ProviderHealth::Degraded,
        };
        let _ = self
            .router
            .registry()
            .update_health(&candidate.provider.id, health)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_image(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        mut req: ImageGenerationRequest,
    ) -> Result<RoutedMediaResult<ImageGenerationResponse>> {
        let required = RequiredCapabilities {
            image_generation: true,
            ..Default::default()
        };
        self.execute_media_with_fallback(
            task_id,
            session_id,
            agent_id,
            workspace_id,
            correlation_id,
            explicit_model_id,
            &required,
            |cand| {
                req.model_name = cand.model.model_name.clone();
                let r = req.clone();
                let adapter = cand.adapter.clone();
                let ctx = cand.call_context.clone();
                async move { adapter.generate_image(&ctx, r).await }
            },
            |resp| resp.usage,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn transcribe_audio(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        mut req: AudioTranscriptionRequest,
    ) -> Result<RoutedMediaResult<AudioTranscriptionResponse>> {
        let required = RequiredCapabilities {
            stt: true,
            ..Default::default()
        };
        self.execute_media_with_fallback(
            task_id,
            session_id,
            agent_id,
            workspace_id,
            correlation_id,
            explicit_model_id,
            &required,
            |cand| {
                req.model_name = cand.model.model_name.clone();
                let r = req.clone();
                let adapter = cand.adapter.clone();
                let ctx = cand.call_context.clone();
                async move { adapter.transcribe_audio(&ctx, r).await }
            },
            |resp| resp.usage,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn synthesize_speech(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        mut req: SpeechSynthesisRequest,
    ) -> Result<RoutedMediaResult<SpeechSynthesisResponse>> {
        let required = RequiredCapabilities {
            tts: true,
            ..Default::default()
        };
        self.execute_media_with_fallback(
            task_id,
            session_id,
            agent_id,
            workspace_id,
            correlation_id,
            explicit_model_id,
            &required,
            |cand| {
                req.model_name = cand.model.model_name.clone();
                let r = req.clone();
                let adapter = cand.adapter.clone();
                let ctx = cand.call_context.clone();
                async move { adapter.synthesize_speech(&ctx, r).await }
            },
            |resp| resp.usage,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_media_with_fallback<R, F, Fut, U>(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        correlation_id: &str,
        explicit_model_id: Option<&str>,
        required: &RequiredCapabilities,
        mut call_fn: F,
        usage_fn: U,
    ) -> Result<RoutedMediaResult<R>>
    where
        F: FnMut(&ResolvedRouteCandidate) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<R, ProviderError>>,
        U: Fn(&R) -> TokenUsage,
    {
        let mut candidates = self
            .router
            .resolve_route(explicit_model_id, None, None, required)
            .await?;

        let mut errors = Vec::new();
        let total_candidates = candidates.len();
        for (cand_idx, candidate) in candidates.iter_mut().enumerate() {
            if candidate.call_context.api_key.is_none()
                && candidate.provider.secret_ref_id.is_some()
            {
                candidate.call_context =
                    self.router.build_call_context(&candidate.provider).await?;
            }
            let max_tries = self.retry_policy.max_retries + 1;
            for try_idx in 0..max_tries {
                if let BudgetCheckOutcome::Exceeded {
                    action_on_exceed,
                    reason,
                    ..
                } = self
                    .budget_checker
                    .check(task_id.unwrap_or(""), agent_id.unwrap_or(""), workspace_id)
                    .await?
                {
                    return Err(CraftoriaError::ProviderUnavailable {
                        code: match action_on_exceed {
                            crate::observability::BudgetActionOnExceed::Pause => {
                                "COMPUTE_BUDGET_EXCEEDED_PAUSE"
                            }
                            crate::observability::BudgetActionOnExceed::Fail => {
                                "COMPUTE_BUDGET_EXCEEDED_FAIL"
                            }
                        },
                        message: reason,
                        retryable: false,
                    });
                }

                let span_started_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let span_timer = Instant::now();
                let media_span = info_span!(
                    "provider.media_call",
                    correlation_id = %correlation_id,
                    task_id = ?task_id,
                    agent_id = ?agent_id,
                    provider_id = %candidate.provider.id,
                    model_id = %candidate.model.id,
                    attempt = try_idx + 1,
                );
                let media_res = call_fn(candidate).instrument(media_span).await;
                let span_duration_ms = span_timer.elapsed().as_millis() as u64;
                let span_ended_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

                match media_res {
                    Ok(resp) => {
                        let _ = self
                            .router
                            .registry()
                            .update_health(&candidate.provider.id, ProviderHealth::Healthy)
                            .await;
                        let usage = usage_fn(&resp);
                        self.record_provider_span(
                            candidate,
                            correlation_id,
                            task_id,
                            agent_id,
                            TraceSpanStatus::Ok,
                            span_started_at,
                            span_ended_at,
                            span_duration_ms,
                            try_idx + 1,
                            Some(usage),
                            None,
                        )
                        .await;
                        self.usage_tracker
                            .record_usage(RecordUsageInput {
                                task_id: task_id.map(str::to_string),
                                session_id: session_id.map(str::to_string),
                                agent_id: agent_id.map(str::to_string),
                                provider_id: candidate.provider.id.clone(),
                                model_id: candidate.model.id.clone(),
                                input_tokens: usage.input_tokens,
                                output_tokens: usage.output_tokens,
                                is_estimated: usage.is_estimated,
                                correlation_id: correlation_id.to_string(),
                            })
                            .await?;

                        return Ok(RoutedMediaResult {
                            provider_id: candidate.provider.id.clone(),
                            model_id: candidate.model.id.clone(),
                            model_name: candidate.model.model_name.clone(),
                            response: resp,
                        });
                    }
                    Err(err) => {
                        let err_msg = err.to_string();
                        errors.push(format!("{}: {err_msg}", candidate.model.model_name));
                        self.mark_provider_degraded(candidate, &err).await;
                        let will_retry = err.is_retryable()
                            && try_idx + 1 < max_tries
                            && err.is_fallback_eligible();
                        let will_fallback = !will_retry
                            && err.is_fallback_eligible()
                            && cand_idx + 1 < total_candidates;
                        let (rec_action, span_status) = if will_retry {
                            (RecoveryAction::Retried, TraceSpanStatus::Retried)
                        } else if will_fallback {
                            (RecoveryAction::FellBack, TraceSpanStatus::FellBack)
                        } else {
                            (RecoveryAction::Failed, TraceSpanStatus::Error)
                        };
                        self.record_provider_error_and_span(
                            candidate,
                            &err,
                            rec_action,
                            span_status,
                            task_id,
                            session_id,
                            agent_id,
                            correlation_id,
                            span_started_at,
                            span_ended_at,
                            span_duration_ms,
                            try_idx + 1,
                        )
                        .await;
                        if !err.is_fallback_eligible() {
                            return Err(CraftoriaError::ProviderUnavailable {
                                code: "PROVIDER_REQUEST_FAILED",
                                message: err_msg,
                                retryable: false,
                            });
                        }
                        if err.is_retryable() && try_idx + 1 < max_tries {
                            let _ = self
                                .retry_policy
                                .sleep_backoff(try_idx, err.retry_after_ms(), None)
                                .await;
                            continue;
                        }
                        break;
                    }
                }
            }
        }

        Err(CraftoriaError::ProviderUnavailable {
            code: "ALL_PROVIDERS_FAILED",
            message: format!(
                "all configured multimodal models failed: {}",
                errors.join(" | ")
            ),
            retryable: true,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_provider_span(
        &self,
        candidate: &ResolvedRouteCandidate,
        correlation_id: &str,
        task_id: Option<&str>,
        agent_id: Option<&str>,
        status: TraceSpanStatus,
        started_at: String,
        ended_at: String,
        duration_ms: u64,
        attempt: u32,
        usage: Option<TokenUsage>,
        error: Option<&str>,
    ) {
        if let Some(ref traces) = self.traces {
            let _ = traces
                .record_span(RecordSpanInput {
                    correlation_id: correlation_id.to_string(),
                    causation_id: None,
                    parent_span_id: None,
                    task_id: task_id.map(str::to_string),
                    agent_id: agent_id.map(str::to_string),
                    span_name: format!("provider.call:{}", candidate.model.model_name),
                    span_kind: TraceSpanKind::ProviderCall,
                    status,
                    started_at,
                    ended_at,
                    duration_ms,
                    attributes_json: serde_json::json!({
                        "provider_id": candidate.provider.id,
                        "model_id": candidate.model.id,
                        "model_name": candidate.model.model_name,
                        "attempt": attempt,
                        "input_tokens": usage.map(|u| u.input_tokens),
                        "output_tokens": usage.map(|u| u.output_tokens),
                        "error": error,
                    }),
                })
                .await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_provider_error_and_span(
        &self,
        candidate: &ResolvedRouteCandidate,
        err: &ProviderError,
        recovery_action: RecoveryAction,
        span_status: TraceSpanStatus,
        task_id: Option<&str>,
        session_id: Option<&str>,
        agent_id: Option<&str>,
        correlation_id: &str,
        started_at: String,
        ended_at: String,
        duration_ms: u64,
        attempt: u32,
    ) {
        let err_msg = err.to_string();
        self.record_provider_span(
            candidate,
            correlation_id,
            task_id,
            agent_id,
            span_status,
            started_at,
            ended_at,
            duration_ms,
            attempt,
            None,
            Some(&err_msg),
        )
        .await;
        if let Some(ref tracker) = self.errors {
            let (category, subcategory, error_code, severity) = classify_provider_error(err);
            let _ = tracker
                .record(RecordErrorInput {
                    category,
                    subcategory: subcategory.to_string(),
                    error_code: error_code.to_string(),
                    severity,
                    message: err_msg,
                    recovery_action,
                    task_id: task_id.map(str::to_string),
                    agent_id: agent_id.map(str::to_string),
                    session_id: session_id.map(str::to_string),
                    provider_id: Some(candidate.provider.id.clone()),
                    model_id: Some(candidate.model.id.clone()),
                    tool_name: None,
                    correlation_id: Some(correlation_id.to_string()),
                    causation_id: None,
                    context_json: serde_json::json!({
                        "attempt": attempt,
                        "model_name": candidate.model.model_name,
                        "provider_name": candidate.provider.name,
                    }),
                })
                .await;
        }
    }
}
