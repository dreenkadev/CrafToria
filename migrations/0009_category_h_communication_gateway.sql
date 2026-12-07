-- Migration 0009: Category H — Communication & Gateway (H1-H10)
-- Additive schema enhancements preserving existing A-G tables and data.
-- Forward-only per CRAFTORIA-DEPLOYMENT-SPECIFICATION.md Section 12; preserves all existing rows.

ALTER TABLE devices ADD COLUMN scopes_json TEXT NOT NULL DEFAULT '["*"]' CHECK (json_valid(scopes_json));
ALTER TABLE devices ADD COLUMN user_agent TEXT;

ALTER TABLE auth_sessions ADD COLUMN scopes_json TEXT NOT NULL DEFAULT '["*"]' CHECK (json_valid(scopes_json));
ALTER TABLE auth_sessions ADD COLUMN last_used_at TEXT;

CREATE TABLE IF NOT EXISTS device_pairing_codes (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_name TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('browser', 'cli', 'mobile', 'api_client')),
    scopes_json TEXT NOT NULL DEFAULT '["*"]' CHECK (json_valid(scopes_json)),
    code_hash TEXT NOT NULL UNIQUE,
    expires_at TEXT NOT NULL,
    used_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

ALTER TABLE channel_connections ADD COLUMN name TEXT;
ALTER TABLE channel_connections ADD COLUMN default_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL;
ALTER TABLE channel_connections ADD COLUMN webhook_secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL;
ALTER TABLE channel_connections ADD COLUMN config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json));
ALTER TABLE channel_connections ADD COLUMN health_status TEXT NOT NULL DEFAULT 'unknown'
    CHECK (health_status IN ('unknown', 'healthy', 'degraded', 'disconnected'));
ALTER TABLE channel_connections ADD COLUMN last_error TEXT;
ALTER TABLE channel_connections ADD COLUMN last_activity_at TEXT;
ALTER TABLE channel_connections ADD COLUMN updated_at TEXT;

UPDATE channel_connections
SET updated_at = COALESCE(updated_at, created_at)
WHERE updated_at IS NULL;

CREATE TABLE IF NOT EXISTS channel_inbound_dedup (
    channel_connection_id TEXT NOT NULL REFERENCES channel_connections(id) ON DELETE CASCADE,
    external_event_id TEXT NOT NULL,
    received_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (channel_connection_id, external_event_id)
);

CREATE TABLE IF NOT EXISTS channel_task_routes (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    channel_connection_id TEXT NOT NULL REFERENCES channel_connections(id) ON DELETE CASCADE,
    channel_type TEXT NOT NULL CHECK (channel_type IN ('telegram', 'discord', 'whatsapp')),
    external_chat_id TEXT NOT NULL,
    reply_to_message_id TEXT,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    delivered_at TEXT,
    delivery_error TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_devices_revoked ON devices(user_id, revoked_at);
CREATE INDEX IF NOT EXISTS idx_auth_sessions_device ON auth_sessions(device_id, revoked_at);
CREATE INDEX IF NOT EXISTS idx_pairing_codes_expires ON device_pairing_codes(expires_at, used_at);
CREATE INDEX IF NOT EXISTS idx_channel_connections_session ON channel_connections(session_id);
CREATE INDEX IF NOT EXISTS idx_channel_connections_type_enabled ON channel_connections(channel_type, enabled);
CREATE INDEX IF NOT EXISTS idx_channel_task_routes_session ON channel_task_routes(session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_notifications_cat_read ON notifications(category, read_at, created_at);
