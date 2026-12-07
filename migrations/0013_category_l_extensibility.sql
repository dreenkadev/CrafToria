-- Migration 0013: Category L — Extensibility & Developer Platform (L1-L7)
-- Additive forward-only schema enhancements preserving all Category A-K tables and rows.

ALTER TABLE plugins
    ADD COLUMN approval_status TEXT NOT NULL DEFAULT 'pending'
    CHECK (approval_status IN ('pending', 'approved', 'rejected'));

ALTER TABLE plugins
    ADD COLUMN approved_permissions_json TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(approved_permissions_json));

ALTER TABLE plugins
    ADD COLUMN validation_errors_json TEXT
    CHECK (validation_errors_json IS NULL OR json_valid(validation_errors_json));

ALTER TABLE plugins
    ADD COLUMN sdk_version TEXT NOT NULL DEFAULT '1.0';

ALTER TABLE plugins
    ADD COLUMN last_error TEXT;

ALTER TABLE plugins
    ADD COLUMN install_dir TEXT;

CREATE INDEX IF NOT EXISTS idx_plugins_state_enabled
    ON plugins(lifecycle_state, enabled);

CREATE INDEX IF NOT EXISTS idx_plugins_approval
    ON plugins(approval_status);

CREATE INDEX IF NOT EXISTS idx_tools_plugin_id
    ON tools(plugin_id)
    WHERE plugin_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_backup_records_created
    ON backup_records(created_at DESC);

-- Seed baseline non-secret L5 runtime settings if absent.
INSERT OR IGNORE INTO app_settings (key, value_json)
VALUES
    ('ui_mode', '"beginner"'),
    ('animations_enabled', 'true'),
    ('default_risk_policy', '"ask_medium"');
