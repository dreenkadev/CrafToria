mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqliteConnection};
use tempfile::TempDir;

use craftoria::core::types::RiskTier;
use craftoria::security::{PermissionDecision, PermissionRules, is_profile_broader};
use craftoria::storage::Database;
use craftoria::tools::ToolDiscoveryFilter;
use craftoria::{AppState, CraftoriaPorts};

fn migrations_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../migrations")
}

fn copy_migrations_range(dest: &Path, prefixes: &[&str]) {
    std::fs::create_dir_all(dest).expect("create temp migrations dir");
    let src_root = migrations_root();
    for entry in std::fs::read_dir(&src_root).expect("read migrations dir") {
        let entry = entry.expect("dir entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if prefixes.iter().any(|prefix| name.starts_with(prefix)) {
            std::fs::copy(entry.path(), dest.join(&name))
                .unwrap_or_else(|e| panic!("copy {name}: {e}"));
        }
    }
}

async fn open_raw_write_pool(db_path: &Path, create_if_missing: bool) -> sqlx::SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(create_if_missing)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .expect("connect raw sqlite pool")
}

async fn assert_no_fk_or_integrity_violations(pool: &sqlx::SqlitePool) {
    let fk_rows = sqlx::query("PRAGMA foreign_key_check;")
        .fetch_all(pool)
        .await
        .expect("PRAGMA foreign_key_check");
    assert!(
        fk_rows.is_empty(),
        "expected zero PRAGMA foreign_key_check violations, found {} rows",
        fk_rows.len()
    );

    let integrity: (String,) = sqlx::query_as("PRAGMA integrity_check;")
        .fetch_one(pool)
        .await
        .expect("PRAGMA integrity_check");
    assert_eq!(integrity.0, "ok", "PRAGMA integrity_check failed");
}

async fn assert_exec_err_contains_all(
    conn: &mut SqliteConnection,
    sql: &str,
    expected_substrings: &[&str],
    context: &str,
) {
    let err = sqlx::query(sql).execute(conn).await.expect_err(context);
    let msg = err.to_string();
    for substr in expected_substrings {
        assert!(
            msg.contains(substr),
            "{context}: expected SQLite error containing '{substr}', got: {msg}"
        );
    }
}

struct SeedPaths {
    db_path: PathBuf,
    ws_root: PathBuf,
    skill_path: PathBuf,
}

