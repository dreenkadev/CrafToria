use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use rand::RngCore;
use rand::rngs::OsRng;
use regex::Regex;
use ring::{aead, hkdf};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio::sync::Mutex as AsyncMutex;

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
                regex: Regex::new(r"(?i)(Basic\s+)[A-Za-z0-9+/=]{12,}")
                    .expect("valid Basic auth regex"),
                replacement: "${1}[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bcrft_[A-Za-z0-9]{16,}\b")
                    .expect("valid Craftoria bearer token regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bcpair_[A-Za-z0-9]{12,}\b")
                    .expect("valid Craftoria pairing code regex"),
                replacement: "[REDACTED]",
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
                regex: Regex::new(r"\bwhsec_[A-Za-z0-9_+/=-]{12,}\b")
                    .expect("valid webhook secret regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bAIza[0-9A-Za-z_-]{20,}\b")
                    .expect("valid Google API key regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid AWS key regex"),
                replacement: "[REDACTED]",
            },
            RedactionPattern {
                regex: Regex::new(
                    r#"(?i)\b(api[_-]?key|access[_-]?token|refresh[_-]?token|client[_-]?secret|secret[_-]?key|bot[_-]?token|webhook[_-]?secret|signing[_-]?secret|x-api-key|password|passwd)\b(\s*[:=]\s*["']?)([^\s"',;]{6,})(["']?)"#,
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

    pub fn max_secret_tail_bytes(&self) -> usize {
        let max_reg = self
            .registered
            .read()
            .expect("redactor lock poisoned")
            .iter()
            .map(|s| s.len())
            .max()
            .unwrap_or(0);
        // Keep enough tail overlap to catch split token patterns (e.g. sk-..., Bearer ..., JWT) + registered secrets.
        max_reg.max(64).min(512)
    }
}

/// Sliding-window streaming secret redactor preventing cross-chunk secret leaks (`F-17`).
pub struct StreamingSecretRedactor {
    redactor: SecretRedactor,
    pending: String,
    tail_keep: usize,
}

impl StreamingSecretRedactor {
    pub fn new(redactor: SecretRedactor) -> Self {
        let tail_keep = redactor.max_secret_tail_bytes();
        Self {
            redactor,
            pending: String::new(),
            tail_keep,
        }
    }

    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        self.pending.push_str(chunk);
        // Always redact accumulated window before slicing off safe prefix.
        self.pending = self.redactor.redact_str(&self.pending);
        if self.pending.len() <= self.tail_keep {
            return String::new();
        }
        let mut split_at = self.pending.len() - self.tail_keep;
        while split_at > 0 && !self.pending.is_char_boundary(split_at) {
            split_at -= 1;
        }
        if split_at == 0 {
            return String::new();
        }
        let emit = self.pending[..split_at].to_string();
        self.pending = self.pending[split_at..].to_string();
        emit
    }

    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let rest = std::mem::take(&mut self.pending);
        self.redactor.redact_str(&rest)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretReferenceRecord {
    pub id: String,
    pub name: String,
    pub backend_type: String,
    pub store_key: String,
    pub masked_preview: Option<String>,
}

/// Non-secret metadata view exposed by secret listing endpoints (`FR-I4-003`).
/// Never contains raw secret material or vault cipherkeys.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretReferenceSummary {
    pub id: String,
    pub name: String,
    pub backend_type: String,
    pub masked_preview: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Secret resolution & storage interface (`I4`).
/// Plaintext secrets never reside in SQLite `secret_references`.
#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn put_secret(&self, name: &str, plaintext: &str) -> Result<SecretReferenceRecord>;
    async fn resolve_secret(&self, secret_ref_id: &str) -> Result<String>;

    async fn put_env_ref(&self, _name: &str, _env_var: &str) -> Result<SecretReferenceRecord> {
        Err(CraftoriaError::Internal(
            "secret backend does not support env_ref creation".into(),
        ))
    }

    async fn list_references(&self) -> Result<Vec<SecretReferenceSummary>> {
        Ok(Vec::new())
    }

    async fn delete_secret(&self, _secret_ref_id: &str) -> Result<()> {
        Err(CraftoriaError::Internal(
            "secret backend does not support deletion".into(),
        ))
    }
}

