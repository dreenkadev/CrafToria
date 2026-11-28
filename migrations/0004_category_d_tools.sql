-- Craftoria Category D (Tool & Integration System) Migration
-- 1. Seed D2-D6 & D10 built-in tools cleanly with valid JSON Schemas (`M7`).
-- 2. Update built-in `Standard` and `Restricted` profiles with Category D tools (`SECURITY-ARCHITECTURE` §12-13).
-- 3. Add composite pagination and discovery indexes (`D10`, `D11`).

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","git_status","git_diff","ask_user","update_plan"],"deny":["terminal","process_spawn","process_list","process_output","process_input","process_kill","write_file","edit_file","patch_file","move_file","delete_file","web_fetch","web_search","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","plugin_exec"]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_restricted' AND is_builtin = 1;

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","write_file","edit_file","patch_file","move_file","delete_file","git_status","git_diff","git_commit","web_fetch","web_search","terminal","process_spawn","process_list","process_output","process_input","process_kill","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","discover_tools","skill_discover","skill_load","skill_unload","skill_read_resource","ask_user","update_plan"],"deny":[]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_standard' AND is_builtin = 1;

-- Enrich existing built-in tools with category/tags metadata & line-range support on read_file.
UPDATE tools
SET schema_json = '{"type":"object","properties":{"path":{"type":"string","minLength":1},"max_bytes":{"type":"integer","minimum":1,"maximum":1048576},"start_line":{"type":"integer","minimum":1},"end_line":{"type":"integer","minimum":1}},"required":["path"],"additionalProperties":false}',
    config_json = '{"read_only":true,"untrusted_output":false,"category":"filesystem","tags":["file","read","workspace"]}'
WHERE id = 'tool_read_file' AND source_type = 'builtin';

UPDATE tools
SET schema_json = '{"type":"object","properties":{"path":{"type":"string"},"recursive":{"type":"boolean"},"max_entries":{"type":"integer","minimum":1,"maximum":2000}},"additionalProperties":false}',
    config_json = '{"read_only":true,"untrusted_output":false,"category":"filesystem","tags":["directory","list","workspace"]}'
WHERE id = 'tool_list_dir' AND source_type = 'builtin';

UPDATE tools
SET config_json = '{"read_only":false,"untrusted_output":false,"category":"filesystem","tags":["file","write","workspace"]}'
WHERE id = 'tool_write_file' AND source_type = 'builtin';

UPDATE tools
SET config_json = '{"read_only":false,"untrusted_output":false,"category":"filesystem","tags":["file","delete","destructive","workspace"]}'
WHERE id = 'tool_delete_file' AND source_type = 'builtin';

UPDATE tools
SET config_json = '{"read_only":true,"untrusted_output":false,"category":"coordination","tags":["clarify","hitl","user"]}'
WHERE id = 'tool_ask_user' AND source_type = 'builtin';

UPDATE tools
SET config_json = '{"read_only":true,"untrusted_output":false,"category":"coordination","tags":["plan","steps","reasoning"]}'
WHERE id = 'tool_update_plan' AND source_type = 'builtin';

