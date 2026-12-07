use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

#[derive(Debug, Clone)]
struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

#[derive(Debug, Clone)]
struct FailureState {
    consecutive_failures: u32,
    locked_until: Option<Instant>,
    last_seen: Instant,
}

/// Shared gateway rate-limiter & login brute-force backoff tracker (`H3`, `I8`).
#[derive(Clone, Default)]
pub struct GatewayRateLimiter {
    buckets: Arc<Mutex<HashMap<String, BucketState>>>,
    auth_failures: Arc<Mutex<HashMap<String, FailureState>>>,
}

impl GatewayRateLimiter {
    pub async fn allow(&self, key: &str, rate_per_min: u32, burst: u32) -> (bool, u64) {
        let cap = burst.max(1) as f64;
        let refill_per_sec = (rate_per_min.max(1) as f64) / 60.0;
        let now = Instant::now();

        let mut guard = self.buckets.lock().await;
        if guard.len() >= 4096 && !guard.contains_key(key) {
            // Evict stale/refilled buckets first instead of wiping active throttles (`F-14`).
            guard.retain(|_, b| now.duration_since(b.last_refill) < Duration::from_secs(300));
            if guard.len() >= 4096
                && let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, b)| b.last_refill)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        let entry = guard.entry(key.to_string()).or_insert(BucketState {
            tokens: cap,
            last_refill: now,
        });

        let elapsed = now.duration_since(entry.last_refill).as_secs_f64();
        entry.tokens = (entry.tokens + elapsed * refill_per_sec).min(cap);
        entry.last_refill = now;

        if entry.tokens >= 1.0 {
            entry.tokens -= 1.0;
            (true, 0)
        } else {
            let needed = (1.0 - entry.tokens).max(0.1);
            let wait_secs = (needed / refill_per_sec).ceil().max(1.0) as u64;
            (false, wait_secs)
        }
    }

    pub async fn check_login_lockout(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let mut guard = self.auth_failures.lock().await;
        if let Some(st) = guard.get(key)
            && let Some(until) = st.locked_until
            && until > now
        {
            return Some((until - now).as_secs().max(1));
        }
        if let Some(st) = guard.get_mut(key)
            && st.locked_until.is_some_and(|u| u <= now)
        {
            st.locked_until = None;
        }
        None
    }

    pub async fn record_login_failure(&self, key: &str, burst_threshold: u32) {
        let now = Instant::now();
        let mut guard = self.auth_failures.lock().await;
        if guard.len() >= 2048 && !guard.contains_key(key) {
            // Never wipe active lockouts (`F-14`): evict only unlocked/stale entries first.
            guard.retain(|_, st| {
                st.locked_until.is_some_and(|u| u > now)
                    || now.duration_since(st.last_seen) < Duration::from_secs(600)
            });
            if guard.len() >= 2048
                && let Some(evict_key) = guard
                    .iter()
                    .filter(|(_, st)| st.locked_until.is_none_or(|u| u <= now))
                    .min_by_key(|(_, st)| st.last_seen)
                    .map(|(k, _)| k.clone())
                    .or_else(|| {
                        guard
                            .iter()
                            .min_by_key(|(_, st)| st.last_seen)
                            .map(|(k, _)| k.clone())
                    })
            {
                guard.remove(&evict_key);
            }
        }
        let entry = guard.entry(key.to_string()).or_insert(FailureState {
            consecutive_failures: 0,
            locked_until: None,
            last_seen: now,
        });
        entry.last_seen = now;
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= burst_threshold.max(3) {
            let exp = (entry.consecutive_failures - burst_threshold.max(3)).min(6);
            let backoff_secs = (2u64.pow(exp)).min(300);
            entry.locked_until = Some(now + Duration::from_secs(backoff_secs));
        }
    }

    pub async fn clear_login_failures(&self, key: &str) {
        self.auth_failures.lock().await.remove(key);
    }

    /// Clear all IP and per-user login lockouts for a username after admin password recovery.
    pub async fn clear_login_failures_for_user(&self, username: &str) {
        let suffix = format!(":{}", username.trim().to_ascii_lowercase());
        self.auth_failures
            .lock()
            .await
            .retain(|k, _| !k.ends_with(&suffix));
        self.buckets.lock().await.remove("login_ip:local");
    }
}
