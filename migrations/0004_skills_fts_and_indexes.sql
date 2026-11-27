-- Craftoria Category C (Skills System) Migration
-- Additive extensions over 0001_initial_schema.sql without altering existing table definitions:
-- 1. Discovery indexes on `skills` (`C4`).
-- 2. External-content FTS5 virtual table (`skills_fts`) + sync triggers (`C4`).
-- 3. Idempotency persistence for `POST /api/v1/skills` (`C5`, API Contract Group H).
-- 4. Built-in skill runtime coordination tools (`C2`/`C3`/`C4`) in `tools`.

CREATE INDEX IF NOT EXISTS idx_skills_discovery
    ON skills(enabled, validation_status, approval_status, name);

CREATE INDEX IF NOT EXISTS idx_skills_source_type
    ON skills(source_type, updated_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS skills_fts USING fts5 (
    name,
    description,
    metadata_json,
    content='skills',
    content_rowid='rowid'
);

CREATE TRIGGER IF NOT EXISTS trg_skills_ai AFTER INSERT ON skills BEGIN
    INSERT INTO skills_fts(rowid, name, description, metadata_json)
    VALUES (new.rowid, new.name, new.description, new.metadata_json);
END;

CREATE TRIGGER IF NOT EXISTS trg_skills_ad AFTER DELETE ON skills BEGIN
    INSERT INTO skills_fts(skills_fts, rowid, name, description, metadata_json)
    VALUES ('delete', old.rowid, old.name, old.description, old.metadata_json);
END;

CREATE TRIGGER IF NOT EXISTS trg_skills_au AFTER UPDATE OF name, description, metadata_json ON skills BEGIN
    INSERT INTO skills_fts(skills_fts, rowid, name, description, metadata_json)
    VALUES ('delete', old.rowid, old.name, old.description, old.metadata_json);
    INSERT INTO skills_fts(rowid, name, description, metadata_json)
    VALUES (new.rowid, new.name, new.description, new.metadata_json);
END;

INSERT INTO skills_fts(skills_fts) VALUES('rebuild');

CREATE TABLE IF NOT EXISTS skill_idempotency_records (
    idempotency_key TEXT PRIMARY KEY,
    request_hash TEXT NOT NULL,
    skill_id TEXT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_skill_discover',
    'skill_discover',
    'builtin',
    NULL,
    NULL,
    'Search validated and enabled skills compatible with the active agent permissions (C4).',
    '{"type":"object","properties":{"query":{"type":"string"},"category":{"type":"string"},"tag":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":50}},"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_skill_load',
    'skill_load',
    'builtin',
    NULL,
    NULL,
    'Dynamically load a validated, approved, and enabled skill body (Tier 2) into active context (C2).',
    '{"type":"object","properties":{"skill":{"type":"string","minLength":1}},"required":["skill"],"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_skill_unload',
    'skill_unload',
    'builtin',
    NULL,
    NULL,
    'Unload a previously loaded skill from the active task or session context (C2).',
    '{"type":"object","properties":{"skill":{"type":"string","minLength":1}},"required":["skill"],"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_skill_read_resource',
    'skill_read_resource',
    'builtin',
    NULL,
    NULL,
    'Read an auxiliary reference or script file inside an active validated skill directory (C3 Tier 3).',
    '{"type":"object","properties":{"skill":{"type":"string","minLength":1},"path":{"type":"string","minLength":1},"max_bytes":{"type":"integer","minimum":1,"maximum":131072}},"required":["skill","path"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true}',
    1
);
