-- Craftoria Category B (Memory System) Migration
-- Additive extensions over 0001_initial_schema.sql without altering existing table definitions:
-- 1. Curation & provenance columns on `memories` (superseded_by, content_hash, trust_level, created_by_agent_id).
-- 2. FTS5 external-content synchronization triggers for `memories_fts`.
-- 3. Polymorphic scope cascade triggers for deleted workspaces (B3) and deleted sessions (B4).
-- 4. Scoped query, deduplication, and source-session indexes.
-- 5. Idempotency persistence for POST /api/v1/memories.

ALTER TABLE memories ADD COLUMN content_hash TEXT;
ALTER TABLE memories ADD COLUMN superseded_by TEXT REFERENCES memories(id) ON DELETE SET NULL;
ALTER TABLE memories ADD COLUMN trust_level TEXT NOT NULL DEFAULT 'user_curated'
    CHECK (trust_level IN ('user_curated', 'agent_extracted', 'untrusted_external'));
ALTER TABLE memories ADD COLUMN created_by_agent_id TEXT;

CREATE INDEX idx_memories_scope_active
    ON memories(scope_type, scope_id, superseded_by, expires_at, updated_at DESC, id DESC);

CREATE INDEX idx_memories_dedup
    ON memories(scope_type, scope_id, content_hash)
    WHERE content_hash IS NOT NULL AND superseded_by IS NULL;

CREATE INDEX idx_memories_source_session
    ON memories(source_session_id)
    WHERE source_session_id IS NOT NULL;

-- External-content FTS5 synchronization triggers (SQLite recommended pattern).
CREATE TRIGGER trg_memories_ai AFTER INSERT ON memories BEGIN
    INSERT INTO memories_fts(rowid, content_redacted)
    VALUES (new.rowid, new.content_redacted);
END;

CREATE TRIGGER trg_memories_ad AFTER DELETE ON memories BEGIN
    INSERT INTO memories_fts(memories_fts, rowid, content_redacted)
    VALUES ('delete', old.rowid, old.content_redacted);
END;

CREATE TRIGGER trg_memories_au AFTER UPDATE OF content_redacted ON memories BEGIN
    INSERT INTO memories_fts(memories_fts, rowid, content_redacted)
    VALUES ('delete', old.rowid, old.content_redacted);
    INSERT INTO memories_fts(rowid, content_redacted)
    VALUES (new.rowid, new.content_redacted);
END;

-- Polymorphic scope cleanup on workspace deletion (B3: ON DELETE CASCADE semantics)
-- and session deletion (B4: cleans session-only scratch while preserving promoted user/project memories).
CREATE TRIGGER trg_workspaces_delete_project_memories AFTER DELETE ON workspaces BEGIN
    DELETE FROM memories WHERE scope_type = 'project' AND scope_id = old.id;
END;

CREATE TRIGGER trg_sessions_delete_session_memories AFTER DELETE ON sessions BEGIN
    DELETE FROM memories WHERE scope_type = 'session' AND scope_id = old.id;
END;

-- Idempotency store for POST /api/v1/memories (API Contract Group G).
CREATE TABLE memory_idempotency_records (
    idempotency_key TEXT PRIMARY KEY,
    scope_type TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
