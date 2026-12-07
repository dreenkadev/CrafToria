use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::RiskTier;
use crate::providers::adapters::{AdapterCallContext, AdapterCapabilities, ProviderAdapter};
use crate::providers::types::{NormalizedChatRequest, NormalizedChatResponse};
use crate::sdk::manifest::{
    CURRENT_SDK_VERSION, PluginManifest, PluginValidationReport, SUPPORTED_SDK_VERSIONS,
    validate_plugin_manifest, validate_sdk_version, validate_tool_schema,
};
use crate::tools::registry::{
    BUILTIN_TOOL_NAMES, RegisterToolExtendedInput, ToolContext, ToolHandler, ToolHandlerOutput,
    ToolRegistry,
};

/// Metadata descriptor returned by `GET /api/v1/sdk/contracts` (`L7`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSdkContractsInfo {
    pub current_sdk_version: String,
    pub supported_sdk_versions: Vec<String>,
    pub permission_taxonomy: Vec<String>,
    pub runtime_types: Vec<String>,
    pub risk_tiers: Vec<String>,
    pub provider_adapter_capabilities: Vec<String>,
    pub reserved_builtin_tool_count: usize,
    pub docs_path: String,
}

pub fn describe_sdk_contracts() -> ExtensionSdkContractsInfo {
    ExtensionSdkContractsInfo {
        current_sdk_version: CURRENT_SDK_VERSION.to_string(),
        supported_sdk_versions: SUPPORTED_SDK_VERSIONS
            .iter()
            .map(|s| s.to_string())
            .collect(),
        permission_taxonomy: vec![
            "filesystem:read".to_string(),
            "filesystem:write".to_string(),
            "network".to_string(),
            "process:exec".to_string(),
            "secret:<name>".to_string(),
        ],
        runtime_types: vec![
            "subprocess_rpc".to_string(),
            "http".to_string(),
            "sdk_in_process".to_string(),
        ],
        risk_tiers: vec!["low".to_string(), "medium".to_string(), "high".to_string()],
        provider_adapter_capabilities: vec![
            "streaming".to_string(),
            "tool_calling".to_string(),
            "vision".to_string(),
            "audio".to_string(),
            "image_generation".to_string(),
            "stt".to_string(),
            "tts".to_string(),
        ],
        reserved_builtin_tool_count: BUILTIN_TOOL_NAMES.len(),
        docs_path: "docs/EXTENSION-SDK.md".to_string(),
    }
}

/// Schema & metadata contract for building `D8`/`L7` custom tools in Rust.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkToolDefinition {
    pub name: String,
    pub sdk_version: String,
    pub description: String,
    pub parameters_schema: Value,
    pub risk_tier: RiskTier,
    pub is_read_only: bool,
    pub is_untrusted_output: bool,
    pub category: Option<String>,
    pub tags: Vec<String>,
}

/// Fluent builder producing schema-validated `SdkToolDefinition` (`L7`, `D8`, `M7`).
pub struct SdkToolBuilder {
    name: String,
    sdk_version: String,
    description: String,
    properties: Map<String, Value>,
    required: Vec<String>,
    risk_tier: RiskTier,
    is_read_only: bool,
    is_untrusted_output: bool,
    category: Option<String>,
    tags: Vec<String>,
}

impl SdkToolBuilder {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sdk_version: CURRENT_SDK_VERSION.to_string(),
            description: description.into(),
            properties: Map::new(),
            required: Vec::new(),
            risk_tier: RiskTier::Medium,
            is_read_only: false,
            is_untrusted_output: true,
            category: Some("extension".to_string()),
            tags: Vec::new(),
        }
    }

    pub fn sdk_version(mut self, version: impl Into<String>) -> Self {
        self.sdk_version = version.into();
        self
    }

    pub fn param(
        mut self,
        name: impl Into<String>,
        json_type: &str,
        description: impl Into<String>,
        is_required: bool,
    ) -> Self {
        let key = name.into();
        if is_required {
            self.required.push(key.clone());
        }
        self.properties.insert(
            key,
            serde_json::json!({
                "type": json_type,
                "description": description.into(),
            }),
        );
        self
    }

    pub fn risk_tier(mut self, tier: RiskTier) -> Self {
        self.risk_tier = tier;
        self
    }

    pub fn read_only(mut self, ro: bool) -> Self {
        self.is_read_only = ro;
        self
    }

    pub fn untrusted_output(mut self, untrusted: bool) -> Self {
        self.is_untrusted_output = untrusted;
        self
    }

    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }

    pub fn tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn build(self) -> Result<SdkToolDefinition> {
        validate_sdk_version(&self.sdk_version)?;
        if BUILTIN_TOOL_NAMES.contains(&self.name.as_str()) {
            return Err(CraftoriaError::validation(
                "BUILTIN_TOOL_SHADOWED",
                format!("SDK tool '{}' cannot shadow a built-in tool", self.name),
            ));
        }
        if self.risk_tier == RiskTier::Prohibited {
            return Err(CraftoriaError::validation(
                "PROHIBITED_TOOL_RISK",
                "SDK tool cannot declare risk_tier 'prohibited'",
            ));
        }
        let schema = serde_json::json!({
            "type": "object",
            "properties": self.properties,
            "required": self.required,
            "additionalProperties": false,
        });
        validate_tool_schema(&schema)?;
        Ok(SdkToolDefinition {
            name: self.name,
            sdk_version: self.sdk_version,
            description: self.description,
            parameters_schema: schema,
            risk_tier: self.risk_tier,
            is_read_only: self.is_read_only,
            is_untrusted_output: self.is_untrusted_output,
            category: self.category,
            tags: self.tags,
        })
    }
}

