use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::Result;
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

fn pattern_matches(pattern: &str, tool_name: &str) -> bool {
    if pattern == "*" || pattern == tool_name {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return tool_name.starts_with(prefix);
    }
    false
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
}
