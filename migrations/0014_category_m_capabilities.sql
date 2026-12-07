-- Migration 0014: Category M — Additional Agent Capabilities (M1-M9)
-- Additive forward-only schema enhancements preserving all Category A-L tables and rows.

CREATE TABLE IF NOT EXISTS skill_pattern_observations (
    pattern_key TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    signature_json TEXT NOT NULL CHECK (json_valid(signature_json)),
    occurrence_count INTEGER NOT NULL DEFAULT 1 CHECK (occurrence_count >= 1),
    last_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    proposed_skill_id TEXT REFERENCES skills(id) ON DELETE SET NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_skill_patterns_agent
    ON skill_pattern_observations(agent_id, occurrence_count DESC);

ALTER TABLE batches ADD COLUMN agent_id TEXT;
ALTER TABLE batches ADD COLUMN workspace_id TEXT;
ALTER TABLE batches
    ADD COLUMN concurrency_limit INTEGER NOT NULL DEFAULT 4 CHECK (concurrency_limit >= 1);
ALTER TABLE batches
    ADD COLUMN max_retries INTEGER NOT NULL DEFAULT 1 CHECK (max_retries >= 0);
ALTER TABLE batches ADD COLUMN paused_reason TEXT;

CREATE INDEX IF NOT EXISTS idx_batches_status
    ON batches(status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_tasks_goal_id
    ON tasks(goal_id)
    WHERE goal_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_workflow_run_id
    ON tasks(workflow_run_id)
    WHERE workflow_run_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_batch_id
    ON tasks(batch_id)
    WHERE batch_id IS NOT NULL;

ALTER TABLE workflow_runs
    ADD COLUMN inputs_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(inputs_json));
ALTER TABLE workflow_runs
    ADD COLUMN outputs_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(outputs_json));
ALTER TABLE workflow_runs
    ADD COLUMN error_json TEXT CHECK (error_json IS NULL OR json_valid(error_json));
ALTER TABLE workflow_runs ADD COLUMN pending_approval_id TEXT;

CREATE INDEX IF NOT EXISTS idx_workflow_runs_wf
    ON workflow_runs(workflow_id, started_at DESC);

ALTER TABLE backup_records ADD COLUMN label TEXT;
ALTER TABLE backup_records
    ADD COLUMN components_json TEXT NOT NULL DEFAULT '["database"]' CHECK (json_valid(components_json));

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES (
    'tool_propose_skill',
    'propose_skill',
    'builtin',
    NULL,
    NULL,
    'Propose a candidate self-learned SKILL.md draft (M1). Remains inactive until explicitly approved via I3.',
    '{"type":"object","properties":{"content_markdown":{"type":"string","minLength":10},"description":{"type":"string"}},"required":["content_markdown"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"category":"skills","tags":["skills","learning","m1"]}',
    1
);

UPDATE permission_profiles
SET rules_json = json_insert(rules_json, '$.allow[#]', 'propose_skill'),
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_standard'
  AND is_builtin = 1
  AND instr(rules_json, '"propose_skill"') = 0;

INSERT OR IGNORE INTO app_settings (key, value_json)
VALUES
    ('m1.self_learning_enabled', 'true'),
    ('m1.min_pattern_occurrences', '2');
