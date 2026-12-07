use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use regex::Regex;
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::storage::Database;

/// Result of applying `I4` secret scrubbing to text before persistence or logging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionResult {
    pub redacted: String,
    pub was_redacted: bool,
    pub match_count: usize,
}

#[derive(Debug)]
struct RedactionPattern {
    regex: Regex,
    replacement: &'static str,
}

/// Central `I4` secret redaction filter applied before persisting to `messages`,
/// `memories`, `tool_executions`, `task_events`, `audit_logs`, or sending API/error responses.
#[derive(Debug, Clone)]
pub struct SecretRedactor {
    registered: Arc<RwLock<Vec<String>>>,
    patterns: Arc<Vec<RedactionPattern>>,
}

impl Default for SecretRedactor {
    fn default() -> Self {
        Self::new()
    }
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
            registered: Arc::new(RwLock::new(Vec::new())),
            patterns: Arc::new(patterns),
        }
    }

    /// Register a plaintext secret so any echo in logs, DB rows, or tool outputs is scrubbed.
    pub fn register_secret(&self, secret: impl AsRef<str>) {
        let trimmed = secret.as_ref().trim();
        if trimmed.len() < 4 {
            return;
        }
        let mut guard = self.registered.write().expect("redactor rwlock poisoned");
        if !guard.iter().any(|s| s == trimmed) {
            guard.push(trimmed.to_string());
            // Longest secrets first to avoid partial prefix replacement leaving suffixes behind.
            guard.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        }
    }

    pub fn clear_registered_secrets(&self) {
        let mut guard = self.registered.write().expect("redactor rwlock poisoned");
        guard.clear();
    }

    pub fn redact(&self, input: &str) -> RedactionResult {
        let mut current = input.to_owned();
        let mut match_count = 0usize;

        {
            let guard = self.registered.read().expect("redactor rwlock poisoned");
            for secret in guard.iter() {
                if current.contains(secret.as_str()) {
                    let count = current.matches(secret.as_str()).count();
                    match_count += count;
                    current = current.replace(secret.as_str(), "[REDACTED]");
                }
            }
        }

        for pat in self.patterns.iter() {
            let hits = pat.regex.find_iter(&current).count();
            if hits > 0 {
                match_count += hits;
                current = pat
                    .regex
                    .replace_all(&current, pat.replacement)
                    .into_owned();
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

    pub fn redact_str(&self, input: &str) -> String {
        self.redact(input).redacted
    }

    pub fn redact_json(&self, value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::String(s) => serde_json::Value::String(self.redact_str(s)),
            serde_json::Value::Array(arr) => {
                serde_json::Value::Array(arr.iter().map(|v| self.redact_json(v)).collect())
            }
            serde_json::Value::Object(map) => {
                let mut next = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    next.insert(k.clone(), self.redact_json(v));
                }
                serde_json::Value::Object(next)
            }
            other => other.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SecretReferenceRecord {
    pub id: String,
    pub name: String,
    pub backend_type: String,
    pub store_key: String,
    pub masked_preview: Option<String>,
}

/// Secret resolution & storage interface (`I4`).
/// Plaintext secrets never reside in SQLite `secret_references`.
#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn put_secret(&self, name: &str, plaintext: &str) -> Result<SecretReferenceRecord>;
    async fn resolve_secret(&self, secret_ref_id: &str) -> Result<String>;
}

/// Register an environment-variable secret reference in `secret_references` (`backend_type = 'env_ref'`) (`I4`).
pub async fn register_env_ref_secret(
    db: &Database,
    redactor: &SecretRedactor,
    name: &str,
    env_var: &str,
) -> Result<SecretReferenceRecord> {
    let trimmed_env = env_var.trim();
    if trimmed_env.is_empty()
        || !trimmed_env
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(CraftoriaError::validation(
            "INVALID_ENV_VAR",
            "environment variable name must contain only ASCII letters, digits, or '_'",
        ));
    }
    let id = format!("sec_{}", new_id());
    let now = now_utc_iso();
    let preview = format!("env:{trimmed_env}");
    let mut tx = db.begin_write().await?;
    sqlx::query(
        r#"
        INSERT INTO secret_references (id, name, backend_type, store_key, masked_preview, created_at, updated_at)
        VALUES (?, ?, 'env_ref', ?, ?, ?, ?)
        ON CONFLICT(name) DO UPDATE SET
            backend_type = 'env_ref',
            store_key = excluded.store_key,
            masked_preview = excluded.masked_preview,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&id)
    .bind(name)
    .bind(trimmed_env)
    .bind(&preview)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    let actual_id: (String,) = sqlx::query_as("SELECT id FROM secret_references WHERE name = ?")
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;

    if let Ok(val) = std::env::var(trimmed_env) {
        redactor.register_secret(&val);
    }

    Ok(SecretReferenceRecord {
        id: actual_id.0,
        name: name.to_string(),
        backend_type: "env_ref".to_string(),
        store_key: trimmed_env.to_string(),
        masked_preview: Some(preview),
    })
}

/// SecretStore backed by `secret_references` metadata in SQLite, resolving `env_ref`
/// variables at runtime and keeping runtime-registered secrets strictly in memory
/// (outside SQLite, scrubbed by `SecretRedactor`).
#[derive(Clone)]
pub struct InMemorySecretStore {
    db: Database,
    redactor: SecretRedactor,
    secrets: Arc<RwLock<HashMap<String, String>>>,
}

impl InMemorySecretStore {
    pub fn new(db: Database, redactor: SecretRedactor) -> Self {
        Self {
            db,
            redactor,
            secrets: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Register an environment-backed reference (`backend_type = 'env_ref'`).
    pub async fn register_env_ref(
        &self,
        name: &str,
        env_var: &str,
    ) -> Result<SecretReferenceRecord> {
        let id = format!("sec_{}", new_id());
        let now = now_utc_iso();
        let preview = format!("env:{env_var}");
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO secret_references (id, name, backend_type, store_key, masked_preview, created_at, updated_at)
            VALUES (?, ?, 'env_ref', ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(name)
        .bind(env_var)
        .bind(&preview)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        if let Ok(val) = std::env::var(env_var) {
            self.redactor.register_secret(&val);
        }

        Ok(SecretReferenceRecord {
            id,
            name: name.to_string(),
            backend_type: "env_ref".to_string(),
            store_key: env_var.to_string(),
            masked_preview: Some(preview),
        })
    }
}

#[async_trait]
impl SecretStore for InMemorySecretStore {
    async fn put_secret(&self, name: &str, plaintext: &str) -> Result<SecretReferenceRecord> {
        if plaintext.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_SECRET",
                "secret value cannot be empty",
            ));
        }
        self.redactor.register_secret(plaintext);
        let store_key = format!("craftoria/secret/{}", new_id());
        let masked = mask_secret(plaintext);
        let id = format!("sec_{}", new_id());
        let now = now_utc_iso();

        {
            let mut guard = self.secrets.write().expect("secret map rwlock poisoned");
            guard.insert(store_key.clone(), plaintext.to_string());
        }

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO secret_references (id, name, backend_type, store_key, masked_preview, created_at, updated_at)
            VALUES (?, ?, 'encrypted_vault', ?, ?, ?, ?)
            ON CONFLICT(name) DO UPDATE SET
                store_key = excluded.store_key,
                masked_preview = excluded.masked_preview,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&id)
        .bind(name)
        .bind(&store_key)
        .bind(&masked)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let actual_id: (String,) =
            sqlx::query_as("SELECT id FROM secret_references WHERE name = ?")
                .bind(name)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;

        Ok(SecretReferenceRecord {
            id: actual_id.0,
            name: name.to_string(),
            backend_type: "encrypted_vault".to_string(),
            store_key,
            masked_preview: Some(masked),
        })
    }

    async fn resolve_secret(&self, secret_ref_id: &str) -> Result<String> {
        let row = sqlx::query("SELECT backend_type, store_key FROM secret_references WHERE id = ?")
            .bind(secret_ref_id)
            .fetch_optional(self.db.read_pool())
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SECRET_REF_NOT_FOUND",
                    format!("secret reference '{secret_ref_id}' not found"),
                )
            })?;

        let backend_type: String = row.get("backend_type");
        let store_key: String = row.get("store_key");

        match backend_type.as_str() {
            "env_ref" => {
                let val = std::env::var(&store_key).map_err(|_| {
                    CraftoriaError::Internal(format!(
                        "environment variable for secret ref '{secret_ref_id}' is missing"
                    ))
                })?;
                self.redactor.register_secret(&val);
                Ok(val)
            }
            "encrypted_vault" | "os_keychain" => {
                let guard = self.secrets.read().expect("secret map rwlock poisoned");
                guard.get(&store_key).cloned().ok_or_else(|| {
                    CraftoriaError::Internal(format!(
                        "secret material for '{secret_ref_id}' is not loaded in secret store"
                    ))
                })
            }
            other => Err(CraftoriaError::Internal(format!(
                "unsupported secret backend '{other}'"
            ))),
        }
    }
}

fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 8 {
        "***".to_string()
    } else {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}...{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redactor_scrubs_registered_secrets_and_token_patterns() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("my-custom-secret-value");

        let out = redactor.redact_str("err with my-custom-secret-value and sk-1234567890abcdef1234 and Bearer abcdefghijklmnopqrstuv");
        assert!(!out.contains("my-custom-secret-value"));
        assert!(!out.contains("sk-1234567890abcdef1234"));
        assert!(!out.contains("abcdefghijklmnopqrstuv"));
        assert!(out.contains("[REDACTED]"));

        let json_val = serde_json::json!({ "nested": ["ok", "my-custom-secret-value"] });
        let scrubbed = redactor.redact_json(&json_val);
        assert_eq!(scrubbed["nested"][1], "[REDACTED]");
    }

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