/// Build an authentic 0001..=0005 SQLite WAL database and seed Category A–D sample data.
/// `mcp_enabled` controls whether `mcp_legacy` starts enabled (`true` for pure `Database::connect`
/// preservation tests, `false` for `AppState::initialize` tests to avoid spawning `echo` on boot).
async fn setup_v5_db_with_sample_data(
    temp_dir: &TempDir,
    db_name: &str,
    mcp_enabled: bool,
) -> SeedPaths {
    let db_path = temp_dir.path().join(db_name);
    let v5_dir = temp_dir.path().join("migrations_v5");
    copy_migrations_range(&v5_dir, &["0001_", "0002_", "0003_", "0004_", "0005_"]);

    let pool = open_raw_write_pool(&db_path, true).await;
    Migrator::new(v5_dir.as_path())
        .await
        .expect("load v5 migrator")
        .run(&pool)
        .await
        .expect("run 0001..=0005");

    let versions: Vec<(i64, bool)> =
        sqlx::query("SELECT version, success FROM _sqlx_migrations ORDER BY version ASC")
            .fetch_all(&pool)
            .await
            .expect("query v5 migrations")
            .into_iter()
            .map(|r| (r.get::<i64, _>("version"), r.get::<i64, _>("success") == 1))
            .collect();
    assert_eq!(
        versions,
        vec![(1, true), (2, true), (3, true), (4, true), (5, true)]
    );

    let ws_root = temp_dir.path().join("ws_legacy_root");
    std::fs::create_dir_all(&ws_root).expect("create legacy workspace root");
    let skill_dir = temp_dir
        .path()
        .join("skills")
        .join("legacy-migration-checker");
    std::fs::create_dir_all(&skill_dir).expect("create legacy skill dir");
    let skill_path = skill_dir.join("SKILL.md");
    std::fs::write(
        &skill_path,
        "---\nname: legacy-migration-checker\nversion: 1.0.0\ndescription: Validates schema integrity\n---\nCheck PRAGMA foreign_key_check.",
    )
    .expect("write legacy SKILL.md");

    let mut tx = pool.begin().await.expect("begin v5 seed tx");

    // Category A: Identity, security, provider, model, workspace, agent, session, messages, tasks, approvals, usage, budgets, audit
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, is_active) \
         VALUES ('usr_legacy', 'legacy_owner', '$argon2id$v=19$m=19456,t=2,p=1$fakehash', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed user");

    sqlx::query(
        "INSERT INTO devices (id, user_id, name, device_type, token_hash) \
         VALUES ('dev_legacy', 'usr_legacy', 'Legacy CLI', 'cli', 'sha256_dev_legacy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed device");

    sqlx::query(
        "INSERT INTO auth_sessions (id, user_id, device_id, token_hash, expires_at) \
         VALUES ('asess_legacy', 'usr_legacy', 'dev_legacy', 'sha256_asess_legacy', '2099-01-01T00:00:00Z')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed auth_session");

    sqlx::query(
        "INSERT INTO secret_references (id, name, backend_type, store_key, masked_preview) \
         VALUES ('sec_legacy', 'legacy_provider_key', 'env_ref', 'CRAFTORIA_LEGACY_KEY', 'sk-...9999')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed secret_reference");

    sqlx::query(
        "INSERT INTO app_settings (key, value_json) \
         VALUES ('legacy.mode', '{\"preserved\":true,\"version\":5}')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed app_settings");

    sqlx::query(
        "INSERT INTO permission_profiles (id, name, description, rules_json, default_risk_policy, is_builtin) \
         VALUES ('prof_custom_ad', 'Legacy Custom', 'User-defined A-D profile', \
         '{\"allow\":[\"read_file\",\"edit_file\"],\"deny\":[\"terminal\"]}', 'ask_medium', 0)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed custom profile");

    sqlx::query(
        "INSERT INTO providers (id, name, provider_type, base_url, secret_ref_id, config_json, enabled, health_status) \
         VALUES ('prov_legacy', 'Legacy OpenAI', 'openai_compatible', 'https://legacy.local/v1', 'sec_legacy', '{\"timeout\":30}', 1, 'healthy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed provider");

    sqlx::query(
        "INSERT INTO models (id, provider_id, model_name, display_name, context_window, supports_streaming, supports_tools) \
         VALUES ('mod_legacy', 'prov_legacy', 'legacy-gpt', 'Legacy GPT', 32000, 1, 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed model");

    sqlx::query(
        "INSERT INTO workspaces (id, name, root_path, description, default_profile_id) \
         VALUES ('ws_legacy', 'Legacy Workspace', ?, 'A-D workspace', 'prof_standard')",
    )
    .bind(ws_root.to_string_lossy().as_ref())
    .execute(&mut *tx)
    .await
    .expect("seed workspace");

    sqlx::query(
        "INSERT INTO agents (id, name, role_id, workspace_id, permission_profile_id, preferred_model_id, config_json, status, enabled) \
         VALUES ('ag_legacy', 'Legacy Coder', 'role_coder', 'ws_legacy', 'prof_standard', 'mod_legacy', '{\"legacy\":true}', 'idle', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed agent");

    sqlx::query(
        "INSERT INTO sessions (id, title, agent_id, workspace_id, compaction_summary, status) \
         VALUES ('sess_legacy', 'Legacy A-D Session', 'ag_legacy', 'ws_legacy', 'Compacted A-D summary', 'active')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed session");

    sqlx::query(
        "INSERT INTO goals (id, workspace_id, title, description, priority, status) \
         VALUES ('goal_legacy', 'ws_legacy', 'Ship A-D', 'Baseline goal', 10, 'active')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed goal");

    sqlx::query(
        "INSERT INTO batches (id, name, total_items, succeeded_items, failed_items, status) \
         VALUES ('batch_legacy', 'Legacy Batch', 1, 1, 0, 'completed')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed batch");

    sqlx::query(
        "INSERT INTO tasks (id, session_id, agent_id, workspace_id, goal_id, batch_id, correlation_id, prompt_redacted, status, iteration_count, result_summary, completed_at) \
         VALUES \
         ('tsk_legacy_done', 'sess_legacy', 'ag_legacy', 'ws_legacy', 'goal_legacy', 'batch_legacy', 'corr_legacy_done', 'Summarize A-D repo', 'COMPLETED', 2, 'Completed cleanly in v5', '2026-11-26T10:00:00Z'), \
         ('tsk_legacy_paused', 'sess_legacy', 'ag_legacy', 'ws_legacy', 'goal_legacy', NULL, 'corr_legacy_paused', 'Paused legacy task', 'PAUSED', 1, NULL, NULL)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed tasks");

    sqlx::query(
        "INSERT INTO messages (id, session_id, task_id, seq_no, role, content_redacted) \
         VALUES \
         ('msg_legacy_1', 'sess_legacy', 'tsk_legacy_done', 0, 'user', 'Summarize A-D repo'), \
         ('msg_legacy_2', 'sess_legacy', 'tsk_legacy_done', 1, 'assistant', 'Summary complete.')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed messages");

    sqlx::query(
        "INSERT INTO task_events (id, task_id, seq_no, event_type, from_status, to_status, payload_json, correlation_id) \
         VALUES ('te_legacy_1', 'tsk_legacy_done', 0, 'task.completed', 'RUNNING', 'COMPLETED', '{\"legacy\":true}', 'corr_legacy_done')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed task_event");

    sqlx::query(
        "INSERT INTO approvals (id, task_id, action_type, risk_tier, summary, payload_redacted_json, status, decided_at) \
         VALUES ('app_legacy', 'tsk_legacy_done', 'tool_call', 'medium', 'Approved legacy write', '{\"path\":\"README.md\"}', 'approved', '2026-11-26T09:59:00Z')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed approval");

    sqlx::query(
        "INSERT INTO usage_records (id, task_id, session_id, agent_id, provider_id, model_id, input_tokens, output_tokens, estimated_cost_micro_usd) \
         VALUES ('use_legacy', 'tsk_legacy_done', 'sess_legacy', 'ag_legacy', 'prov_legacy', 'mod_legacy', 120, 45, 210)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed usage_record");

    sqlx::query(
        "INSERT INTO compute_budgets (id, scope_type, scope_id, period, max_tokens, max_cost_micro_usd, action_on_exceed, enabled) \
         VALUES ('bud_legacy', 'workspace', 'ws_legacy', 'daily', 500000, 1000000, 'pause', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed compute_budget");

    sqlx::query(
        "INSERT INTO audit_logs (id, actor_type, actor_id, action, target_resource, outcome, metadata_redacted_json, correlation_id) \
         VALUES ('aud_legacy', 'user', 'usr_legacy', 'task.submit', 'tsk_legacy_done', 'allow', '{\"v\":5}', 'corr_legacy_done')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed audit_log");

    // Category B: user, project (with superseded_by chain), and session memories + memory_idempotency_records
    sqlx::query(
        "INSERT INTO memories (id, scope_type, scope_id, content_redacted, tags_json, source_session_id, content_hash, trust_level, created_by_agent_id) \
         VALUES \
         ('mem_user_legacy', 'user', 'default', 'Legacy user prefers deterministic sqlite migrations', '[\"sqlite\",\"migrations\"]', 'sess_legacy', 'hash_user_1', 'user_curated', 'ag_legacy'), \
         ('mem_proj_new', 'project', 'ws_legacy', 'Legacy workspace uses WAL journal mode', '[\"wal\"]', 'sess_legacy', 'hash_proj_new', 'agent_extracted', 'ag_legacy'), \
         ('mem_sess_legacy', 'session', 'sess_legacy', 'Transient session scratchpad note', '[\"scratch\"]', 'sess_legacy', 'hash_sess_1', 'agent_extracted', 'ag_legacy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed active memories");

    sqlx::query(
        "INSERT INTO memories (id, scope_type, scope_id, content_redacted, tags_json, source_session_id, content_hash, superseded_by, trust_level, created_by_agent_id) \
         VALUES ('mem_proj_old', 'project', 'ws_legacy', 'Legacy workspace used rollback journal', '[\"journal\"]', 'sess_legacy', 'hash_proj_old', 'mem_proj_new', 'agent_extracted', 'ag_legacy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed superseded memory");

    sqlx::query(
        "INSERT INTO memory_idempotency_records (idempotency_key, scope_type, scope_id, request_hash, memory_id) \
         VALUES ('idem_mem_key_1', 'project', 'ws_legacy', 'req_hash_mem_1', 'mem_proj_new')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed memory_idempotency_records");

    // Category C: Skills + skills_fts + skill_idempotency_records
    sqlx::query(
        "INSERT INTO skills (id, name, version, description, source_type, file_path, metadata_json, validation_status, approval_status, enabled) \
         VALUES ('sk_legacy', 'legacy-migration-checker', '1.0.0', 'Validates schema integrity across upgrades', 'custom', ?, '{\"category\":\"qa\",\"tags\":[\"sqlite\"]}', 'valid', 'approved', 1)",
    )
    .bind(skill_path.to_string_lossy().as_ref())
    .execute(&mut *tx)
    .await
    .expect("seed skill");

    sqlx::query(
        "INSERT INTO skill_idempotency_records (idempotency_key, request_hash, skill_id) \
         VALUES ('idem_skill_key_1', 'req_hash_skill_1', 'sk_legacy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed skill_idempotency_records");

    // Category D: MCP server, custom tool, tool_executions
    sqlx::query(
        "INSERT INTO mcp_servers (id, name, transport_type, endpoint_or_cmd, trust_approved, health_status, enabled) \
         VALUES ('mcp_legacy', 'legacy-mcp', 'stdio', 'echo legacy', 1, 'healthy', ?)",
    )
    .bind(if mcp_enabled { 1 } else { 0 })
    .execute(&mut *tx)
    .await
    .expect("seed mcp_server");

    sqlx::query(
        "INSERT INTO tools (id, name, source_type, description, schema_json, risk_tier, config_json, enabled) \
         VALUES ('tool_custom_legacy', 'legacy_ping', 'custom', 'Custom legacy ping tool', '{\"type\":\"object\",\"properties\":{}}', 'low', '{\"read_only\":true}', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed custom tool");

    sqlx::query(
        "INSERT INTO tool_executions (id, task_id, agent_id, tool_id, args_redacted_json, output_redacted, status, duration_ms, correlation_id) \
         VALUES ('tx_legacy', 'tsk_legacy_done', 'ag_legacy', 'tool_read_file', '{\"path\":\"README.md\"}', 'ok', 'succeeded', 12, 'corr_legacy_done')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed tool_execution");

    // Baseline 0001 automation tables
    sqlx::query(
        "INSERT INTO workflows (id, name, version, description, definition_json, enabled) \
         VALUES ('wf_legacy', 'Legacy Workflow', 1, 'Pre-v7 workflow', '{\"steps\":[]}', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed workflow");

    sqlx::query(
        "INSERT INTO workflow_runs (id, workflow_id, trigger_source, status, step_states_json, correlation_id) \
         VALUES ('wfr_legacy', 'wf_legacy', 'manual', 'completed', '{}', 'corr_wf_legacy')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed workflow_run");

    sqlx::query(
        "INSERT INTO scheduled_jobs (id, name, job_type, cron_expr, timezone, target_type, target_id, payload_json, status) \
         VALUES ('job_legacy', 'Legacy Daily Check', 'recurring', '0 0 * * *', 'UTC', 'agent_task', 'ag_legacy', '{\"prompt\":\"ping\"}', 'paused')",
    )
    .execute(&mut *tx)
    .await
    .expect("seed scheduled_job");

    sqlx::query(
        "INSERT INTO event_hooks (id, name, event_type, filter_json, action_type, target_id, max_depth, enabled) \
         VALUES ('hook_legacy', 'Legacy Hook', 'task.completed', '{}', 'notification', 'notif_target', 3, 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed event_hook");

    sqlx::query(
        "INSERT INTO webhooks (id, name, route_token, secret_ref_id, target_type, target_id, enabled) \
         VALUES ('wh_legacy', 'Legacy Webhook', 'tok_legacy_route', 'sec_legacy', 'agent_task', 'ag_legacy', 1)",
    )
    .execute(&mut *tx)
    .await
    .expect("seed webhook");

    tx.commit().await.expect("commit v5 seed tx");

    let mem_fts: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH 'deterministic'",
    )
    .fetch_one(&pool)
    .await
    .expect("v5 memories_fts check");
    assert_eq!(mem_fts.0, 1);

    let skill_fts: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM skills_fts WHERE skills_fts MATCH 'integrity'")
            .fetch_one(&pool)
            .await
            .expect("v5 skills_fts check");
    assert_eq!(skill_fts.0, 1);

    assert_no_fk_or_integrity_violations(&pool).await;
    pool.close().await;

    SeedPaths {
        db_path,
        ws_root,
        skill_path,
    }
}