/// Query public non-secret metadata pointers (`FR-I4-003`).
pub async fn list_secret_reference_summaries(db: &Database) -> Result<Vec<SecretReferenceSummary>> {
    let rows = sqlx::query(
        "SELECT id, name, backend_type, masked_preview, created_at, updated_at FROM secret_references ORDER BY name ASC",
    )
    .fetch_all(db.read_pool())
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| SecretReferenceSummary {
            id: r.get("id"),
            name: r.get("name"),
            backend_type: r.get("backend_type"),
            masked_preview: r.get("masked_preview"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        })
        .collect())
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
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_SECRET_NAME",
                "secret name cannot be empty",
            ));
        }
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

        let actual_id = upsert_secret_ref_in_db(
            &self.db,
            &id,
            trimmed_name,
            "encrypted_vault",
            &store_key,
            &masked,
            &now,
        )
        .await?;

        Ok(SecretReferenceRecord {
            id: actual_id,
            name: trimmed_name.to_string(),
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
                    "CONFIG_MISSING",
                    format!("secret reference '{secret_ref_id}' not found"),
                )
            })?;

        let backend_type: String = row.get("backend_type");
        let store_key: String = row.get("store_key");

        match backend_type.as_str() {
            "env_ref" => resolve_env_ref_value(secret_ref_id, &store_key, &self.redactor),
            "encrypted_vault" | "os_keychain" => {
                let guard = self.secrets.read().expect("secret map rwlock poisoned");
                guard.get(&store_key).cloned().ok_or_else(|| {
                    CraftoriaError::not_found(
                        "CONFIG_MISSING",
                        format!(
                            "secret material for '{secret_ref_id}' is not loaded in secret store"
                        ),
                    )
                })
            }
            other => Err(CraftoriaError::Internal(format!(
                "unsupported secret backend '{other}'"
            ))),
        }
    }

    async fn put_env_ref(&self, name: &str, env_var: &str) -> Result<SecretReferenceRecord> {
        register_env_ref_secret(&self.db, &self.redactor, name, env_var).await
    }

    async fn list_references(&self) -> Result<Vec<SecretReferenceSummary>> {
        list_secret_reference_summaries(&self.db).await
    }

    async fn delete_secret(&self, secret_ref_id: &str) -> Result<()> {
        let existing =
            sqlx::query("SELECT backend_type, store_key FROM secret_references WHERE id = ?")
                .bind(secret_ref_id)
                .fetch_optional(self.db.read_pool())
                .await?
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "CONFIG_MISSING",
                        format!("secret reference '{secret_ref_id}' not found"),
                    )
                })?;

        let store_key: String = existing.get("store_key");
        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM secret_references WHERE id = ?")
            .bind(secret_ref_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        self.secrets
            .write()
            .expect("secret map rwlock poisoned")
            .remove(&store_key);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedVaultEntry {
    nonce_hex: String,
    ciphertext_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedVaultFile {
    version: u32,
    cipher: String,
    entries: HashMap<String, EncryptedVaultEntry>,
}

impl Default for EncryptedVaultFile {
    fn default() -> Self {
        Self {
            version: 1,
            cipher: "AES-256-GCM".to_string(),
            entries: HashMap::new(),
        }
    }
}

struct VaultInner {
    file: EncryptedVaultFile,
    aead_key: aead::LessSafeKey,
}

/// Persistent AES-256-GCM encrypted secret vault (`I4`, `SECURITY-ARCHITECTURE` §20).
///
/// Ciphertext resides in a dedicated `0600` vault file separate from SQLite (`craftoria.db`)
/// and ordinary backups (`M9`), keyed by `CRAFTORIA_MASTER_KEY` or an isolated `0600` master
/// key file. Fails closed on missing key or AEAD authentication/decryption errors.
#[derive(Clone)]
pub struct EncryptedVaultSecretStore {
    db: Database,
    redactor: SecretRedactor,
    vault_path: PathBuf,
    inner: Arc<AsyncMutex<VaultInner>>,
}

impl EncryptedVaultSecretStore {
    pub async fn open_or_create(
        db: Database,
        redactor: SecretRedactor,
        vault_path: PathBuf,
        key_path: PathBuf,
        master_key_env_name: &str,
        explicit_master_key: Option<&str>,
    ) -> Result<Self> {
        let vault_exists = vault_path.exists();
        let raw_key_bytes = load_or_init_master_key(
            &key_path,
            vault_exists,
            master_key_env_name,
            explicit_master_key,
        )?;
        // Register the vault master key hex (and explicit override) with SecretRedactor (`F-09`)
        // so it can never leak via logs, tool outputs, errors, or backups.
        redactor.register_secret(&hex::encode(raw_key_bytes));
        if let Some(explicit) = explicit_master_key {
            redactor.register_secret(explicit);
        }
        let unbound = aead::UnboundKey::new(&aead::AES_256_GCM, &raw_key_bytes).map_err(|_| {
            CraftoriaError::Config("SECRET_KEY_INVALID: invalid AES-256 key".into())
        })?;
        let aead_key = aead::LessSafeKey::new(unbound);

        let file = if vault_exists {
            set_file_mode_0600(&vault_path)?;
            let raw = std::fs::read(&vault_path).map_err(|e| {
                CraftoriaError::Config(format!(
                    "SECRET_VAULT_UNREADABLE: failed reading secret vault '{}': {e}",
                    vault_path.display()
                ))
            })?;
            let parsed: EncryptedVaultFile = serde_json::from_slice(&raw).map_err(|e| {
                CraftoriaError::Config(format!(
                    "SECRET_DECRYPTION_FAILED: corrupted encrypted vault format: {e}"
                ))
            })?;
            if parsed.version != 1 || parsed.cipher != "AES-256-GCM" {
                return Err(CraftoriaError::Config(format!(
                    "SECRET_DECRYPTION_FAILED: unsupported vault version={} cipher={}",
                    parsed.version, parsed.cipher
                )));
            }
            // Verify and preload every secret entry at startup so restarts keep redaction intact
            // and tampered ciphertext fails closed immediately (`I4`).
            for (store_key, entry) in &parsed.entries {
                let plaintext = decrypt_vault_entry(&aead_key, store_key, entry)?;
                redactor.register_secret(&plaintext);
            }
            parsed
        } else {
            EncryptedVaultFile::default()
        };

        // Preload any `env_ref` values already present at startup into SecretRedactor.
        if let Ok(env_rows) = sqlx::query_scalar::<_, String>(
            "SELECT store_key FROM secret_references WHERE backend_type = 'env_ref'",
        )
        .fetch_all(db.read_pool())
        .await
        {
            for env_var in env_rows {
                if let Ok(val) = std::env::var(&env_var) {
                    redactor.register_secret(&val);
                }
            }
        }

        Ok(Self {
            db,
            redactor,
            vault_path,
            inner: Arc::new(AsyncMutex::new(VaultInner { file, aead_key })),
        })
    }

    pub fn vault_path(&self) -> &Path {
        &self.vault_path
    }

    /// Re-read vault from disk and verify AEAD integrity across every entry (`I4` tamper detection).
    pub async fn verify_disk_integrity(&self) -> Result<()> {
        if !self.vault_path.exists() {
            return Ok(());
        }
        let guard = self.inner.lock().await;
        let raw = std::fs::read(&self.vault_path)
            .map_err(|e| CraftoriaError::Config(format!("SECRET_VAULT_UNREADABLE: {e}")))?;
        let parsed: EncryptedVaultFile = serde_json::from_slice(&raw)
            .map_err(|e| CraftoriaError::Config(format!("SECRET_DECRYPTION_FAILED: {e}")))?;
        if parsed.version != 1 || parsed.cipher != "AES-256-GCM" {
            return Err(CraftoriaError::Config(
                "SECRET_DECRYPTION_FAILED: invalid vault header".into(),
            ));
        }
        for (k, entry) in &parsed.entries {
            let _ = decrypt_vault_entry(&guard.aead_key, k, entry)?;
        }
        Ok(())
    }
}

#[async_trait]
impl SecretStore for EncryptedVaultSecretStore {
    async fn put_secret(&self, name: &str, plaintext: &str) -> Result<SecretReferenceRecord> {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_SECRET_NAME",
                "secret name cannot be empty",
            ));
        }
        if plaintext.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_SECRET",
                "secret value cannot be empty",
            ));
        }

        // Register immediately so even an error path cannot echo plaintext.
        self.redactor.register_secret(plaintext);

        let old_store_key: Option<(String, String)> =
            sqlx::query_as("SELECT backend_type, store_key FROM secret_references WHERE name = ?")
                .bind(trimmed_name)
                .fetch_optional(self.db.read_pool())
                .await?;

        let store_key = format!("craftoria/secret/{}", new_id());
        let masked = mask_secret(plaintext);
        let id = format!("sec_{}", new_id());
        let now = now_utc_iso();

        {
            let mut guard = self.inner.lock().await;
            let enc = encrypt_vault_entry(&guard.aead_key, &store_key, plaintext)?;
            let mut next_file = guard.file.clone();
            if let Some((old_backend, old_key)) = &old_store_key
                && old_backend == "encrypted_vault"
            {
                next_file.entries.remove(old_key);
            }
            next_file.entries.insert(store_key.clone(), enc);
            persist_vault_file(&self.vault_path, &next_file)?;
            guard.file = next_file;
        }

        let actual_id = upsert_secret_ref_in_db(
            &self.db,
            &id,
            trimmed_name,
            "encrypted_vault",
            &store_key,
            &masked,
            &now,
        )
        .await?;

        Ok(SecretReferenceRecord {
            id: actual_id,
            name: trimmed_name.to_string(),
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
                    "CONFIG_MISSING",
                    format!("secret reference '{secret_ref_id}' not found"),
                )
            })?;

        let backend_type: String = row.get("backend_type");
        let store_key: String = row.get("store_key");

        match backend_type.as_str() {
            "env_ref" => resolve_env_ref_value(secret_ref_id, &store_key, &self.redactor),
            "encrypted_vault" | "os_keychain" => {
                let guard = self.inner.lock().await;
                let entry = guard.file.entries.get(&store_key).ok_or_else(|| {
                    CraftoriaError::not_found(
                        "CONFIG_MISSING",
                        format!(
                            "secret material for '{secret_ref_id}' is missing from encrypted vault"
                        ),
                    )
                })?;
                let plaintext = decrypt_vault_entry(&guard.aead_key, &store_key, entry)?;
                self.redactor.register_secret(&plaintext);
                Ok(plaintext)
            }
            other => Err(CraftoriaError::Internal(format!(
                "unsupported secret backend '{other}'"
            ))),
        }
    }

    async fn put_env_ref(&self, name: &str, env_var: &str) -> Result<SecretReferenceRecord> {
        register_env_ref_secret(&self.db, &self.redactor, name, env_var).await
    }

    async fn list_references(&self) -> Result<Vec<SecretReferenceSummary>> {
        list_secret_reference_summaries(&self.db).await
    }

    async fn delete_secret(&self, secret_ref_id: &str) -> Result<()> {
        let row = sqlx::query("SELECT backend_type, store_key FROM secret_references WHERE id = ?")
            .bind(secret_ref_id)
            .fetch_optional(self.db.read_pool())
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "CONFIG_MISSING",
                    format!("secret reference '{secret_ref_id}' not found"),
                )
            })?;
        let backend_type: String = row.get("backend_type");
        let store_key: String = row.get("store_key");

        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM secret_references WHERE id = ?")
            .bind(secret_ref_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        if backend_type == "encrypted_vault" {
            let mut guard = self.inner.lock().await;
            let mut next_file = guard.file.clone();
            if next_file.entries.remove(&store_key).is_some() && self.vault_path.exists() {
                persist_vault_file(&self.vault_path, &next_file)?;
            }
            guard.file = next_file;
        }
        Ok(())
    }
}

