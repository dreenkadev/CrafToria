use crate::agent::AgentRepository;
use crate::core::error::{CraftoriaError, Result};
use crate::security::permissions::PermissionEvaluator;
use crate::skills::model::{
    SkillApprovalStatus, SkillDiscoveryHit, SkillDiscoveryQuery, SkillRecord, SkillTier1Summary,
    SkillValidationStatus,
};
use crate::skills::parser::truncate_tier1_description;
use crate::skills::repository::SkillRepository;
use crate::skills::validator::SkillValidator;

/// `C4` Skill Discovery service indexing `skills` via `skills_fts`, filtering by
/// `enabled`, `validation_status`, `approval_status`, metadata tags/categories,
/// and agent `I1`/`I2` permission profile compatibility.
#[derive(Clone)]
pub struct SkillDiscovery {
    repo: SkillRepository,
    validator: SkillValidator,
    agents: AgentRepository,
    permissions: PermissionEvaluator,
    tier1_max_desc_chars: usize,
}

impl SkillDiscovery {
    pub fn new(
        repo: SkillRepository,
        validator: SkillValidator,
        agents: AgentRepository,
        permissions: PermissionEvaluator,
        tier1_max_desc_chars: usize,
    ) -> Self {
        Self {
            repo,
            validator,
            agents,
            permissions,
            tier1_max_desc_chars,
        }
    }

    /// General discovery/listing used by Control Dashboard (`GET /api/v1/skills`) and CLI (`C4`, `C5`).
    /// When `agent_id` is provided, excludes skills requiring tools denied by that agent's `I1`/`I2` profile.
    pub async fn search(&self, mut query: SkillDiscoveryQuery) -> Result<Vec<SkillDiscoveryHit>> {
        if query.limit == 0 {
            query.limit = 50;
        } else {
            query.limit = query.limit.min(200);
        }

        let fts_expr = match query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => match sanitize_skill_fts5_query(raw) {
                Some(expr) => Some(expr),
                // Query had no searchable alphanumeric tokens -> return empty list cleanly (`C4`).
                None => return Ok(Vec::new()),
            },
            None => None,
        };

        let profile = if let Some(ref agent_id) = query.agent_id {
            let agent = self
                .agents
                .get_agent(agent_id)
                .await?
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "AGENT_NOT_FOUND",
                        format!("agent '{agent_id}' not found"),
                    )
                })?;
            self.permissions
                .load_profile(&agent.permission_profile_id)
                .await?
        } else {
            None
        };

        let raw_hits = self.repo.search(&query, fts_expr.as_deref()).await?;
        let mut results = Vec::with_capacity(raw_hits.len());

        for (skill, score) in raw_hits {
            if query.agent_id.is_some()
                && !self
                    .validator
                    .is_compatible_with_profile(&skill, profile.as_ref())
                    .await?
            {
                continue;
            }
            let summary = to_tier1_summary(&skill, self.tier1_max_desc_chars);
            results.push(SkillDiscoveryHit {
                skill,
                summary,
                relevance_score: score,
            });
        }

        Ok(results)
    }

    /// Agent-safe discovery (`FR-C4-002`, `AC-C4-001`): strictly restricts results to
    /// `enabled == true && validation_status == Valid && approval_status == Approved`
    /// and compatible with the requesting agent's `I1`/`I2` permission profile.
    pub async fn discover_for_agent(
        &self,
        agent_id: &str,
        q: Option<&str>,
        category: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SkillDiscoveryHit>> {
        self.search(SkillDiscoveryQuery {
            q: q.map(str::to_string),
            enabled: Some(true),
            validation_status: Some(SkillValidationStatus::Valid),
            approval_status: Some(SkillApprovalStatus::Approved),
            source_type: None,
            category: category.map(str::to_string),
            tag: tag.map(str::to_string),
            required_tool: None,
            agent_id: Some(agent_id.to_string()),
            limit: limit.clamp(1, 100),
        })
        .await
    }
}

pub fn to_tier1_summary(skill: &SkillRecord, max_desc_chars: usize) -> SkillTier1Summary {
    let category = skill
        .metadata_json
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let tags = skill
        .metadata_json
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    SkillTier1Summary {
        id: skill.id.clone(),
        name: skill.name.clone(),
        description: truncate_tier1_description(&skill.description, max_desc_chars),
        version: skill.version.clone(),
        category,
        tags,
        source_type: skill.source_type,
    }
}

/// Convert arbitrary keyword search input into a safe FTS5 `MATCH` expression (`C4`),
/// stripping operators (`AND`, `OR`, `NOT`, `NEAR`, `:`, `*`, quotes) so malformed queries
/// never trigger FTS5 syntax errors.
pub fn sanitize_skill_fts5_query(raw: &str) -> Option<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();

    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            if !tokens.contains(&current) {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if !current.is_empty() && !tokens.contains(&current) {
        tokens.push(current);
    }

    if tokens.is_empty() {
        return None;
    }

    let expr = tokens
        .into_iter()
        .take(12)
        .map(|tok| {
            let escaped = tok.replace('"', "\"\"");
            if escaped.chars().count() >= 2 {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" OR ");

    Some(expr)
}