async fn assert_a_to_d_payloads_preserved(
    pool: &sqlx::SqlitePool,
    paths: &SeedPaths,
    expected_mcp_enabled: i64,
) {
    let checks: &[(&str, &str)] = &[
        (
            "SELECT username || ':' || is_active FROM users WHERE id = 'usr_legacy'",
            "legacy_owner:1",
        ),
        (
            "SELECT device_type || ':' || token_hash FROM devices WHERE id = 'dev_legacy'",
            "cli:sha256_dev_legacy",
        ),
        (
            "SELECT user_id || ':' || device_id || ':' || token_hash FROM auth_sessions WHERE id = 'asess_legacy'",
            "usr_legacy:dev_legacy:sha256_asess_legacy",
        ),
        (
            "SELECT backend_type || ':' || store_key || ':' || masked_preview FROM secret_references WHERE id = 'sec_legacy'",
            "env_ref:CRAFTORIA_LEGACY_KEY:sk-...9999",
        ),
        (
            "SELECT value_json FROM app_settings WHERE key = 'legacy.mode'",
            "{\"preserved\":true,\"version\":5}",
        ),
        (
            "SELECT default_risk_policy || ':' || is_builtin || ':' || rules_json FROM permission_profiles WHERE id = 'prof_custom_ad'",
            "ask_medium:0:{\"allow\":[\"read_file\",\"edit_file\"],\"deny\":[\"terminal\"]}",
        ),
        (
            "SELECT provider_type || ':' || secret_ref_id || ':' || health_status FROM providers WHERE id = 'prov_legacy'",
            "openai_compatible:sec_legacy:healthy",
        ),
        (
            "SELECT provider_id || ':' || model_name || ':' || context_window FROM models WHERE id = 'mod_legacy'",
            "prov_legacy:legacy-gpt:32000",
        ),
        (
            "SELECT name || ':' || default_profile_id FROM workspaces WHERE id = 'ws_legacy'",
            "Legacy Workspace:prof_standard",
        ),
        (
            "SELECT name || ':' || role_id || ':' || permission_profile_id FROM agents WHERE id = 'ag_legacy'",
            "Legacy Coder:role_coder:prof_standard",
        ),
        (
            "SELECT compaction_summary || ':' || status FROM sessions WHERE id = 'sess_legacy'",
            "Compacted A-D summary:active",
        ),
        (
            "SELECT title || ':' || priority || ':' || status FROM goals WHERE id = 'goal_legacy'",
            "Ship A-D:10:active",
        ),
        (
            "SELECT name || ':' || total_items || ':' || succeeded_items || ':' || status FROM batches WHERE id = 'batch_legacy'",
            "Legacy Batch:1:1:completed",
        ),
        (
            "SELECT event_type || ':' || to_status || ':' || payload_json FROM task_events WHERE id = 'te_legacy_1'",
            "task.completed:COMPLETED:{\"legacy\":true}",
        ),
        (
            "SELECT action_type || ':' || risk_tier || ':' || status || ':' || payload_redacted_json FROM approvals WHERE id = 'app_legacy'",
            "tool_call:medium:approved:{\"path\":\"README.md\"}",
        ),
        (
            "SELECT input_tokens || ':' || output_tokens || ':' || estimated_cost_micro_usd FROM usage_records WHERE id = 'use_legacy'",
            "120:45:210",
        ),
        (
            "SELECT scope_type || ':' || scope_id || ':' || max_tokens || ':' || max_cost_micro_usd FROM compute_budgets WHERE id = 'bud_legacy'",
            "workspace:ws_legacy:500000:1000000",
        ),
        (
            "SELECT action || ':' || outcome || ':' || metadata_redacted_json FROM audit_logs WHERE id = 'aud_legacy'",
            "task.submit:allow:{\"v\":5}",
        ),
        (
            "SELECT scope_type || ':' || scope_id || ':' || content_redacted || ':' || tags_json || ':' || trust_level || ':' || created_by_agent_id FROM memories WHERE id = 'mem_user_legacy'",
            "user:default:Legacy user prefers deterministic sqlite migrations:[\"sqlite\",\"migrations\"]:user_curated:ag_legacy",
        ),
        (
            "SELECT seq_no || ':' || role || ':' || content_redacted || ':' || task_id FROM messages WHERE id = 'msg_legacy_1'",
            "0:user:Summarize A-D repo:tsk_legacy_done",
        ),
        (
            "SELECT seq_no || ':' || role || ':' || content_redacted || ':' || task_id FROM messages WHERE id = 'msg_legacy_2'",
            "1:assistant:Summary complete.:tsk_legacy_done",
        ),
        (
            "SELECT scope_type || ':' || scope_id || ':' || content_redacted FROM memories WHERE id = 'mem_proj_new'",
            "project:ws_legacy:Legacy workspace uses WAL journal mode",
        ),
        (
            "SELECT scope_type || ':' || scope_id || ':' || content_redacted FROM memories WHERE id = 'mem_sess_legacy'",
            "session:sess_legacy:Transient session scratchpad note",
        ),
        (
            "SELECT superseded_by || ':' || trust_level FROM memories WHERE id = 'mem_proj_old'",
            "mem_proj_new:agent_extracted",
        ),
        (
            "SELECT request_hash || ':' || memory_id FROM memory_idempotency_records WHERE idempotency_key = 'idem_mem_key_1'",
            "req_hash_mem_1:mem_proj_new",
        ),
        (
            "SELECT name || ':' || version || ':' || validation_status || ':' || approval_status || ':' || enabled FROM skills WHERE id = 'sk_legacy'",
            "legacy-migration-checker:1.0.0:valid:approved:1",
        ),
        (
            "SELECT request_hash || ':' || skill_id FROM skill_idempotency_records WHERE idempotency_key = 'idem_skill_key_1'",
            "req_hash_skill_1:sk_legacy",
        ),
        (
            "SELECT name || ':' || source_type || ':' || risk_tier || ':' || enabled FROM tools WHERE id = 'tool_custom_legacy'",
            "legacy_ping:custom:low:1",
        ),
        (
            "SELECT tool_id || ':' || status || ':' || output_redacted || ':' || duration_ms FROM tool_executions WHERE id = 'tx_legacy'",
            "tool_read_file:succeeded:ok:12",
        ),
        (
            "SELECT name || ':' || version || ':' || definition_json FROM workflows WHERE id = 'wf_legacy'",
            "Legacy Workflow:1:{\"steps\":[]}",
        ),
        (
            "SELECT workflow_id || ':' || status || ':' || correlation_id FROM workflow_runs WHERE id = 'wfr_legacy'",
            "wf_legacy:completed:corr_wf_legacy",
        ),
        (
            "SELECT name || ':' || cron_expr || ':' || status FROM scheduled_jobs WHERE id = 'job_legacy'",
            "Legacy Daily Check:0 0 * * *:paused",
        ),
        (
            "SELECT name || ':' || event_type || ':' || max_depth FROM event_hooks WHERE id = 'hook_legacy'",
            "Legacy Hook:task.completed:3",
        ),
        (
            "SELECT name || ':' || route_token || ':' || secret_ref_id FROM webhooks WHERE id = 'wh_legacy'",
            "Legacy Webhook:tok_legacy_route:sec_legacy",
        ),
    ];

    for (sql, expected) in checks {
        let actual: (String,) = sqlx::query_as(sql)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|e| panic!("failed payload query `{sql}`: {e}"));
        assert_eq!(actual.0, *expected, "mismatch for `{sql}`");
    }

    let ws_path: (String,) =
        sqlx::query_as("SELECT root_path FROM workspaces WHERE id = 'ws_legacy'")
            .fetch_one(pool)
            .await
            .expect("workspace root_path");
    assert_eq!(ws_path.0, paths.ws_root.to_string_lossy().as_ref());

    let sk_path: (String,) = sqlx::query_as("SELECT file_path FROM skills WHERE id = 'sk_legacy'")
        .fetch_one(pool)
        .await
        .expect("skill file_path");
    assert_eq!(sk_path.0, paths.skill_path.to_string_lossy().as_ref());

    let mcp_row: (String, String, i64, String, i64) = sqlx::query_as(
        "SELECT name, endpoint_or_cmd, trust_approved, health_status, enabled FROM mcp_servers WHERE id = 'mcp_legacy'",
    )
    .fetch_one(pool)
    .await
    .expect("mcp_legacy preserved");
    assert_eq!(
        mcp_row,
        (
            "legacy-mcp".to_string(),
            "echo legacy".to_string(),
            1,
            "healthy".to_string(),
            expected_mcp_enabled,
        )
    );

    let msg_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM messages WHERE session_id = 'sess_legacy'")
            .fetch_one(pool)
            .await
            .expect("legacy messages preserved");
    assert_eq!(msg_count.0, 2);

    let legacy_task = sqlx::query(
        "SELECT status, result_summary, checkpoint_json, causation_id, hook_depth FROM tasks WHERE id = 'tsk_legacy_done'",
    )
    .fetch_one(pool)
    .await
    .expect("legacy completed task preserved");
    assert_eq!(legacy_task.get::<String, _>("status"), "COMPLETED");
    assert_eq!(
        legacy_task
            .get::<Option<String>, _>("result_summary")
            .as_deref(),
        Some("Completed cleanly in v5")
    );
    assert_eq!(
        legacy_task.get::<Option<String>, _>("checkpoint_json"),
        None
    );
    assert_eq!(legacy_task.get::<Option<String>, _>("causation_id"), None);
    assert_eq!(legacy_task.get::<i64, _>("hook_depth"), 0);

    let paused_task = sqlx::query(
        "SELECT status, prompt_redacted, iteration_count, result_summary, checkpoint_json, causation_id, hook_depth FROM tasks WHERE id = 'tsk_legacy_paused'",
    )
    .fetch_one(pool)
    .await
    .expect("legacy paused task preserved");
    assert_eq!(paused_task.get::<String, _>("status"), "PAUSED");
    assert_eq!(
        paused_task.get::<String, _>("prompt_redacted"),
        "Paused legacy task"
    );
    assert_eq!(paused_task.get::<i64, _>("iteration_count"), 1);
    assert_eq!(paused_task.get::<Option<String>, _>("result_summary"), None);
    assert_eq!(
        paused_task.get::<Option<String>, _>("checkpoint_json"),
        None
    );
    assert_eq!(paused_task.get::<Option<String>, _>("causation_id"), None);
    assert_eq!(paused_task.get::<i64, _>("hook_depth"), 0);

    let mem_hit: (String,) = sqlx::query_as(
        "SELECT m.id FROM memories m JOIN memories_fts f ON m.rowid = f.rowid WHERE memories_fts MATCH 'deterministic'",
    )
    .fetch_one(pool)
    .await
    .expect("memories_fts preserved after upgrade");
    assert_eq!(mem_hit.0, "mem_user_legacy");

    let skill_hit: (String,) = sqlx::query_as(
        "SELECT s.id FROM skills s JOIN skills_fts f ON s.rowid = f.rowid WHERE skills_fts MATCH 'integrity'",
    )
    .fetch_one(pool)
    .await
    .expect("skills_fts preserved after upgrade");
    assert_eq!(skill_hit.0, "sk_legacy");
}