-- Seed D2, D3, D4, D5, D6, D10 built-in tools.
INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_edit_file',
    'edit_file',
    'builtin',
    NULL,
    NULL,
    'Edit a UTF-8 file inside the assigned workspace by replacing an exact target snippet.',
    '{"type":"object","properties":{"path":{"type":"string","minLength":1},"target":{"type":"string","minLength":1},"replacement":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","target","replacement"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"filesystem","tags":["file","edit","patch","workspace"]}',
    1
),
(
    'tool_search_files',
    'search_files',
    'builtin',
    NULL,
    NULL,
    'Search text or regex patterns across UTF-8 files inside the assigned workspace.',
    '{"type":"object","properties":{"query":{"type":"string","minLength":1},"path":{"type":"string"},"regex":{"type":"boolean"},"case_sensitive":{"type":"boolean"},"max_results":{"type":"integer","minimum":1,"maximum":500}},"required":["query"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"filesystem","tags":["search","grep","find","workspace"]}',
    1
),
(
    'tool_move_file',
    'move_file',
    'builtin',
    NULL,
    NULL,
    'Move or rename a file or directory within the assigned workspace boundaries.',
    '{"type":"object","properties":{"source_path":{"type":"string","minLength":1},"destination_path":{"type":"string","minLength":1},"overwrite":{"type":"boolean"}},"required":["source_path","destination_path"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"filesystem","tags":["file","move","rename","workspace"]}',
    1
),
(
    'tool_terminal',
    'terminal',
    'builtin',
    NULL,
    NULL,
    'Execute a command inside the assigned workspace with stripped environment variables and timeout enforcement.',
    '{"type":"object","properties":{"command":{"type":"string","minLength":1},"args":{"type":"array","items":{"type":"string"}},"cwd":{"type":"string"},"timeout_secs":{"type":"integer","minimum":1,"maximum":900},"env_passthrough":{"type":"array","items":{"type":"string"}}},"required":["command"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"terminal","tags":["shell","command","exec","build","test"]}',
    1
),
(
    'tool_process_spawn',
    'process_spawn',
    'builtin',
    NULL,
    NULL,
    'Spawn a tracked background child process inside the assigned workspace with stripped environment variables.',
    '{"type":"object","properties":{"command":{"type":"string","minLength":1},"args":{"type":"array","items":{"type":"string"}},"cwd":{"type":"string"},"env_passthrough":{"type":"array","items":{"type":"string"}}},"required":["command"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"process","tags":["process","spawn","background"]}',
    1
),
(
    'tool_process_list',
    'process_list',
    'builtin',
    NULL,
    NULL,
    'List tracked child processes for the current task or workspace.',
    '{"type":"object","properties":{"include_finished":{"type":"boolean"}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"process","tags":["process","list","status"]}',
    1
),
(
    'tool_process_output',
    'process_output',
    'builtin',
    NULL,
    NULL,
    'Inspect captured stdout, stderr, status, and exit code of a tracked process.',
    '{"type":"object","properties":{"process_id":{"type":"string","minLength":1},"tail_bytes":{"type":"integer","minimum":1,"maximum":1048576}},"required":["process_id"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"process","tags":["process","logs","stdout","stderr"]}',
    1
),
(
    'tool_process_input',
    'process_input',
    'builtin',
    NULL,
    NULL,
    'Send UTF-8 input to stdin of a running tracked background process.',
    '{"type":"object","properties":{"process_id":{"type":"string","minLength":1},"input":{"type":"string"},"append_newline":{"type":"boolean"}},"required":["process_id","input"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"process","tags":["process","stdin","input"]}',
    1
),
(
    'tool_process_kill',
    'process_kill',
    'builtin',
    NULL,
    NULL,
    'Terminate a running tracked child process and its process group.',
    '{"type":"object","properties":{"process_id":{"type":"string","minLength":1},"force":{"type":"boolean"}},"required":["process_id"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"process","tags":["process","kill","terminate"]}',
    1
),
(
    'tool_web_fetch',
    'web_fetch',
    'builtin',
    NULL,
    NULL,
    'Fetch and extract readable text from an HTTP/HTTPS URL with post-DNS SSRF protection and untrusted delimiting.',
    '{"type":"object","properties":{"url":{"type":"string","minLength":1},"max_bytes":{"type":"integer","minimum":256,"maximum":2097152},"timeout_secs":{"type":"integer","minimum":1,"maximum":120}},"required":["url"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true,"category":"web","tags":["web","http","fetch","url"]}',
    1
),
(
    'tool_web_search',
    'web_search',
    'builtin',
    NULL,
    NULL,
    'Search the web using the configured search provider and return structured untrusted results.',
    '{"type":"object","properties":{"query":{"type":"string","minLength":1},"max_results":{"type":"integer","minimum":1,"maximum":20}},"required":["query"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true,"category":"web","tags":["web","search","query"]}',
    1
),
(
    'tool_browser_navigate',
    'browser_navigate',
    'builtin',
    NULL,
    NULL,
    'Navigate an isolated headless browser session to an HTTP/HTTPS URL with SSRF protection.',
    '{"type":"object","properties":{"url":{"type":"string","minLength":1},"session_id":{"type":"string"},"capture_screenshot":{"type":"boolean"},"wait_ms":{"type":"integer","minimum":0,"maximum":30000}},"required":["url"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":true,"category":"browser","tags":["browser","navigate","dom"]}',
    1
),
(
    'tool_browser_interact',
    'browser_interact',
    'builtin',
    NULL,
    NULL,
    'Interact with a page element in an isolated browser session (click, type, or submit form).',
    '{"type":"object","properties":{"session_id":{"type":"string","minLength":1},"action":{"type":"string","enum":["click","type","submit"]},"selector":{"type":"string","minLength":1},"text":{"type":"string"},"is_sensitive":{"type":"boolean"}},"required":["session_id","action","selector"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":true,"category":"browser","tags":["browser","click","type","form"]}',
    1
),
(
    'tool_browser_extract',
    'browser_extract',
    'builtin',
    NULL,
    NULL,
    'Extract DOM text or selector contents from an active isolated browser session.',
    '{"type":"object","properties":{"session_id":{"type":"string","minLength":1},"selector":{"type":"string"}},"required":["session_id"],"additionalProperties":false}',
    'medium',
    '{"read_only":true,"untrusted_output":true,"category":"browser","tags":["browser","dom","extract"]}',
    1
),
(
    'tool_browser_screenshot',
    'browser_screenshot',
    'builtin',
    NULL,
    NULL,
    'Capture a PNG screenshot from an isolated browser session and store it as a task artifact.',
    '{"type":"object","properties":{"session_id":{"type":"string"},"url":{"type":"string"},"filename":{"type":"string"}},"additionalProperties":false}',
    'medium',
    '{"read_only":true,"untrusted_output":true,"category":"browser","tags":["browser","screenshot","artifact"]}',
    1
),
(
    'tool_browser_close',
    'browser_close',
    'builtin',
    NULL,
    NULL,
    'Close an isolated browser session and release its temporary profile and process resources.',
    '{"type":"object","properties":{"session_id":{"type":"string","minLength":1}},"required":["session_id"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"browser","tags":["browser","close","cleanup"]}',
    1
),
(
    'tool_discover_tools',
    'discover_tools',
    'builtin',
    NULL,
    NULL,
    'Search and filter permitted tools in the Tool Registry by keyword, category, or source type.',
    '{"type":"object","properties":{"query":{"type":"string"},"category":{"type":"string"},"source_type":{"type":"string","enum":["builtin","custom","mcp","plugin"]},"include_schema":{"type":"boolean"}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":false,"category":"discovery","tags":["tools","discovery","schema"]}',
    1
);

CREATE INDEX IF NOT EXISTS idx_tool_executions_created_id
    ON tool_executions(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_tools_source_enabled
    ON tools(source_type, enabled, name ASC);
