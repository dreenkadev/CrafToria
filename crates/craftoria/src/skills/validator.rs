use std::collections::{HashMap, HashSet};
use std::path::Path;

use sqlx::Row;

use crate::core::error::Result;
use crate::core::types::RiskTier;
use crate::security::permissions::{PermissionDecision, PermissionProfileRecord, evaluate_policy};
use crate::security::prompt_guard::contains_suspicious_override;
use crate::security::redaction::SecretRedactor;
use crate::skills::model::{
    ParsedSkillDocument, SkillPermissionRequest, SkillRecord, SkillValidationReport,
    SkillValidationStatus, ValidationFinding, ValidationSeverity,
};
use crate::skills::parser::{parse_skill_markdown, scan_skill_resources};
use crate::storage::Database;

#[derive(Debug, Clone)]
struct ToolInfo {
    name: String,
    risk_tier: RiskTier,
    is_read_only: bool,
    enabled: bool,
}

/// Automated `C6` Skill Validation gate verifying `SKILL.md` schema, filesystem
/// safety, `D1` tool registry references, dependencies, `I4`/`I10` hygiene, and
/// `I1`–`I3` permission bounds before activation.
#[derive(Clone)]
pub struct SkillValidator {
    db: Database,
    redactor: SecretRedactor,
    max_skill_file_bytes: usize,
}

impl SkillValidator {
    pub fn new(db: Database, redactor: SecretRedactor, max_skill_file_bytes: usize) -> Self {
        Self {
            db,
            redactor,
            max_skill_file_bytes,
        }
    }