#[tokio::test]
async fn upgrade_v5_to_v7_preserves_a_to_d_data_and_passes_schema_and_fk_check() {
    let temp_dir = TempDir::new().expect("tempdir");
    // Use `mcp_enabled = false` for `AppState::initialize` so `McpManager::connect_enabled_servers`
    // does not spawn `echo legacy` or mutate `health_status` during startup.
    let paths = setup_v5_db_with_sample_data(&temp_dir, "upgrade_v5_to_v7.db", false).await;

    let state = AppState::initialize(
        common::test_config(paths.db_path.clone(), true),
        CraftoriaPorts::default(),
    )
    .await
    .expect("upgrade 0001..=0005 DB to 0007 via AppState::initialize");

    // 1. Verify _sqlx_migrations prefix 1..=7 all succeeded (forward-compatible with 0008+)
    let migs: Vec<(i64, String, bool)> = sqlx::query(
        "SELECT version, description, success FROM _sqlx_migrations ORDER BY version ASC",
    )
    .fetch_all(state.db.read_pool())
    .await
    .expect("query _sqlx_migrations")
    .into_iter()
    .map(|r| {
        (
            r.get::<i64, _>("version"),
            r.get::<String, _>("description"),
            r.get::<i64, _>("success") == 1,
        )
    })
    .collect();
    assert!(
        migs.len() >= 7,
        "expected at least 7 migrations, got {migs:?}"
    );
    assert_eq!(
        &migs[..7],
        &[
            (1, "initial schema".to_string(), true),
            (2, "seed builtins".to_string(), true),
            (3, "memories fts triggers and curation".to_string(), true),
            (4, "category d tools".to_string(), true),
            (5, "skills fts and indexes".to_string(), true),
            (6, "category e multi agent".to_string(), true),
            (7, "category f automation".to_string(), true),
        ]
    );
    assert!(migs.iter().all(|(_, _, ok)| *ok));

    // 2. Verify PRAGMA foreign_keys = ON on read_pool and write_pool
    let read_fk: (i64,) = sqlx::query_as("PRAGMA foreign_keys;")
        .fetch_one(state.db.read_pool())
        .await
        .expect("read_pool foreign_keys");
    assert_eq!(read_fk.0, 1);
    {
        let mut tx = state.db.begin_write().await.expect("begin write");
        let write_fk: (i64,) = sqlx::query_as("PRAGMA foreign_keys;")
            .fetch_one(&mut *tx)
            .await
            .expect("write_pool foreign_keys");
        assert_eq!(write_fk.0, 1);
        tx.rollback().await.expect("rollback probe");
    }

    // 3. Verify full A-D payload preservation
    assert_a_to_d_payloads_preserved(state.db.read_pool(), &paths, 0).await;

    // 4. Verify expected tables and explicit indexes from 0001..=0007
    let tables: BTreeSet<String> =
        sqlx::query_scalar::<_, String>("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(state.db.read_pool())
            .await
            .expect("list tables")
            .into_iter()
            .collect();
    let expected_tables = [
        "users",
        "devices",
        "auth_sessions",
        "secret_references",
        "app_settings",
        "permission_profiles",
        "providers",
        "models",
        "workspaces",
        "agent_roles",
        "agents",
        "skills",
        "mcp_servers",
        "plugins",
        "tools",
        "sessions",
        "goals",
        "workflows",
        "workflow_runs",
        "batches",
        "scheduled_jobs",
        "tasks",
        "messages",
        "task_events",
        "subagent_runs",
        "tool_executions",
        "approvals",
        "memories",
        "memories_fts",
        "event_hooks",
        "webhooks",
        "channel_connections",
        "artifacts",
        "checkpoints",
        "audit_logs",
        "usage_records",
        "compute_budgets",
        "notifications",
        "system_events",
        "backup_records",
        "world_state",
        "world_locations",
        "world_chunk_deltas",
        "world_entities",
        "player_state",
        "inventory_items",
        "custom_map_pins",
        "quests",
        "player_progression",
        "world_agent_bindings",
        "memory_idempotency_records",
        "skills_fts",
        "skill_idempotency_records",
        "agent_messages",
        "webhook_deliveries",
        "hook_executions",
        "automation_idempotency_records",
    ];
    for tbl in expected_tables {
        assert!(tables.contains(tbl), "missing expected table '{tbl}'");
    }

    let indexes: BTreeSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_%'",
    )
    .fetch_all(state.db.read_pool())
    .await
    .expect("list idx_* indexes")
    .into_iter()
    .collect();
    let expected_indexes = [
        "idx_devices_user",
        "idx_auth_sessions_token",
        "idx_models_provider",
        "idx_agents_role",
        "idx_sessions_agent",
        "idx_sessions_workspace",
        "idx_messages_session_seq",
        "idx_tasks_status_created",
        "idx_tasks_session",
        "idx_tasks_parent",
        "idx_tasks_correlation",
        "idx_task_events_task_seq",
        "idx_subagent_runs_parent",
        "idx_tool_executions_task",
        "idx_approvals_status",
        "idx_memories_scope",
        "idx_scheduled_jobs_due",
        "idx_artifacts_task",
        "idx_checkpoints_workspace",
        "idx_audit_logs_created",
        "idx_usage_records_task",
        "idx_usage_records_created",
        "idx_notifications_unread",
        "idx_system_events_status",
        "idx_world_locations_type_biome",
        "idx_world_chunk_deltas_lookup",
        "idx_world_entities_area",
        "idx_quests_status_type",
        "idx_world_agent_bindings_task",
        "idx_memories_scope_active",
        "idx_memories_dedup",
        "idx_memories_source_session",
        "idx_tool_executions_created_id",
        "idx_tools_source_enabled",
        "idx_skills_discovery",
        "idx_skills_source_type",
        "idx_subagent_runs_child",
        "idx_subagent_runs_corr",
        "idx_agent_messages_corr",
        "idx_agent_messages_run",
        "idx_agent_messages_parent_task",
        "idx_scheduled_jobs_status_type",
        "idx_tasks_scheduled_job",
        "idx_event_hooks_event_enabled",
        "idx_webhooks_route_token",
    ];
    for idx in expected_indexes {
        assert!(indexes.contains(idx), "missing expected index '{idx}'");
    }

    // 5. Verify columns added by 0006 and 0007
    let role_cols: BTreeSet<String> = sqlx::query("PRAGMA table_info(agent_roles);")
        .fetch_all(state.db.read_pool())
        .await
        .expect("agent_roles table_info")
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();
    assert!(role_cols.contains("allowed_tools_json"));

    let task_cols: BTreeSet<String> = sqlx::query("PRAGMA table_info(tasks);")
        .fetch_all(state.db.read_pool())
        .await
        .expect("tasks table_info")
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();
    for col in ["checkpoint_json", "causation_id", "hook_depth"] {
        assert!(task_cols.contains(col), "tasks missing column '{col}'");
    }

    // 6. Verify 0006 built-in roles, default Main Agent, and multi-agent tools + handlers
    let roles = state.agents.list_roles().await.expect("list roles");
    let tester = roles
        .iter()
        .find(|r| r.id == "role_tester")
        .expect("role_tester seeded");
    assert!(tester.is_builtin);
    assert_eq!(tester.default_profile_id.as_deref(), Some("prof_standard"));
    assert_eq!(tester.allowed_tools, None);

    let reviewer = roles
        .iter()
        .find(|r| r.id == "role_reviewer")
        .expect("role_reviewer seeded");
    assert!(reviewer.is_builtin);
    assert_eq!(
        reviewer.default_profile_id.as_deref(),
        Some("prof_restricted")
    );
    assert_eq!(
        reviewer.allowed_tools.as_deref(),
        Some(
            &[
                "read_file".to_string(),
                "list_dir".to_string(),
                "search_files".to_string(),
                "git_status".to_string(),
                "git_diff".to_string(),
                "ask_user".to_string(),
                "update_plan".to_string(),
            ][..]
        )
    );

    let main_ag = state
        .agents
        .get_agent("ag_main")
        .await
        .expect("get ag_main")
        .expect("ag_main seeded by 0006");
    assert_eq!(main_ag.name, "Main Agent");
    assert_eq!(main_ag.role_id, "role_main");
    assert_eq!(main_ag.permission_profile_id, "prof_standard");

    for tool_name in [
        "delegate_task",
        "delegate_parallel",
        "send_agent_message",
        "list_subagents",
    ] {
        let def = state
            .tools_registry
            .get_by_name(tool_name)
            .await
            .expect("query tool")
            .unwrap_or_else(|| panic!("missing 0006 tool '{tool_name}'"));
        assert_eq!(def.source_type, "builtin");
        assert!(def.enabled);
        assert!(
            state.tools_registry.get_handler(tool_name).is_some(),
            "missing runtime handler for '{tool_name}'"
        );
    }

    let raw_check_pool = open_raw_write_pool(&paths.db_path, false).await;
    assert_no_fk_or_integrity_violations(&raw_check_pool).await;
    raw_check_pool.close().await;

    state.automation.shutdown();
    state.db.shutdown().await;
}