/// Developer trait for authoring schema-typed custom tools against `L7` SDK contracts.
#[async_trait]
pub trait ExtensionTool: Send + Sync {
    fn definition(&self) -> Result<SdkToolDefinition>;
    async fn invoke(&self, ctx: &ToolContext, args: Value) -> Result<ToolHandlerOutput>;
}

/// Bridges an `ExtensionTool` into `ToolRegistry` (`D1`) with schema validation & panic guard.
pub struct SdkToolHandler {
    name: String,
    inner: Arc<dyn ExtensionTool>,
}

impl SdkToolHandler {
    pub fn from_tool(inner: Arc<dyn ExtensionTool>) -> Result<(SdkToolDefinition, Arc<Self>)> {
        let def = inner.definition()?;
        validate_sdk_version(&def.sdk_version)?;
        validate_tool_schema(&def.parameters_schema)?;
        let wrapper = Arc::new(Self {
            name: def.name.clone(),
            inner,
        });
        Ok((def, wrapper))
    }
}

#[async_trait]
impl ToolHandler for SdkToolHandler {
    fn name(&self) -> &str {
        &self.name
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolHandlerOutput> {
        let inner = self.inner.clone();
        let ctx_owned = ctx.clone();
        let handle = tokio::spawn(async move { inner.invoke(&ctx_owned, args).await });
        match handle.await {
            Ok(res) => res,
            Err(join_err) => {
                if join_err.is_panic() {
                    Err(CraftoriaError::bad_request(
                        "SDK_TOOL_PANICKED",
                        format!(
                            "SDK extension tool '{}' panicked (isolated cleanly): {join_err}",
                            self.name
                        ),
                    ))
                } else {
                    Err(CraftoriaError::bad_request(
                        "SDK_TOOL_CANCELLED",
                        format!(
                            "SDK extension tool '{}' execution cancelled: {join_err}",
                            self.name
                        ),
                    ))
                }
            }
        }
    }
}

/// Developer test & validation harness for `L7` (`AC-L7-001`, `FR-L7-002`).
pub struct SdkTestHarness;

impl SdkTestHarness {
    /// Validate a manifest against all `L1`/`L7`/`D1` rules.
    pub fn check_manifest(manifest: &PluginManifest) -> PluginValidationReport {
        validate_plugin_manifest(manifest, BUILTIN_TOOL_NAMES)
    }

    /// Validate and register an `ExtensionTool` into `ToolRegistry` (`D1`), enforcing schema checks (`M7`).
    pub async fn register_extension_tool(
        registry: &ToolRegistry,
        tool: Arc<dyn ExtensionTool>,
        enabled: bool,
    ) -> Result<crate::tools::ToolDefinition> {
        let (def, handler) = SdkToolHandler::from_tool(tool)?;
        let config_json = serde_json::json!({
            "read_only": def.is_read_only,
            "untrusted_output": def.is_untrusted_output,
            "category": def.category.unwrap_or_else(|| "extension".to_string()),
            "tags": def.tags,
            "sdk_version": def.sdk_version,
        });
        let stored = registry
            .register_tool_extended(
                RegisterToolExtendedInput {
                    name: def.name.clone(),
                    source_type: "custom".to_string(),
                    description: def.description.clone(),
                    schema_json: def.parameters_schema.clone(),
                    risk_tier: def.risk_tier,
                    config_json,
                    mcp_server_id: None,
                    plugin_id: None,
                    enabled,
                },
                Some(handler),
            )
            .await?;
        Ok(stored)
    }

    /// Verify that an `ExtensionTool` definition validates arguments cleanly via JSON Schema.
    pub async fn dry_run_tool(
        tool: &dyn ExtensionTool,
        ctx: &ToolContext,
        args: Value,
    ) -> Result<ToolHandlerOutput> {
        let def = tool.definition()?;
        validate_sdk_version(&def.sdk_version)?;
        validate_tool_schema(&def.parameters_schema)?;
        let validator = jsonschema::validator_for(&def.parameters_schema).map_err(|e| {
            CraftoriaError::validation("INVALID_TOOL_SCHEMA", format!("invalid schema: {e}"))
        })?;
        if let Err(err) = validator.validate(&args) {
            return Err(CraftoriaError::validation(
                "TOOL_ARGS_SCHEMA_INVALID",
                format!("tool '{}' arguments invalid: {err}", def.name),
            ));
        }
        tool.invoke(ctx, args).await
    }

    /// Verify a custom `ProviderAdapter` contract (`L2` + `L7`) by asserting capability declaration & chat call.
    pub async fn verify_provider_adapter(
        adapter: &dyn ProviderAdapter,
        ctx: &AdapterCallContext,
        req: NormalizedChatRequest,
    ) -> Result<(AdapterCapabilities, NormalizedChatResponse)> {
        let caps = adapter.declared_capabilities();
        let resp = adapter.chat_completion(ctx, req).await.map_err(|e| {
            CraftoriaError::ProviderUnavailable {
                code: "SDK_PROVIDER_CALL_FAILED",
                message: e.to_string(),
                retryable: false,
            }
        })?;
        Ok((caps, resp))
    }
}
