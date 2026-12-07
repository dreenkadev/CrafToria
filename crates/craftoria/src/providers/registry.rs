use std::net::IpAddr;

use serde::Deserialize;
use sqlx::Row;

use crate::core::config::DeclarativeProviderConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{ProviderHealth, ProviderType};
use crate::providers::capabilities::{ModelRecord, ProviderRecord};
use crate::security::redaction::SecretStore;
use crate::storage::Database;

#[derive(Debug, Clone, Deserialize)]
pub struct CreateProviderInput {
    pub name: String,
    pub provider_type: ProviderType,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProviderInput {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub config_json: Option<serde_json::Value>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateModelInput {
    pub provider_id: String,
    pub model_name: String,
    pub display_name: Option<String>,
    pub context_window: u32,
    #[serde(default = "default_true")]
    pub supports_streaming: bool,
    #[serde(default = "default_true")]
    pub supports_tools: bool,
    #[serde(default)]
    pub supports_vision: bool,
    #[serde(default)]
    pub supports_audio: bool,
    #[serde(default)]
    pub input_cost_micro_usd_per_1k: i64,
    #[serde(default)]
    pub output_cost_micro_usd_per_1k: i64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ModelFilter {
    pub provider_id: Option<String>,
    pub supports_vision: Option<bool>,
    pub supports_tools: Option<bool>,
    pub supports_audio: Option<bool>,
    pub supports_image_generation: Option<bool>,
    pub supports_stt: Option<bool>,
    pub supports_tts: Option<bool>,
}

fn default_true() -> bool {
    true
}

/// Persistence & configuration registry for `providers` and `models` (`A6`, `L2`, `I4`).
#[derive(Clone)]
pub struct ProviderRegistry {
    db: Database,
    secrets: std::sync::Arc<dyn SecretStore>,
    allow_private_endpoints: bool,
}

impl ProviderRegistry {
    pub fn new(
        db: Database,
        secrets: std::sync::Arc<dyn SecretStore>,
        allow_private_endpoints: bool,
    ) -> Self {
        Self {
            db,
            secrets,
            allow_private_endpoints,
        }
    }

    pub async fn create_provider(&self, input: CreateProviderInput) -> Result<ProviderRecord> {
        self.create_provider_linked(input, None, None).await
    }

    pub async fn create_provider_linked(
        &self,
        input: CreateProviderInput,
        explicit_secret_ref_id: Option<String>,
        explicit_secret_ref_name: Option<String>,
    ) -> Result<ProviderRecord> {
        if input.name.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_PROVIDER_NAME",
                "provider name cannot be empty",
            ));
        }

        if let Some(url) = &input.base_url {
            validate_provider_url(url, input.provider_type, self.allow_private_endpoints)?;
        }

        validate_provider_config_headers(&input.config_json)?;

        let secret_ref_id = if let Some(key) = &input.api_key {
            let sec = self
                .secrets
                .put_secret(&format!("provider:{}", input.name), key)
                .await?;
            Some(sec.id)
        } else if let Some(ref_id) = explicit_secret_ref_id {
            // Verify referenced `I4` secret exists cleanly before binding FK.
            let _ = self.secrets.resolve_secret(&ref_id).await?;
            Some(ref_id)
        } else if let Some(ref_name) = explicit_secret_ref_name {
            let list = self.secrets.list_references().await?;
            let found = list
                .into_iter()
                .find(|s| s.name == ref_name)
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "SECRET_NOT_FOUND",
                        format!("secret reference '{ref_name}' not found"),
                    )
                })?;
            Some(found.id)
        } else {
            None
        };

        let id = format!("prv_{}", new_id());
        let now = now_utc_iso();
        let config_val = if input.config_json.is_null() {
            serde_json::json!({})
        } else {
            input.config_json
        };
        let config_str = serde_json::to_string(&config_val).map_err(|e| {
            CraftoriaError::validation("INVALID_CONFIG_JSON", format!("invalid config_json: {e}"))
        })?;
        let enabled_int = if input.enabled { 1i64 } else { 0i64 };

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO providers (
                id, name, provider_type, base_url, secret_ref_id, config_json,
                enabled, health_status, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'unknown', ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.name)
        .bind(input.provider_type.as_str())
        .bind(&input.base_url)
        .bind(&secret_ref_id)
        .bind(&config_str)
        .bind(enabled_int)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "PROVIDER_NAME_CONFLICT",
                format!("provider '{}' already exists", input.name),
            ));
        }
        res?;
        tx.commit().await?;

        Ok(ProviderRecord {
            id,
            name: input.name,
            provider_type: input.provider_type,
            base_url: input.base_url,
            secret_ref_id,
            config_json: config_val,
            enabled: input.enabled,
            health_status: ProviderHealth::Unknown,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn update_provider(
        &self,
        provider_id: &str,
        input: UpdateProviderInput,
    ) -> Result<ProviderRecord> {
        let existing = self.get_provider(provider_id).await?.ok_or_else(|| {
            CraftoriaError::not_found(
                "PROVIDER_NOT_FOUND",
                format!("provider '{provider_id}' not found"),
            )
        })?;

        let new_base_url = match input.base_url {
            Some(url) => {
                validate_provider_url(&url, existing.provider_type, self.allow_private_endpoints)?;
                Some(url)
            }
            None => existing.base_url.clone(),
        };

        let origin_changed = url_origin_tuple(existing.base_url.as_deref())
            != url_origin_tuple(new_base_url.as_deref());
        let new_secret_ref = if let Some(key) = &input.api_key {
            let sec = self
                .secrets
                .put_secret(&format!("provider:{}", existing.name), key)
                .await?;
            Some(sec.id)
        } else if origin_changed {
            // Security (`F-04`): prevent exfiltrating an existing provider secret by redirecting `base_url`.
            None
        } else {
            existing.secret_ref_id.clone()
        };

        let new_config = input
            .config_json
            .unwrap_or_else(|| existing.config_json.clone());
        validate_provider_config_headers(&new_config)?;
        let config_str = serde_json::to_string(&new_config).map_err(|e| {
            CraftoriaError::validation("INVALID_CONFIG_JSON", format!("invalid config_json: {e}"))
        })?;
        let new_enabled = input.enabled.unwrap_or(existing.enabled);
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE providers SET base_url = ?, secret_ref_id = ?, config_json = ?, enabled = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&new_base_url)
        .bind(&new_secret_ref)
        .bind(&config_str)
        .bind(if new_enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(provider_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        self.get_provider(provider_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("PROVIDER_NOT_FOUND", "provider disappeared after update")
        })
    }

    pub async fn get_provider(&self, provider_id: &str) -> Result<Option<ProviderRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, provider_type, base_url, secret_ref_id, config_json,
                   enabled, health_status, created_at, updated_at
            FROM providers WHERE id = ?
            "#,
        )
        .bind(provider_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_provider))
    }

    pub async fn list_providers(&self) -> Result<Vec<ProviderRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, provider_type, base_url, secret_ref_id, config_json,
                   enabled, health_status, created_at, updated_at
            FROM providers ORDER BY created_at ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_provider).collect())
    }

    pub async fn update_health(&self, provider_id: &str, health: ProviderHealth) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE providers SET health_status = ?, updated_at = ? WHERE id = ?")
            .bind(health.as_str())
            .bind(&now)
            .bind(provider_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn register_model(&self, input: CreateModelInput) -> Result<ModelRecord> {
        self.register_model_with_media_caps(input, false, false, false)
            .await
    }

    pub async fn register_model_with_media_caps(
        &self,
        input: CreateModelInput,
        supports_image_generation: bool,
        supports_stt: bool,
        supports_tts: bool,
    ) -> Result<ModelRecord> {
        if input.context_window == 0 {
            return Err(CraftoriaError::validation(
                "INVALID_CONTEXT_WINDOW",
                "context_window must be > 0",
            ));
        }

        let id = format!("mod_{}", new_id());
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO models (
                id, provider_id, model_name, display_name, context_window,
                supports_streaming, supports_tools, supports_vision, supports_audio,
                supports_image_generation, supports_stt, supports_tts,
                input_cost_micro_usd_per_1k, output_cost_micro_usd_per_1k, enabled
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.provider_id)
        .bind(&input.model_name)
        .bind(&input.display_name)
        .bind(input.context_window as i64)
        .bind(bool_int(input.supports_streaming))
        .bind(bool_int(input.supports_tools))
        .bind(bool_int(input.supports_vision))
        .bind(bool_int(input.supports_audio))
        .bind(bool_int(supports_image_generation))
        .bind(bool_int(supports_stt))
        .bind(bool_int(supports_tts))
        .bind(input.input_cost_micro_usd_per_1k.max(0))
        .bind(input.output_cost_micro_usd_per_1k.max(0))
        .bind(bool_int(input.enabled))
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res {
            let msg = db_err.message();
            if msg.contains("FOREIGN KEY") {
                return Err(CraftoriaError::validation(
                    "PROVIDER_NOT_FOUND",
                    format!("provider '{}' does not exist", input.provider_id),
                ));
            }
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::conflict(
                    "MODEL_ALREADY_EXISTS",
                    format!(
                        "model '{}' already exists for provider '{}'",
                        input.model_name, input.provider_id
                    ),
                ));
            }
        }
        res?;
        tx.commit().await?;

        Ok(ModelRecord {
            id,
            provider_id: input.provider_id,
            model_name: input.model_name,
            display_name: input.display_name,
            context_window: input.context_window,
            supports_streaming: input.supports_streaming,
            supports_tools: input.supports_tools,
            supports_vision: input.supports_vision,
            supports_audio: input.supports_audio,
            supports_image_generation,
            supports_stt,
            supports_tts,
            input_cost_micro_usd_per_1k: input.input_cost_micro_usd_per_1k.max(0),
            output_cost_micro_usd_per_1k: input.output_cost_micro_usd_per_1k.max(0),
            enabled: input.enabled,
        })
    }

    pub async fn update_model_multimodal_capabilities(
        &self,
        model_id: &str,
        supports_image_generation: bool,
        supports_stt: bool,
        supports_tts: bool,
    ) -> Result<ModelRecord> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "UPDATE models SET supports_image_generation = ?, supports_stt = ?, supports_tts = ? WHERE id = ?",
        )
        .bind(bool_int(supports_image_generation))
        .bind(bool_int(supports_stt))
        .bind(bool_int(supports_tts))
        .bind(model_id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "MODEL_NOT_FOUND",
                format!("model '{model_id}' not found"),
            ));
        }
        tx.commit().await?;
        self.get_model(model_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("MODEL_NOT_FOUND", format!("model '{model_id}' not found"))
        })
    }

    pub async fn get_model(&self, model_id: &str) -> Result<Option<ModelRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, provider_id, model_name, display_name, context_window,
                   supports_streaming, supports_tools, supports_vision, supports_audio,
                   supports_image_generation, supports_stt, supports_tts,
                   input_cost_micro_usd_per_1k, output_cost_micro_usd_per_1k, enabled
            FROM models WHERE id = ?
            "#,
        )
        .bind(model_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_model))
    }

    pub async fn list_models(
        &self,
        provider_id: Option<&str>,
        supports_vision: Option<bool>,
        supports_tools: Option<bool>,
    ) -> Result<Vec<ModelRecord>> {
        self.list_models_filtered(&ModelFilter {
            provider_id: provider_id.map(str::to_string),
            supports_vision,
            supports_tools,
            ..Default::default()
        })
        .await
    }

    pub async fn list_models_filtered(&self, filter: &ModelFilter) -> Result<Vec<ModelRecord>> {
        let vis = filter.supports_vision.map(bool_int);
        let tls = filter.supports_tools.map(bool_int);
        let aud = filter.supports_audio.map(bool_int);
        let img = filter.supports_image_generation.map(bool_int);
        let stt = filter.supports_stt.map(bool_int);
        let tts = filter.supports_tts.map(bool_int);

        let rows = sqlx::query(
            r#"
            SELECT id, provider_id, model_name, display_name, context_window,
                   supports_streaming, supports_tools, supports_vision, supports_audio,
                   supports_image_generation, supports_stt, supports_tts,
                   input_cost_micro_usd_per_1k, output_cost_micro_usd_per_1k, enabled
            FROM models
            WHERE (? IS NULL OR provider_id = ?)
              AND (? IS NULL OR supports_vision = ?)
              AND (? IS NULL OR supports_tools = ?)
              AND (? IS NULL OR supports_audio = ?)
              AND (? IS NULL OR supports_image_generation = ?)
              AND (? IS NULL OR supports_stt = ?)
              AND (? IS NULL OR supports_tts = ?)
            ORDER BY model_name ASC
            "#,
        )
        .bind(filter.provider_id.as_deref())
        .bind(filter.provider_id.as_deref())
        .bind(vis)
        .bind(vis)
        .bind(tls)
        .bind(tls)
        .bind(aud)
        .bind(aud)
        .bind(img)
        .bind(img)
        .bind(stt)
        .bind(stt)
        .bind(tts)
        .bind(tts)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_model).collect())
    }

    pub async fn list_enabled_candidates(&self) -> Result<Vec<(ProviderRecord, ModelRecord)>> {
        let rows = sqlx::query(
            r#"
            SELECT
                p.id AS p_id, p.name AS p_name, p.provider_type, p.base_url,
                p.secret_ref_id, p.config_json AS p_config_json, p.enabled AS p_enabled,
                p.health_status, p.created_at AS p_created_at, p.updated_at AS p_updated_at,
                m.id AS m_id, m.provider_id, m.model_name, m.display_name, m.context_window,
                m.supports_streaming, m.supports_tools, m.supports_vision, m.supports_audio,
                m.supports_image_generation, m.supports_stt, m.supports_tts,
                m.input_cost_micro_usd_per_1k, m.output_cost_micro_usd_per_1k, m.enabled AS m_enabled
            FROM models m
            INNER JOIN providers p ON p.id = m.provider_id
            WHERE p.enabled = 1 AND m.enabled = 1
            ORDER BY m.id ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let p_config: String = r.get("p_config_json");
                let prov = ProviderRecord {
                    id: r.get("p_id"),
                    name: r.get("p_name"),
                    provider_type: ProviderType::from_db(
                        r.get::<String, _>("provider_type").as_str(),
                    )
                    .unwrap_or(ProviderType::Custom),
                    base_url: r.get("base_url"),
                    secret_ref_id: r.get("secret_ref_id"),
                    config_json: serde_json::from_str(&p_config).unwrap_or(serde_json::json!({})),
                    enabled: r.get::<i64, _>("p_enabled") == 1,
                    health_status: ProviderHealth::from_db(
                        r.get::<String, _>("health_status").as_str(),
                    )
                    .unwrap_or(ProviderHealth::Unknown),
                    created_at: r.get("p_created_at"),
                    updated_at: r.get("p_updated_at"),
                };
                let model = ModelRecord {
                    id: r.get("m_id"),
                    provider_id: r.get("provider_id"),
                    model_name: r.get("model_name"),
                    display_name: r.get("display_name"),
                    context_window: r.get::<i64, _>("context_window") as u32,
                    supports_streaming: r.get::<i64, _>("supports_streaming") == 1,
                    supports_tools: r.get::<i64, _>("supports_tools") == 1,
                    supports_vision: r.get::<i64, _>("supports_vision") == 1,
                    supports_audio: r.get::<i64, _>("supports_audio") == 1,
                    supports_image_generation: r.get::<i64, _>("supports_image_generation") == 1,
                    supports_stt: r.get::<i64, _>("supports_stt") == 1,
                    supports_tts: r.get::<i64, _>("supports_tts") == 1,
                    input_cost_micro_usd_per_1k: r.get("input_cost_micro_usd_per_1k"),
                    output_cost_micro_usd_per_1k: r.get("output_cost_micro_usd_per_1k"),
                    enabled: r.get::<i64, _>("m_enabled") == 1,
                };
                (prov, model)
            })
            .collect())
    }

    pub async fn resolve_api_key(&self, provider: &ProviderRecord) -> Result<Option<String>> {
        match &provider.secret_ref_id {
            Some(ref_id) => Ok(Some(self.secrets.resolve_secret(ref_id).await?)),
            None => Ok(None),
        }
    }

    /// Resolve OpenAI-compatible `model` field (`model_id`, `model_name`, or `<provider>/<model>`).
    pub async fn resolve_model_identifier(&self, identifier: &str) -> Result<Option<String>> {
        let trimmed = identifier.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let candidates = self.list_enabled_candidates().await?;
        if let Some((_, m)) = candidates.iter().find(|(_, m)| m.id == trimmed) {
            return Ok(Some(m.id.clone()));
        }
        if let Some((prov_name, model_name)) = trimmed.split_once('/')
            && let Some((_, m)) = candidates.iter().find(|(p, m)| {
                p.name.eq_ignore_ascii_case(prov_name.trim()) && m.model_name == model_name.trim()
            })
        {
            return Ok(Some(m.id.clone()));
        }
        if let Some((_, m)) = candidates.iter().find(|(_, m)| m.model_name == trimmed) {
            return Ok(Some(m.id.clone()));
        }
        Ok(None)
    }

    /// Sync declarative `L5` config providers & models idempotently on startup (`FR-L2-002`).
    pub async fn sync_declarative_providers(
        &self,
        entries: &[DeclarativeProviderConfig],
    ) -> Result<usize> {
        let existing_providers = self.list_providers().await?;
        let mut synced = 0usize;

        for entry in entries {
            let prov = if let Some(found) = existing_providers
                .iter()
                .find(|p| p.name == entry.name)
                .cloned()
            {
                found
            } else {
                let api_key = entry
                    .api_key_env
                    .as_deref()
                    .and_then(|var| std::env::var(var).ok())
                    .filter(|s| !s.trim().is_empty());
                let mut cfg = serde_json::json!({});
                if let Some(ah) = &entry.auth_header {
                    cfg["auth_header"] = serde_json::json!(ah);
                }
                if let Some(ap) = &entry.auth_prefix {
                    cfg["auth_prefix"] = serde_json::json!(ap);
                }
                if !entry.headers.is_empty() {
                    cfg["headers"] = serde_json::json!(entry.headers);
                }
                if let Some(t) = entry.timeout_secs {
                    cfg["timeout_secs"] = serde_json::json!(t);
                }

                self.create_provider_linked(
                    CreateProviderInput {
                        name: entry.name.clone(),
                        provider_type: entry.provider_type,
                        base_url: entry.base_url.clone(),
                        api_key,
                        config_json: cfg,
                        enabled: entry.enabled,
                    },
                    None,
                    entry.secret_ref_name.clone(),
                )
                .await?
            };

            let existing_models = self.list_models(Some(&prov.id), None, None).await?;
            for m in &entry.models {
                if !existing_models
                    .iter()
                    .any(|em| em.model_name == m.model_name)
                {
                    let _ = self
                        .register_model_with_media_caps(
                            CreateModelInput {
                                provider_id: prov.id.clone(),
                                model_name: m.model_name.clone(),
                                display_name: m.display_name.clone(),
                                context_window: m.context_window,
                                supports_streaming: m.supports_streaming,
                                supports_tools: m.supports_tools,
                                supports_vision: m.supports_vision,
                                supports_audio: m.supports_audio,
                                input_cost_micro_usd_per_1k: m.input_cost_micro_usd_per_1k,
                                output_cost_micro_usd_per_1k: m.output_cost_micro_usd_per_1k,
                                enabled: m.enabled,
                            },
                            m.supports_image_generation,
                            m.supports_stt,
                            m.supports_tts,
                        )
                        .await?;
                }
            }
            synced += 1;
        }
        Ok(synced)
    }
}