#[tokio::test]
async fn database_connect_upgrade_preserves_enabled_mcp_and_running_task_without_startup_mutation()
{
    let temp_dir = TempDir::new().expect("tempdir");
    // Seed `mcp_legacy` with `enabled = 1, trust_approved = 1, health_status = 'healthy'`
    // plus a `RUNNING` task, then upgrade purely via `Database::connect` (no AppState startup).
    let paths = setup_v5_db_with_sample_data(&temp_dir, "upgrade_db_only.db", true).await;
    {
        let pool = open_raw_write_pool(&paths.db_path, false).await;
        sqlx::query(
            "INSERT INTO tasks (id, session_id, agent_id, workspace_id, correlation_id, prompt_redacted, status, iteration_count) \
             VALUES ('tsk_legacy_running', 'sess_legacy', 'ag_legacy', 'ws_legacy', 'corr_legacy_run', 'In-flight task', 'RUNNING', 3)",
        )
        .execute(&pool)
        .await
        .expect("seed RUNNING task");
        pool.close().await;
    }

    let db_cfg = common::test_config(paths.db_path.clone(), true).database;
    let db = Database::connect(&db_cfg)
        .await
        .expect("upgrade DB via Database::connect");

    assert_a_to_d_payloads_preserved(db.read_pool(), &paths, 1).await;

    let running_row = sqlx::query(
        "SELECT status, iteration_count, checkpoint_json, causation_id, hook_depth FROM tasks WHERE id = 'tsk_legacy_running'",
    )
    .fetch_one(db.read_pool())
    .await
    .expect("RUNNING task preserved");
    assert_eq!(running_row.get::<String, _>("status"), "RUNNING");
    assert_eq!(running_row.get::<i64, _>("iteration_count"), 3);
    assert_eq!(
        running_row.get::<Option<String>, _>("checkpoint_json"),
        None
    );
    assert_eq!(running_row.get::<Option<String>, _>("causation_id"), None);
    assert_eq!(running_row.get::<i64, _>("hook_depth"), 0);

    let raw_check_pool = open_raw_write_pool(&paths.db_path, false).await;
    assert_no_fk_or_integrity_violations(&raw_check_pool).await;
    raw_check_pool.close().await;
    db.shutdown().await;
}

