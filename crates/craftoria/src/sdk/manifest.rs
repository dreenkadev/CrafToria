use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::RiskTier;
use crate::tools::terminal::classify_command_risk;

/// Current Extension SDK contract version (`L7`, `FR-L7-001`).
pub const CURRENT_SDK_VERSION: &str = "1.0";

/// Supported SDK minor versions accepted by this Craftoria runtime (`L7`).
pub const SUPPORTED_SDK_VERSIONS: &[&str] = &["1.0", "1.1"];

const PROHIBITED_PERMISSIONS: &[&str] = &[
    "prohibited",
    "sudo",
    "sudo_root",
    "root",
    "bypass_sandbox",
    "bypass_approval",
    "kernel_module",
    "host_full_access",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SdkFindingSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkValidationFinding {
    pub severity: SdkFindingSeverity,
    pub code: String,
    pub message: String,
}

/// Versioned permission taxonomy requested by plugins in `manifest.json` (`L1`, `L7`, `I1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginPermissionKind {
    FilesystemRead,
    FilesystemWrite,
    Network,
    ProcessExec,
    SecretRef(String),
    Custom(String),
}

impl PluginPermissionKind {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_PLUGIN_PERMISSION",
                "permission entry cannot be empty",
            ));
        }
        let lower = trimmed.to_ascii_lowercase();
        if PROHIBITED_PERMISSIONS.iter().any(|p| *p == lower) {
            return Err(CraftoriaError::forbidden(
                "PROHIBITED_PLUGIN_PERMISSION",
                format!("plugin requested prohibited permission '{trimmed}'"),
            ));
        }
        match lower.as_str() {
            "filesystem:read" | "fs:read" | "filesystem_read" => Ok(Self::FilesystemRead),
            "filesystem:write" | "fs:write" | "filesystem_write" => Ok(Self::FilesystemWrite),
            "network" | "net:outbound" | "http" => Ok(Self::Network),
            "process:exec" | "process" | "subprocess" => Ok(Self::ProcessExec),
            _ if lower.starts_with("secret:") => {
                let name = trimmed[7..].trim();
                if name.is_empty() {
                    return Err(CraftoriaError::validation(
                        "INVALID_PLUGIN_PERMISSION",
                        "secret permission must specify 'secret:<name>'",
                    ));
                }
                Ok(Self::SecretRef(name.to_string()))
            }
            _ => Ok(Self::Custom(lower)),
        }
    }

    pub fn canonical_name(&self) -> String {
        match self {
            Self::FilesystemRead => "filesystem:read".to_string(),
            Self::FilesystemWrite => "filesystem:write".to_string(),
            Self::Network => "network".to_string(),
            Self::ProcessExec => "process:exec".to_string(),
            Self::SecretRef(name) => format!("secret:{name}"),
            Self::Custom(c) => c.clone(),
        }
    }

    pub fn minimum_risk_tier(&self) -> RiskTier {
        match self {
            Self::FilesystemRead => RiskTier::Low,
            Self::FilesystemWrite | Self::Network | Self::ProcessExec => RiskTier::High,
            Self::SecretRef(_) | Self::Custom(_) => RiskTier::High,
        }
    }
}

/// Execution runtime specification declared in `PluginManifest` (`L1`, `I5`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginRuntimeSpec {
    SubprocessRpc {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
    Http {
        base_url: String,
        #[serde(default)]
        auth_header: Option<String>,
        #[serde(default)]
        auth_prefix: Option<String>,
        #[serde(default)]
        secret_ref_name: Option<String>,
        #[serde(default)]
        headers: HashMap<String, String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
    SdkInProcess {
        entrypoint: String,
    },
}

/// Tool capability exported by a Craftoria plugin (`L1`, `L7`, `D1`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginToolDeclaration {
    pub name: String,
    pub description: String,
    pub parameters_schema: Value,
    #[serde(default)]
    pub risk_tier: Option<RiskTier>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub untrusted_output: Option<bool>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// Canonical `PluginManifest` contract (`L1`, `L7`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default = "default_sdk_version")]
    pub sdk_version: String,
    pub description: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub runtime: PluginRuntimeSpec,
    #[serde(default)]
    pub tools: Vec<PluginToolDeclaration>,
    #[serde(default)]
    pub config_schema: Option<Value>,
}

