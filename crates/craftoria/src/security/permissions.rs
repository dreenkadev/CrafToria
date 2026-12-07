use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::{DefaultRiskPolicy, RiskTier};
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRules {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionProfileRecord {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub rules: PermissionRules,
    pub default_risk_policy: DefaultRiskPolicy,
    pub is_builtin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    RequireApproval { risk_tier: RiskTier, reason: String },
    Deny { reason: String },
}

/// Deterministic `I1`/`I2`/`D9` evaluator (`Prohibited > Deny > Allow > Default Deny`).
/// Fails closed (`Deny`) whenever a profile is missing or malformed.
#[derive(Clone)]
pub struct PermissionEvaluator {
    db: Database,
}

impl PermissionEvaluator {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn load_profile(&self, profile_id: &str) -> Result<Option<PermissionProfileRecord>> {
        let row = sqlx::query(
            "SELECT id, name, description, rules_json, default_risk_policy, is_builtin FROM permission_profiles WHERE id = ?",
        )
        .bind(profile_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let rules_str: String = row.get("rules_json");
        let Ok(rules) = serde_json::from_str::<PermissionRules>(&rules_str) else {
            // Fail closed on corrupted profile JSON.
            return Ok(None);
        };
        if validate_permission_rules(&rules).is_err() {
            // Fail closed on corrupted/invalid pattern syntax (`I1`, `I2`).
            return Ok(None);
        }

        let policy_str: String = row.get("default_risk_policy");
        let Some(default_risk_policy) = DefaultRiskPolicy::from_db(&policy_str) else {
            return Ok(None);
        };

        Ok(Some(PermissionProfileRecord {
            id: row.get("id"),
            name: row.get("name"),
            description: row.get("description"),
            rules,
            default_risk_policy,
            is_builtin: row.get::<i64, _>("is_builtin") == 1,
        }))
    }

    /// Evaluate whether `tool_name` (with `risk_tier` and `is_read_only`) can be discovered/invoked.
    pub fn evaluate(
        &self,
        profile: Option<&PermissionProfileRecord>,
        tool_name: &str,
        risk_tier: RiskTier,
        is_read_only: bool,
    ) -> PermissionDecision {
        evaluate_policy(profile, tool_name, risk_tier, is_read_only)
    }

    pub fn is_discoverable(
        &self,
        profile: Option<&PermissionProfileRecord>,
        tool_name: &str,
        risk_tier: RiskTier,
        is_read_only: bool,
    ) -> bool {
        !matches!(
            evaluate_policy(profile, tool_name, risk_tier, is_read_only),
            PermissionDecision::Deny { .. }
        )
    }
}

/// Pure deterministic `I1`/`I2`/`D9` policy evaluation (`Prohibited > Deny > Allow > Default Deny`).
pub fn evaluate_policy(
    profile: Option<&PermissionProfileRecord>,
    tool_name: &str,
    risk_tier: RiskTier,
    is_read_only: bool,
) -> PermissionDecision {
    // 1. Fail closed if missing/corrupt profile (`AC-I1-001`).
    let Some(profile) = profile else {
        return PermissionDecision::Deny {
            reason: "missing or invalid permission profile (fail-closed)".to_string(),
        };
    };

    // 2. Global Prohibited tier cannot be overridden by any profile (`FR-I2-002`).
    if risk_tier == RiskTier::Prohibited {
        return PermissionDecision::Deny {
            reason: format!("tool '{tool_name}' is classified as prohibited"),
        };
    }

    // 3. Explicit Denylist always overrides Allowlist (`Deny > Allow`, `AC-I2-001`).
    if matches_any_pattern(&profile.rules.deny, tool_name) {
        return PermissionDecision::Deny {
            reason: format!(
                "tool '{tool_name}' is explicitly denied by profile '{}'",
                profile.name
            ),
        };
    }

    // 4. Default Deny: tool must match explicit Allowlist.
    if !matches_any_pattern(&profile.rules.allow, tool_name) {
        return PermissionDecision::Deny {
            reason: format!(
                "tool '{tool_name}' is not in allowlist for profile '{}' (default deny)",
                profile.name
            ),
        };
    }

    // 5. Risk tier & default_risk_policy evaluation (`I3`).
    match profile.default_risk_policy {
        DefaultRiskPolicy::DenyAll => PermissionDecision::Deny {
            reason: format!("profile '{}' enforces deny_all policy", profile.name),
        },
        DefaultRiskPolicy::AutoLow => match risk_tier {
            RiskTier::Low | RiskTier::Medium => PermissionDecision::Allow,
            RiskTier::High => PermissionDecision::RequireApproval {
                risk_tier,
                reason: format!("high-risk tool '{tool_name}' requires human approval"),
            },
            RiskTier::Prohibited => unreachable!(),
        },
        DefaultRiskPolicy::AskMedium => match risk_tier {
            RiskTier::Low => PermissionDecision::Allow,
            RiskTier::Medium | RiskTier::High => PermissionDecision::RequireApproval {
                risk_tier,
                reason: format!(
                    "{}-risk tool '{tool_name}' requires human approval",
                    risk_tier.as_str()
                ),
            },
            RiskTier::Prohibited => unreachable!(),
        },
        DefaultRiskPolicy::AskAll => {
            if is_read_only && risk_tier == RiskTier::Low && profile.name == "Restricted" {
                PermissionDecision::Allow
            } else {
                let effective = if risk_tier == RiskTier::Low {
                    RiskTier::Medium
                } else {
                    risk_tier
                };
                PermissionDecision::RequireApproval {
                    risk_tier: effective,
                    reason: format!(
                        "profile '{}' requires human approval for '{tool_name}'",
                        profile.name
                    ),
                }
            }
        }
    }
}

fn matches_any_pattern(patterns: &[String], tool_name: &str) -> bool {
    patterns.iter().any(|p| pattern_matches(p, tool_name))
}

/// Validate `allow`/`deny` tool patterns (`FR-I2-002`): reject empty strings,
/// whitespace, control chars, `**`, or unsupported characters so policy typos fail early.
pub fn validate_permission_rules(rules: &PermissionRules) -> Result<()> {
    for (bucket, list) in [("allow", &rules.allow), ("deny", &rules.deny)] {
        if list.len() > 512 {
            return Err(CraftoriaError::validation(
                "INVALID_RULES_JSON",
                format!("{bucket} list exceeds 512 patterns"),
            ));
        }
        for pat in list {
            if pat.is_empty() || pat != pat.trim() || pat.len() > 128 {
                return Err(CraftoriaError::validation(
                    "INVALID_RULES_JSON",
                    format!("invalid {bucket} rule pattern '{pat}'"),
                ));
            }
            if pat.contains("**") || pat.matches('*').count() > 4 {
                return Err(CraftoriaError::validation(
                    "INVALID_RULES_JSON",
                    format!("unsupported wildcard pattern '{pat}' in {bucket} rules"),
                ));
            }
            if !pat
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '*'))
            {
                return Err(CraftoriaError::validation(
                    "INVALID_RULES_JSON",
                    format!("invalid character in {bucket} rule pattern '{pat}'"),
                ));
            }
        }
    }
    Ok(())
}

