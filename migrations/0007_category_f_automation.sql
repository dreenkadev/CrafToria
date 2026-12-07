-- Craftoria Category F (Automation & Scheduling) Migration
-- Additive extensions over 0001_initial_schema.sql without altering existing definitions:
-- 1. Task execution checkpoint persistence (`F9`) and hook causation/depth tracking (`F4`).
-- 2. Scheduler, hook, and webhook lookup indexes (`F1`, `F2`, `F4`, `F5`, `F7`).
-- 3. Persistent webhook delivery replay/idempotency (`F5`), hook execution log (`F4`),
--    and restart-safe automation endpoint idempotency records.

ALTER TABLE tasks ADD COLUMN checkpoint_json TEXT CHECK (checkpoint_json IS NULL OR json_valid(checkpoint_json));
ALTER TABLE tasks ADD COLUMN causation_id TEXT;
ALTER TABLE tasks ADD COLUMN hook_depth INTEGER NOT NULL DEFAULT 0 CHECK (hook_depth >= 0);

CREATE INDEX IF NOT EXISTS idx_scheduled_jobs_status_type
    ON scheduled_jobs(status, job_type, next_run_at);

CREATE INDEX IF NOT EXISTS idx_tasks_scheduled_job
    ON tasks(scheduled_job_id)
    WHERE scheduled_job_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_event_hooks_event_enabled
    ON event_hooks(event_type, enabled);

CREATE INDEX IF NOT EXISTS idx_webhooks_route_token
    ON webhooks(route_token, enabled);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    delivery_key TEXT PRIMARY KEY,
    webhook_id TEXT NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    delivery_id TEXT NOT NULL,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    workflow_run_id TEXT REFERENCES workflow_runs(id) ON DELETE SET NULL,
    response_json TEXT NOT NULL CHECK (json_valid(response_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS hook_executions (
    id TEXT PRIMARY KEY,
    hook_id TEXT NOT NULL REFERENCES event_hooks(id) ON DELETE CASCADE,
    trigger_event_id TEXT NOT NULL,
    causation_id TEXT,
    depth INTEGER NOT NULL CHECK (depth >= 1),
    status TEXT NOT NULL CHECK (status IN ('triggered', 'halted_max_depth', 'skipped_filter', 'failed')),
    target_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    target_workflow_run_id TEXT REFERENCES workflow_runs(id) ON DELETE SET NULL,
    error_text TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (hook_id, trigger_event_id)
);

CREATE TABLE IF NOT EXISTS automation_idempotency_records (
    scope TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    status_code INTEGER NOT NULL,
    response_json TEXT NOT NULL CHECK (json_valid(response_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (scope, idempotency_key)
);