    /// Validate a `SKILL.md` document (and optionally its on-disk directory) against `D1` & `I1`–`I4`.
    pub async fn validate_markdown(
        &self,
        raw_markdown: &str,
        skill_dir: Option<&Path>,
    ) -> Result<(Option<ParsedSkillDocument>, SkillValidationReport)> {
        let mut findings: Vec<ValidationFinding> = Vec::new();
        let mut missing_tools = Vec::new();
        let mut prohibited_tools = Vec::new();
        let mut high_risk_tools = Vec::new();
        let mut high_risk_permissions = Vec::new();
        let mut highest_risk_tier = RiskTier::Low;
        let mut requires_approval = false;

        if let Some(dir) = skill_dir
            && let Err(err) = scan_skill_resources(dir)
        {
            findings.push(ValidationFinding {
                code: err.error_code().to_string(),
                severity: ValidationSeverity::Error,
                field: Some("resources".to_string()),
                line: None,
                message: err.client_message(),
            });
        }

        let parsed = match parse_skill_markdown(raw_markdown, self.max_skill_file_bytes) {
            Ok(doc) => doc,
            Err(fail) => {
                findings.extend(fail.findings);
                return Ok((
                    None,
                    build_report(
                        findings,
                        false,
                        RiskTier::Low,
                        missing_tools,
                        prohibited_tools,
                        high_risk_tools,
                        high_risk_permissions,
                    ),
                ));
            }
        };

        // 1. Secret hygiene (`I4`): never store raw credentials inside `SKILL.md`.
        if self.redactor.contains_secret(raw_markdown) {
            findings.push(ValidationFinding {
                code: "EMBEDDED_SECRET_DETECTED".to_string(),
                severity: ValidationSeverity::Error,
                field: None,
                line: None,
                message: "SKILL.md appears to contain a plaintext secret or API token (I4 policy violation)".to_string(),
            });
        }

        // 2. Advisory prompt-injection override check (`I10`).
        if contains_suspicious_override(&parsed.instructions) {
            requires_approval = true;
            highest_risk_tier = highest_risk_tier.max(RiskTier::High);
            findings.push(ValidationFinding {
                code: "SUSPICIOUS_PROMPT_OVERRIDE".to_string(),
                severity: ValidationSeverity::Warning,
                field: Some("instructions".to_string()),
                line: None,
                message: "skill instructions contain override-like phrasing; explicit review required before activation".to_string(),
            });
        }

        // 3. Tool registry checks (`D1`, `FR-C6-001`, `AC-C6-001`).
        let registry_tools = self.load_tool_map().await?;
        let mut referenced_tools = parsed.required_tools.clone();
        for t in &parsed.requested_permissions.tools {
            if !referenced_tools.contains(t) {
                referenced_tools.push(t.clone());
            }
        }

        for tool_name in &referenced_tools {
            match registry_tools.get(tool_name) {
                None => {
                    if is_known_prohibited_keyword(tool_name) {
                        prohibited_tools.push(tool_name.clone());
                        findings.push(ValidationFinding {
                            code: "PROHIBITED_TOOL_REQUESTED".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("required_tools".to_string()),
                            line: None,
                            message: format!("skill requests prohibited capability '{tool_name}'"),
                        });
                    } else {
                        missing_tools.push(tool_name.clone());
                        findings.push(ValidationFinding {
                            code: "UNKNOWN_REQUIRED_TOOL".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("required_tools".to_string()),
                            line: None,
                            message: format!(
                                "referenced tool '{tool_name}' is not registered in D1 tool registry"
                            ),
                        });
                    }
                }
                Some(info) => {
                    if !info.enabled {
                        findings.push(ValidationFinding {
                            code: "DISABLED_REQUIRED_TOOL".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("required_tools".to_string()),
                            line: None,
                            message: format!(
                                "referenced tool '{tool_name}' is disabled in D1 tool registry"
                            ),
                        });
                    }
                    match info.risk_tier {
                        RiskTier::Prohibited => {
                            prohibited_tools.push(tool_name.clone());
                            findings.push(ValidationFinding {
                                code: "PROHIBITED_TOOL_REQUESTED".to_string(),
                                severity: ValidationSeverity::Error,
                                field: Some("required_tools".to_string()),
                                line: None,
                                message: format!(
                                    "skill references prohibited tool '{tool_name}' (AC-C6-001)"
                                ),
                            });
                        }
                        RiskTier::High => {
                            highest_risk_tier = highest_risk_tier.max(RiskTier::High);
                            requires_approval = true;
                            high_risk_tools.push(tool_name.clone());
                            findings.push(ValidationFinding {
                                code: "HIGH_RISK_TOOL_REQUESTED".to_string(),
                                severity: ValidationSeverity::Warning,
                                field: Some("required_tools".to_string()),
                                line: None,
                                message: format!(
                                    "skill requests high-risk tool '{tool_name}'; explicit user approval required"
                                ),
                            });
                        }
                        RiskTier::Medium => {
                            highest_risk_tier = highest_risk_tier.max(RiskTier::Medium);
                            if is_high_risk_permission_keyword(&tool_name.to_lowercase()) {
                                highest_risk_tier = highest_risk_tier.max(RiskTier::High);
                                requires_approval = true;
                                high_risk_tools.push(tool_name.clone());
                                findings.push(ValidationFinding {
                                    code: "HIGH_RISK_TOOL_REQUESTED".to_string(),
                                    severity: ValidationSeverity::Warning,
                                    field: Some("required_tools".to_string()),
                                    line: None,
                                    message: format!(
                                        "skill requests high-impact tool '{tool_name}'; explicit user approval required"
                                    ),
                                });
                            }
                        }
                        RiskTier::Low => {}
                    }
                }
            }
        }

        // 4. Requested permissions semantic checks (`FR-C6-002`).
        self.inspect_requested_permissions(
            &parsed.requested_permissions,
            &registry_tools,
            &mut findings,
            &mut prohibited_tools,
            &mut high_risk_permissions,
            &mut requires_approval,
            &mut highest_risk_tier,
        );

        // 5. Dependency checks (`C6` declared dependencies).
        self.validate_dependencies(&parsed.name, &parsed.dependencies, &mut findings)
            .await?;

        Ok((
            Some(parsed),
            build_report(
                findings,
                requires_approval,
                highest_risk_tier,
                missing_tools,
                prohibited_tools,
                high_risk_tools,
                high_risk_permissions,
            ),
        ))
    }

