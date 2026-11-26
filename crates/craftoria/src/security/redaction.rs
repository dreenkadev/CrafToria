use std::sync::{Arc, RwLock};

use regex::Regex;

/// Result of applying `I4` secret scrubbing to text before persistence or logging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionResult {
    pub redacted: String,
    pub was_redacted: bool,
    pub match_count: usize,
}

/// Central `I4` Secret Redaction Filter (`CRAFTORIA-SECURITY-ARCHITECTURE.md` Section 20).
///
/// Scrubs registered runtime secret values plus common credential/token patterns
/// (`sk-`, `sk-ant-`, `ghp_`, `xox*-`, `AKIA`, `Bearer`, PEM private keys, and
/// explicit secret assignments) before writing to `memories` or logs.
#[derive(Debug, Clone)]
pub struct SecretRedactor {
    registered_secrets: Arc<RwLock<Vec<String>>>,
    patterns: Arc<Vec<RedactionPattern>>,
}

#[derive(Debug)]
struct RedactionPattern {
    regex: Regex,
    replacement: &'static str,
}

impl SecretRedactor {
    pub fn new() -> Self {
        let patterns = vec![
            RedactionPattern {
                regex: Regex::new(
                    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                )
                .expect("valid PEM regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]{12,}")
                    .expect("valid Bearer regex"),
                replacement: "${1}[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bsk-(?:proj|ant|live|test)?-?[A-Za-z0-9_-]{12,}\b")
                    .expect("valid sk- regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{12,}\b")
                    .expect("valid GitHub token regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{16,}\b")
                    .expect("valid GitHub PAT regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b")
                    .expect("valid Slack token regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid AWS key regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(
                    r#"(?i)\b(api[_-]?key|access[_-]?token|refresh[_-]?token|client[_-]?secret|secret[_-]?key|password|passwd)\b(\s*[:=]\s*["']?)([^\s"',;]{6,})(["']?)"#,
                )
                .expect("valid credential assignment regex"),
                replacement: "${1}${2}[REDACTED]${4}",
            },
        ];

        Self {
            registered_secrets: Arc::new(RwLock::new(Vec::new())),
            patterns: Arc::new(patterns),
        }
    }

    /// Registers a concrete secret value so any occurrence is scrubbed with `[REDACTED]`.
    pub fn register_secret(&self, secret: impl Into<String>) {
        let secret = secret.into();
        if secret.len() < 4 {
            return;
        }
        let mut guard = self
            .registered_secrets
            .write()
            .expect("secret redactor lock poisoned");
        if !guard.iter().any(|existing| existing == &secret) {
            guard.push(secret);
            // Sort longest first so prefixes cannot leave tail fragments unredacted.
            guard.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        }
    }

    pub fn clear_registered_secrets(&self) {
        let mut guard = self
            .registered_secrets
            .write()
            .expect("secret redactor lock poisoned");
        guard.clear();
    }

    pub fn redact(&self, input: &str) -> RedactionResult {
        let mut current = input.to_owned();
        let mut match_count = 0usize;

        {
            let guard = self
                .registered_secrets
                .read()
                .expect("secret redactor lock poisoned");
            for secret in guard.iter() {
                if current.contains(secret) {
                    let count = current.matches(secret).count();
                    match_count += count;
                    current = current.replace(secret, "[REDACTED]");
                }
            }
        }

        for pat in self.patterns.iter() {
            let hits = pat.regex.find_iter(&current).count();
            if hits > 0 {
                match_count += hits;
                current = pat.regex.replace_all(&current, pat.replacement).into_owned();
            }
        }

        RedactionResult {
            was_redacted: match_count > 0,
            redacted: current,
            match_count,
        }
    }

    pub fn contains_secret(&self, input: &str) -> bool {
        self.redact(input).was_redacted
    }
}

impl Default for SecretRedactor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_common_tokens_and_registered_secrets_longest_first() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("short-sec");
        redactor.register_secret("short-sec-extended-value");

        let input = "keys: sk-ant-1234567890abcdef ghp_abcdef1234567890 \
            Authorization: Bearer jwt_token_123456789 \
            AKIAIOSFODNN7EXAMPLE \
            api_key=\"my_secret_value_123\" \
            custom=short-sec-extended-value";

        let res = redactor.redact(input);
        assert!(res.was_redacted);
        assert!(res.match_count >= 5);
        assert!(!res.redacted.contains("sk-ant-"));
        assert!(!res.redacted.contains("ghp_"));
        assert!(!res.redacted.contains("jwt_token_123456789"));
        assert!(!res.redacted.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!res.redacted.contains("my_secret_value_123"));
        assert!(!res.redacted.contains("short-sec-extended-value"));
        assert!(!res.redacted.contains("-extended-value"));
        assert!(res.redacted.contains("Bearer [REDACTED]"));
    }

    #[test]
    fn leaves_ordinary_text_untouched() {
        let redactor = SecretRedactor::new();
        let res = redactor.redact("Use SQLite WAL mode with cargo test --offline.");
        assert!(!res.was_redacted);
        assert_eq!(res.match_count, 0);
        assert_eq!(
            res.redacted,
            "Use SQLite WAL mode with cargo test --offline."
        );
    }
}
