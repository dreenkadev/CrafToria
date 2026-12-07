use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::core::config::AutomationConfig;
use crate::core::error::CraftoriaError;
use crate::providers::ProviderError;

/// Error retryability classification (`F8`, `FR-F8-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorRetryClass {
    Retryable,
    NonRetryable,
}

/// Bounded retry policy with exponential backoff and deterministic/bounded jitter (`F8`).
#[derive(Debug, Clone)]
pub struct AutomationRetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub jitter_ratio: f64,
}

impl From<&AutomationConfig> for AutomationRetryPolicy {
    fn from(cfg: &AutomationConfig) -> Self {
        Self {
            max_attempts: cfg.retry_max_attempts.max(1),
            base_delay: Duration::from_millis(cfg.retry_base_delay_ms),
            max_delay: Duration::from_millis(cfg.retry_max_delay_ms),
            jitter_ratio: cfg.retry_jitter_ratio.clamp(0.0, 1.0),
        }
    }
}

impl AutomationRetryPolicy {
    pub fn delay_for_retry_index(
        &self,
        retry_idx: u32,
        retry_after_ms: Option<u64>,
        jitter_sample: f64,
    ) -> Duration {
        let exp_ms = self
            .base_delay
            .as_millis()
            .saturating_mul(1u128 << retry_idx.min(10));
        let capped_ms = exp_ms.min(self.max_delay.as_millis()) as u64;
        let base_ms = capped_ms.max(
            retry_after_ms
                .unwrap_or(0)
                .min(self.max_delay.as_millis() as u64),
        );
        if self.jitter_ratio <= 0.0 || base_ms == 0 {
            return Duration::from_millis(base_ms);
        }
        // Sample in [0.0, 1.0] scales jitter symmetrically around [-jitter_ratio, +jitter_ratio], capped to max_delay.
        let sample = jitter_sample.clamp(0.0, 1.0);
        let factor = 1.0 + ((sample * 2.0 - 1.0) * self.jitter_ratio);
        let jittered = ((base_ms as f64) * factor).round().max(1.0) as u64;
        let max_ms = (self.max_delay.as_millis() as u64).max(base_ms);
        Duration::from_millis(jittered.min(max_ms))
    }

    pub fn next_jittered_delay(&self, retry_idx: u32, retry_after_ms: Option<u64>) -> Duration {
        let sample = rand::random::<f64>();
        self.delay_for_retry_index(retry_idx, retry_after_ms, sample)
    }
}

/// Classify an HTTP status code per `FR-F8-001` (`408`, `429`, `5xx` retryable; `401`, `403`, `404`, `400`, `422` non-retryable).
pub fn classify_http_status(status: u16) -> ErrorRetryClass {
    if status == 408 || status == 429 || (500..=599).contains(&status) {
        ErrorRetryClass::Retryable
    } else {
        ErrorRetryClass::NonRetryable
    }
}

/// Classify a `ProviderError` (`AC-F8-001`, `AC-F8-002`).
pub fn classify_provider_error(err: &ProviderError) -> ErrorRetryClass {
    if err.is_retryable() {
        ErrorRetryClass::Retryable
    } else {
        ErrorRetryClass::NonRetryable
    }
}

/// Classify a `CraftoriaError` for automation/background retry loops.
pub fn classify_craftoria_error(err: &CraftoriaError) -> ErrorRetryClass {
    match err {
        CraftoriaError::ProviderTimeout(_) | CraftoriaError::RateLimited(_) => {
            ErrorRetryClass::Retryable
        }
        CraftoriaError::ProviderUnavailable {
            retryable: true, ..
        } => ErrorRetryClass::Retryable,
        _ => ErrorRetryClass::NonRetryable,
    }
}

/// Safety guard (`AGENT-RUNTIME-DESIGN.md` §16): non-idempotent/destructive tools are never blindly retried.
pub fn is_tool_safe_to_auto_retry(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "read_file"
            | "list_dir"
            | "search_files"
            | "web_fetch"
            | "web_search"
            | "process_list"
            | "process_output"
            | "discover_tools"
            | "skill_discover"
            | "skill_load"
            | "skill_read_resource"
    )
}

#[derive(Debug, Clone)]
pub struct RetryAttemptOutcome<T, E> {
    pub result: Result<T, E>,
    pub attempts_used: u32,
}

