PRAGMA foreign_keys = ON;

-- ============================================================
-- 1. IDENTITY, SECURITY & CONFIGURATION
-- ============================================================

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('browser', 'cli', 'mobile', 'api_client')),
    token_hash TEXT NOT NULL UNIQUE,
    last_seen_at TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE auth_sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id TEXT REFERENCES devices(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TEXT NOT NULL,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE secret_references (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    backend_type TEXT NOT NULL CHECK (backend_type IN ('os_keychain', 'encrypted_vault', 'env_ref')),
    store_key TEXT NOT NULL,
    masked_preview TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL CHECK (json_valid(value_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE permission_profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    rules_json TEXT NOT NULL CHECK (json_valid(rules_json)),
    default_risk_policy TEXT NOT NULL DEFAULT 'ask_medium'
        CHECK (default_risk_policy IN ('auto_low', 'ask_medium', 'ask_all', 'deny_all')),
    is_builtin INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 2. PROVIDERS, AGENTS, SKILLS & TOOLS
-- ============================================================

CREATE TABLE providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    provider_type TEXT NOT NULL CHECK (provider_type IN ('openai', 'anthropic', 'openai_compatible', 'ollama', 'custom')),
    base_url TEXT,
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    health_status TEXT NOT NULL DEFAULT 'unknown' CHECK (health_status IN ('unknown', 'healthy', 'degraded', 'unreachable')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE models (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    model_name TEXT NOT NULL,
    display_name TEXT,
    context_window INTEGER NOT NULL CHECK (context_window > 0),
    supports_streaming INTEGER NOT NULL DEFAULT 1 CHECK (supports_streaming IN (0, 1)),
    supports_tools INTEGER NOT NULL DEFAULT 1 CHECK (supports_tools IN (0, 1)),
    supports_vision INTEGER NOT NULL DEFAULT 0 CHECK (supports_vision IN (0, 1)),
    supports_audio INTEGER NOT NULL DEFAULT 0 CHECK (supports_audio IN (0, 1)),
    input_cost_micro_usd_per_1k INTEGER NOT NULL DEFAULT 0 CHECK (input_cost_micro_usd_per_1k >= 0),
    output_cost_micro_usd_per_1k INTEGER NOT NULL DEFAULT 0 CHECK (output_cost_micro_usd_per_1k >= 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    UNIQUE (provider_id, model_name)
);

CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    root_path TEXT NOT NULL UNIQUE,
    description TEXT,
    default_profile_id TEXT REFERENCES permission_profiles(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE agent_roles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    system_prompt TEXT NOT NULL,
    default_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    default_profile_id TEXT REFERENCES permission_profiles(id) ON DELETE SET NULL,
    is_builtin INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE agents (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    role_id TEXT NOT NULL REFERENCES agent_roles(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    permission_profile_id TEXT NOT NULL REFERENCES permission_profiles(id) ON DELETE RESTRICT,
    preferred_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    heartbeat_interval_sec INTEGER CHECK (heartbeat_interval_sec IS NULL OR heartbeat_interval_sec > 0),
    last_heartbeat_at TEXT,
    status TEXT NOT NULL DEFAULT 'idle' CHECK (status IN ('idle', 'running', 'paused', 'waiting', 'failed', 'disabled')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE skills (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version TEXT NOT NULL DEFAULT '0.1.0',
    description TEXT NOT NULL,
    source_type TEXT NOT NULL CHECK (source_type IN ('builtin', 'custom', 'imported', 'self_learned')),
    file_path TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json)),
    validation_status TEXT NOT NULL DEFAULT 'pending' CHECK (validation_status IN ('pending', 'valid', 'invalid')),
    validation_errors_json TEXT CHECK (validation_errors_json IS NULL OR json_valid(validation_errors_json)),
    approval_status TEXT NOT NULL DEFAULT 'pending' CHECK (approval_status IN ('pending', 'approved', 'rejected')),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE mcp_servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    transport_type TEXT NOT NULL CHECK (transport_type IN ('stdio', 'http', 'sse')),
    endpoint_or_cmd TEXT NOT NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    trust_approved INTEGER NOT NULL DEFAULT 0 CHECK (trust_approved IN (0, 1)),
    health_status TEXT NOT NULL DEFAULT 'unknown' CHECK (health_status IN ('unknown', 'healthy', 'degraded', 'disconnected')),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE plugins (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version TEXT NOT NULL,
    manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
    lifecycle_state TEXT NOT NULL DEFAULT 'installed'
        CHECK (lifecycle_state IN ('installed', 'validated', 'active', 'disabled', 'failed', 'removed')),
    sandbox_policy_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(sandbox_policy_json)),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    installed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE tools (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    source_type TEXT NOT NULL CHECK (source_type IN ('builtin', 'custom', 'mcp', 'plugin')),
    mcp_server_id TEXT REFERENCES mcp_servers(id) ON DELETE CASCADE,
    plugin_id TEXT REFERENCES plugins(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    schema_json TEXT NOT NULL CHECK (json_valid(schema_json)),
    risk_tier TEXT NOT NULL DEFAULT 'high' CHECK (risk_tier IN ('low', 'medium', 'high', 'prohibited')),
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 3. SESSIONS, TASKS, MULTI-AGENT & MEMORY
-- ============================================================

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    title TEXT,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    compaction_summary TEXT,
    compacted_until_msg_id TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'archived')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE goals (
    id TEXT PRIMARY KEY,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    description TEXT,
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'completed', 'cancelled')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    description TEXT,
    definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE workflow_runs (
    id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    trigger_source TEXT NOT NULL CHECK (trigger_source IN ('manual', 'cron', 'event_hook', 'webhook')),
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'paused', 'awaiting_approval', 'completed', 'failed', 'cancelled')),
    step_states_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(step_states_json)),
    correlation_id TEXT NOT NULL,
    started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE batches (
    id TEXT PRIMARY KEY,
    name TEXT,
    total_items INTEGER NOT NULL CHECK (total_items >= 0),
    succeeded_items INTEGER NOT NULL DEFAULT 0 CHECK (succeeded_items >= 0),
    failed_items INTEGER NOT NULL DEFAULT 0 CHECK (failed_items >= 0),
    fail_fast INTEGER NOT NULL DEFAULT 0 CHECK (fail_fast IN (0, 1)),
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'paused', 'completed', 'failed', 'cancelled')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE scheduled_jobs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    job_type TEXT NOT NULL CHECK (job_type IN ('one_time', 'recurring')),
    cron_expr TEXT,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    target_type TEXT NOT NULL CHECK (target_type IN ('agent_task', 'workflow', 'heartbeat')),
    target_id TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload_json)),
    misfire_policy TEXT NOT NULL DEFAULT 'skip' CHECK (misfire_policy IN ('skip', 'run_once')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'completed', 'disabled')),
    next_run_at TEXT,
    last_run_at TEXT,
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE tasks (
    id TEXT PRIMARY KEY,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
    workflow_run_id TEXT REFERENCES workflow_runs(id) ON DELETE SET NULL,
    batch_id TEXT REFERENCES batches(id) ON DELETE SET NULL,
    scheduled_job_id TEXT REFERENCES scheduled_jobs(id) ON DELETE SET NULL,
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    correlation_id TEXT NOT NULL,
    prompt_redacted TEXT NOT NULL,
    plan_json TEXT CHECK (plan_json IS NULL OR json_valid(plan_json)),
    depends_on_json TEXT CHECK (depends_on_json IS NULL OR json_valid(depends_on_json)),
    status TEXT NOT NULL DEFAULT 'CREATED'
        CHECK (status IN ('CREATED', 'PLANNING', 'AWAITING_APPROVAL', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'COMPLETED', 'FAILED', 'CANCELLED')),
    iteration_count INTEGER NOT NULL DEFAULT 0 CHECK (iteration_count >= 0),
    result_summary TEXT,
    error_json TEXT CHECK (error_json IS NULL OR json_valid(error_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    seq_no INTEGER NOT NULL CHECK (seq_no >= 0),
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system', 'tool')),
    content_redacted TEXT NOT NULL,
    attachments_json TEXT CHECK (attachments_json IS NULL OR json_valid(attachments_json)),
    metadata_json TEXT CHECK (metadata_json IS NULL OR json_valid(metadata_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (session_id, seq_no)
);

CREATE TABLE task_events (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq_no INTEGER NOT NULL CHECK (seq_no >= 0),
    event_type TEXT NOT NULL,
    from_status TEXT,
    to_status TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload_json)),
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (task_id, seq_no)
);

CREATE TABLE subagent_runs (
    id TEXT PRIMARY KEY,
    parent_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    child_task_id TEXT NOT NULL UNIQUE REFERENCES tasks(id) ON DELETE CASCADE,
    parent_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    child_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    role_id TEXT NOT NULL REFERENCES agent_roles(id) ON DELETE RESTRICT,
    permission_profile_id TEXT NOT NULL REFERENCES permission_profiles(id) ON DELETE RESTRICT,
    root_correlation_id TEXT NOT NULL,
    depth INTEGER NOT NULL DEFAULT 1 CHECK (depth >= 1),
    brief TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'RUNNING'
        CHECK (status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL', 'COMPLETED', 'FAILED', 'CANCELLED')),
    result_summary TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE tool_executions (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    tool_id TEXT NOT NULL REFERENCES tools(id) ON DELETE RESTRICT,
    args_redacted_json TEXT NOT NULL CHECK (json_valid(args_redacted_json)),
    output_redacted TEXT,
    error_text TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'denied', 'running', 'succeeded', 'failed', 'timed_out')),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    correlation_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE approvals (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tool_execution_id TEXT REFERENCES tool_executions(id) ON DELETE SET NULL,
    action_type TEXT NOT NULL CHECK (action_type IN ('tool_call', 'skill_activation', 'plugin_activation', 'git_remote', 'rollback')),
    risk_tier TEXT NOT NULL CHECK (risk_tier IN ('medium', 'high')),
    summary TEXT NOT NULL,
    payload_redacted_json TEXT NOT NULL CHECK (json_valid(payload_redacted_json)),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'denied', 'cancelled')),
    decision_note TEXT,
    decided_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE memories (
    id TEXT PRIMARY KEY,
    scope_type TEXT NOT NULL CHECK (scope_type IN ('user', 'project', 'agent', 'session')),
    scope_id TEXT NOT NULL,
    content_redacted TEXT NOT NULL,
    tags_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(tags_json)),
    source_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE VIRTUAL TABLE memories_fts USING fts5 (
    content_redacted,
    content='memories',
    content_rowid='rowid'
);

-- ============================================================
-- 4. AUTOMATION HOOKS, CHANNELS, ARTIFACTS & CHECKPOINTS
-- ============================================================

CREATE TABLE event_hooks (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    event_type TEXT NOT NULL,
    filter_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(filter_json)),
    action_type TEXT NOT NULL CHECK (action_type IN ('agent_task', 'workflow', 'notification')),
    target_id TEXT NOT NULL,
    max_depth INTEGER NOT NULL DEFAULT 3 CHECK (max_depth >= 1),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE webhooks (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    route_token TEXT NOT NULL UNIQUE,
    secret_ref_id TEXT NOT NULL REFERENCES secret_references(id) ON DELETE RESTRICT,
    target_type TEXT NOT NULL CHECK (target_type IN ('agent_task', 'workflow')),
    target_id TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE channel_connections (
    id TEXT PRIMARY KEY,
    channel_type TEXT NOT NULL CHECK (channel_type IN ('telegram', 'discord', 'whatsapp')),
    external_chat_id TEXT NOT NULL,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    allowlist_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(allowlist_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (channel_type, external_chat_id)
);

CREATE TABLE artifacts (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    storage_path TEXT NOT NULL UNIQUE,
    checksum_sha256 TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE checkpoints (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    snapshot_path TEXT NOT NULL,
    affected_paths_json TEXT NOT NULL CHECK (json_valid(affected_paths_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 5. OBSERVABILITY, AUDIT, USAGE & BACKUPS
-- ============================================================

CREATE TABLE audit_logs (
    id TEXT PRIMARY KEY,
    actor_type TEXT NOT NULL CHECK (actor_type IN ('user', 'device', 'agent', 'system', 'webhook')),
    actor_id TEXT,
    action TEXT NOT NULL,
    target_resource TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('allow', 'deny', 'approve', 'revoke', 'error')),
    metadata_redacted_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_redacted_json)),
    correlation_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE usage_records (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
    provider_id TEXT REFERENCES providers(id) ON DELETE SET NULL,
    model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    estimated_cost_micro_usd INTEGER NOT NULL DEFAULT 0 CHECK (estimated_cost_micro_usd >= 0),
    is_estimated INTEGER NOT NULL DEFAULT 0 CHECK (is_estimated IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE compute_budgets (
    id TEXT PRIMARY KEY,
    scope_type TEXT NOT NULL CHECK (scope_type IN ('global', 'agent', 'workspace', 'task')),
    scope_id TEXT NOT NULL,
    period TEXT NOT NULL CHECK (period IN ('per_task', 'daily', 'monthly')),
    max_tokens INTEGER CHECK (max_tokens IS NULL OR max_tokens > 0),
    max_cost_micro_usd INTEGER CHECK (max_cost_micro_usd IS NULL OR max_cost_micro_usd > 0),
    action_on_exceed TEXT NOT NULL DEFAULT 'pause' CHECK (action_on_exceed IN ('pause', 'fail')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (scope_type, scope_id, period)
);

CREATE TABLE notifications (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL CHECK (category IN ('task', 'approval', 'input', 'system', 'budget')),
    severity TEXT NOT NULL CHECK (severity IN ('info', 'warning', 'error')),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    target_ref TEXT,
    read_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE system_events (
    event_id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    source_domain TEXT NOT NULL CHECK (source_domain IN ('agent', 'world', 'progression', 'security', 'infra')),
    aggregate_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK (schema_version >= 1),
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    delivery_status TEXT NOT NULL DEFAULT 'pending' CHECK (delivery_status IN ('pending', 'processed', 'failed')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE backup_records (
    id TEXT PRIMARY KEY,
    archive_path TEXT NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    craftoria_version TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    includes_secrets_encrypted INTEGER NOT NULL DEFAULT 0 CHECK (includes_secrets_encrypted IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('created', 'verified', 'restored', 'failed')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 6. WORLD, PROGRESSION & AGENT-WORLD INTEGRATION
-- ============================================================

CREATE TABLE world_state (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    world_seed INTEGER NOT NULL,
    world_time_minutes INTEGER NOT NULL DEFAULT 480 CHECK (world_time_minutes >= 0),
    day_count INTEGER NOT NULL DEFAULT 1 CHECK (day_count >= 1),
    current_weather TEXT NOT NULL DEFAULT 'Clear'
        CHECK (current_weather IN ('Clear', 'Cloudy', 'Rain', 'Thunderstorm', 'Snow', 'Fog', 'Heatwave')),
    flags_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(flags_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE world_locations (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    location_type TEXT NOT NULL
        CHECK (location_type IN ('Village', 'Town', 'Hub', 'Cave', 'Dungeon', 'Secret Area', 'Mine', 'Ruins', 'Outpost', 'Boss Arena')),
    biome TEXT NOT NULL
        CHECK (biome IN ('Meadow', 'Forest', 'Coast', 'Swamp', 'Desert', 'Snowfield', 'Enchanted Forest', 'Volcanic')),
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    discovered INTEGER NOT NULL DEFAULT 0 CHECK (discovered IN (0, 1)),
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json))
);

CREATE TABLE world_chunk_deltas (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    chunk_x INTEGER NOT NULL,
    chunk_y INTEGER NOT NULL,
    delta_type TEXT NOT NULL CHECK (delta_type IN ('fog_of_war', 'resource_node', 'farm_plot', 'tile_mod')),
    delta_json TEXT NOT NULL CHECK (json_valid(delta_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (world_id, area_id, chunk_x, chunk_y, delta_type)
);

CREATE TABLE world_entities (
    id TEXT PRIMARY KEY,
    location_id TEXT REFERENCES world_locations(id) ON DELETE SET NULL,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    entity_type TEXT NOT NULL CHECK (entity_type IN ('npc', 'boss', 'monster', 'animal', 'world_object')),
    name TEXT NOT NULL,
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    state_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(state_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE player_state (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    area_id TEXT NOT NULL DEFAULT 'overworld',
    pos_x REAL NOT NULL DEFAULT 0.0,
    pos_y REAL NOT NULL DEFAULT 0.0,
    return_area_id TEXT,
    return_x REAL,
    return_y REAL,
    hp INTEGER NOT NULL DEFAULT 100 CHECK (hp >= 0),
    max_hp INTEGER NOT NULL DEFAULT 100 CHECK (max_hp > 0),
    mana INTEGER NOT NULL DEFAULT 50 CHECK (mana >= 0),
    max_mana INTEGER NOT NULL DEFAULT 50 CHECK (max_mana > 0),
    stamina INTEGER NOT NULL DEFAULT 100 CHECK (stamina >= 0),
    hunger INTEGER NOT NULL DEFAULT 100 CHECK (hunger >= 0),
    thirst INTEGER NOT NULL DEFAULT 100 CHECK (thirst >= 0),
    temperature REAL NOT NULL DEFAULT 20.0,
    equipped_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(equipped_json)),
    status_effects_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(status_effects_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE inventory_items (
    id TEXT PRIMARY KEY,
    slot_index INTEGER NOT NULL UNIQUE CHECK (slot_index >= 0),
    item_id TEXT NOT NULL,
    category TEXT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json))
);

CREATE TABLE custom_map_pins (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    category TEXT NOT NULL,
    label TEXT NOT NULL,
    notes TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE quests (
    id TEXT PRIMARY KEY,
    quest_type TEXT NOT NULL CHECK (quest_type IN ('world', 'agent_linked')),
    linked_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    description TEXT,
    status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'active', 'completed', 'failed')),
    objectives_json TEXT NOT NULL CHECK (json_valid(objectives_json)),
    rewards_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(rewards_json)),
    reward_claimed_event_id TEXT UNIQUE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE player_progression (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    player_xp INTEGER NOT NULL DEFAULT 0 CHECK (player_xp >= 0),
    player_level INTEGER NOT NULL DEFAULT 1 CHECK (player_level >= 1),
    unlocked_biomes_json TEXT NOT NULL DEFAULT '["Meadow"]' CHECK (json_valid(unlocked_biomes_json)),
    achievements_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(achievements_json)),
    cosmetics_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(cosmetics_json)),
    world_skills_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(world_skills_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE world_agent_bindings (
    id TEXT PRIMARY KEY,
    binding_type TEXT NOT NULL CHECK (binding_type IN ('worker', 'subagent', 'dungeon', 'boss', 'automation', 'artifact')),
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    subagent_run_id TEXT REFERENCES subagent_runs(id) ON DELETE CASCADE,
    agent_id TEXT REFERENCES agents(id) ON DELETE CASCADE,
    artifact_id TEXT REFERENCES artifacts(id) ON DELETE CASCADE,
    location_id TEXT REFERENCES world_locations(id) ON DELETE SET NULL,
    visual_state TEXT NOT NULL,
    last_event_id TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 7. INDEXES
-- ============================================================

CREATE INDEX idx_devices_user ON devices(user_id);
CREATE INDEX idx_auth_sessions_token ON auth_sessions(token_hash);
CREATE INDEX idx_models_provider ON models(provider_id);
CREATE INDEX idx_agents_role ON agents(role_id);
CREATE INDEX idx_sessions_agent ON sessions(agent_id);
CREATE INDEX idx_sessions_workspace ON sessions(workspace_id);
CREATE INDEX idx_messages_session_seq ON messages(session_id, seq_no);
CREATE INDEX idx_tasks_status_created ON tasks(status, created_at);
CREATE INDEX idx_tasks_session ON tasks(session_id);
CREATE INDEX idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX idx_tasks_correlation ON tasks(correlation_id);
CREATE INDEX idx_task_events_task_seq ON task_events(task_id, seq_no);
CREATE INDEX idx_subagent_runs_parent ON subagent_runs(parent_task_id);
CREATE INDEX idx_tool_executions_task ON tool_executions(task_id, created_at);
CREATE INDEX idx_approvals_status ON approvals(status, created_at);
CREATE INDEX idx_memories_scope ON memories(scope_type, scope_id);
CREATE INDEX idx_scheduled_jobs_due ON scheduled_jobs(status, next_run_at);
CREATE INDEX idx_artifacts_task ON artifacts(task_id);
CREATE INDEX idx_checkpoints_workspace ON checkpoints(workspace_id, created_at);
CREATE INDEX idx_audit_logs_created ON audit_logs(created_at);
CREATE INDEX idx_usage_records_task ON usage_records(task_id);
CREATE INDEX idx_usage_records_created ON usage_records(created_at);
CREATE INDEX idx_notifications_unread ON notifications(read_at, created_at);
CREATE INDEX idx_system_events_status ON system_events(delivery_status, created_at);
CREATE INDEX idx_world_locations_type_biome ON world_locations(location_type, biome);
CREATE INDEX idx_world_chunk_deltas_lookup ON world_chunk_deltas(area_id, chunk_x, chunk_y);
CREATE INDEX idx_world_entities_area ON world_entities(area_id, entity_type);
CREATE INDEX idx_quests_status_type ON quests(status, quest_type);
CREATE INDEX idx_world_agent_bindings_task ON world_agent_bindings(task_id);