fn default_sdk_version() -> String {
    CURRENT_SDK_VERSION.to_string()
}

/// Sandbox isolation limits derived from plugin permissions & Craftoria config (`L1`, `I5`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SandboxPolicy {
    #[serde(default)]
    pub allow_fs_read: bool,
    #[serde(default)]
    pub allow_fs_write: bool,
    #[serde(default)]
    pub allow_network: bool,
    #[serde(default)]
    pub allow_process: bool,
    #[serde(default)]
    pub approved_secret_refs: Vec<String>,
    #[serde(default = "default_sandbox_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_sandbox_output_bytes")]
    pub max_output_bytes: usize,
    #[serde(default)]
    pub max_memory_bytes: Option<u64>,
    #[serde(default = "default_workspace_only")]
    pub workspace_only: bool,
}

fn default_sandbox_timeout() -> u64 {
    30
}

fn default_sandbox_output_bytes() -> usize {
    1024 * 1024
}

fn default_workspace_only() -> bool {
    true
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            allow_fs_read: false,
            allow_fs_write: false,
            allow_network: false,
            allow_process: false,
            approved_secret_refs: Vec::new(),
            timeout_secs: default_sandbox_timeout(),
            max_output_bytes: default_sandbox_output_bytes(),
            max_memory_bytes: None,
            workspace_only: true,
        }
    }
}

/// Structured manifest validation report (`L1`, `L7`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginValidationReport {
    pub valid: bool,
    pub sdk_version_compatible: bool,
    pub highest_risk_tier: RiskTier,
    pub requires_approval: bool,
    pub normalized_permissions: Vec<String>,
    pub derived_sandbox_policy: SandboxPolicy,
    pub findings: Vec<SdkValidationFinding>,
}

/// Verify Extension SDK version compatibility (`FR-L7-001`, Step 11 SDK mismatch error).
pub fn validate_sdk_version(sdk_version: &str) -> Result<()> {
    let trimmed = sdk_version.trim();
    if SUPPORTED_SDK_VERSIONS.contains(&trimmed) {
        return Ok(());
    }
    Err(CraftoriaError::validation(
        "SDK_VERSION_MISMATCH",
        format!(
            "unsupported extension SDK version '{trimmed}'; supported versions: {}",
            SUPPORTED_SDK_VERSIONS.join(", ")
        ),
    ))
}

/// Validate tool JSON schema against `D1` / `M7` expectations using `jsonschema`.
pub fn validate_tool_schema(schema: &Value) -> Result<()> {
    let Some(obj) = schema.as_object() else {
        return Err(CraftoriaError::validation(
            "INVALID_TOOL_SCHEMA",
            "tool parameters_schema must be a JSON object",
        ));
    };
    if let Some(ty) = obj.get("type").and_then(|v| v.as_str())
        && ty != "object"
    {
        return Err(CraftoriaError::validation(
            "INVALID_TOOL_SCHEMA",
            "tool parameters_schema top-level 'type' must be 'object'",
        ));
    }
    jsonschema::validator_for(schema).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_TOOL_SCHEMA",
            format!("invalid JSON Schema in tool definition: {e}"),
        )
    })?;
    Ok(())
}

