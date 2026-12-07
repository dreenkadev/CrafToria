-- Migration 0015: Audit Remediation — FTS5 Rebuild, Duplicate Index Cleanup, and Hot Operational Indexes
-- Addresses F-23 (schema/index hygiene & memories_fts pre-v3 backfill) and F-31 (query/index performance).

-- 1. Backfill / synchronize FTS5 external-content table for any pre-v3 memories rows.
INSERT INTO memories_fts(memories_fts) VALUES ('rebuild');

-- 2. Upgrade artifacts and checkpoints indexes in-place to composite ordering indexes and remove duplicate.
DROP INDEX IF EXISTS idx_artifacts_task;
CREATE INDEX IF NOT EXISTS idx_artifacts_task
    ON artifacts(task_id, created_at DESC);

DROP INDEX IF EXISTS idx_checkpoints_workspace_created;
DROP INDEX IF EXISTS idx_checkpoints_workspace;
CREATE INDEX IF NOT EXISTS idx_checkpoints_workspace
    ON checkpoints(workspace_id, created_at DESC, id DESC);

-- 3. Hot operational indexes for task queries, approvals, hooks, observability, outbox, and exports.
CREATE INDEX IF NOT EXISTS idx_tasks_agent_status
    ON tasks(agent_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_workspace
    ON tasks(workspace_id)
    WHERE workspace_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tasks_created_id
    ON tasks(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_approvals_task_status
    ON approvals(task_id, status);

CREATE INDEX IF NOT EXISTS idx_hook_executions_trigger_event
    ON hook_executions(trigger_event_id);

CREATE INDEX IF NOT EXISTS idx_error_records_fingerprint_created
    ON error_records(fingerprint, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_notifications_target_category
    ON notifications(target_ref, category);

CREATE INDEX IF NOT EXISTS idx_structured_logs_timestamp_id
    ON structured_logs(timestamp DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_usage_records_agent_created
    ON usage_records(agent_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_subagent_runs_status
    ON subagent_runs(status);

CREATE INDEX IF NOT EXISTS idx_messages_created_id
    ON messages(created_at ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_task_events_created_id
    ON task_events(created_at ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_memories_created_id
    ON memories(created_at ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_tool_executions_agent_created
    ON tool_executions(agent_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_actor
    ON audit_logs(actor_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_system_events_status_created
    ON system_events(delivery_status, created_at ASC);