fn validate_provider_config_headers(config_json: &serde_json::Value) -> Result<()> {
    if let Some(hdrs) = config_json.get("headers").and_then(|v| v.as_object()) {
        for key in hdrs.keys() {
            let lower = key.to_ascii_lowercase();
            if lower == "authorization" || lower == "x-api-key" {
                return Err(CraftoriaError::validation(
                    "SECRET_IN_CONFIG_FORBIDDEN",
                    format!(
                        "custom header '{key}' cannot embed credentials in config_json; use api_key / secret_ref_id (I4)"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Validates provider URLs against disallowed schemes and cloud metadata SSRF targets (`I10`, `L2`).
pub fn validate_provider_url(
    raw: &str,
    provider_type: ProviderType,
    allow_private_endpoints: bool,
) -> Result<()> {
    let parsed = url::Url::parse(raw).map_err(|e| {
        CraftoriaError::validation("INVALID_PROVIDER_URL", format!("invalid URL '{raw}': {e}"))
    })?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(CraftoriaError::forbidden(
                "SSRF_SCHEME_BLOCKED",
                format!("URL scheme '{other}' is not allowed for providers"),
            ));
        }
    }

    let Some(host) = parsed.host_str() else {
        return Err(CraftoriaError::validation(
            "INVALID_PROVIDER_URL",
            "provider URL missing host",
        ));
    };

    // Always block link-local / cloud metadata addresses (169.254.0.0/16, fe80::/10, fd00:ec2::254).
    let unbracketed_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = unbracketed_host.parse::<IpAddr>() {
        if is_metadata_or_link_local(ip) {
            return Err(CraftoriaError::forbidden(
                "SSRF_BLOCKED",
                format!("link-local/metadata address '{ip}' is blocked"),
            ));
        }

        let is_local_ollama = provider_type == ProviderType::Ollama && ip.is_loopback();
        if !allow_private_endpoints && !is_local_ollama && is_private_or_loopback(ip) {
            return Err(CraftoriaError::forbidden(
                "SSRF_BLOCKED",
                format!("private/loopback provider endpoint '{ip}' is blocked"),
            ));
        }
    } else if unbracketed_host.eq_ignore_ascii_case("localhost")
        && !allow_private_endpoints
        && provider_type != ProviderType::Ollama
    {
        return Err(CraftoriaError::forbidden(
            "SSRF_BLOCKED",
            "localhost endpoint requires Ollama provider type or allow_private_endpoints=true",
        ));
    }

    Ok(())
}

fn url_origin_tuple(raw: Option<&str>) -> Option<(String, String, u16)> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(0);
    Some((parsed.scheme().to_ascii_lowercase(), host, port))
}

fn is_metadata_or_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_link_local();
            }
            (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn is_private_or_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_or_loopback(IpAddr::V4(mapped));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn bool_int(b: bool) -> i64 {
    if b { 1 } else { 0 }
}

fn row_to_provider(r: sqlx::sqlite::SqliteRow) -> ProviderRecord {
    let cfg_str: String = r.get("config_json");
    let ptype: String = r.get("provider_type");
    let health: String = r.get("health_status");

    ProviderRecord {
        id: r.get("id"),
        name: r.get("name"),
        provider_type: ProviderType::from_db(&ptype).unwrap_or(ProviderType::Custom),
        base_url: r.get("base_url"),
        secret_ref_id: r.get("secret_ref_id"),
        config_json: serde_json::from_str(&cfg_str).unwrap_or(serde_json::json!({})),
        enabled: r.get::<i64, _>("enabled") == 1,
        health_status: ProviderHealth::from_db(&health).unwrap_or(ProviderHealth::Unknown),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_model(r: sqlx::sqlite::SqliteRow) -> ModelRecord {
    ModelRecord {
        id: r.get("id"),
        provider_id: r.get("provider_id"),
        model_name: r.get("model_name"),
        display_name: r.get("display_name"),
        context_window: r.get::<i64, _>("context_window") as u32,
        supports_streaming: r.get::<i64, _>("supports_streaming") == 1,
        supports_tools: r.get::<i64, _>("supports_tools") == 1,
        supports_vision: r.get::<i64, _>("supports_vision") == 1,
        supports_audio: r.get::<i64, _>("supports_audio") == 1,
        supports_image_generation: r
            .try_get::<i64, _>("supports_image_generation")
            .unwrap_or(0)
            == 1,
        supports_stt: r.try_get::<i64, _>("supports_stt").unwrap_or(0) == 1,
        supports_tts: r.try_get::<i64, _>("supports_tts").unwrap_or(0) == 1,
        input_cost_micro_usd_per_1k: r.get("input_cost_micro_usd_per_1k"),
        output_cost_micro_usd_per_1k: r.get("output_cost_micro_usd_per_1k"),
        enabled: r.get::<i64, _>("enabled") == 1,
    }
}
