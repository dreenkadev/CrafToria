use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use sqlx::Row;

use crate::core::config::ProvidersConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::types::ProviderHealth;
use crate::providers::adapters::{
    AdapterCallContext, AdapterRegistry, ProviderAdapter, default_base_url,
};
use crate::providers::capabilities::{ModelRecord, ProviderRecord, RequiredCapabilities};
use crate::providers::registry::ProviderRegistry;
use crate::storage::Database;

#[derive(Clone)]
pub struct ResolvedRouteCandidate {
    pub provider: ProviderRecord,
    pub model: ModelRecord,
    pub adapter: Arc<dyn ProviderAdapter>,
    pub call_context: AdapterCallContext,
}

/// Capability-aware Provider Router (`A6`, `CRAFTORIA-AGENT-RUNTIME-DESIGN` Section 9).
#[derive(Clone)]
pub struct ProviderRouter {
    db: Database,
    registry: ProviderRegistry,
    adapters: AdapterRegistry,
    config: ProvidersConfig,
}

impl ProviderRouter {
    pub fn new(
        db: Database,
        registry: ProviderRegistry,
        adapters: AdapterRegistry,
        config: ProvidersConfig,
    ) -> Self {
        Self {
            db,
            registry,
            adapters,
            config,
        }
    }

    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    pub fn adapters(&self) -> &AdapterRegistry {
        &self.adapters
    }

