-- Migration 0010: Category I — Security, Authorization & Trust (I1-I10)
-- Additive forward-only hardening preserving all Category A-H tables and rows.

ALTER TABLE approvals ADD COLUMN expires_at TEXT;

CREATE INDEX IF NOT EXISTS idx_approvals_status_expires
    ON approvals(status, expires_at);

CREATE INDEX IF NOT EXISTS idx_audit_logs_created_id
    ON audit_logs(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_action_outcome
    ON audit_logs(action, outcome, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_correlation
    ON audit_logs(correlation_id)
    WHERE correlation_id IS NOT NULL;

-- Append-only enforcement on audit_logs (`FR-I7-001`, `AC-I7-001`).
-- Prevents SQL-level or buggy runtime modification or deletion of forensic audit records.
CREATE TRIGGER IF NOT EXISTS trg_audit_logs_no_update
BEFORE UPDATE ON audit_logs
BEGIN
    SELECT RAISE(ABORT, 'audit_logs is append-only and cannot be modified');
END;

CREATE TRIGGER IF NOT EXISTS trg_audit_logs_no_delete
BEFORE DELETE ON audit_logs
BEGIN
    SELECT RAISE(ABORT, 'audit_logs is append-only and cannot be deleted');
END;
