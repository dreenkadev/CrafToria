-- Craftoria Category E (Multi-Agent System) Migration
-- 1. Additive `allowed_tools_json` column on `agent_roles` (`FR-E4-002`).
-- 2. Seed additional built-in roles (`Tester`, `Reviewer`) and default `Main Agent` (`E4`, `E5`).
-- 3. Seed built-in multi-agent orchestration tools (`delegate_task`, `delegate_parallel`, `send_agent_message`, `list_subagents`)
--    and update `prof_standard` / `prof_restricted` rules cleanly.
-- 4. Create `agent_messages` table (`E6`) and multi-agent lineage/lookup indexes (`E9`).

ALTER TABLE agent_roles
    ADD COLUMN allowed_tools_json TEXT DEFAULT NULL
    CHECK (allowed_tools_json IS NULL OR json_valid(allowed_tools_json));

INSERT OR IGNORE INTO agent_roles (id, name, description, system_prompt, default_model_id, default_profile_id, is_builtin, allowed_tools_json)
VALUES
(
    'role_tester',
    'Tester',
    'Verification and QA agent focused on running tests and reporting failures accurately.',
    'You are a Craftoria Tester agent. Verify behavior through real workspace inspections and test commands without fabricating results.',
    NULL,
    'prof_standard',
    1,
    NULL
),
(
    'role_reviewer',
    'Reviewer',
    'Read-only code and security review agent.',
    'You are a Craftoria Reviewer agent. Inspect code, diffs, and logs carefully for bugs, security issues, and spec compliance without mutating files.',
    NULL,
    'prof_restricted',
    1,
    '["read_file","list_dir","search_files","git_status","git_diff","ask_user","update_plan"]'
);

INSERT OR IGNORE INTO agents (id, name, role_id, workspace_id, permission_profile_id, preferred_model_id, config_json, status, enabled)
VALUES
(
    'ag_main',
    'Main Agent',
    'role_main',
    NULL,
    'prof_standard',
    NULL,
    '{"is_default_main":true}',
    'idle',
    1
);

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_delegate_task',
    'delegate_task',
    'builtin',
    NULL,
    NULL,
    'Delegate a scoped sub-task to a specialized subagent role with isolated context and non-escalating permissions (E1).',
    '{"type":"object","properties":{"role_id":{"type":"string","minLength":1},"brief":{"type":"string","minLength":1},"workspace_id":{"type":"string"},"permission_profile_id":{"type":"string"},"model_id":{"type":"string"},"wait":{"type":"boolean"},"read_only":{"type":"boolean"},"file_scope":{"type":"array","items":{"type":"string"}},"max_iterations":{"type":"integer","minimum":1,"maximum":50}},"required":["role_id","brief"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"multi_agent","tags":["subagent","delegate","orchestration"]}',
    1
),
(
    'tool_delegate_parallel',
    'delegate_parallel',
    'builtin',
    NULL,
    NULL,
    'Execute multiple independent subagent tasks concurrently on Tokio and aggregate results including partial failures (E2, E8).',
    '{"type":"object","properties":{"tasks":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","properties":{"role_id":{"type":"string","minLength":1},"brief":{"type":"string","minLength":1},"workspace_id":{"type":"string"},"permission_profile_id":{"type":"string"},"model_id":{"type":"string"},"read_only":{"type":"boolean"},"file_scope":{"type":"array","items":{"type":"string"}},"max_iterations":{"type":"integer","minimum":1,"maximum":50}},"required":["role_id","brief"],"additionalProperties":false}},"fail_fast":{"type":"boolean"}},"required":["tasks"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"multi_agent","tags":["subagent","parallel","aggregation"]}',
    1
),
(
    'tool_send_agent_message',
    'send_agent_message',
    'builtin',
    NULL,
    NULL,
    'Send a structured, backend-mediated message between an authorized parent agent and child subagent run (E6).',
    '{"type":"object","properties":{"target_run_id":{"type":"string","minLength":1},"message_type":{"type":"string","enum":["brief","status_update","clarification","report"]},"content":{"type":"string","minLength":1},"causation_id":{"type":"string"}},"required":["target_run_id","content"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"multi_agent","tags":["subagent","communication","message"]}',
    1
),
(
    'tool_list_subagents',
    'list_subagents',
    'builtin',
    NULL,
    NULL,
    'Inspect child subagent runs, lineage, statuses, and rolled-up token usage for the current task (E9).',
    '{"type":"object","properties":{"include_descendants":{"type":"boolean"}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"multi_agent","tags":["subagent","lineage","status"]}',
    1
);

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","git_status","git_diff","ask_user","update_plan"],"deny":["terminal","process_spawn","process_list","process_output","process_input","process_kill","write_file","edit_file","patch_file","move_file","delete_file","web_fetch","web_search","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","plugin_exec","delegate_task","delegate_parallel","send_agent_message","list_subagents"]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_restricted' AND is_builtin = 1;

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","write_file","edit_file","patch_file","move_file","delete_file","git_status","git_diff","git_commit","web_fetch","web_search","terminal","process_spawn","process_list","process_output","process_input","process_kill","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","discover_tools","skill_discover","skill_load","skill_unload","skill_read_resource","delegate_task","delegate_parallel","send_agent_message","list_subagents","ask_user","update_plan"],"deny":[]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_standard' AND is_builtin = 1;

CREATE TABLE IF NOT EXISTS agent_messages (
    id TEXT PRIMARY KEY,
    parent_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    subagent_run_id TEXT REFERENCES subagent_runs(id) ON DELETE CASCADE,
    from_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    to_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    direction TEXT NOT NULL CHECK (direction IN ('parent_to_child', 'child_to_parent', 'clarification', 'status_update')),
    message_type TEXT NOT NULL CHECK (message_type IN ('brief', 'status_update', 'clarification', 'report', 'error')),
    content_redacted TEXT NOT NULL,
    is_untrusted INTEGER NOT NULL DEFAULT 0 CHECK (is_untrusted IN (0, 1)),
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_subagent_runs_child
    ON subagent_runs(child_agent_id);

CREATE INDEX IF NOT EXISTS idx_subagent_runs_corr
    ON subagent_runs(root_correlation_id);

CREATE INDEX IF NOT EXISTS idx_agent_messages_corr
    ON agent_messages(correlation_id, created_at);

CREATE INDEX IF NOT EXISTS idx_agent_messages_run
    ON agent_messages(subagent_run_id, created_at);

CREATE INDEX IF NOT EXISTS idx_agent_messages_parent_task
    ON agent_messages(parent_task_id, created_at);