#[tokio::test]
async fn upgraded_v7_db_enforces_ef_foreign_keys_check_constraints_and_cascades() {
    let temp_dir = TempDir::new().expect("tempdir");
    let paths = setup_v5_db_with_sample_data(&temp_dir, "ef_constraints.db", false).await;

    let state = AppState::initialize(
        common::test_config(paths.db_path.clone(), true),
        CraftoriaPorts::default(),
    )
    .await
    .expect("upgrade DB to v7");

    // 1. CHECK constraints on 0006/0007 altered columns.
    // SQLite includes the exact CHECK expression in `CHECK constraint failed: <expr>`,
    // whereas `FOREIGN KEY constraint failed` omits the column name (isolated per test query).
    {
        let mut tx = state.db.begin_write().await.expect("begin write");
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO agent_roles (id, name, system_prompt, allowed_tools_json) \
             VALUES ('role_bad', 'BadRole', 'sys', '{not-json')",
            &["CHECK constraint failed", "allowed_tools_json"],
            "agent_roles.allowed_tools_json must reject invalid JSON",
        )
        .await;
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, checkpoint_json) \
             VALUES ('tsk_bad_cp', 'ag_legacy', 'c_bad', 'p', '{bad')",
            &["CHECK constraint failed", "checkpoint_json"],
            "tasks.checkpoint_json must reject invalid JSON",
        )
        .await;
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, hook_depth) \
             VALUES ('tsk_bad_depth', 'ag_legacy', 'c_bad2', 'p', -1)",
            &["CHECK constraint failed", "hook_depth >= 0"],
            "tasks.hook_depth must reject negative values",
        )
        .await;
        tx.rollback().await.expect("rollback");
    }

    // 2. E relations (`subagent_runs` + `agent_messages`) with strictly isolated ON DELETE RESTRICT probes
    {
        let mut tx = state.db.begin_write().await.expect("begin write");
        // Create two dedicated agents not referenced by `tasks`, `sessions`, or `tools` so
        // `ON DELETE RESTRICT` on `subagent_runs` and `agent_messages` is isolated from `tasks.agent_id`.
        sqlx::query(
            "INSERT INTO agents (id, name, role_id, workspace_id, permission_profile_id) VALUES \
             ('ag_sub_restrict', 'Subagent Restrict Probe', 'role_reviewer', 'ws_legacy', 'prof_restricted'), \
             ('ag_msg_restrict', 'Message Restrict Probe', 'role_reviewer', 'ws_legacy', 'prof_restricted')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert isolated probe agents");

        sqlx::query(
            "INSERT INTO tasks (id, session_id, agent_id, workspace_id, parent_task_id, correlation_id, prompt_redacted, status, causation_id, hook_depth) VALUES \
             ('tsk_e_parent', 'sess_legacy', 'ag_legacy', 'ws_legacy', NULL, 'corr_e_root', 'Parent task', 'RUNNING', NULL, 0), \
             ('tsk_e_child', NULL, 'ag_legacy', 'ws_legacy', 'tsk_e_parent', 'corr_e_root', 'Child task', 'RUNNING', 'evt_parent_1', 1)",
        )
        .execute(&mut *tx)
        .await
        .expect("insert parent and child tasks");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO subagent_runs (id, parent_task_id, child_task_id, parent_agent_id, child_agent_id, role_id, permission_profile_id, root_correlation_id, depth, brief) \
             VALUES ('sr_bad', 'tsk_e_parent', 'tsk_e_child', 'ag_legacy', 'ag_sub_restrict', 'role_missing', 'prof_restricted', 'corr_e_root', 1, 'bad')",
            &["FOREIGN KEY constraint failed"],
            "subagent_runs.role_id FK must reject missing role",
        )
        .await;

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO subagent_runs (id, parent_task_id, child_task_id, parent_agent_id, child_agent_id, role_id, permission_profile_id, root_correlation_id, depth, brief) \
             VALUES ('sr_bad_d', 'tsk_e_parent', 'tsk_e_child', 'ag_legacy', 'ag_sub_restrict', 'role_reviewer', 'prof_restricted', 'corr_e_root', 0, 'bad')",
            &["CHECK constraint failed", "depth >= 1"],
            "subagent_runs.depth CHECK must reject depth < 1",
        )
        .await;

        sqlx::query(
            "INSERT INTO subagent_runs (id, parent_task_id, child_task_id, parent_agent_id, child_agent_id, role_id, permission_profile_id, root_correlation_id, depth, brief) \
             VALUES ('sr_1', 'tsk_e_parent', 'tsk_e_child', 'ag_legacy', 'ag_sub_restrict', 'role_reviewer', 'prof_restricted', 'corr_e_root', 1, 'Review legacy code')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert valid subagent_run");

        // Isolated ON DELETE RESTRICT for `subagent_runs.child_agent_id` BEFORE any `agent_messages`
        // row exists: ONLY `sr_1` references `ag_sub_restrict`.
        assert_exec_err_contains_all(
            &mut tx,
            "DELETE FROM agents WHERE id = 'ag_sub_restrict'",
            &["FOREIGN KEY constraint failed"],
            "subagent_runs.child_agent_id ON DELETE RESTRICT must block agent deletion",
        )
        .await;
        sqlx::query("DELETE FROM subagent_runs WHERE id = 'sr_1'")
            .execute(&mut *tx)
            .await
            .expect("delete sr_1");
        sqlx::query("DELETE FROM agents WHERE id = 'ag_sub_restrict'")
            .execute(&mut *tx)
            .await
            .expect("ag_sub_restrict must delete cleanly once sr_1 is removed");

        // Re-create `ag_sub_restrict` and `sr_1` for `agent_messages` + parent-task cascade checks.
        sqlx::query(
            "INSERT INTO agents (id, name, role_id, workspace_id, permission_profile_id) \
             VALUES ('ag_sub_restrict', 'Subagent Restrict Probe', 'role_reviewer', 'ws_legacy', 'prof_restricted')",
        )
        .execute(&mut *tx)
        .await
        .expect("re-insert ag_sub_restrict");
        sqlx::query(
            "INSERT INTO subagent_runs (id, parent_task_id, child_task_id, parent_agent_id, child_agent_id, role_id, permission_profile_id, root_correlation_id, depth, brief) \
             VALUES ('sr_1', 'tsk_e_parent', 'tsk_e_child', 'ag_legacy', 'ag_sub_restrict', 'role_reviewer', 'prof_restricted', 'corr_e_root', 1, 'Review legacy code')",
        )
        .execute(&mut *tx)
        .await
        .expect("re-insert sr_1");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO subagent_runs (id, parent_task_id, child_task_id, parent_agent_id, child_agent_id, role_id, permission_profile_id, root_correlation_id, depth, brief) \
             VALUES ('sr_dup', 'tsk_e_parent', 'tsk_e_child', 'ag_legacy', 'ag_sub_restrict', 'role_reviewer', 'prof_restricted', 'corr_e_root', 1, 'Dup')",
            &["UNIQUE constraint failed", "subagent_runs.child_task_id"],
            "subagent_runs.child_task_id must enforce UNIQUE",
        )
        .await;

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO agent_messages (id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id, direction, message_type, content_redacted, correlation_id) \
             VALUES ('am_bad_dir', 'tsk_e_parent', 'sr_1', 'ag_legacy', 'ag_sub_restrict', 'sideways', 'brief', 'hi', 'corr_e_root')",
            &["CHECK constraint failed", "direction IN"],
            "agent_messages.direction CHECK must reject invalid value",
        )
        .await;

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO agent_messages (id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id, direction, message_type, content_redacted, correlation_id) \
             VALUES ('am_bad_type', 'tsk_e_parent', 'sr_1', 'ag_legacy', 'ag_sub_restrict', 'parent_to_child', 'invalid_type', 'hi', 'corr_e_root')",
            &["CHECK constraint failed", "message_type IN"],
            "agent_messages.message_type CHECK must reject invalid value",
        )
        .await;

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO agent_messages (id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id, direction, message_type, content_redacted, correlation_id) \
             VALUES ('am_bad_fk', 'tsk_e_parent', 'sr_1', 'ag_nonexistent', 'ag_sub_restrict', 'parent_to_child', 'brief', 'hi', 'corr_e_root')",
            &["FOREIGN KEY constraint failed"],
            "agent_messages.from_agent_id FK must reject missing agent",
        )
        .await;

        // `am_1` ties to `sr_1`, while `am_msg_only` ties ONLY to `ag_msg_restrict` (`subagent_run_id = NULL`)
        sqlx::query(
            "INSERT INTO agent_messages (id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id, direction, message_type, content_redacted, correlation_id, causation_id) VALUES \
             ('am_1', 'tsk_e_parent', 'sr_1', 'ag_legacy', 'ag_sub_restrict', 'parent_to_child', 'brief', 'Inspect schema', 'corr_e_root', NULL), \
             ('am_msg_only', 'tsk_e_parent', NULL, 'ag_legacy', 'ag_msg_restrict', 'parent_to_child', 'brief', 'Message-only probe', 'corr_e_root', NULL)",
        )
        .execute(&mut *tx)
        .await
        .expect("insert agent_messages");

        // Isolated ON DELETE RESTRICT for `agent_messages.to_agent_id`: ONLY `am_msg_only` references `ag_msg_restrict`.
        assert_exec_err_contains_all(
            &mut tx,
            "DELETE FROM agents WHERE id = 'ag_msg_restrict'",
            &["FOREIGN KEY constraint failed"],
            "agent_messages.to_agent_id ON DELETE RESTRICT must block agent deletion",
        )
        .await;

        // Deleting `am_msg_only` unblocks deletion of `ag_msg_restrict` (proving nothing else held it).
        sqlx::query("DELETE FROM agent_messages WHERE id = 'am_msg_only'")
            .execute(&mut *tx)
            .await
            .expect("delete am_msg_only");
        sqlx::query("DELETE FROM agents WHERE id = 'ag_msg_restrict'")
            .execute(&mut *tx)
            .await
            .expect("ag_msg_restrict must delete cleanly once agent_messages row is removed");

        tx.commit().await.expect("commit E rows");
    }

    // 3. Test runtime TaskRepository checkpoint persistence on upgraded v7 DB
    state
        .runtime
        .tasks()
        .save_checkpoint(
            "tsk_e_parent",
            &craftoria::agent::runtime::task_repo::TaskCheckpoint {
                in_loop_messages: vec![],
                explicit_model_id: Some("mod_legacy".into()),
                file_refs: vec!["README.md".into()],
                attachments: vec![],
                max_iterations: Some(8),
                is_subagent: false,
            },
        )
        .await
        .expect("save task checkpoint");
    let loaded_cp = state
        .runtime
        .tasks()
        .load_checkpoint("tsk_e_parent")
        .await
        .expect("load task checkpoint")
        .expect("checkpoint exists");
    assert_eq!(loaded_cp.explicit_model_id.as_deref(), Some("mod_legacy"));
    assert_eq!(loaded_cp.file_refs, vec!["README.md"]);
    assert_eq!(loaded_cp.max_iterations, Some(8));
    assert!(!loaded_cp.is_subagent);

    // 4. Test F relations (`webhook_deliveries`, `hook_executions`, `automation_idempotency_records`)
    {
        let mut tx = state.db.begin_write().await.expect("begin F write");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO webhook_deliveries (delivery_key, webhook_id, delivery_id, response_json) \
             VALUES ('dk_bad', 'wh_missing', 'del_1', '{}')",
            &["FOREIGN KEY constraint failed"],
            "webhook_deliveries.webhook_id FK must enforce parent",
        )
        .await;
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO webhook_deliveries (delivery_key, webhook_id, delivery_id, response_json) \
             VALUES ('dk_bad_json', 'wh_legacy', 'del_1', '{bad')",
            &["CHECK constraint failed", "json_valid(response_json)"],
            "webhook_deliveries.response_json must enforce json_valid",
        )
        .await;

        sqlx::query(
            "INSERT INTO webhook_deliveries (delivery_key, webhook_id, delivery_id, task_id, workflow_run_id, response_json) \
             VALUES ('dk_1', 'wh_legacy', 'del_1', 'tsk_e_parent', 'wfr_legacy', '{\"accepted\":true}')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert webhook_delivery");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO hook_executions (id, hook_id, trigger_event_id, depth, status) \
             VALUES ('he_bad_d', 'hook_legacy', 'evt_1', 0, 'triggered')",
            &["CHECK constraint failed", "depth >= 1"],
            "hook_executions.depth must be >= 1",
        )
        .await;
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO hook_executions (id, hook_id, trigger_event_id, depth, status) \
             VALUES ('he_bad_s', 'hook_legacy', 'evt_1', 1, 'unknown_status')",
            &["CHECK constraint failed", "status IN"],
            "hook_executions.status CHECK must reject invalid enum",
        )
        .await;

        sqlx::query(
            "INSERT INTO hook_executions (id, hook_id, trigger_event_id, causation_id, depth, status, target_task_id, target_workflow_run_id) \
             VALUES ('he_1', 'hook_legacy', 'evt_1', 'evt_0', 1, 'triggered', 'tsk_e_parent', 'wfr_legacy')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert hook_execution");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO hook_executions (id, hook_id, trigger_event_id, depth, status) \
             VALUES ('he_dup', 'hook_legacy', 'evt_1', 1, 'triggered')",
            &[
                "UNIQUE constraint failed",
                "hook_executions.hook_id, hook_executions.trigger_event_id",
            ],
            "hook_executions UNIQUE(hook_id, trigger_event_id)",
        )
        .await;

        sqlx::query(
            "INSERT INTO automation_idempotency_records (scope, idempotency_key, request_hash, status_code, response_json) \
             VALUES ('jobs:create', 'key_1', 'hash_1', 201, '{\"id\":\"job_1\"}')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert automation_idempotency_record");

        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO automation_idempotency_records (scope, idempotency_key, request_hash, status_code, response_json) \
             VALUES ('jobs:create', 'key_1', 'hash_1', 201, '{}')",
            &[
                "UNIQUE constraint failed",
                "automation_idempotency_records.scope, automation_idempotency_records.idempotency_key",
            ],
            "automation_idempotency_records PK must reject duplicate",
        )
        .await;
        assert_exec_err_contains_all(
            &mut tx,
            "INSERT INTO automation_idempotency_records (scope, idempotency_key, request_hash, status_code, response_json) \
             VALUES ('jobs:create', 'key_2', 'hash_2', 201, 'not-json')",
            &["CHECK constraint failed", "json_valid(response_json)"],
            "automation_idempotency_records.response_json must enforce json_valid",
        )
        .await;

        // Deleting parent task cascades E (`subagent_runs`, `agent_messages`) AND sets NULL on F (`webhook_deliveries`, `hook_executions`)
        sqlx::query("DELETE FROM tasks WHERE id = 'tsk_e_parent'")
            .execute(&mut *tx)
            .await
            .expect("delete parent task");

        // Now `ag_sub_restrict` is also completely unreferenced and must delete cleanly!
        sqlx::query("DELETE FROM agents WHERE id = 'ag_sub_restrict'")
            .execute(&mut *tx)
            .await
            .expect("ag_sub_restrict must delete cleanly after subagent_run cascade");

        let sr_left: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM subagent_runs WHERE id = 'sr_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("count subagent_runs");
        assert_eq!(sr_left.0, 0);

        let am_left: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM agent_messages WHERE id = 'am_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("count agent_messages");
        assert_eq!(am_left.0, 0);

        let wh_task_id: (Option<String>,) =
            sqlx::query_as("SELECT task_id FROM webhook_deliveries WHERE delivery_key = 'dk_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("fetch webhook_delivery after task delete");
        assert_eq!(wh_task_id.0, None);

        let he_task_id: (Option<String>,) =
            sqlx::query_as("SELECT target_task_id FROM hook_executions WHERE id = 'he_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("fetch hook_execution after task delete");
        assert_eq!(he_task_id.0, None);

        sqlx::query("DELETE FROM webhooks WHERE id = 'wh_legacy'")
            .execute(&mut *tx)
            .await
            .expect("delete webhook");
        let dk_left: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM webhook_deliveries WHERE delivery_key = 'dk_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("count webhook_deliveries");
        assert_eq!(dk_left.0, 0);

        sqlx::query("DELETE FROM event_hooks WHERE id = 'hook_legacy'")
            .execute(&mut *tx)
            .await
            .expect("delete event_hook");
        let he_left: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM hook_executions WHERE id = 'he_1'")
                .fetch_one(&mut *tx)
                .await
                .expect("count hook_executions");
        assert_eq!(he_left.0, 0);

        tx.commit().await.expect("commit cascade checks");
    }

    let raw_check_pool = open_raw_write_pool(&paths.db_path, false).await;
    assert_no_fk_or_integrity_violations(&raw_check_pool).await;
    raw_check_pool.close().await;

    state.automation.shutdown();
    state.db.shutdown().await;
}

