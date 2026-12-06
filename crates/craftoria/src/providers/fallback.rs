use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::core::config::ProvidersConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::types::ProviderHealth;
use crate::observability::usage::{
    BudgetCheckOutcome, ComputeBudgetChecker, RecordUsageInput, UsageTracker,
};
use crate::providers::capabilities::RequiredCapabilities;
use crate::providers::retry::RetryPolicy;
use crate::providers::router::{ProviderRouter, ResolvedRouteCandidate};
use crate::providers::types::{
    NormalizedChatRequest, NormalizedChatResponse, ProviderError, StreamChunk,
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

/// Executes model calls with `F8` bounded retry, `A7` capability-compatible fallback,
/// `W42` pre-call Compute Budget enforcement, and `K5` usage persistence.
#[derive(Clone)]
pub struct ModelFallbackExecutor {
    router: ProviderRouter,
    retry_policy: RetryPolicy,
    usage_tracker: UsageTracker,
    budget_checker: ComputeBudgetChecker,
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
        }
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
        let candidates = self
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

        for candidate in &candidates {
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

            let max_tries = self.retry_policy.max_retries + 1;
            for try_idx in 0..max_tries {
                // W42 Compute Budget check before every model attempt (`FR-W42-001`).
                if let (Some(tid), Some(aid)) = (task_id, agent_id)
                    && let BudgetCheckOutcome::Exceeded {
                        action_on_exceed,
                        reason,
                        ..
                    } = self.budget_checker.check(tid, aid, workspace_id).await?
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

                let call_res = match (&stream_tx, use_stream) {
                    (Some(tx), true) => {
                        candidate
                            .adapter
                            .stream_completion(&candidate.call_context, request.clone(), tx.clone())
                            .await
                    }
                    (Some(tx), false) => {
                        // Graceful non-streaming degradation (`A8` Error Handling).
                        let res = candidate
                            .adapter
                            .chat_completion(&candidate.call_context, request.clone())
                            .await;
                        if let Ok(ref resp) = res {
                            if !resp.content.is_empty() {
                                let _ = tx.send(StreamChunk::TextDelta(resp.content.clone())).await;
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
                };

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

                        if matches!(err, ProviderError::ContextExceeded(_)) {
                            return Err(CraftoriaError::Validation {
                                code: "CONTEXT_WINDOW_EXCEEDED",
                                message: err_msg,
                                details: serde_json::json!({ "model_id": candidate.model.id }),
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
}