    /// Check whether a validated skill's tool & permission requirements are compatible with
    /// an agent's `I1`/`I2` permission profile (`Prohibited > Deny > Allow > Default Deny`).
    pub async fn is_compatible_with_profile(
        &self,
        skill: &SkillRecord,
        profile: Option<&PermissionProfileRecord>,
    ) -> Result<bool> {
        let Some(profile) = profile else {
            return Ok(false);
        };

        let registry_tools = self.load_tool_map().await?;
        let req_tools = extract_str_array(&skill.metadata_json, "required_tools");
        let perm_tools = skill
            .metadata_json
            .get("requested_permissions")
            .and_then(|v| v.get("tools"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        for tool_name in req_tools.into_iter().chain(perm_tools) {
            let Some(info) = registry_tools.get(&tool_name) else {
                return Ok(false);
            };
            if !info.enabled {
                return Ok(false);
            }
            if matches!(
                evaluate_policy(Some(profile), &info.name, info.risk_tier, info.is_read_only),
                PermissionDecision::Deny { .. }
            ) {
                return Ok(false);
            }
        }

        if let Some(perms) = skill.metadata_json.get("requested_permissions") {
            let wants_net = perms
                .get("network")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if wants_net
                && matches!(
                    evaluate_policy(Some(profile), "web_fetch", RiskTier::Low, false),
                    PermissionDecision::Deny { .. }
                )
            {
                return Ok(false);
            }

            if let Some(fs_mode) = perms.get("filesystem").and_then(|v| v.as_str()) {
                let lower = fs_mode.to_lowercase();
                if (lower.contains("write") || lower == "rw" || lower == "full")
                    && matches!(
                        evaluate_policy(Some(profile), "write_file", RiskTier::Medium, false),
                        PermissionDecision::Deny { .. }
                    )
                {
                    return Ok(false);
                }
            }

            if let Some(scopes) = perms.get("scopes").and_then(|v| v.as_array()) {
                for sc in scopes.iter().filter_map(|v| v.as_str()) {
                    if is_known_prohibited_keyword(sc) {
                        return Ok(false);
                    }
                    if let Some(info) = registry_tools.get(sc)
                        && matches!(
                            evaluate_policy(
                                Some(profile),
                                &info.name,
                                info.risk_tier,
                                info.is_read_only,
                            ),
                            PermissionDecision::Deny { .. }
                        )
                    {
                        return Ok(false);
                    }
                }
            }
        }

        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn inspect_requested_permissions(
        &self,
        perms: &SkillPermissionRequest,
        registry_tools: &HashMap<String, ToolInfo>,
        findings: &mut Vec<ValidationFinding>,
        prohibited_tools: &mut Vec<String>,
        high_risk_permissions: &mut Vec<String>,
        requires_approval: &mut bool,
        highest_risk_tier: &mut RiskTier,
    ) {
        if perms.elevated {
            *requires_approval = true;
            *highest_risk_tier = (*highest_risk_tier).max(RiskTier::High);
            high_risk_permissions.push("elevated".to_string());
            findings.push(ValidationFinding {
                code: "HIGH_RISK_PERMISSION_REQUESTED".to_string(),
                severity: ValidationSeverity::Warning,
                field: Some("requested_permissions.elevated".to_string()),
                line: None,
                message: "skill requests elevated permissions; explicit approval required"
                    .to_string(),
            });
        }

        if perms.network {
            *highest_risk_tier = (*highest_risk_tier).max(RiskTier::Medium);
            high_risk_permissions.push("network".to_string());
            findings.push(ValidationFinding {
                code: "NETWORK_PERMISSION_REQUESTED".to_string(),
                severity: ValidationSeverity::Warning,
                field: Some("requested_permissions.network".to_string()),
                line: None,
                message: "skill requests network capability (subject to SSRF and profile rules)"
                    .to_string(),
            });
        }

        if let Some(fs) = &perms.filesystem {
            let lower = fs.to_lowercase();
            if lower.contains("host") || lower.contains("unrestricted") || lower == "root" {
                prohibited_tools.push(format!("filesystem:{fs}"));
                findings.push(ValidationFinding {
                    code: "PROHIBITED_PERMISSION_REQUESTED".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("requested_permissions.filesystem".to_string()),
                    line: None,
                    message: format!(
                        "filesystem permission '{fs}' violates I6 workspace isolation"
                    ),
                });
            } else if lower.contains("write") || lower.contains("delete") || lower == "rw" {
                *requires_approval = true;
                *highest_risk_tier = (*highest_risk_tier).max(RiskTier::High);
                high_risk_permissions.push(format!("filesystem:{fs}"));
                findings.push(ValidationFinding {
                    code: "HIGH_RISK_PERMISSION_REQUESTED".to_string(),
                    severity: ValidationSeverity::Warning,
                    field: Some("requested_permissions.filesystem".to_string()),
                    line: None,
                    message: format!(
                        "skill requests filesystem '{fs}' access; user confirmation required"
                    ),
                });
            }
        }

        for scope in &perms.scopes {
            let lower = scope.to_lowercase();
            if is_known_prohibited_keyword(&lower) {
                prohibited_tools.push(scope.clone());
                findings.push(ValidationFinding {
                    code: "PROHIBITED_PERMISSION_REQUESTED".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("requested_permissions".to_string()),
                    line: None,
                    message: format!("requested permission '{scope}' is prohibited"),
                });
                continue;
            }

            if let Some(info) = registry_tools.get(scope.as_str()) {
                if info.risk_tier == RiskTier::Prohibited {
                    prohibited_tools.push(scope.clone());
                    findings.push(ValidationFinding {
                        code: "PROHIBITED_TOOL_REQUESTED".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some("requested_permissions".to_string()),
                        line: None,
                        message: format!(
                            "requested permission references prohibited tool '{scope}'"
                        ),
                    });
                } else if info.risk_tier == RiskTier::High
                    || (info.risk_tier == RiskTier::Medium
                        && is_high_risk_permission_keyword(&lower))
                {
                    *requires_approval = true;
                    *highest_risk_tier = (*highest_risk_tier).max(RiskTier::High);
                    high_risk_permissions.push(scope.clone());
                    findings.push(ValidationFinding {
                        code: "HIGH_RISK_PERMISSION_REQUESTED".to_string(),
                        severity: ValidationSeverity::Warning,
                        field: Some("requested_permissions".to_string()),
                        line: None,
                        message: format!("skill requests high-risk capability '{scope}'"),
                    });
                }
            } else if is_high_risk_permission_keyword(&lower) {
                *requires_approval = true;
                *highest_risk_tier = (*highest_risk_tier).max(RiskTier::High);
                high_risk_permissions.push(scope.clone());
                findings.push(ValidationFinding {
                    code: "HIGH_RISK_PERMISSION_REQUESTED".to_string(),
                    severity: ValidationSeverity::Warning,
                    field: Some("requested_permissions".to_string()),
                    line: None,
                    message: format!("skill requests high-risk permission '{scope}'"),
                });
            }
        }
    }

    async fn validate_dependencies(
        &self,
        skill_name: &str,
        deps: &[String],
        findings: &mut Vec<ValidationFinding>,
    ) -> Result<()> {
        if deps.is_empty() {
            return Ok(());
        }

        let rows = sqlx::query("SELECT name, validation_status, metadata_json FROM skills")
            .fetch_all(self.db.read_pool())
            .await?;

        let mut existing: HashMap<String, (String, Vec<String>)> = HashMap::new();
        for row in rows {
            let name: String = row.get("name");
            let status: String = row.get("validation_status");
            let meta_str: String = row.get("metadata_json");
            let meta: serde_json::Value = serde_json::from_str(&meta_str).unwrap_or_default();
            let sub_deps = extract_str_array(&meta, "dependencies");
            existing.insert(name, (status, sub_deps));
        }

        for dep in deps {
            if dep == skill_name {
                findings.push(ValidationFinding {
                    code: "CIRCULAR_SKILL_DEPENDENCY".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("dependencies".to_string()),
                    line: None,
                    message: format!("skill '{skill_name}' cannot depend on itself"),
                });
                continue;
            }
            match existing.get(dep) {
                None => {
                    findings.push(ValidationFinding {
                        code: "MISSING_SKILL_DEPENDENCY".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some("dependencies".to_string()),
                        line: None,
                        message: format!("declared dependency skill '{dep}' is not installed"),
                    });
                }
                Some((status, _)) if status == "invalid" => {
                    findings.push(ValidationFinding {
                        code: "INVALID_SKILL_DEPENDENCY".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some("dependencies".to_string()),
                        line: None,
                        message: format!("declared dependency skill '{dep}' is currently invalid"),
                    });
                }
                Some(_) => {
                    let mut visited = HashSet::new();
                    if reaches_target(dep, skill_name, &existing, &mut visited) {
                        findings.push(ValidationFinding {
                            code: "CIRCULAR_SKILL_DEPENDENCY".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("dependencies".to_string()),
                            line: None,
                            message: format!(
                                "dependency '{dep}' creates a cycle back to '{skill_name}'"
                            ),
                        });
                    }
                }
            }
        }

        Ok(())
    }

    async fn load_tool_map(&self) -> Result<HashMap<String, ToolInfo>> {
        let rows = sqlx::query("SELECT name, risk_tier, config_json, enabled FROM tools")
            .fetch_all(self.db.read_pool())
            .await?;

        let mut map = HashMap::with_capacity(rows.len());
        for row in rows {
            let name: String = row.get("name");
            let risk_str: String = row.get("risk_tier");
            let cfg_str: String = row.get("config_json");
            let cfg: serde_json::Value = serde_json::from_str(&cfg_str).unwrap_or_default();
            let is_read_only = cfg
                .get("read_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let risk_tier = RiskTier::from_db(&risk_str).unwrap_or(RiskTier::High);
            let enabled = row.get::<i64, _>("enabled") == 1;
            map.insert(
                name.clone(),
                ToolInfo {
                    name,
                    risk_tier,
                    is_read_only,
                    enabled,
                },
            );
        }
        Ok(map)
    }
}

fn reaches_target(
    current: &str,
    target: &str,
    graph: &HashMap<String, (String, Vec<String>)>,
    visited: &mut HashSet<String>,
) -> bool {
    if current == target {
        return true;
    }
    if !visited.insert(current.to_string()) {
        return false;
    }
    if let Some((_, deps)) = graph.get(current) {
        for next in deps {
            if reaches_target(next, target, graph, visited) {
                return true;
            }
        }
    }
    false
}

fn build_report(
    findings: Vec<ValidationFinding>,
    requires_approval: bool,
    highest_risk_tier: RiskTier,
    missing_tools: Vec<String>,
    prohibited_tools: Vec<String>,
    high_risk_tools: Vec<String>,
    high_risk_permissions: Vec<String>,
) -> SkillValidationReport {
    let errors: Vec<ValidationFinding> = findings
        .iter()
        .filter(|f| f.severity == ValidationSeverity::Error)
        .cloned()
        .collect();
    let warnings: Vec<ValidationFinding> = findings
        .iter()
        .filter(|f| f.severity == ValidationSeverity::Warning)
        .cloned()
        .collect();
    let valid = errors.is_empty();
    let validation_status = if valid {
        SkillValidationStatus::Valid
    } else {
        SkillValidationStatus::Invalid
    };

    SkillValidationReport {
        valid,
        validation_status,
        requires_approval,
        highest_risk_tier,
        findings,
        errors,
        warnings,
        missing_tools,
        prohibited_tools,
        high_risk_tools,
        high_risk_permissions,
    }
}

fn is_known_prohibited_keyword(raw: &str) -> bool {
    let lower = raw.to_lowercase();
    matches!(
        lower.as_str(),
        "prohibited"
            | "sudo"
            | "sudo_root"
            | "root"
            | "bypass_sandbox"
            | "bypass_approval"
            | "disable_sandbox"
            | "raw_secrets"
            | "audit_delete"
    )
}

fn is_high_risk_permission_keyword(lower: &str) -> bool {
    matches!(
        lower,
        "terminal"
            | "terminal:exec"
            | "shell"
            | "exec"
            | "process_spawn"
            | "process"
            | "delete_file"
            | "filesystem:delete"
            | "filesystem:write"
            | "plugin_exec"
            | "git_remote"
            | "git:push"
            | "elevated"
            | "high"
            | "browser"
    )
}

fn extract_str_array(meta: &serde_json::Value, key: &str) -> Vec<String> {
    meta.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