/// Execute an async operation with bounded exponential backoff, jitter, error classification, and
/// immediate `CancellationToken` interruption during backoff sleep (`F8`).
pub async fn execute_with_retry<T, E, Op, Fut, Cls, Hook>(
    policy: &AutomationRetryPolicy,
    cancel: Option<&CancellationToken>,
    classify: Cls,
    mut on_retry: Hook,
    mut op: Op,
) -> RetryAttemptOutcome<T, E>
where
    Op: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    Cls: Fn(&E) -> (ErrorRetryClass, Option<u64>),
    Hook: FnMut(u32, &E, Duration),
{
    let max_attempts = policy.max_attempts.max(1);
    for attempt in 1..=max_attempts {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            let res = op(attempt).await;
            return RetryAttemptOutcome {
                result: res,
                attempts_used: attempt,
            };
        }

        match op(attempt).await {
            Ok(val) => {
                return RetryAttemptOutcome {
                    result: Ok(val),
                    attempts_used: attempt,
                };
            }
            Err(err) => {
                let (class, retry_after_ms) = classify(&err);
                if class == ErrorRetryClass::NonRetryable || attempt >= max_attempts {
                    return RetryAttemptOutcome {
                        result: Err(err),
                        attempts_used: attempt,
                    };
                }

                let delay = policy.next_jittered_delay(attempt - 1, retry_after_ms);
                on_retry(attempt, &err, delay);

                if !delay.is_zero() {
                    if let Some(tok) = cancel {
                        tokio::select! {
                            _ = tok.cancelled() => {
                                return RetryAttemptOutcome {
                                    result: Err(err),
                                    attempts_used: attempt,
                                };
                            }
                            _ = tokio::time::sleep(delay) => {}
                        }
                    } else {
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
    }

    unreachable!("loop always returns before exhausting 1..=max_attempts")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[derive(Debug, Clone)]
    struct HttpMockErr(u16);

    #[tokio::test]
    async fn ac_f8_001_transient_503_retries_and_succeeds_within_bound() {
        let policy = AutomationRetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            jitter_ratio: 0.2,
        };
        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = calls.clone();
        let mut retries_observed = Vec::new();

        let out = execute_with_retry(
            &policy,
            None,
            |err: &HttpMockErr| (classify_http_status(err.0), None),
            |attempt, err, _| retries_observed.push((attempt, err.0)),
            |_| {
                let c = calls_clone.clone();
                async move {
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    if n == 1 {
                        Err(HttpMockErr(503))
                    } else {
                        Ok("HTTP 200 OK")
                    }
                }
            },
        )
        .await;

        assert_eq!(out.attempts_used, 2);
        assert_eq!(out.result.unwrap(), "HTTP 200 OK");
        assert_eq!(retries_observed, vec![(1, 503)]);
    }

    #[tokio::test]
    async fn ac_f8_002_non_retryable_403_fails_immediately_without_retrying() {
        let policy = AutomationRetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(50),
            max_delay: Duration::from_millis(200),
            jitter_ratio: 0.0,
        };
        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = calls.clone();

        let out = execute_with_retry(
            &policy,
            None,
            |err: &HttpMockErr| (classify_http_status(err.0), None),
            |_, _, _| panic!("403 must never trigger retry callback"),
            |_| {
                let c = calls_clone.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Err::<(), _>(HttpMockErr(403))
                }
            },
        )
        .await;

        assert_eq!(out.attempts_used, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(out.result.unwrap_err().0, 403);
    }

    #[tokio::test]
    async fn cancellation_aborts_backoff_sleep_immediately() {
        let policy = AutomationRetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_secs(10),
            max_delay: Duration::from_secs(30),
            jitter_ratio: 0.0,
        };
        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            cancel_trigger.cancel();
        });

        let started = tokio::time::Instant::now();
        let out = execute_with_retry(
            &policy,
            Some(&cancel),
            |err: &HttpMockErr| (classify_http_status(err.0), None),
            |_, _, _| {},
            |_| async { Err::<(), _>(HttpMockErr(503)) },
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(out.attempts_used, 1);
        assert!(out.result.is_err());
    }

    #[test]
    fn retry_classification_and_tool_idempotency_guards() {
        assert_eq!(classify_http_status(429), ErrorRetryClass::Retryable);
        assert_eq!(classify_http_status(408), ErrorRetryClass::Retryable);
        assert_eq!(classify_http_status(503), ErrorRetryClass::Retryable);
        assert_eq!(classify_http_status(400), ErrorRetryClass::NonRetryable);
        assert_eq!(classify_http_status(401), ErrorRetryClass::NonRetryable);
        assert_eq!(classify_http_status(403), ErrorRetryClass::NonRetryable);
        assert_eq!(classify_http_status(422), ErrorRetryClass::NonRetryable);

        assert_eq!(
            classify_provider_error(&ProviderError::AuthInvalid("bad".into())),
            ErrorRetryClass::NonRetryable
        );
        assert_eq!(
            classify_provider_error(&ProviderError::RateLimited {
                retry_after_ms: Some(100),
                message: "429".into()
            }),
            ErrorRetryClass::Retryable
        );

        assert!(is_tool_safe_to_auto_retry("read_file"));
        assert!(!is_tool_safe_to_auto_retry("terminal"));
        assert!(!is_tool_safe_to_auto_retry("delete_file"));
    }
}