async fn upsert_secret_ref_in_db(
    db: &Database,
    id: &str,
    name: &str,
    backend_type: &str,
    store_key: &str,
    masked_preview: &str,
    now: &str,
) -> Result<String> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        r#"
        INSERT INTO secret_references (id, name, backend_type, store_key, masked_preview, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(name) DO UPDATE SET
            backend_type = excluded.backend_type,
            store_key = excluded.store_key,
            masked_preview = excluded.masked_preview,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(id)
    .bind(name)
    .bind(backend_type)
    .bind(store_key)
    .bind(masked_preview)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    let actual_id: (String,) = sqlx::query_as("SELECT id FROM secret_references WHERE name = ?")
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(actual_id.0)
}

fn resolve_env_ref_value(
    secret_ref_id: &str,
    env_var: &str,
    redactor: &SecretRedactor,
) -> Result<String> {
    let val = std::env::var(env_var).map_err(|_| {
        CraftoriaError::not_found(
            "CONFIG_MISSING",
            format!("environment variable for secret ref '{secret_ref_id}' is missing"),
        )
    })?;
    if val.trim().is_empty() {
        return Err(CraftoriaError::not_found(
            "CONFIG_MISSING",
            format!("environment variable for secret ref '{secret_ref_id}' is empty"),
        ));
    }
    redactor.register_secret(&val);
    Ok(val)
}