    /// Resolve ordered candidate chain `[primary, fallback_1, ...]` matching `required`.
    /// Resolution order (`AGENT-RUNTIME-DESIGN` Section 9):
    /// `explicit_model_id` -> `agent.preferred_model_id` -> `agent_roles.default_model_id` -> enabled capable models.
    pub async fn resolve_route(
        &self,
        explicit_model_id: Option<&str>,
        agent_preferred_model_id: Option<&str>,
        role_default_model_id: Option<&str>,
        required: &RequiredCapabilities,
    ) -> Result<Vec<ResolvedRouteCandidate>> {
        let all_enabled = self.registry.list_enabled_candidates().await?;
        if all_enabled.is_empty() {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "NO_PROVIDER_CONFIGURED",
                message: "No enabled AI provider/model is configured. Configure an AI provider to run tasks."
                    .to_string(),
                retryable: false,
            });
        }

        // Collect fallback IDs from global `app_settings` (`provider_fallback_chain`) if configured.
        let global_fallbacks = self.load_global_fallback_chain().await?;

        let mut ordered_ids: Vec<String> = Vec::new();
        for candidate_id in [
            explicit_model_id,
            agent_preferred_model_id,
            role_default_model_id,
        ]
        .into_iter()
        .flatten()
        {
            if !ordered_ids.iter().any(|x| x == candidate_id) {
                ordered_ids.push(candidate_id.to_string());
            }
        }

        // Append provider-specific fallback_model_ids if primary provider defines any.
        if let Some(first_id) = ordered_ids.first().cloned()
            && let Some((primary_prov, _)) = all_enabled.iter().find(|(_, m)| m.id == first_id)
            && let Some(arr) = primary_prov
                .config_json
                .get("fallback_model_ids")
                .and_then(|v| v.as_array())
        {
            for item in arr {
                if let Some(id_str) = item.as_str()
                    && !ordered_ids.iter().any(|x| x == id_str)
                {
                    ordered_ids.push(id_str.to_string());
                }
            }
        }

        for fid in global_fallbacks {
            if !ordered_ids.iter().any(|x| x == &fid) {
                ordered_ids.push(fid);
            }
        }

        // Finally append remaining enabled models so auto-selection works when no preference is set,
        // or capability-compatible fallback exists if explicitly preferred model lacks a capability.
        for (_, m) in &all_enabled {
            if !ordered_ids.iter().any(|x| x == &m.id) {
                ordered_ids.push(m.id.clone());
            }
        }

        let mut seen = HashSet::new();
        let mut eligible = Vec::new();
        let mut mismatch_reasons = Vec::new();

        for target_id in ordered_ids {
            if !seen.insert(target_id.clone()) {
                continue;
            }
            if let Some((prov, model)) = all_enabled.iter().find(|(_, m)| m.id == target_id) {
                if required.satisfied_by(model) {
                    // Build non-secret call context here; API keys are decrypted lazily only for the
                    // candidate actually attempted (`F-33`).
                    let call_context = self.build_call_context_without_secret(prov);
                    let adapter = self.adapters.resolve_adapter(prov);
                    eligible.push(ResolvedRouteCandidate {
                        provider: prov.clone(),
                        model: model.clone(),
                        adapter,
                        call_context,
                    });
                    if eligible.len() > self.config.max_fallback_hops {
                        break;
                    }
                } else if let Some(reason) = required.mismatch_reason(model) {
                    mismatch_reasons.push(reason);
                }
            }
        }

        if eligible.is_empty() {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "CAPABILITY_MISMATCH",
                message: format!(
                    "No enabled model satisfies required capabilities ({})",
                    if mismatch_reasons.is_empty() {
                        "none matched".to_string()
                    } else {
                        mismatch_reasons.join("; ")
                    }
                ),
                retryable: false,
            });
        }

        Ok(eligible)
    }

    pub fn build_call_context_without_secret(&self, prov: &ProviderRecord) -> AdapterCallContext {
        let base_url = prov
            .base_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_base_url(prov.provider_type).to_string());

        let timeout_secs = prov
            .config_json
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(self.config.default_timeout_secs)
            .max(1);

        AdapterCallContext {
            provider_id: prov.id.clone(),
            base_url,
            api_key: None,
            timeout: Duration::from_secs(timeout_secs),
            config_json: prov.config_json.clone(),
            allow_private_endpoints: self.config.allow_private_endpoints,
        }
    }

    pub async fn build_call_context(&self, prov: &ProviderRecord) -> Result<AdapterCallContext> {
        let mut ctx = self.build_call_context_without_secret(prov);
        ctx.api_key = self.registry.resolve_api_key(prov).await?;
        Ok(ctx)
    }

    pub async fn test_provider_health(&self, provider_id: &str) -> Result<(ProviderHealth, u64)> {
        let prov = self
            .registry
            .get_provider(provider_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "PROVIDER_NOT_FOUND",
                    format!("provider '{provider_id}' not found"),
                )
            })?;
        let ctx = self.build_call_context(&prov).await?;
        let adapter = self.adapters.resolve_adapter(&prov);

        match adapter.health_check(&ctx).await {
            Ok(latency_ms) => {
                self.registry
                    .update_health(provider_id, ProviderHealth::Healthy)
                    .await?;
                Ok((ProviderHealth::Healthy, latency_ms))
            }
            Err(err) => {
                let status = match err {
                    crate::providers::types::ProviderError::Timeout(_) => {
                        ProviderHealth::Unreachable
                    }
                    crate::providers::types::ProviderError::RateLimited { .. } => {
                        ProviderHealth::Degraded
                    }
                    _ => ProviderHealth::Unreachable,
                };
                self.registry.update_health(provider_id, status).await?;
                Err(CraftoriaError::ProviderUnavailable {
                    code: "PROVIDER_UNREACHABLE",
                    message: err.to_string(),
                    retryable: true,
                })
            }
        }
    }

    async fn load_global_fallback_chain(&self) -> Result<Vec<String>> {
        let row = sqlx::query(
            "SELECT value_json FROM app_settings WHERE key = 'provider_fallback_chain'",
        )
        .fetch_optional(self.db.read_pool())
        .await?;

        let Some(row) = row else {
            return Ok(Vec::new());
        };
        let raw: String = row.get("value_json");
        let parsed: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        Ok(parsed)
    }
}
