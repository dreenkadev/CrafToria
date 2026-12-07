-- Craftoria Category K (Observability & Reliability: K1-K9) Migration
-- 1. Persistent trace spans (K1, FR-K1-002) for provider calls, tool runs, subagent delegations, and planning/tasks.
-- 2. Centralized categorized error tracking records (K3, FR-K3-001, FR-K3-002, AC-K3-001).
-- 3. Persistent redacted structured logs (K2, K9) for warnings/errors/recovery events surviving restarts.
-- 4. Append-only immutability protection on task_events (K7) while preserving cascade cleanup on task delete.
-- 5. Targeted correlation and usage lookup indexes (K1, K5, K9).

CREATE TABLE IF NOT EXISTS trace_spans (
    id TEXT PRIMARY KEY,
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    parent_span_id TEXT,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    agent_id TEXT,
    span_name TEXT NOT NULL,
    span_kind TEXT NOT NULL CHECK (
        span_kind IN (
            'gateway',
            'task',
            'planner',
            'provider_call',
            'tool_execution',
            'subagent_delegation',
            'recovery',
            'world_event',
            'system'
        )
    ),
    status TEXT NOT NULL CHECK (status IN ('ok', 'error', 'retried', 'fell_back', 'cancelled')),
    started_at TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    attributes_redacted_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(attributes_redacted_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_trace_spans_corr_started
    ON trace_spans(correlation_id, started_at);

CREATE INDEX IF NOT EXISTS idx_trace_spans_task_started
    ON trace_spans(task_id, started_at);

CREATE TABLE IF NOT EXISTS error_records (
    id TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    category TEXT NOT NULL CHECK (
        category IN ('provider', 'tool', 'permission', 'validation', 'storage', 'network', 'internal')
    ),
    subcategory TEXT NOT NULL DEFAULT 'unknown',
    error_code TEXT NOT NULL,
    severity TEXT NOT NULL DEFAULT 'error' CHECK (severity IN ('warning', 'error', 'critical')),
    message_redacted TEXT NOT NULL,
    recovery_action TEXT NOT NULL DEFAULT 'none' CHECK (
        recovery_action IN ('none', 'retried', 'fell_back', 'failed', 'degraded', 'paused')
    ),
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    agent_id TEXT,
    session_id TEXT,
    provider_id TEXT,
    model_id TEXT,
    tool_name TEXT,
    correlation_id TEXT,
    causation_id TEXT,
    context_redacted_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(context_redacted_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_error_records_created_id
    ON error_records(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_error_records_cat_task
    ON error_records(category, task_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_error_records_corr
    ON error_records(correlation_id)
    WHERE correlation_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS structured_logs (
    id TEXT PRIMARY KEY,
    timestamp TEXT NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('TRACE', 'DEBUG', 'INFO', 'WARN', 'ERROR')),
    target TEXT NOT NULL,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    correlation_id TEXT,
    agent_id TEXT,
    message_redacted TEXT NOT NULL,
    fields_redacted_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(fields_redacted_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_structured_logs_created_id
    ON structured_logs(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_structured_logs_corr_task
    ON structured_logs(correlation_id, task_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_task_events_correlation
    ON task_events(correlation_id, seq_no);

CREATE INDEX IF NOT EXISTS idx_system_events_correlation
    ON system_events(correlation_id, created_at);

CREATE INDEX IF NOT EXISTS idx_usage_records_agent_prov
    ON usage_records(agent_id, provider_id, created_at);

-- Immutable append-only enforcement on task_events (`K7`, `AC-K7-001`),
-- preventing accidental UPDATE or direct DELETE while allowing parent task ON DELETE CASCADE.
CREATE TRIGGER IF NOT EXISTS trg_task_events_no_update
BEFORE UPDATE ON task_events
BEGIN
    SELECT RAISE(ABORT, 'task_events is immutable and cannot be modified');
END;

CREATE TRIGGER IF NOT EXISTS trg_task_events_no_direct_delete
BEFORE DELETE ON task_events
WHEN EXISTS (SELECT 1 FROM tasks WHERE id = OLD.task_id)
BEGIN
    SELECT RAISE(ABORT, 'task_events is immutable and cannot be deleted directly');
END;
