use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;

use crate::core::config::AppConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::now_utc_iso;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

const SENSITIVE_KEY_MARKERS: &[&str] = &[
    "api_key",
    "apikey",
    "secret",
    "password",
    "passwd",
    "private_key",
    "bearer_token",
    "auth_token",
    "master_key",
    "client_secret",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeSettingEntry {
    pub key: String,
    pub value: Value,
    pub updated_at: String,
}

/// Persisted `app_settings` store & non-secret `GET /api/v1/system/config` snapshot builder (`L5`).
#[derive(Clone)]
pub struct ConfigStore {
    db: Database,
    audit: AuditLogger,
    redactor: SecretRedactor,
}

impl ConfigStore {
    pub fn new(db: Database, audit: AuditLogger, redactor: SecretRedactor) -> Self {
        Self {
            db,
            audit,
            redactor,
        }
    }

    pub async fn get(&self, key: &str) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT value_json FROM app_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(self.db.read_pool())
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let raw: String = row.get("value_json");
        let parsed = serde_json::from_str::<Value>(&raw).map_err(|e| {
            CraftoriaError::Internal(format!("corrupt app_settings JSON for '{key}': {e}"))
        })?;
        Ok(Some(parsed))
    }

    pub async fn list_all(&self) -> Result<Vec<RuntimeSettingEntry>> {
        let rows =
            sqlx::query("SELECT key, value_json, updated_at FROM app_settings ORDER BY key ASC")
                .fetch_all(self.db.read_pool())
                .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let key: String = row.get("key");
            let raw: String = row.get("value_json");
            let val = serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null);
            out.push(RuntimeSettingEntry {
                key,
                value: self.redactor.redact_json(&val),
                updated_at: row.get("updated_at"),
            });
        }
        Ok(out)
    }

    pub async fn set(
        &self,
        key: &str,
        value: &Value,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<RuntimeSettingEntry> {
        let mut map = BTreeMap::new();
        map.insert(key.to_string(), value.clone());
        let updated = self.patch_many(&map, actor_id, correlation_id).await?;
        updated
            .into_iter()
            .next()
            .ok_or_else(|| CraftoriaError::Internal("setting update produced no entry".into()))
    }

    /// Validate and atomically persist runtime configuration settings (`L5`).
    /// Never stores plaintext secrets (`I4`, `SECURITY-ARCHITECTURE` §12.3).
    pub async fn patch_many(
        &self,
        updates: &BTreeMap<String, Value>,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<Vec<RuntimeSettingEntry>> {
        if updates.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_CONFIG_UPDATE",
                "at least one setting key must be provided",
            ));
        }

        for (k, v) in updates {
            validate_setting_key_value(k, v)?;
        }

        let now = now_utc_iso();
        let mut results = Vec::with_capacity(updates.len());
        let mut tx = self.db.begin_write().await?;

        for (k, v) in updates {
            let val_str = serde_json::to_string(v).map_err(|e| {
                CraftoriaError::validation("INVALID_SETTING_JSON", format!("'{k}': {e}"))
            })?;
            sqlx::query(
                r#"
                INSERT INTO app_settings (key, value_json, updated_at)
                VALUES (?, ?, ?)
                ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
                "#,
            )
            .bind(k)
            .bind(&val_str)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            results.push(RuntimeSettingEntry {
                key: k.clone(),
                value: v.clone(),
                updated_at: now.clone(),
            });
        }

        let keys: Vec<&String> = updates.keys().collect();
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "system_config_updated".to_string(),
                    target_resource: "app_settings".to_string(),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "keys": keys }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        tx.commit().await?;
        Ok(results)
    }

    /// Build non-secret `GET /api/v1/system/config` payload merging `AppConfig` and persisted `app_settings` (`L5`, `I4`).
    pub async fn build_public_config_snapshot(&self, cfg: &AppConfig) -> Result<Value> {
        let entries = self.list_all().await?;
        let mut settings_map = serde_json::Map::new();
        for e in entries {
            settings_map.insert(e.key, e.value);
        }

        let ui_mode = settings_map
            .get("ui_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("beginner")
            .to_string();
        let animations_enabled = settings_map
            .get("animations_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let default_risk_policy = settings_map
            .get("default_risk_policy")
            .and_then(|v| v.as_str())
            .unwrap_or("ask_medium")
            .to_string();

        // Serialize static config and scrub any defensive patterns before merging.
        let mut static_json = serde_json::to_value(cfg)
            .map_err(|e| CraftoriaError::Internal(format!("serialize AppConfig: {e}")))?;
        static_json = self.redactor.redact_json(&static_json);

        // Omit raw local filesystem vault/master key paths beyond clean metadata.
        if let Some(sec_obj) = static_json
            .get_mut("secrets")
            .and_then(|v| v.as_object_mut())
        {
            sec_obj.remove("master_key_env");
            sec_obj.insert(
                "master_key_configured".to_string(),
                Value::Bool(
                    std::env::var(&cfg.secrets.master_key_env)
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .is_some(),
                ),
            );
        }

        Ok(serde_json::json!({
            "deployment_mode": cfg.server.deployment_mode,
            "ui_mode": ui_mode,
            "default_risk_policy": default_risk_policy,
            "animations_enabled": animations_enabled,
            "config": static_json,
            "settings": Value::Object(settings_map),
            "openai_compatible": {
                "enabled": true,
                "models_endpoint": "/v1/models",
                "chat_completions_endpoint": "/v1/chat/completions"
            }
        }))
    }
}

pub fn validate_setting_key_value(key: &str, value: &Value) -> Result<()> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed != key {
        return Err(CraftoriaError::validation(
            "INVALID_SETTING_KEY",
            "setting key must be non-empty, trimmed, and <= 128 chars",
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(CraftoriaError::validation(
            "INVALID_SETTING_KEY",
            format!("setting key '{key}' contains unsupported characters"),
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    if SENSITIVE_KEY_MARKERS.iter().any(|m| lower.contains(m)) {
        return Err(CraftoriaError::validation(
            "SECRET_IN_CONFIG_FORBIDDEN",
            format!("setting '{key}' cannot store credentials; use I4 Secrets Manager"),
        ));
    }

    if contains_secret_like_value(value) {
        return Err(CraftoriaError::validation(
            "SECRET_IN_CONFIG_FORBIDDEN",
            format!(
                "value for '{key}' looks like a plaintext credential or key; use I4 Secrets Manager"
            ),
        ));
    }

    match trimmed {
        "ui_mode" => match value.as_str() {
            Some("beginner" | "advanced") => {}
            _ => {
                return Err(CraftoriaError::validation(
                    "INVALID_SETTING_VALUE",
                    "ui_mode must be 'beginner' or 'advanced'",
                ));
            }
        },
        "default_risk_policy" => match value.as_str() {
            Some("auto_low" | "ask_medium" | "ask_all" | "deny_all") => {}
            _ => {
                return Err(CraftoriaError::validation(
                    "INVALID_SETTING_VALUE",
                    "default_risk_policy must be one of auto_low, ask_medium, ask_all, deny_all",
                ));
            }
        },
        "animations_enabled" => {
            if !value.is_boolean() {
                return Err(CraftoriaError::validation(
                    "INVALID_SETTING_VALUE",
                    "animations_enabled must be a boolean",
                ));
            }
        }
        "provider_fallback_chain" => {
            let Some(arr) = value.as_array() else {
                return Err(CraftoriaError::validation(
                    "INVALID_SETTING_VALUE",
                    "provider_fallback_chain must be an array of model IDs",
                ));
            };
            if !arr.iter().all(|v| v.is_string()) {
                return Err(CraftoriaError::validation(
                    "INVALID_SETTING_VALUE",
                    "provider_fallback_chain entries must be strings",
                ));
            }
        }
        _ => {}
    }

    Ok(())
}

fn contains_secret_like_value(value: &Value) -> bool {
    match value {
        Value::String(s) => {
            let t = s.trim();
            t.starts_with("sk-")
                || t.starts_with("sk_ant_")
                || t.starts_with("ghp_")
                || t.starts_with("xoxb-")
                || t.starts_with("-----BEGIN ")
                || t.starts_with("Bearer ")
        }
        Value::Array(items) => items.iter().any(contains_secret_like_value),
        Value::Object(map) => map.iter().any(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            SENSITIVE_KEY_MARKERS.iter().any(|m| kl.contains(m)) || contains_secret_like_value(v)
        }),
        _ => false,
    }
}
