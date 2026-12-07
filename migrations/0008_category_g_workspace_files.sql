-- Craftoria Category G (Workspace & File Operations) Migration
-- Additive extensions over 0001_initial_schema.sql without altering existing definitions:
-- 1. Link artifacts optionally to session_id + descriptive metadata (`G5`, `FR-G5-001`).
-- 2. Extend checkpoints with operation, summary, status, rolled_back_at, and manifest_sha256 integrity (`G7`, `G8`).
-- 3. Add artifact & checkpoint query indexes (`G5`, `G7`, `G8`) and idempotency records.
-- 4. Seed built-in Category G tools (`G3` patch_file, `G4` git_*, `G5` save_artifact) and update built-in profiles (`I1`, `I2`).

ALTER TABLE artifacts ADD COLUMN session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL;
ALTER TABLE artifacts ADD COLUMN title TEXT;
ALTER TABLE artifacts ADD COLUMN description TEXT;

ALTER TABLE checkpoints ADD COLUMN operation TEXT NOT NULL DEFAULT 'edit';
ALTER TABLE checkpoints ADD COLUMN summary TEXT;
ALTER TABLE checkpoints ADD COLUMN status TEXT NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'rolled_back', 'corrupted'));
ALTER TABLE checkpoints ADD COLUMN rolled_back_at TEXT;
ALTER TABLE checkpoints ADD COLUMN manifest_sha256 TEXT;