fn load_or_init_master_key(
    key_path: &Path,
    vault_exists: bool,
    env_name: &str,
    explicit_key: Option<&str>,
) -> Result<[u8; 32]> {
    if let Some(raw) = explicit_key {
        return derive_key_material(raw);
    }
    if !env_name.trim().is_empty()
        && let Ok(env_val) = std::env::var(env_name.trim())
    {
        return derive_key_material(&env_val);
    }

    if key_path.exists() {
        set_file_mode_0600(key_path)?;
        let raw = std::fs::read_to_string(key_path).map_err(|e| {
            CraftoriaError::Config(format!(
                "CONFIG_MISSING: cannot read vault master key '{}': {e}",
                key_path.display()
            ))
        })?;
        return parse_hex_key_32(raw.trim());
    }

    // Fail closed: never regenerate a key when an encrypted vault already exists on disk!
    if vault_exists {
        return Err(CraftoriaError::Config(format!(
            "CONFIG_MISSING: vault master key '{}' is missing while encrypted vault exists",
            key_path.display()
        )));
    }

    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    let encoded = hex::encode(key);
    write_private_atomic(key_path, encoded.as_bytes())?;
    Ok(key)
}

fn derive_key_material(raw: &str) -> Result<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::Config(
            "CONFIG_MISSING: secret vault master key cannot be empty".into(),
        ));
    }
    if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return parse_hex_key_32(trimmed);
    }
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"craftoria-secret-vault-v1");
    let prk = salt.extract(trimmed.as_bytes());
    let info = [b"aes-256-gcm-key".as_slice()];
    let okm = prk
        .expand(&info, HkdfLen32)
        .map_err(|_| CraftoriaError::Internal("HKDF key derivation failed".into()))?;
    let mut out = [0u8; 32];
    okm.fill(&mut out)
        .map_err(|_| CraftoriaError::Internal("HKDF output fill failed".into()))?;
    Ok(out)
}