#[tokio::test]
async fn failed_migration_rolls_back_ddl_and_dml_atomically_across_database_connect_and_migrator() {
    // Part A: Production `Database::connect` failing mid-way inside `0006_category_e_multi_agent.sql`
    // (`0006` executes DDL `ALTER TABLE agent_roles`, DML `INSERT`s, DML `UPDATE prof_restricted`,
    // and then `UPDATE prof_standard`). Injecting a test trigger that aborts on `prof_standard`
    // verifies that `Database::connect` rolls back BOTH `0006` DDL and `0006` DML atomically.
    let temp_a = TempDir::new().expect("tempdir A");
    let paths_a = setup_v5_db_with_sample_data(&temp_a, "rollback_0006.db", false).await;
    {
        let pool = open_raw_write_pool(&paths_a.db_path, false).await;
        sqlx::query(
            "CREATE TRIGGER trg_test_abort_0006 \
             BEFORE UPDATE ON permission_profiles \
             WHEN NEW.id = 'prof_standard' \
             BEGIN \
                 SELECT RAISE(ABORT, 'simulated 0006 profile update failure'); \
             END;",
        )
        .execute(&pool)
        .await
        .expect("create abort trigger for 0006");
        pool.close().await;
    }

    let db_cfg_a = common::test_config(paths_a.db_path.clone(), true).database;
    let err_0006 = match Database::connect(&db_cfg_a).await {
        Ok(_) => panic!("Database::connect must fail when 0006 hits trigger abort"),
        Err(e) => e,
    };
    assert!(
        err_0006.to_string().contains("migration failed")
            && err_0006
                .to_string()
                .contains("simulated 0006 profile update failure"),
        "unexpected 0006 error: {err_0006}"
    );

    let check_a = open_raw_write_pool(&paths_a.db_path, false).await;
    let role_cols_a: BTreeSet<String> = sqlx::query("PRAGMA table_info(agent_roles);")
        .fetch_all(&check_a)
        .await
        .expect("agent_roles table_info")
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();
    assert!(
        !role_cols_a.contains("allowed_tools_json"),
        "0006 DDL ALTER TABLE agent_roles must have rolled back"
    );

    let seeded_e_count: (i64,) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM agent_roles WHERE id IN ('role_tester', 'role_reviewer')) \
              + (SELECT COUNT(*) FROM agents WHERE id = 'ag_main') \
              + (SELECT COUNT(*) FROM tools WHERE id IN ('tool_delegate_task', 'tool_delegate_parallel', 'tool_send_agent_message', 'tool_list_subagents'))",
    )
    .fetch_one(&check_a)
    .await
    .expect("check 0006 DML rolled back");
    assert_eq!(
        seeded_e_count.0, 0,
        "0006 DML inserts must have rolled back"
    );

    let rst_rules_a: (String,) =
        sqlx::query_as("SELECT rules_json FROM permission_profiles WHERE id = 'prof_restricted'")
            .fetch_one(&check_a)
            .await
            .expect("prof_restricted rules_json");
    let parsed_rst_a: PermissionRules =
        serde_json::from_str(&rst_rules_a.0).expect("parse prof_restricted");
    assert!(
        !parsed_rst_a.deny.iter().any(|t| t == "delegate_task"),
        "0006 DML UPDATE on prof_restricted must have rolled back"
    );

    let agent_messages_tbl: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_messages'",
    )
    .fetch_one(&check_a)
    .await
    .expect("check agent_messages not created");
    assert_eq!(
        agent_messages_tbl.0, 0,
        "0006 DDL CREATE TABLE agent_messages must not exist before recovery"
    );

    let v6_plus_records: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations WHERE version >= 6")
            .fetch_one(&check_a)
            .await
            .expect("check no version >= 6 recorded (neither success nor failed)");
    assert_eq!(v6_plus_records.0, 0);

    // Removing the trigger allows production Database::connect to recover cleanly to v7
    sqlx::query("DROP TRIGGER trg_test_abort_0006;")
        .execute(&check_a)
        .await
        .expect("drop abort trigger");
    assert_no_fk_or_integrity_violations(&check_a).await;
    check_a.close().await;

    let recovered_db = Database::connect(&db_cfg_a)
        .await
        .expect("upgrade succeeds cleanly once blocker removed");
    let recovered_6_7: Vec<(i64, bool)> = sqlx::query(
        "SELECT version, success FROM _sqlx_migrations WHERE version IN (6, 7) ORDER BY version ASC",
    )
    .fetch_all(recovered_db.read_pool())
    .await
    .expect("query versions 6 and 7 after recovery")
    .into_iter()
    .map(|r| (r.get::<i64, _>("version"), r.get::<i64, _>("success") == 1))
    .collect();
    assert_eq!(recovered_6_7, vec![(6, true), (7, true)]);

    let recovered_check_pool = open_raw_write_pool(&paths_a.db_path, false).await;
    assert_no_fk_or_integrity_violations(&recovered_check_pool).await;
    recovered_check_pool.close().await;
    recovered_db.shutdown().await;

    // Part B: Production `Database::connect` failing mid-way inside `0007_category_f_automation.sql`
    let temp_b = TempDir::new().expect("tempdir B");
    let paths_b = setup_v5_db_with_sample_data(&temp_b, "rollback_0007.db", false).await;
    {
        let pool = open_raw_write_pool(&paths_b.db_path, false).await;
        sqlx::query("ALTER TABLE tasks ADD COLUMN hook_depth INTEGER NOT NULL DEFAULT 0;")
            .execute(&pool)
            .await
            .expect("inject conflicting hook_depth column");
        pool.close().await;
    }

    let db_cfg_b = common::test_config(paths_b.db_path.clone(), true).database;
    let err_0007 = match Database::connect(&db_cfg_b).await {
        Ok(_) => panic!("Database::connect must fail when 0007 hits conflicting column"),
        Err(e) => e,
    };
    let err_0007_msg = err_0007.to_string();
    assert!(
        err_0007_msg.contains("migration failed")
            && err_0007_msg.contains("duplicate column name: hook_depth"),
        "unexpected 0007 error message (expected hook_depth conflict): {err_0007_msg}"
    );

    let check_b = open_raw_write_pool(&paths_b.db_path, false).await;
    let v6_committed: Option<(i64,)> =
        sqlx::query_as("SELECT success FROM _sqlx_migrations WHERE version = 6")
            .fetch_optional(&check_b)
            .await
            .expect("query version 6 migration row");
    assert_eq!(
        v6_committed,
        Some((1,)),
        "0006 must have committed with success = 1 before 0007 failed"
    );

    let task_cols_b: BTreeSet<String> = sqlx::query("PRAGMA table_info(tasks);")
        .fetch_all(&check_b)
        .await
        .expect("tasks table_info")
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();
    assert!(!task_cols_b.contains("checkpoint_json"));
    assert!(!task_cols_b.contains("causation_id"));

    let tbl_count_0007: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
         AND name IN ('webhook_deliveries', 'hook_executions', 'automation_idempotency_records')",
    )
    .fetch_one(&check_b)
    .await
    .expect("check 0007 tables absent");
    assert_eq!(tbl_count_0007.0, 0);

    let idx_count_0007: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
         AND name IN ('idx_scheduled_jobs_status_type', 'idx_tasks_scheduled_job', 'idx_event_hooks_event_enabled', 'idx_webhooks_route_token')",
    )
    .fetch_one(&check_b)
    .await
    .expect("check 0007 indexes absent");
    assert_eq!(idx_count_0007.0, 0);

    let v7_any_records: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations WHERE version >= 7")
            .fetch_one(&check_b)
            .await
            .expect("check zero version >= 7 rows in _sqlx_migrations");
    assert_eq!(v7_any_records.0, 0);
    assert_no_fk_or_integrity_violations(&check_b).await;
    check_b.close().await;

    // Part C: Custom `Migrator::new` with synthetic failing migration containing DDL + DML + FK failure
    let temp_c = TempDir::new().expect("tempdir C");
    let paths_c = setup_v5_db_with_sample_data(&temp_c, "rollback_synth.db", false).await;
    let mig_dir_c = temp_c.path().join("migrations_v7_fail");
    copy_migrations_range(
        &mig_dir_c,
        &["0001_", "0002_", "0003_", "0004_", "0005_", "0006_"],
    );
    std::fs::write(
        mig_dir_c.join("0007_synthetic_failure.sql"),
        r#"
        CREATE TABLE temp_should_rollback (id TEXT PRIMARY KEY);
        INSERT INTO temp_should_rollback (id) VALUES ('ephemeral');
        UPDATE app_settings SET value_json = '{"mutated":true}' WHERE key = 'legacy.mode';
        INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted)
            VALUES ('tsk_bad_fk', 'nonexistent_agent', 'corr_fail', 'should fail FK');
        "#,
    )
    .expect("write failing synthetic migration");

    let pool_c = open_raw_write_pool(&paths_c.db_path, false).await;
    let run_err = Migrator::new(mig_dir_c.as_path())
        .await
        .expect("load synthetic migrator")
        .run(&pool_c)
        .await
        .expect_err("synthetic 0007 must fail on FK violation");
    assert!(
        run_err
            .to_string()
            .contains("FOREIGN KEY constraint failed"),
        "unexpected synthetic migration error: {run_err}"
    );

    let temp_tbl: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'temp_should_rollback'",
    )
    .fetch_one(&pool_c)
    .await
    .expect("check temp table rolled back");
    assert_eq!(temp_tbl.0, 0);

    let setting_val: (String,) =
        sqlx::query_as("SELECT value_json FROM app_settings WHERE key = 'legacy.mode'")
            .fetch_one(&pool_c)
            .await
            .expect("query app_settings after rollback");
    assert_eq!(setting_val.0, "{\"preserved\":true,\"version\":5}");

    let v7_synth_rows: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations WHERE version >= 7")
            .fetch_one(&pool_c)
            .await
            .expect("check zero version >= 7 rows after synthetic rollback");
    assert_eq!(v7_synth_rows.0, 0);

    assert_no_fk_or_integrity_violations(&pool_c).await;
    pool_c.close().await;
}

