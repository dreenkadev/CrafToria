use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sdk::{PluginManifest, PluginValidationReport, SandboxPolicy};

/// Explicit state machine for `L1` plugins (`FR-L1-001`, schema `0001_initial_schema.sql`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginLifecycleState {
    Installed,
    Validated,
    Active,
    Disabled,
    Failed,
    Removed,
}

impl PluginLifecycleState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Validated => "validated",
            Self::Active => "active",
            Self::Disabled => "disabled",
            Self::Failed => "failed",
            Self::Removed => "removed",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "installed" => Some(Self::Installed),
            "validated" => Some(Self::Validated),
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            "failed" => Some(Self::Failed),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }
}

/// Explicit permission approval state for `L1` plugins (`FR-L1-002`, `I1`/`I3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

impl PluginApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Persisted `plugins` row projection (`L1`). Never exposes raw secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub sdk_version: String,
    pub manifest: PluginManifest,
    pub lifecycle_state: PluginLifecycleState,
    pub approval_status: PluginApprovalStatus,
    pub approved_permissions: Vec<String>,
    pub sandbox_policy: SandboxPolicy,
    pub validation_errors: Option<Value>,
    pub last_error: Option<String>,
    pub install_dir: Option<String>,
    pub enabled: bool,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallPluginInput {
    pub manifest: PluginManifest,
    #[serde(default)]
    pub source_dir: Option<PathBuf>,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdatePluginInput {
    #[serde(default)]
    pub manifest: Option<PluginManifest>,
    #[serde(default)]
    pub sandbox_policy: Option<SandboxPolicy>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApprovePluginInput {
    pub approved: bool,
    #[serde(default)]
    pub sandbox_policy: Option<SandboxPolicy>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ActivatePluginInput {
    #[serde(default)]
    pub confirm_permissions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginValidateOutcome {
    pub plugin: PluginRecord,
    pub report: PluginValidationReport,
}
