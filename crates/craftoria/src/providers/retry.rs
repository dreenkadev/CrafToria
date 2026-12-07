use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::core::config::ProvidersConfig;

/// Bounded exponential backoff retry policy (`F8`).
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub jitter_ratio: f64,
}

impl From<&ProvidersConfig> for RetryPolicy {
    fn from(cfg: &ProvidersConfig) -> Self {
        Self {
            max_retries: cfg.max_retries,
            base_delay: Duration::from_millis(cfg.retry_base_delay_ms),
            max_delay: Duration::from_millis(cfg.retry_max_delay_ms),
            jitter_ratio: 0.2,
        }
    }
}

impl RetryPolicy {
    pub fn delay_for_attempt(&self, attempt_idx: u32, retry_after_ms: Option<u64>) -> Duration {
        let exp_ms = self
            .base_delay
            .as_millis()
            .saturating_mul(1u128 << attempt_idx.min(10));
        let capped_ms = exp_ms.min(self.max_delay.as_millis()) as u64;
        let requested_ms = retry_after_ms
            .unwrap_or(0)
            .min(self.max_delay.as_millis() as u64);
        let base_ms = capped_ms.max(requested_ms);
        if self.jitter_ratio <= 0.0 || base_ms == 0 {
            return Duration::from_millis(base_ms);
        }
        let sample = rand::random::<f64>();
        let factor = 1.0 + ((sample * 2.0 - 1.0) * self.jitter_ratio.clamp(0.0, 1.0));
        let jittered = ((base_ms as f64) * factor).round().max(1.0) as u64;
        Duration::from_millis(jittered.min((self.max_delay.as_millis() as u64).max(base_ms)))
    }

    pub async fn sleep_backoff(
        &self,
        attempt_idx: u32,
        retry_after_ms: Option<u64>,
        cancel: Option<&CancellationToken>,
    ) -> bool {
        let delay = self.delay_for_attempt(attempt_idx, retry_after_ms);
        if delay.is_zero() {
            return true;
        }
        if let Some(tok) = cancel {
            tokio::select! {
                _ = tok.cancelled() => false,
                _ = tokio::time::sleep(delay) => true,
            }
        } else {
            tokio::time::sleep(delay).await;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_backoff_respects_exponential_and_cap() {
        let policy = RetryPolicy {
            max_retries: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(500),
            jitter_ratio: 0.0,
        };
        assert_eq!(
            policy.delay_for_attempt(0, None),
            Duration::from_millis(100)
        );
        assert_eq!(
            policy.delay_for_attempt(1, None),
            Duration::from_millis(200)
        );
        assert_eq!(
            policy.delay_for_attempt(2, None),
            Duration::from_millis(400)
        );
        assert_eq!(
            policy.delay_for_attempt(3, None),
            Duration::from_millis(500)
        );
        assert_eq!(
            policy.delay_for_attempt(0, Some(350)),
            Duration::from_millis(350)
        );
    }
}