#[tokio::test]
async fn migration_0006_updates_builtin_profiles_rules_json_and_preserves_custom_profiles() {
    let temp_dir = TempDir::new().expect("tempdir");
    let paths = setup_v5_db_with_sample_data(&temp_dir, "prof_0006_behavior.db", false).await;

    // 1. Verify pre-0006 (post-0004) built-in rules_json state and inject customizations
    {
        let pool = open_raw_write_pool(&paths.db_path, false).await;

        let (rst_rules_str, rst_policy): (String, String) = sqlx::query_as(
            "SELECT rules_json, default_risk_policy FROM permission_profiles WHERE id = 'prof_restricted'",
        )
        .fetch_one(&pool)
        .await
        .expect("pre-0006 prof_restricted");
        let rst_rules: PermissionRules =
            serde_json::from_str(&rst_rules_str).expect("parse pre-0006 prof_restricted");
        assert_eq!(rst_policy, "ask_all");
        assert!(rst_rules.allow.iter().any(|t| t == "read_file"));
        assert!(rst_rules.deny.iter().any(|t| t == "terminal"));
        assert!(!rst_rules.deny.iter().any(|t| t == "delegate_task"));

        let (std_rules_str, std_policy): (String, String) = sqlx::query_as(
            "SELECT rules_json, default_risk_policy FROM permission_profiles WHERE id = 'prof_standard'",
        )
        .fetch_one(&pool)
        .await
        .expect("pre-0006 prof_standard");
        let std_rules: PermissionRules =
            serde_json::from_str(&std_rules_str).expect("parse pre-0006 prof_standard");
        assert_eq!(std_policy, "ask_medium");
        assert!(std_rules.allow.iter().any(|t| t == "skill_discover"));
        assert!(std_rules.allow.iter().any(|t| t == "discover_tools"));
        assert!(!std_rules.allow.iter().any(|t| t == "delegate_task"));
        assert!(std_rules.deny.is_empty());

        // Inject a temporary marker on built-in `prof_restricted` (`is_builtin = 1`) and backdate `updated_at`
        // to prove 0006 runs a full-replacement UPDATE (not JSON merge) on `is_builtin = 1` rows.
        sqlx::query(
            "UPDATE permission_profiles \
             SET rules_json = '{\"allow\":[\"read_file\",\"custom_marker_tool\"],\"deny\":[]}', \
                 updated_at = '2026-01-01T00:00:00.000Z' \
             WHERE id = 'prof_restricted' AND is_builtin = 1",
        )
        .execute(&pool)
        .await
        .expect("customize prof_restricted before 0006");

        // Pre-seed `ag_main` to verify `INSERT OR IGNORE` in 0006 preserves an existing default agent.
        sqlx::query(
            "INSERT INTO agents (id, name, role_id, permission_profile_id, config_json) \
             VALUES ('ag_main', 'Preexisting Main', 'role_main', 'prof_standard', '{\"custom_pre_v6\":true}')",
        )
        .execute(&pool)
        .await
        .expect("pre-seed ag_main");

        // Run strictly 0001..=0006 via isolated Migrator::new so assertions test 0006 directly
        // without breaking if 0008+ later modifies built-in profiles.
        let v6_dir = temp_dir.path().join("migrations_v6");
        copy_migrations_range(
            &v6_dir,
            &["0001_", "0002_", "0003_", "0004_", "0005_", "0006_"],
        );
        Migrator::new(v6_dir.as_path())
            .await
            .expect("load v6 migrator")
            .run(&pool)
            .await
            .expect("apply 0006");

        let (rst_v6_str, rst_v6_updated): (String, String) = sqlx::query_as(
            "SELECT rules_json, updated_at FROM permission_profiles WHERE id = 'prof_restricted'",
        )
        .fetch_one(&pool)
        .await
        .expect("post-0006 prof_restricted");
        let rst_v6: PermissionRules =
            serde_json::from_str(&rst_v6_str).expect("parse post-0006 prof_restricted");
        assert_ne!(rst_v6_updated, "2026-01-01T00:00:00.000Z");
        assert_eq!(
            rst_v6.allow,
            vec![
                "read_file",
                "list_dir",
                "search_files",
                "git_status",
                "git_diff",
                "ask_user",
                "update_plan",
            ]
        );
        assert!(!rst_v6.allow.iter().any(|t| t == "custom_marker_tool"));
        for expected_denied in [
            "terminal",
            "write_file",
            "edit_file",
            "delete_file",
            "web_fetch",
            "browser_navigate",
            "plugin_exec",
            "delegate_task",
            "delegate_parallel",
            "send_agent_message",
            "list_subagents",
        ] {
            assert!(
                rst_v6.deny.iter().any(|t| t == expected_denied),
                "post-0006 prof_restricted must explicitly deny '{expected_denied}'"
            );
        }

        let std_v6_str: String = sqlx::query_scalar(
            "SELECT rules_json FROM permission_profiles WHERE id = 'prof_standard'",
        )
        .fetch_one(&pool)
        .await
        .expect("post-0006 prof_standard");
        let std_v6: PermissionRules =
            serde_json::from_str(&std_v6_str).expect("parse post-0006 prof_standard");
        assert!(std_v6.deny.is_empty());
        for expected_allowed in [
            "read_file",
            "write_file",
            "terminal",
            "discover_tools",
            "skill_discover",
            "skill_load",
            "skill_unload",
            "skill_read_resource",
            "delegate_task",
            "delegate_parallel",
            "send_agent_message",
            "list_subagents",
            "ask_user",
            "update_plan",
        ] {
            assert!(
                std_v6.allow.iter().any(|t| t == expected_allowed),
                "post-0006 prof_standard must allow '{expected_allowed}'"
            );
        }

        pool.close().await;
    }

    // 2. Finish upgrading to current latest (`0007`) and verify runtime evaluation & discovery
    let state = AppState::initialize(
        common::test_config(paths.db_path.clone(), true),
        CraftoriaPorts::default(),
    )
    .await
    .expect("complete upgrade to latest via AppState::initialize");

    let rst = state
        .permissions
        .load_profile("prof_restricted")
        .await
        .expect("load prof_restricted")
        .expect("prof_restricted exists");
    let std_prof = state
        .permissions
        .load_profile("prof_standard")
        .await
        .expect("load prof_standard")
        .expect("prof_standard exists");
    let trusted = state
        .permissions
        .load_profile("prof_trusted")
        .await
        .expect("load prof_trusted")
        .expect("prof_trusted exists");
    let custom = state
        .permissions
        .load_profile("prof_custom_ad")
        .await
        .expect("load prof_custom_ad")
        .expect("prof_custom_ad exists");

    assert_eq!(trusted.rules.allow, vec!["*"]);
    assert!(trusted.rules.deny.is_empty());
    assert_eq!(custom.rules.allow, vec!["read_file", "edit_file"]);
    assert_eq!(custom.rules.deny, vec!["terminal"]);

    let pre_main = state
        .agents
        .get_agent("ag_main")
        .await
        .expect("get ag_main")
        .expect("ag_main exists");
    assert_eq!(pre_main.name, "Preexisting Main");
    assert_eq!(pre_main.config_json, json!({ "custom_pre_v6": true }));

    for tool_name in [
        "delegate_task",
        "delegate_parallel",
        "send_agent_message",
        "list_subagents",
    ] {
        let is_ro = tool_name == "list_subagents";
        assert!(matches!(
            state
                .permissions
                .evaluate(Some(&rst), tool_name, RiskTier::Low, is_ro),
            PermissionDecision::Deny { .. }
        ));
        assert_eq!(
            state
                .permissions
                .evaluate(Some(&std_prof), tool_name, RiskTier::Low, is_ro),
            PermissionDecision::Allow
        );
    }

    let rst_discovered: BTreeSet<String> = state
        .tools_registry
        .discover_filtered(Some(&rst), &ToolDiscoveryFilter::default())
        .await
        .expect("discover prof_restricted")
        .into_iter()
        .map(|t| t.name)
        .collect();
    let std_discovered: BTreeSet<String> = state
        .tools_registry
        .discover_filtered(Some(&std_prof), &ToolDiscoveryFilter::default())
        .await
        .expect("discover prof_standard")
        .into_iter()
        .map(|t| t.name)
        .collect();

    for tool_name in [
        "delegate_task",
        "delegate_parallel",
        "send_agent_message",
        "list_subagents",
        "skill_discover",
        "discover_tools",
    ] {
        assert!(
            !rst_discovered.contains(tool_name),
            "prof_restricted discovery must exclude '{tool_name}'"
        );
        assert!(
            std_discovered.contains(tool_name),
            "prof_standard discovery must include '{tool_name}'"
        );
    }

    let known_tools: Vec<String> = state
        .tools_registry
        .list_all(Some(true))
        .await
        .expect("list all enabled tools")
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert!(is_profile_broader(&std_prof, &rst, &known_tools));
    assert!(!is_profile_broader(&rst, &std_prof, &known_tools));
    assert!(is_profile_broader(&trusted, &std_prof, &known_tools));

    state.automation.shutdown();
    state.db.shutdown().await;
}
