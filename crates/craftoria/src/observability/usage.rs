use chrono::Datelike;
use serde::{Deserialize, Serialize};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordUsageInput {
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: String,
    pub model_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub is_estimated: bool,
    pub correlation_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskUsageRollup {
    pub task_id: String,
    pub direct_input_tokens: i64,
    pub direct_output_tokens: i64,
    pub direct_cost_micro_usd: i64,
    pub subagent_input_tokens: i64,
    pub subagent_output_tokens: i64,
    pub subagent_cost_micro_usd: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cost_micro_usd: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub id: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub is_estimated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetActionOnExceed {
    Pause,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetCheckOutcome {
    WithinBudget,
    Exceeded {
        budget_id: String,
        scope_type: String,
        period: String,
        action_on_exceed: BudgetActionOnExceed,
        reason: String,
    },
}

/// Persists token consumption & micro-USD cost estimates (`K5`).
#[derive(Clone)]
pub struct UsageTracker {
    db: Database,
    events: EventBus,
}

impl UsageTracker {
    pub fn new(db: Database, events: EventBus) -> Self {
        Self { db, events }
    }

    pub async fn record_usage(&self, input: RecordUsageInput) -> Result<UsageSummary> {
        let pricing: Option<(i64, i64)> = sqlx::query_as(
            "SELECT input_cost_micro_usd_per_1k, output_cost_micro_usd_per_1k FROM models WHERE id = ?",
        )
        .bind(&input.model_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        let (in_rate, out_rate) = pricing.unwrap_or((0, 0));
        let in_tokens = input.input_tokens as i64;
        let out_tokens = input.output_tokens as i64;
        let cost_micro_usd =
            compute_cost_micro_usd(input.input_tokens, input.output_tokens, in_rate, out_rate);

        let id = format!("usg_{}", new_id());
        let now = now_utc_iso();
        let is_est = if input.is_estimated { 1i64 } else { 0i64 };

        let envelope = EventEnvelope::new(
            "usage.recorded",
            "observability",
            SourceDomain::Agent,
            input
                .task_id
                .clone()
                .unwrap_or_else(|| input.model_id.clone()),
            input.correlation_id.clone(),
            None,
            serde_json::json!({
                "usage_id": id,
                "task_id": input.task_id,
                "session_id": input.session_id,
                "agent_id": input.agent_id,
                "provider_id": input.provider_id,
                "model_id": input.model_id,
                "input_tokens": in_tokens,
                "output_tokens": out_tokens,
                "estimated_cost_micro_usd": cost_micro_usd,
                "is_estimated": input.is_estimated
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO usage_records (
                id, task_id, session_id, agent_id, provider_id, model_id,
                input_tokens, output_tokens, estimated_cost_micro_usd, is_estimated, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.task_id)
        .bind(&input.session_id)
        .bind(&input.agent_id)
        .bind(&input.provider_id)
        .bind(&input.model_id)
        .bind(in_tokens)
        .bind(out_tokens)
        .bind(cost_micro_usd)
        .bind(is_est)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        insert_outbox_event(&mut tx, &envelope).await?;
        tx.commit().await?;

        self.events.publish(envelope);

        Ok(UsageSummary {
            id,
            input_tokens: in_tokens,
            output_tokens: out_tokens,
            estimated_cost_micro_usd: cost_micro_usd,
            is_estimated: input.is_estimated,
        })
    }

    /// Roll up token and cost usage (`K5`, `FR-E9-003`) across a parent task and all descendant subagent tasks.
    pub async fn get_task_usage_rollup(&self, task_id: &str) -> Result<TaskUsageRollup> {
        let (direct_in, direct_out, direct_cost): (i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT COALESCE(SUM(input_tokens), 0),
                   COALESCE(SUM(output_tokens), 0),
                   COALESCE(SUM(estimated_cost_micro_usd), 0)
            FROM usage_records
            WHERE task_id = ?
            "#,
        )
        .bind(task_id)
        .fetch_one(self.db.read_pool())
        .await?;

        let (total_in, total_out, total_cost): (i64, i64, i64) = sqlx::query_as(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT COALESCE(SUM(u.input_tokens), 0),
                   COALESCE(SUM(u.output_tokens), 0),
                   COALESCE(SUM(u.estimated_cost_micro_usd), 0)
            FROM usage_records u
            INNER JOIN task_tree tt ON u.task_id = tt.id
            "#,
        )
        .bind(task_id)
        .fetch_one(self.db.read_pool())
        .await?;

        Ok(TaskUsageRollup {
            task_id: task_id.to_string(),
            direct_input_tokens: direct_in,
            direct_output_tokens: direct_out,
            direct_cost_micro_usd: direct_cost,
            subagent_input_tokens: (total_in - direct_in).max(0),
            subagent_output_tokens: (total_out - direct_out).max(0),
            subagent_cost_micro_usd: (total_cost - direct_cost).max(0),
            total_input_tokens: total_in,
            total_output_tokens: total_out,
            total_cost_micro_usd: total_cost,
        })
    }

    /// Query aggregated token consumption, micro-USD cost estimates, and breakdowns (`K5`, `GET /api/v1/usage`).
    pub async fn query_usage(&self, filter: UsageQueryFilter) -> Result<UsageReport> {
        let from_iso = match filter.from.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(raw) => Some(normalize_rfc3339_millis(raw, "from")?),
            None => None,
        };
        let to_iso = match filter.to.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(raw) => Some(normalize_rfc3339_millis(raw, "to")?),
            None => None,
        };
        if let (Some(f), Some(t)) = (&from_iso, &to_iso)
            && f > t
        {
            return Err(CraftoriaError::bad_request(
                "INVALID_DATE_RANGE",
                "'from' timestamp must be <= 'to' timestamp",
            ));
        }

        let limit = filter.limit.unwrap_or(50).clamp(1, 200);

        let mut agg_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COALESCE(SUM(input_tokens), 0) AS in_tok, \
             COALESCE(SUM(output_tokens), 0) AS out_tok, \
             COALESCE(SUM(estimated_cost_micro_usd), 0) AS cost, \
             COUNT(*) AS cnt, \
             COALESCE(SUM(is_estimated), 0) AS est_cnt \
             FROM usage_records WHERE 1=1",
        );
        push_usage_filters(&mut agg_qb, &filter, from_iso.as_deref(), to_iso.as_deref());
        let agg_row = agg_qb.build().fetch_one(self.db.read_pool()).await?;
        let total_input_tokens: i64 = agg_row.get("in_tok");
        let total_output_tokens: i64 = agg_row.get("out_tok");
        let estimated_cost_micro_usd: i64 = agg_row.get("cost");
        let record_count: i64 = agg_row.get("cnt");
        let estimated_record_count: i64 = agg_row.get("est_cnt");

        let mut prov_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COALESCE(u.provider_id, 'unknown') AS grp_id, \
             COALESCE(p.name, 'Unknown Provider') AS grp_label, \
             COALESCE(SUM(u.input_tokens), 0) AS in_tok, \
             COALESCE(SUM(u.output_tokens), 0) AS out_tok, \
             COALESCE(SUM(u.estimated_cost_micro_usd), 0) AS cost, \
             COUNT(*) AS cnt \
             FROM usage_records u \
             LEFT JOIN providers p ON p.id = u.provider_id \
             WHERE 1=1",
        );
        push_usage_filters_aliased(
            &mut prov_qb,
            &filter,
            from_iso.as_deref(),
            to_iso.as_deref(),
        );
        prov_qb
            .push(" GROUP BY COALESCE(u.provider_id, 'unknown') ORDER BY cost DESC, in_tok DESC");
        let by_provider = map_breakdown_rows(prov_qb.build().fetch_all(self.db.read_pool()).await?);

        let mut mod_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COALESCE(u.model_id, 'unknown') AS grp_id, \
             COALESCE(m.model_name, 'Unknown Model') AS grp_label, \
             COALESCE(SUM(u.input_tokens), 0) AS in_tok, \
             COALESCE(SUM(u.output_tokens), 0) AS out_tok, \
             COALESCE(SUM(u.estimated_cost_micro_usd), 0) AS cost, \
             COUNT(*) AS cnt \
             FROM usage_records u \
             LEFT JOIN models m ON m.id = u.model_id \
             WHERE 1=1",
        );
        push_usage_filters_aliased(&mut mod_qb, &filter, from_iso.as_deref(), to_iso.as_deref());
        mod_qb.push(" GROUP BY COALESCE(u.model_id, 'unknown') ORDER BY cost DESC, in_tok DESC");
        let by_model = map_breakdown_rows(mod_qb.build().fetch_all(self.db.read_pool()).await?);

        let mut ag_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COALESCE(u.agent_id, 'unassigned') AS grp_id, \
             COALESCE(a.name, 'Unassigned') AS grp_label, \
             COALESCE(SUM(u.input_tokens), 0) AS in_tok, \
             COALESCE(SUM(u.output_tokens), 0) AS out_tok, \
             COALESCE(SUM(u.estimated_cost_micro_usd), 0) AS cost, \
             COUNT(*) AS cnt \
             FROM usage_records u \
             LEFT JOIN agents a ON a.id = u.agent_id \
             WHERE 1=1",
        );
        push_usage_filters_aliased(&mut ag_qb, &filter, from_iso.as_deref(), to_iso.as_deref());
        ag_qb.push(" GROUP BY COALESCE(u.agent_id, 'unassigned') ORDER BY cost DESC, in_tok DESC");
        let by_agent = map_breakdown_rows(ag_qb.build().fetch_all(self.db.read_pool()).await?);

        let mut rec_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT u.id, u.task_id, u.session_id, u.agent_id, u.provider_id, u.model_id, \
             m.model_name, u.input_tokens, u.output_tokens, u.estimated_cost_micro_usd, \
             u.is_estimated, u.created_at \
             FROM usage_records u \
             LEFT JOIN models m ON m.id = u.model_id \
             WHERE 1=1",
        );
        push_usage_filters_aliased(&mut rec_qb, &filter, from_iso.as_deref(), to_iso.as_deref());
        rec_qb.push(" ORDER BY u.created_at DESC, u.id DESC LIMIT ");
        rec_qb.push_bind(limit as i64);
        let rec_rows = rec_qb.build().fetch_all(self.db.read_pool()).await?;
        let records = rec_rows
            .into_iter()
            .map(|r| UsageRecordView {
                id: r.get("id"),
                task_id: r.get("task_id"),
                session_id: r.get("session_id"),
                agent_id: r.get("agent_id"),
                provider_id: r.get("provider_id"),
                model_id: r.get("model_id"),
                model_name: r.get("model_name"),
                input_tokens: r.get("input_tokens"),
                output_tokens: r.get("output_tokens"),
                estimated_cost_micro_usd: r.get("estimated_cost_micro_usd"),
                is_estimated: r.get::<i64, _>("is_estimated") != 0,
                created_at: r.get("created_at"),
            })
            .collect();

        Ok(UsageReport {
            total_input_tokens,
            total_output_tokens,
            total_tokens: total_input_tokens + total_output_tokens,
            estimated_cost_micro_usd,
            record_count,
            estimated_record_count,
            by_provider,
            by_model,
            by_agent,
            records,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct UsageQueryFilter {
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBreakdownItem {
    pub id: String,
    pub label: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub call_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRecordView {
    pub id: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub is_estimated: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageReport {
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub record_count: i64,
    pub estimated_record_count: i64,
    pub by_provider: Vec<UsageBreakdownItem>,
    pub by_model: Vec<UsageBreakdownItem>,
    pub by_agent: Vec<UsageBreakdownItem>,
    pub records: Vec<UsageRecordView>,
}

fn normalize_rfc3339_millis(raw: &str, field: &str) -> Result<String> {
    let dt = chrono::DateTime::parse_from_rfc3339(raw.trim()).map_err(|_| {
        CraftoriaError::bad_request(
            "INVALID_DATE_RANGE",
            format!("invalid RFC-3339 timestamp in '{field}' parameter"),
        )
    })?;
    Ok(dt
        .with_timezone(&chrono::Utc)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn push_usage_filters<'a>(
    qb: &mut QueryBuilder<'a, Sqlite>,
    filter: &'a UsageQueryFilter,
    from_iso: Option<&'a str>,
    to_iso: Option<&'a str>,
) {
    if let Some(v) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND task_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter
        .session_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        qb.push(" AND session_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter.agent_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND agent_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter
        .provider_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        qb.push(" AND provider_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter.model_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND model_id = ");
        qb.push_bind(v);
    }
    if let Some(f) = from_iso {
        qb.push(" AND created_at >= ");
        qb.push_bind(f);
    }
    if let Some(t) = to_iso {
        qb.push(" AND created_at <= ");
        qb.push_bind(t);
    }
}

fn push_usage_filters_aliased<'a>(
    qb: &mut QueryBuilder<'a, Sqlite>,
    filter: &'a UsageQueryFilter,
    from_iso: Option<&'a str>,
    to_iso: Option<&'a str>,
) {
    if let Some(v) = filter.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND u.task_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter
        .session_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        qb.push(" AND u.session_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter.agent_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND u.agent_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter
        .provider_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        qb.push(" AND u.provider_id = ");
        qb.push_bind(v);
    }
    if let Some(v) = filter.model_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND u.model_id = ");
        qb.push_bind(v);
    }
    if let Some(f) = from_iso {
        qb.push(" AND u.created_at >= ");
        qb.push_bind(f);
    }
    if let Some(t) = to_iso {
        qb.push(" AND u.created_at <= ");
        qb.push_bind(t);
    }
}

fn map_breakdown_rows(rows: Vec<sqlx::sqlite::SqliteRow>) -> Vec<UsageBreakdownItem> {
    rows.into_iter()
        .map(|r| {
            let input_tokens: i64 = r.get("in_tok");
            let output_tokens: i64 = r.get("out_tok");
            UsageBreakdownItem {
                id: r.get("grp_id"),
                label: r.get("grp_label"),
                input_tokens,
                output_tokens,
                total_tokens: input_tokens + output_tokens,
                estimated_cost_micro_usd: r.get("cost"),
                call_count: r.get("cnt"),
            }
        })
        .collect()
}

/// Evaluates `W42` Compute Budget limits strictly from persisted `usage_records` and `compute_budgets`.
/// Completely isolated from World/Progression `W32` Mana.
#[derive(Clone)]
pub struct ComputeBudgetChecker {
    db: Database,
}

impl ComputeBudgetChecker {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn check(
        &self,
        task_id: &str,
        agent_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<BudgetCheckOutcome> {
        let budgets = sqlx::query(
            r#"
            SELECT id, scope_type, scope_id, period, max_tokens, max_cost_micro_usd, action_on_exceed
            FROM compute_budgets
            WHERE enabled = 1
              AND (
                    (scope_type = 'global' AND scope_id = 'global')
                 OR (scope_type = 'agent' AND scope_id = ?)
                 OR (scope_type = 'task' AND scope_id = ?)
                 OR (scope_type = 'workspace' AND scope_id = ?)
              )
            "#,
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(workspace_id.unwrap_or(""))
        .fetch_all(self.db.read_pool())
        .await?;

        if budgets.is_empty() {
            return Ok(BudgetCheckOutcome::WithinBudget);
        }

        let now = chrono::Utc::now();
        let day_start = now.format("%Y-%m-%dT00:00:00.000Z").to_string();
        let month_start = format!("{:04}-{:02}-01T00:00:00.000Z", now.year(), now.month());

        for row in budgets {
            let budget_id: String = row.get("id");
            let scope_type: String = row.get("scope_type");
            let scope_id: String = row.get("scope_id");
            let period: String = row.get("period");
            let max_tokens: Option<i64> = row.get("max_tokens");
            let max_cost: Option<i64> = row.get("max_cost_micro_usd");
            let action_str: String = row.get("action_on_exceed");
            let action = if action_str == "fail" {
                BudgetActionOnExceed::Fail
            } else {
                BudgetActionOnExceed::Pause
            };

            let since = match period.as_str() {
                "daily" => Some(day_start.as_str()),
                "monthly" => Some(month_start.as_str()),
                _ => None,
            };

            let (used_tokens, used_cost) = self
                .query_usage_totals(&scope_type, &scope_id, task_id, since)
                .await?;

            if let Some(cap) = max_tokens
                && used_tokens >= cap
            {
                return Ok(BudgetCheckOutcome::Exceeded {
                    budget_id,
                    scope_type: scope_type.clone(),
                    period: period.clone(),
                    action_on_exceed: action,
                    reason: format!(
                        "token budget exceeded for {scope_type} ({period}): {used_tokens} >= {cap}"
                    ),
                });
            }

            if let Some(cap) = max_cost
                && used_cost >= cap
            {
                return Ok(BudgetCheckOutcome::Exceeded {
                    budget_id,
                    scope_type: scope_type.clone(),
                    period: period.clone(),
                    action_on_exceed: action,
                    reason: format!(
                        "cost budget exceeded for {scope_type} ({period}): {used_cost} >= {cap} micro-USD"
                    ),
                });
            }
        }

        Ok(BudgetCheckOutcome::WithinBudget)
    }

    async fn query_usage_totals(
        &self,
        scope_type: &str,
        scope_id: &str,
        task_id: &str,
        since_iso: Option<&str>,
    ) -> Result<(i64, i64)> {
        let since = since_iso.unwrap_or("1970-01-01T00:00:00.000Z");

        let (tokens, cost): (i64, i64) = match scope_type {
            "global" => {
                sqlx::query_as(
                    "SELECT COALESCE(SUM(input_tokens + output_tokens), 0), COALESCE(SUM(estimated_cost_micro_usd), 0) FROM usage_records WHERE created_at >= ?",
                )
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "agent" => {
                sqlx::query_as(
                    "SELECT COALESCE(SUM(input_tokens + output_tokens), 0), COALESCE(SUM(estimated_cost_micro_usd), 0) FROM usage_records WHERE agent_id = ? AND created_at >= ?",
                )
                .bind(scope_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "task" => {
                sqlx::query_as(
                    r#"
                    WITH RECURSIVE task_tree(id) AS (
                        SELECT ?
                        UNION ALL
                        SELECT t.id
                        FROM tasks t
                        INNER JOIN task_tree tt ON t.parent_task_id = tt.id
                    )
                    SELECT COALESCE(SUM(u.input_tokens + u.output_tokens), 0),
                           COALESCE(SUM(u.estimated_cost_micro_usd), 0)
                    FROM usage_records u
                    INNER JOIN task_tree tt ON u.task_id = tt.id
                    WHERE u.created_at >= ?
                    "#,
                )
                .bind(task_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "workspace" => {
                sqlx::query_as(
                    r#"
                    SELECT COALESCE(SUM(u.input_tokens + u.output_tokens), 0),
                           COALESCE(SUM(u.estimated_cost_micro_usd), 0)
                    FROM usage_records u
                    INNER JOIN tasks t ON t.id = u.task_id
                    WHERE t.workspace_id = ? AND u.created_at >= ?
                    "#,
                )
                .bind(scope_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            _ => (0, 0),
        };

        Ok((tokens, cost))
    }
}

pub(crate) fn compute_cost_micro_usd(
    input_tokens: u64,
    output_tokens: u64,
    in_rate_per_1k: i64,
    out_rate_per_1k: i64,
) -> i64 {
    let cost = ((input_tokens as i128 * in_rate_per_1k as i128)
        + (output_tokens as i128 * out_rate_per_1k as i128))
        / 1000;
    cost.max(0) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k5_cost_calculation_handles_cloud_and_zero_cost_local_models() {
        assert_eq!(compute_cost_micro_usd(1500, 500, 3000, 15_000), 12_000);
        // Local models (e.g. Ollama) with 0 pricing record tokens without cost error.
        assert_eq!(compute_cost_micro_usd(10_000, 4000, 0, 0), 0);
    }
}