CREATE INDEX IF NOT EXISTS idx_artifacts_task
    ON artifacts(task_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_artifacts_workspace
    ON artifacts(workspace_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_artifacts_session
    ON artifacts(session_id, created_at DESC)
    WHERE session_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_checkpoints_workspace_created
    ON checkpoints(workspace_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_checkpoints_task_created
    ON checkpoints(task_id, created_at DESC)
    WHERE task_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS workspace_idempotency_records (
    scope TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    status_code INTEGER NOT NULL,
    response_json TEXT NOT NULL CHECK (json_valid(response_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (scope, idempotency_key)
);

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_patch_file',
    'patch_file',
    'builtin',
    NULL,
    NULL,
    'Validate and atomically apply a unified diff or structured multi-file patch within workspace boundaries after creating a G7 checkpoint.',
    '{"type":"object","properties":{"path":{"type":"string","minLength":1},"patch":{"type":"string","minLength":1},"files":{"type":"array","minItems":1,"items":{"type":"object","properties":{"path":{"type":"string","minLength":1},"old_path":{"type":"string"},"operation":{"type":"string","enum":["modify","create","delete"]},"hunks":{"type":"array","items":{"type":"object","properties":{"old_start":{"type":"integer","minimum":0},"old_count":{"type":"integer","minimum":0},"new_start":{"type":"integer","minimum":0},"new_count":{"type":"integer","minimum":0},"lines":{"type":"array","items":{"type":"string"}}},"required":["lines"],"additionalProperties":false}}},"required":["path","hunks"],"additionalProperties":false}},"dry_run":{"type":"boolean"}},"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"filesystem","tags":["patch","diff","edit","workspace"]}',
    1
),
(
    'tool_git_status',
    'git_status',
    'builtin',
    NULL,
    NULL,
    'Inspect Git repository status, active branch, ahead/behind counts, staged/unstaged files, untracked files, and merge conflicts inside the workspace.',
    '{"type":"object","properties":{},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"git","tags":["git","status","vcs","workspace"]}',
    1
),
(
    'tool_git_diff',
    'git_diff',
    'builtin',
    NULL,
    NULL,
    'Inspect staged or unstaged Git diffs within workspace boundaries.',
    '{"type":"object","properties":{"staged":{"type":"boolean"},"paths":{"type":"array","items":{"type":"string"}}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"git","tags":["git","diff","vcs","workspace"]}',
    1
),
(
    'tool_git_log',
    'git_log',
    'builtin',
    NULL,
    NULL,
    'Inspect Git commit history inside the workspace repository.',
    '{"type":"object","properties":{"limit":{"type":"integer","minimum":1,"maximum":200},"branch":{"type":"string"},"path":{"type":"string"}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"git","tags":["git","log","history","vcs"]}',
    1
),
(
    'tool_git_branch',
    'git_branch',
    'builtin',
    NULL,
    NULL,
    'List, create, checkout, or delete local Git branches within the workspace repository (deletion requires I3 approval).',
    '{"type":"object","properties":{"action":{"type":"string","enum":["list","create","checkout","delete"]},"name":{"type":"string"},"start_point":{"type":"string"},"checkout":{"type":"boolean"},"force":{"type":"boolean"}},"required":["action"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"git","tags":["git","branch","vcs"]}',
    1
),
(
    'tool_git_stage',
    'git_stage',
    'builtin',
    NULL,
    NULL,
    'Stage workspace files for local Git commit.',
    '{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}},"all":{"type":"boolean"}},"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"git","tags":["git","stage","add","vcs"]}',
    1
),
(
    'tool_git_commit',
    'git_commit',
    'builtin',
    NULL,
    NULL,
    'Create a local Git commit from staged changes inside the workspace.',
    '{"type":"object","properties":{"message":{"type":"string","minLength":1},"author_name":{"type":"string"},"author_email":{"type":"string"}},"required":["message"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"git","tags":["git","commit","vcs"]}',
    1
),
(
    'tool_git_push',
    'git_push',
    'builtin',
    NULL,
    NULL,
    'Push local Git commits to a remote repository (always requires I3 human approval).',
    '{"type":"object","properties":{"remote":{"type":"string"},"branch":{"type":"string"},"force":{"type":"boolean"},"set_upstream":{"type":"boolean"}},"additionalProperties":false}',
    'high',
    '{"read_only":false,"untrusted_output":false,"category":"git","tags":["git","push","remote","vcs"]}',
    1
),
(
    'tool_git_reset',
    'git_reset',
    'builtin',
    NULL,
    NULL,
    'Reset Git index or working tree inside the workspace (destructive modes always require I3 human approval).',
    '{"type":"object","properties":{"mode":{"type":"string","enum":["soft","mixed","hard"]},"target":{"type":"string"}},"required":["mode"],"additionalProperties":false}',
    'high',
    '{"read_only":false,"untrusted_output":false,"category":"git","tags":["git","reset","vcs"]}',
    1
),
(
    'tool_save_artifact',
    'save_artifact',
    'builtin',
    NULL,
    NULL,
    'Persist and index a deliverable file into Craftoria Artifact Storage linked to the active task, session, and workspace (G5).',
    '{"type":"object","properties":{"filename":{"type":"string","minLength":1},"content":{"type":"string"},"source_workspace_path":{"type":"string"},"mime_type":{"type":"string"},"title":{"type":"string"},"description":{"type":"string"}},"required":["filename"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"artifacts","tags":["artifact","deliverable","export"]}',
    1
);

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","git_status","git_diff","git_log","ask_user","update_plan"],"deny":["terminal","process_spawn","process_list","process_output","process_input","process_kill","write_file","edit_file","patch_file","move_file","delete_file","git_branch","git_stage","git_commit","git_push","git_reset","save_artifact","web_fetch","web_search","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","plugin_exec","delegate_task","delegate_parallel","send_agent_message","list_subagents"]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_restricted' AND is_builtin = 1;

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","write_file","edit_file","patch_file","move_file","delete_file","git_status","git_diff","git_log","git_branch","git_stage","git_commit","git_push","git_reset","save_artifact","web_fetch","web_search","terminal","process_spawn","process_list","process_output","process_input","process_kill","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","discover_tools","skill_discover","skill_load","skill_unload","skill_read_resource","delegate_task","delegate_parallel","send_agent_message","list_subagents","ask_user","update_plan"],"deny":[]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_standard' AND is_builtin = 1;