struct HkdfLen32;
impl hkdf::KeyType for HkdfLen32 {
    fn len(&self) -> usize {
        32
    }
}

fn parse_hex_key_32(hex_str: &str) -> Result<[u8; 32]> {
    let decoded = hex::decode(hex_str).map_err(|e| {
        CraftoriaError::Config(format!("SECRET_KEY_INVALID: malformed hex key: {e}"))
    })?;
    if decoded.len() != 32 {
        return Err(CraftoriaError::Config(format!(
            "SECRET_KEY_INVALID: expected 32-byte key, found {} bytes",
            decoded.len()
        )));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&decoded);
    Ok(key)
}

fn encrypt_vault_entry(
    key: &aead::LessSafeKey,
    store_key: &str,
    plaintext: &str,
) -> Result<EncryptedVaultEntry> {
    let mut nonce_bytes = [0u8; aead::NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = aead::Nonce::assume_unique_for_key(nonce_bytes);
    let aad_str = format!("craftoria-vault-v1:{store_key}");
    let mut buf = plaintext.as_bytes().to_vec();
    key.seal_in_place_append_tag(nonce, aead::Aad::from(aad_str.as_bytes()), &mut buf)
        .map_err(|_| CraftoriaError::Internal("secret encryption failed".into()))?;
    Ok(EncryptedVaultEntry {
        nonce_hex: hex::encode(nonce_bytes),
        ciphertext_hex: hex::encode(buf),
    })
}

fn decrypt_vault_entry(
    key: &aead::LessSafeKey,
    store_key: &str,
    entry: &EncryptedVaultEntry,
) -> Result<String> {
    let nonce_vec = hex::decode(&entry.nonce_hex).map_err(|e| {
        CraftoriaError::Config(format!("SECRET_DECRYPTION_FAILED: bad nonce hex: {e}"))
    })?;
    let nonce_arr: [u8; aead::NONCE_LEN] = nonce_vec.try_into().map_err(|_| {
        CraftoriaError::Config("SECRET_DECRYPTION_FAILED: invalid nonce length".into())
    })?;
    let mut ciphertext = hex::decode(&entry.ciphertext_hex).map_err(|e| {
        CraftoriaError::Config(format!("SECRET_DECRYPTION_FAILED: bad ciphertext hex: {e}"))
    })?;
    let aad_str = format!("craftoria-vault-v1:{store_key}");
    let plain = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce_arr),
            aead::Aad::from(aad_str.as_bytes()),
            &mut ciphertext,
        )
        .map_err(|_| {
            CraftoriaError::Config(
                "SECRET_DECRYPTION_FAILED: AEAD authentication failed for vault entry".into(),
            )
        })?;
    String::from_utf8(plain.to_vec()).map_err(|_| {
        CraftoriaError::Config(
            "SECRET_DECRYPTION_FAILED: decrypted secret is not valid UTF-8".into(),
        )
    })
}

fn persist_vault_file(path: &Path, file: &EncryptedVaultFile) -> Result<()> {
    let json = serde_json::to_vec_pretty(file)
        .map_err(|e| CraftoriaError::Internal(format!("serialize secret vault: {e}")))?;
    write_private_atomic(path, &json)
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            CraftoriaError::Internal(format!(
                "create vault parent dir '{}': {e}",
                parent.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_file_name(format!(
        ".{}.tmp_{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("vault"),
        new_id()
    ));
    std::fs::write(&tmp, bytes).map_err(|e| {
        CraftoriaError::Internal(format!("write secret file '{}': {e}", tmp.display()))
    })?;
    set_file_mode_0600(&tmp)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        CraftoriaError::Internal(format!("commit secret file '{}': {e}", path.display()))
    })?;
    set_file_mode_0600(path)?;
    Ok(())
}

fn set_file_mode_0600(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
            CraftoriaError::Internal(format!("set 0600 permissions on '{}': {e}", path.display()))
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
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
