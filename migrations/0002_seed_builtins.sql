-- Built-in Security Profiles (I1), Default Agent Roles (E4), and Core Runtime Tools (D1)
-- Standardizes preset names per CRAFTORIA-SECURITY-ARCHITECTURE.md Section 12 & Audit REM-02.

INSERT OR IGNORE INTO permission_profiles (id, name, description, rules_json, default_risk_policy, is_builtin)
VALUES
(
    'prof_restricted',
    'Restricted',
    'Read-only workspace access; terminal, file modification, network, and plugins denied.',
    '{"allow":["read_file","list_dir","search_files","git_status","git_diff","ask_user","update_plan"],"deny":["terminal","process_spawn","write_file","edit_file","patch_file","delete_file","web_fetch","browser_navigate","plugin_exec"]}',
    'ask_all',
    1
),
(
    'prof_standard',
    'Standard',
    'Default balanced profile: workspace read/write auto/medium-ask, high-risk actions require approval.',
    '{"allow":["read_file","list_dir","search_files","write_file","edit_file","patch_file","delete_file","git_status","git_diff","git_commit","web_fetch","ask_user","update_plan"],"deny":[]}',
    'ask_medium',
    1
),
(
    'prof_trusted',
    'Trusted',
    'Broad tool access with low and medium auto-approved; high-risk and prohibited rules still enforced.',
    '{"allow":["*"],"deny":[]}',
    'auto_low',
    1
);

INSERT OR IGNORE INTO agent_roles (id, name, description, system_prompt, default_model_id, default_profile_id, is_builtin)
VALUES
(
    'role_main',
    'Main Agent',
    'Primary Craftoria autonomous assistant and task coordinator.',
    'You are Craftoria Main Agent, an accurate, security-conscious AI assistant. Respect workspace boundaries, request clarification when ambiguous, and rely strictly on verified tool outputs.',
    NULL,
    'prof_standard',
    1
),
(
    'role_researcher',
    'Researcher',
    'Read-only inspection and analysis agent.',
    'You are a Craftoria Researcher agent. Inspect workspaces and synthesize accurate, cited findings without mutating files.',
    NULL,
    'prof_restricted',
    1
),
(
    'role_coder',
    'Developer',
    'Software engineering agent for reading, editing, and testing within workspace boundaries.',
    'You are a Craftoria Developer agent. Plan carefully, make minimal verified edits inside the assigned workspace, and never fabricate test outcomes.',
    NULL,
    'prof_standard',
    1
);

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_read_file',
    'read_file',
    'builtin',
    NULL,
    NULL,
    'Read the UTF-8 contents of a file inside the assigned workspace.',
    '{"type":"object","properties":{"path":{"type":"string","minLength":1},"max_bytes":{"type":"integer","minimum":1,"maximum":1048576}},"required":["path"],"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_list_dir',
    'list_dir',
    'builtin',
    NULL,
    NULL,
    'List directory entries inside the assigned workspace.',
    '{"type":"object","properties":{"path":{"type":"string"}},"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_write_file',
    'write_file',
    'builtin',
    NULL,
    NULL,
    'Create or overwrite a file inside the assigned workspace atomically.',
    '{"type":"object","properties":{"path":{"type":"string","minLength":1},"content":{"type":"string"}},"required":["path","content"],"additionalProperties":false}',
    'medium',
    '{"read_only":false}',
    1
),
(
    'tool_delete_file',
    'delete_file',
    'builtin',
    NULL,
    NULL,
    'Delete a file inside the assigned workspace (requires human approval).',
    '{"type":"object","properties":{"path":{"type":"string","minLength":1}},"required":["path"],"additionalProperties":false}',
    'high',
    '{"read_only":false}',
    1
),
(
    'tool_ask_user',
    'ask_user',
    'builtin',
    NULL,
    NULL,
    'Pause task execution in WAITING_FOR_INPUT to ask the user a clarifying question.',
    '{"type":"object","properties":{"question":{"type":"string","minLength":1},"choices":{"type":"array","items":{"type":"string"}}},"required":["question"],"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
),
(
    'tool_update_plan',
    'update_plan',
    'builtin',
    NULL,
    NULL,
    'Create or update the structured multi-step execution plan for the current task.',
    '{"type":"object","properties":{"steps":{"type":"array","minItems":1,"items":{"type":"object","properties":{"step_id":{"type":"string","minLength":1},"description":{"type":"string","minLength":1},"status":{"type":"string","enum":["pending","in_progress","completed","failed","skipped"]},"depends_on":{"type":"array","items":{"type":"string"}},"notes":{"type":"string"}},"required":["step_id","description","status"],"additionalProperties":false}}},"required":["steps"],"additionalProperties":false}',
    'low',
    '{"read_only":true}',
    1
);
