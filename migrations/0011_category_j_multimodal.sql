-- Craftoria Category J (Multimodal: J1-J7) Migration
-- 1. Extend models table with explicit capability flags for image generation (J3), STT (J5), and TTS (J6).
-- 2. Seed built-in Category J multimodal tools (analyze_image, generate_image, transcribe_audio, text_to_speech, process_document).
-- 3. Update built-in prof_restricted and prof_standard profiles while preserving all prior tools and custom profiles.
-- 4. Add multimodal model capability lookup index.

ALTER TABLE models ADD COLUMN supports_image_generation INTEGER NOT NULL DEFAULT 0 CHECK (supports_image_generation IN (0, 1));
ALTER TABLE models ADD COLUMN supports_stt INTEGER NOT NULL DEFAULT 0 CHECK (supports_stt IN (0, 1));
ALTER TABLE models ADD COLUMN supports_tts INTEGER NOT NULL DEFAULT 0 CHECK (supports_tts IN (0, 1));

CREATE INDEX IF NOT EXISTS idx_models_multimodal_caps
    ON models(enabled, supports_vision, supports_audio, supports_image_generation, supports_stt, supports_tts);

INSERT OR IGNORE INTO tools (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled)
VALUES
(
    'tool_analyze_image',
    'analyze_image',
    'builtin',
    NULL,
    NULL,
    'Inspect and analyze an image from the workspace or Artifact Storage (including browser screenshots) using a vision-capable AI model (J2).',
    '{"type":"object","properties":{"prompt":{"type":"string","minLength":1},"workspace_path":{"type":"string","minLength":1},"artifact_id":{"type":"string","minLength":1},"model_id":{"type":"string","minLength":1},"untrusted":{"type":"boolean"}},"required":["prompt"],"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true,"category":"multimodal","tags":["vision","image","ocr","screenshot","multimodal"]}',
    1
),
(
    'tool_generate_image',
    'generate_image',
    'builtin',
    NULL,
    NULL,
    'Generate an image from a text prompt using a compatible provider and persist it into Artifact Storage (J3, G5).',
    '{"type":"object","properties":{"prompt":{"type":"string","minLength":1},"size":{"type":"string"},"style":{"type":"string"},"filename":{"type":"string"},"model_id":{"type":"string"},"title":{"type":"string"},"description":{"type":"string"}},"required":["prompt"],"additionalProperties":false}',
    'medium',
    '{"read_only":false,"untrusted_output":false,"category":"multimodal","tags":["image","generation","artifact","multimodal"]}',
    1
),
(
    'tool_transcribe_audio',
    'transcribe_audio',
    'builtin',
    NULL,
    NULL,
    'Transcribe spoken audio (WAV, OGG, MP3, M4A) from a workspace path or Artifact Storage using a configured Speech-to-Text provider (J4, J5).',
    '{"type":"object","properties":{"workspace_path":{"type":"string","minLength":1},"artifact_id":{"type":"string","minLength":1},"language":{"type":"string"},"prompt":{"type":"string"},"model_id":{"type":"string"}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true,"category":"multimodal","tags":["audio","stt","transcription","multimodal"]}',
    1
),
(
    'tool_text_to_speech',
    'text_to_speech',
    'builtin',
    NULL,
    NULL,
    'Synthesize text into spoken audio (MP3, WAV, OGG) using a configured TTS provider and save it in Artifact Storage (J6, G5).',
    '{"type":"object","properties":{"text":{"type":"string","minLength":1},"voice":{"type":"string"},"format":{"type":"string","enum":["mp3","wav","ogg"]},"filename":{"type":"string"},"model_id":{"type":"string"},"title":{"type":"string"}},"required":["text"],"additionalProperties":false}',
    'low',
    '{"read_only":false,"untrusted_output":false,"category":"multimodal","tags":["audio","tts","speech","artifact","multimodal"]}',
    1
),
(
    'tool_process_document',
    'process_document',
    'builtin',
    NULL,
    NULL,
    'Safely extract bounded structured text, tables, and metadata from PDF, DOCX, CSV, JSON, Markdown, or plain text documents inside the workspace or Artifact Storage (J7).',
    '{"type":"object","properties":{"workspace_path":{"type":"string","minLength":1},"artifact_id":{"type":"string","minLength":1},"max_chars":{"type":"integer","minimum":64,"maximum":500000},"max_pages":{"type":"integer","minimum":1,"maximum":500}},"additionalProperties":false}',
    'low',
    '{"read_only":true,"untrusted_output":true,"category":"multimodal","tags":["document","pdf","csv","docx","markdown","multimodal"]}',
    1
);

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","git_status","git_diff","git_log","process_document","ask_user","update_plan"],"deny":["terminal","process_spawn","process_list","process_output","process_input","process_kill","write_file","edit_file","patch_file","move_file","delete_file","git_branch","git_stage","git_commit","git_push","git_reset","save_artifact","web_fetch","web_search","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","analyze_image","generate_image","transcribe_audio","text_to_speech","plugin_exec","delegate_task","delegate_parallel","send_agent_message","list_subagents"]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_restricted' AND is_builtin = 1;

UPDATE permission_profiles
SET rules_json = '{"allow":["read_file","list_dir","search_files","write_file","edit_file","patch_file","move_file","delete_file","git_status","git_diff","git_log","git_branch","git_stage","git_commit","git_push","git_reset","save_artifact","web_fetch","web_search","terminal","process_spawn","process_list","process_output","process_input","process_kill","browser_navigate","browser_interact","browser_extract","browser_screenshot","browser_close","discover_tools","skill_discover","skill_load","skill_unload","skill_read_resource","delegate_task","delegate_parallel","send_agent_message","list_subagents","analyze_image","generate_image","transcribe_audio","text_to_speech","process_document","ask_user","update_plan"],"deny":[]}',
    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE id = 'prof_standard' AND is_builtin = 1;