/// Validate identifier syntax cleanly (`[a-z0-9][a-z0-9_-]*`).
pub fn is_valid_extension_slug(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 2 || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// Validate semver `major.minor.patch` (allowing optional pre-release suffix).
pub fn is_valid_semver(ver: &str) -> bool {
    let core = ver.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Validate a `PluginManifest` against `L1` and `L7` contracts (`BUILTIN_TOOL_NAMES`, `I5`, `D1`).
pub fn validate_plugin_manifest(
    manifest: &PluginManifest,
    reserved_builtin_tools: &[&str],
) -> PluginValidationReport {
    let mut findings = Vec::new();
    let mut sdk_ok = true;
    let mut highest_risk = RiskTier::Low;
    let mut norm_perms = BTreeSet::new();
    let mut policy = SandboxPolicy::default();

    if !is_valid_extension_slug(&manifest.name) {
        findings.push(SdkValidationFinding {
            severity: SdkFindingSeverity::Error,
            code: "INVALID_PLUGIN_NAME".to_string(),
            message: format!(
                "plugin name '{}' must be 2-64 lowercase alphanumeric/dash/underscore chars",
                manifest.name
            ),
        });
    }

    if !is_valid_semver(&manifest.version) {
        findings.push(SdkValidationFinding {
            severity: SdkFindingSeverity::Error,
            code: "INVALID_PLUGIN_VERSION".to_string(),
            message: format!(
                "plugin version '{}' must follow semver major.minor.patch",
                manifest.version
            ),
        });
    }

    if let Err(err) = validate_sdk_version(&manifest.sdk_version) {
        sdk_ok = false;
        findings.push(SdkValidationFinding {
            severity: SdkFindingSeverity::Error,
            code: "SDK_VERSION_MISMATCH".to_string(),
            message: err.to_string(),
        });
    }

    if manifest.description.trim().is_empty() {
        findings.push(SdkValidationFinding {
            severity: SdkFindingSeverity::Error,
            code: "MISSING_DESCRIPTION".to_string(),
            message: "plugin manifest must include a non-empty description".to_string(),
        });
    }

    for raw_perm in &manifest.permissions {
        match PluginPermissionKind::parse(raw_perm) {
            Ok(parsed) => {
                let risk = parsed.minimum_risk_tier();
                highest_risk = max_risk(highest_risk, risk);
                match &parsed {
                    PluginPermissionKind::FilesystemRead => policy.allow_fs_read = true,
                    PluginPermissionKind::FilesystemWrite => policy.allow_fs_write = true,
                    PluginPermissionKind::Network => policy.allow_network = true,
                    PluginPermissionKind::ProcessExec => policy.allow_process = true,
                    PluginPermissionKind::SecretRef(name) => {
                        policy.approved_secret_refs.push(name.clone());
                    }
                    PluginPermissionKind::Custom(_) => {}
                }
                norm_perms.insert(parsed.canonical_name());
            }
            Err(e) => {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "FORBIDDEN_PERMISSION".to_string(),
                    message: e.to_string(),
                });
            }
        }
    }

    match &manifest.runtime {
        PluginRuntimeSpec::SubprocessRpc {
            command,
            args,
            cwd,
            timeout_secs,
        } => {
            if command.trim().is_empty() {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "INVALID_RUNTIME".to_string(),
                    message: "subprocess_rpc runtime requires non-empty command".to_string(),
                });
            } else {
                let full_cmd = if args.is_empty() {
                    command.clone()
                } else {
                    format!("{command} {}", args.join(" "))
                };
                if classify_command_risk(&full_cmd) == Some(RiskTier::Prohibited) {
                    findings.push(SdkValidationFinding {
                        severity: SdkFindingSeverity::Error,
                        code: "PROHIBITED_RUNTIME_COMMAND".to_string(),
                        message: "plugin runtime command matches prohibited shell pattern"
                            .to_string(),
                    });
                }
            }
            if !policy.allow_process {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Warning,
                    code: "UNDECLARED_PROCESS_PERM".to_string(),
                    message: "subprocess_rpc plugin does not declare 'process:exec'; sandbox will require explicit approval"
                        .to_string(),
                });
            }
            if let Some(c) = cwd
                && (c.contains("..") || std::path::Path::new(c).is_absolute())
            {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "INVALID_RUNTIME_CWD".to_string(),
                    message: "plugin runtime cwd must be a relative path inside workspace"
                        .to_string(),
                });
            }
            if let Some(t) = timeout_secs {
                policy.timeout_secs = (*t).clamp(1, 300);
            }
            highest_risk = max_risk(highest_risk, RiskTier::High);
        }
        PluginRuntimeSpec::Http {
            base_url,
            auth_header,
            headers,
            timeout_secs,
            ..
        } => {
            if let Err(e) = url::Url::parse(base_url) {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "INVALID_HTTP_URL".to_string(),
                    message: format!("invalid plugin HTTP base_url: {e}"),
                });
            }
            if !policy.allow_network {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "MISSING_NETWORK_PERMISSION".to_string(),
                    message: "http plugin runtime must declare 'network' permission".to_string(),
                });
            }
            for k in headers.keys() {
                let kl = k.to_ascii_lowercase();
                if kl == "authorization" || kl == "x-api-key" {
                    findings.push(SdkValidationFinding {
                        severity: SdkFindingSeverity::Error,
                        code: "SECRET_IN_MANIFEST_FORBIDDEN".to_string(),
                        message: format!(
                            "manifest header '{k}' must not inline credentials; use secret_ref_name (I4)"
                        ),
                    });
                }
            }
            if let Some(ah) = auth_header
                && axum::http::HeaderName::from_bytes(ah.as_bytes()).is_err()
            {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "INVALID_AUTH_HEADER".to_string(),
                    message: format!("invalid HTTP auth_header '{ah}'"),
                });
            }
            if let Some(t) = timeout_secs {
                policy.timeout_secs = (*t).clamp(1, 300);
            }
            highest_risk = max_risk(highest_risk, RiskTier::High);
        }
        PluginRuntimeSpec::SdkInProcess { entrypoint } => {
            if entrypoint.trim().is_empty() {
                findings.push(SdkValidationFinding {
                    severity: SdkFindingSeverity::Error,
                    code: "INVALID_RUNTIME".to_string(),
                    message: "sdk_in_process runtime requires non-empty entrypoint".to_string(),
                });
            }
            highest_risk = max_risk(highest_risk, RiskTier::Medium);
        }
    }

    if let Some(cfg_schema) = &manifest.config_schema
        && let Err(e) = validate_tool_schema(cfg_schema)
    {
        findings.push(SdkValidationFinding {
            severity: SdkFindingSeverity::Error,
            code: "INVALID_CONFIG_SCHEMA".to_string(),
            message: e.to_string(),
        });
    }

    let mut seen_tools = BTreeSet::new();
    for tool in &manifest.tools {
        if !is_valid_extension_slug(&tool.name) {
            findings.push(SdkValidationFinding {
                severity: SdkFindingSeverity::Error,
                code: "INVALID_TOOL_NAME".to_string(),
                message: format!(
                    "plugin tool name '{}' must be valid extension slug",
                    tool.name
                ),
            });
        }
        if reserved_builtin_tools.contains(&tool.name.as_str()) {
            findings.push(SdkValidationFinding {
                severity: SdkFindingSeverity::Error,
                code: "SHADOWED_BUILTIN_TOOL".to_string(),
                message: format!(
                    "plugin tool '{}' attempts to shadow built-in tool",
                    tool.name
                ),
            });
        }
        if !seen_tools.insert(tool.name.clone()) {
            findings.push(SdkValidationFinding {
                severity: SdkFindingSeverity::Error,
                code: "DUPLICATE_PLUGIN_TOOL".to_string(),
                message: format!("duplicate tool '{}' declared in plugin manifest", tool.name),
            });
        }
        if tool.risk_tier == Some(RiskTier::Prohibited) {
            findings.push(SdkValidationFinding {
                severity: SdkFindingSeverity::Error,
                code: "PROHIBITED_TOOL_RISK".to_string(),
                message: format!(
                    "plugin tool '{}' cannot declare risk_tier 'prohibited'",
                    tool.name
                ),
            });
        }
        if let Some(tier) = tool.risk_tier {
            highest_risk = max_risk(highest_risk, tier);
        }
        if let Err(e) = validate_tool_schema(&tool.parameters_schema) {
            findings.push(SdkValidationFinding {
                severity: SdkFindingSeverity::Error,
                code: "INVALID_TOOL_SCHEMA".to_string(),
                message: format!("tool '{}': {e}", tool.name),
            });
        }
    }

    let valid = !findings
        .iter()
        .any(|f| f.severity == SdkFindingSeverity::Error);

    PluginValidationReport {
        valid,
        sdk_version_compatible: sdk_ok,
        highest_risk_tier: highest_risk,
        requires_approval: true, // Plugins are NEVER auto-approved (`FR-L1-002`, §18)
        normalized_permissions: norm_perms.into_iter().collect(),
        derived_sandbox_policy: policy,
        findings,
    }
}

fn max_risk(a: RiskTier, b: RiskTier) -> RiskTier {
    match (a, b) {
        (RiskTier::Prohibited, _) | (_, RiskTier::Prohibited) => RiskTier::Prohibited,
        (RiskTier::High, _) | (_, RiskTier::High) => RiskTier::High,
        (RiskTier::Medium, _) | (_, RiskTier::Medium) => RiskTier::Medium,
        (RiskTier::Low, RiskTier::Low) => RiskTier::Low,
    }
}
