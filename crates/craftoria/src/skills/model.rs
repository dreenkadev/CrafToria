use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::core::error::CraftoriaError;
use crate::core::types::RiskTier;

/// Authoritative `skills.source_type` values (`CRAFTORIA-DATABASE-SCHEMA.md` L524).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceType {
    Builtin,
    Custom,
    Imported,
    SelfLearned,
}

impl SkillSourceType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Custom => "custom",
            Self::Imported => "imported",
            Self::SelfLearned => "self_learned",
        }
    }
}

impl fmt::Display for SkillSourceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SkillSourceType {
    type Err = CraftoriaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "builtin" => Ok(Self::Builtin),
            "custom" => Ok(Self::Custom),
            "imported" => Ok(Self::Imported),
            "self_learned" => Ok(Self::SelfLearned),
            other => Err(CraftoriaError::BadRequest {
                code: "INVALID_SKILL_SOURCE_TYPE",
                message: format!(
                    "Unsupported skill source_type '{other}'; expected builtin, custom, imported, or self_learned."
                ),
            }),
        }
    }
}

/// Authoritative `skills.validation_status` values (`CRAFTORIA-DATABASE-SCHEMA.md` L527).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillValidationStatus {
    Pending,
    Valid,
    Invalid,
}

impl SkillValidationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Valid => "valid",
            Self::Invalid => "invalid",
        }
    }
}

impl FromStr for SkillValidationStatus {
    type Err = CraftoriaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "pending" => Ok(Self::Pending),
            "valid" => Ok(Self::Valid),
            "invalid" => Ok(Self::Invalid),
            other => Err(CraftoriaError::BadRequest {
                code: "INVALID_VALIDATION_STATUS",
                message: format!(
                    "Unsupported validation_status '{other}'; expected pending, valid, or invalid."
                ),
            }),
        }
    }
}

/// Authoritative `skills.approval_status` values (`CRAFTORIA-DATABASE-SCHEMA.md` L529).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

impl SkillApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }
}

impl FromStr for SkillApprovalStatus {
    type Err = CraftoriaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            other => Err(CraftoriaError::BadRequest {
                code: "INVALID_APPROVAL_STATUS",
                message: format!(
                    "Unsupported approval_status '{other}'; expected pending, approved, or rejected."
                ),
            }),
        }
    }
}

/// Normalized permission requests declared in `SKILL.md` frontmatter (`C1`, `C6`).
/// Declared permissions are requests only, never auto-granted (`FR-C1` / `I1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPermissionRequest {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub network: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystem: Option<String>,
    #[serde(default)]
    pub elevated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillResourceKind {
    Reference,
    Script,
    Asset,
}

/// Auxiliary file inside a skill directory (`references/`, `scripts/`, `assets/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResourceEntry {
    pub relative_path: String,
    pub kind: SkillResourceKind,
    pub size_bytes: u64,
}

/// Parsed representation of a `SKILL.md` document (`C1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedSkillDocument {
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub requested_permissions: SkillPermissionRequest,
    pub instructions: String,
    #[serde(skip_serializing)]
    pub raw_markdown: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationFinding {
    pub code: String,
    pub severity: ValidationSeverity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
}

/// Structured output of `C6` Skill Validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillValidationReport {
    pub valid: bool,
    pub validation_status: SkillValidationStatus,
    pub requires_approval: bool,
    pub highest_risk_tier: RiskTier,
    pub findings: Vec<ValidationFinding>,
    pub errors: Vec<ValidationFinding>,
    pub warnings: Vec<ValidationFinding>,
    pub missing_tools: Vec<String>,
    pub prohibited_tools: Vec<String>,
    pub high_risk_tools: Vec<String>,
    pub high_risk_permissions: Vec<String>,
}

/// Persisted skill entity mapped from `skills` (`CRAFTORIA-DATABASE-SCHEMA.md` L519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub source_type: SkillSourceType,
    pub file_path: String,
    pub metadata_json: serde_json::Value,
    pub validation_status: SkillValidationStatus,
    pub validation_errors_json: Option<serde_json::Value>,
    pub approval_status: SkillApprovalStatus,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Tier 1 concise skill metadata for `C3` Progressive Disclosure and `C4` Discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTier1Summary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub source_type: SkillSourceType,
}

/// Tier 2 full instructions + auxiliary file paths loaded dynamically (`C2`/`C3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTier2Payload {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub source_type: SkillSourceType,
    pub instructions: String,
    pub resources: Vec<SkillResourceEntry>,
    pub required_tools: Vec<String>,
    pub metadata_json: serde_json::Value,
}

/// Tier 3 auxiliary file contents read on demand (`C3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTier3Resource {
    pub skill_id: String,
    pub skill_name: String,
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SkillResourceFileInput {
    pub relative_path: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct InstallSkillInput {
    pub name: Option<String>,
    pub source_type: SkillSourceType,
    pub content_markdown: String,
    pub resources: Vec<SkillResourceFileInput>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateSkillInput {
    pub enabled: Option<bool>,
    pub content_markdown: Option<String>,
    pub approval_status: Option<SkillApprovalStatus>,
    pub confirm_permissions: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SkillDiscoveryQuery {
    pub q: Option<String>,
    pub enabled: Option<bool>,
    pub validation_status: Option<SkillValidationStatus>,
    pub approval_status: Option<SkillApprovalStatus>,
    pub source_type: Option<SkillSourceType>,
    pub category: Option<String>,
    pub tag: Option<String>,
    pub required_tool: Option<String>,
    pub agent_id: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDiscoveryHit {
    pub skill: SkillRecord,
    pub summary: SkillTier1Summary,
    pub relevance_score: f64,
}

/// Scoped target for dynamic loading (`C2`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SkillLoadScope {
    Session(String),
    Task(String),
}

impl SkillLoadScope {
    pub fn key(&self) -> String {
        match self {
            Self::Session(id) => format!("session:{id}"),
            Self::Task(id) => format!("task:{id}"),
        }
    }
}