fn pattern_matches(pattern: &str, tool_name: &str) -> bool {
    if pattern == "*" || pattern == tool_name {
        return true;
    }
    if !pattern.contains('*') {
        return false;
    }
    if let Some(prefix) = pattern.strip_suffix('*')
        && !prefix.contains('*')
    {
        return tool_name.starts_with(prefix);
    }
    glob_matches(pattern.as_bytes(), tool_name.as_bytes())
}

fn glob_matches(pat: &[u8], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut match_t) = (None, 0usize);
    while ti < text.len() {
        if pi < pat.len() && pat[pi] == text[ti] {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_p = Some(pi);
            match_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            match_t += 1;
            ti = match_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

pub(crate) fn risk_policy_permissiveness_rank(policy: DefaultRiskPolicy) -> u8 {
    match policy {
        DefaultRiskPolicy::DenyAll => 0,
        DefaultRiskPolicy::AskAll => 1,
        DefaultRiskPolicy::AskMedium => 2,
        DefaultRiskPolicy::AutoLow => 3,
    }
}

fn strictest_risk_policy(a: DefaultRiskPolicy, b: DefaultRiskPolicy) -> DefaultRiskPolicy {
    if risk_policy_permissiveness_rank(a) <= risk_policy_permissiveness_rank(b) {
        a
    } else {
        b
    }
}

/// True if `pattern_a` covers every tool name matched by `pattern_b` (or equals it).
fn pattern_subsumes(a: &str, b: &str) -> bool {
    if a == "*" || a == b {
        return true;
    }
    if let Some(pa) = a.strip_suffix('*') {
        if let Some(pb) = b.strip_suffix('*') {
            return pb.starts_with(pa);
        }
        return b.starts_with(pa);
    }
    false
}

fn intersect_allow_patterns(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for pa in a {
        for pb in b {
            let narrowed = if pa == "*" || pattern_subsumes(pa, pb) {
                Some(pb.clone())
            } else if pb == "*" || pattern_subsumes(pb, pa) {
                Some(pa.clone())
            } else {
                None
            };
            if let Some(p) = narrowed
                && !out.contains(&p)
            {
                out.push(p);
            }
        }
    }
    out
}

/// Determine whether `candidate` grants any tool permission or looser risk policy
/// than `parent` (`E1`: `subagent_profile <= parent_profile`).
pub fn is_profile_broader(
    candidate: &PermissionProfileRecord,
    parent: &PermissionProfileRecord,
    known_tool_names: &[String],
) -> bool {
    if risk_policy_permissiveness_rank(candidate.default_risk_policy)
        > risk_policy_permissiveness_rank(parent.default_risk_policy)
    {
        return true;
    }

    // Fail closed if parent is deny_all while candidate is not (caught above, but explicit).
    if parent.default_risk_policy == DefaultRiskPolicy::DenyAll
        && candidate.default_risk_policy != DefaultRiskPolicy::DenyAll
    {
        return true;
    }

    // `Restricted` auto-allows read-only low-risk tools under AskAll, whereas custom AskAll requires approval.
    if candidate.default_risk_policy == DefaultRiskPolicy::AskAll
        && parent.default_risk_policy == DefaultRiskPolicy::AskAll
        && candidate.name == "Restricted"
        && parent.name != "Restricted"
    {
        return true;
    }

    // Compare pattern allowances directly (e.g., candidate "*" vs non-"*" parent).
    for pat in &candidate.rules.allow {
        if pat == "*" && !parent.rules.allow.iter().any(|p| p == "*") {
            return true;
        }
        if !parent.rules.allow.iter().any(|p| pattern_subsumes(p, pat)) {
            return true;
        }
        if matches_any_pattern(&parent.rules.deny, pat)
            && !matches_any_pattern(&candidate.rules.deny, pat)
        {
            return true;
        }
    }

    // Catch parent deny patterns (even before dynamic tools exist in `known_tool_names`).
    for parent_deny in &parent.rules.deny {
        let cand_allows_denied = candidate
            .rules
            .allow
            .iter()
            .any(|ca| pattern_subsumes(ca, parent_deny) || pattern_subsumes(parent_deny, ca));
        let cand_also_denies = candidate
            .rules
            .deny
            .iter()
            .any(|cd| pattern_subsumes(cd, parent_deny));
        if cand_allows_denied && !cand_also_denies {
            return true;
        }
    }

    // Compare across every registered tool to catch wildcard/deny asymmetry.
    for tool_name in known_tool_names {
        let parent_allowed = !matches_any_pattern(&parent.rules.deny, tool_name)
            && matches_any_pattern(&parent.rules.allow, tool_name);
        let cand_allowed = !matches_any_pattern(&candidate.rules.deny, tool_name)
            && matches_any_pattern(&candidate.rules.allow, tool_name);
        if cand_allowed && !parent_allowed {
            return true;
        }
    }

    false
}

/// Compute the deterministic intersection of all ancestor/assigned profiles and
/// optional role tool allowances (`child_profile ∩ parent_profile ∩ role.allowed_tools`).
pub fn intersect_profiles(
    profiles: &[&PermissionProfileRecord],
    role_allowed_tools: Option<&[String]>,
) -> Option<PermissionProfileRecord> {
    let first = *profiles.first()?;

    let mut effective_policy = first.default_risk_policy;
    let mut effective_allow = first.rules.allow.clone();
    let mut effective_deny = first.rules.deny.clone();
    let mut all_allow_ro_low = first.default_risk_policy != DefaultRiskPolicy::DenyAll
        && (first.default_risk_policy != DefaultRiskPolicy::AskAll || first.name == "Restricted");

    for prof in profiles.iter().skip(1) {
        effective_policy = strictest_risk_policy(effective_policy, prof.default_risk_policy);
        effective_allow = intersect_allow_patterns(&effective_allow, &prof.rules.allow);
        for d in &prof.rules.deny {
            if !effective_deny.contains(d) {
                effective_deny.push(d.clone());
            }
        }
        let prof_allows_ro_low = prof.default_risk_policy != DefaultRiskPolicy::DenyAll
            && (prof.default_risk_policy != DefaultRiskPolicy::AskAll || prof.name == "Restricted");
        all_allow_ro_low = all_allow_ro_low && prof_allows_ro_low;
    }

    if let Some(role_tools) = role_allowed_tools {
        let role_allow: Vec<String> = role_tools.to_vec();
        effective_allow = intersect_allow_patterns(&effective_allow, &role_allow);
    }

    let name = if effective_policy == DefaultRiskPolicy::AskAll && all_allow_ro_low {
        "Restricted".to_string()
    } else {
        profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join("∩")
    };

    Some(PermissionProfileRecord {
        id: format!("prof_eff_{}", first.id),
        name,
        description: Some("Effective intersected permission profile".to_string()),
        rules: PermissionRules {
            allow: effective_allow,
            deny: effective_deny,
        },
        default_risk_policy: effective_policy,
        is_builtin: false,
    })
}

/// Restrict a permission profile strictly to read-only tools (used when `read_only = true`
/// is explicitly requested on a subagent delegation).
pub fn restrict_profile_to_tools(
    mut profile: PermissionProfileRecord,
    allowed_read_only_tools: &[String],
) -> PermissionProfileRecord {
    profile.rules.allow = intersect_allow_patterns(&profile.rules.allow, allowed_read_only_tools);
    profile
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(
        allow: &[&str],
        deny: &[&str],
        policy: DefaultRiskPolicy,
    ) -> PermissionProfileRecord {
        PermissionProfileRecord {
            id: "p_test".into(),
            name: "Test".into(),
            description: None,
            rules: PermissionRules {
                allow: allow.iter().map(|s| s.to_string()).collect(),
                deny: deny.iter().map(|s| s.to_string()).collect(),
            },
            default_risk_policy: policy,
            is_builtin: false,
        }
    }

    #[test]
    fn unit_missing_profile_fails_closed_and_deny_beats_allow() {
        assert!(matches!(
            evaluate_policy(None, "read_file", RiskTier::Low, true),
            PermissionDecision::Deny { .. }
        ));

        let p = profile(
            &["*", "terminal"],
            &["terminal"],
            DefaultRiskPolicy::AutoLow,
        );
        assert!(matches!(
            evaluate_policy(Some(&p), "terminal", RiskTier::Medium, false),
            PermissionDecision::Deny { .. }
        ));
        assert!(matches!(
            evaluate_policy(Some(&p), "nuke", RiskTier::Prohibited, false),
            PermissionDecision::Deny { .. }
        ));
        assert!(matches!(
            evaluate_policy(Some(&p), "delete_file", RiskTier::High, false),
            PermissionDecision::RequireApproval { .. }
        ));
        assert_eq!(
            evaluate_policy(Some(&p), "write_file", RiskTier::Medium, false),
            PermissionDecision::Allow
        );
    }

    #[test]
    fn unit_non_escalation_and_profile_intersection() {
        let restricted = PermissionProfileRecord {
            id: "prof_restricted".into(),
            name: "Restricted".into(),
            description: None,
            rules: PermissionRules {
                allow: vec!["read_file".into(), "search_files".into()],
                deny: vec!["write_file".into(), "terminal".into()],
            },
            default_risk_policy: DefaultRiskPolicy::AskAll,
            is_builtin: true,
        };
        let standard = PermissionProfileRecord {
            id: "prof_standard".into(),
            name: "Standard".into(),
            description: None,
            rules: PermissionRules {
                allow: vec![
                    "read_file".into(),
                    "search_files".into(),
                    "write_file".into(),
                ],
                deny: vec![],
            },
            default_risk_policy: DefaultRiskPolicy::AskMedium,
            is_builtin: true,
        };
        let trusted = PermissionProfileRecord {
            id: "prof_trusted".into(),
            name: "Trusted".into(),
            description: None,
            rules: PermissionRules {
                allow: vec!["*".into()],
                deny: vec![],
            },
            default_risk_policy: DefaultRiskPolicy::AutoLow,
            is_builtin: true,
        };
        let known = vec![
            "read_file".into(),
            "search_files".into(),
            "write_file".into(),
            "terminal".into(),
        ];

        assert!(is_profile_broader(&trusted, &standard, &known));
        assert!(is_profile_broader(&standard, &restricted, &known));
        assert!(!is_profile_broader(&restricted, &standard, &known));
        assert!(!is_profile_broader(&standard, &trusted, &known));
        assert!(!is_profile_broader(&standard, &standard, &known));

        let intersected =
            intersect_profiles(&[&standard, &trusted], Some(&["read_file".into()])).unwrap();
        assert_eq!(
            intersected.default_risk_policy,
            DefaultRiskPolicy::AskMedium
        );
        assert_eq!(
            evaluate_policy(Some(&intersected), "read_file", RiskTier::Low, true),
            PermissionDecision::Allow
        );
        assert!(matches!(
            evaluate_policy(Some(&intersected), "write_file", RiskTier::Medium, false),
            PermissionDecision::Deny { .. }
        ));

        let rst_intersected = intersect_profiles(&[&restricted, &standard], None).unwrap();
        assert_eq!(
            evaluate_policy(Some(&rst_intersected), "read_file", RiskTier::Low, true),
            PermissionDecision::Allow
        );
        assert!(matches!(
            evaluate_policy(
                Some(&rst_intersected),
                "write_file",
                RiskTier::Medium,
                false
            ),
            PermissionDecision::Deny { .. }
        ));
    }
}
