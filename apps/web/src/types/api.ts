export interface ApiMeta {
  request_id: string;
  timestamp: string;
  next_cursor?: string;
}

export interface ApiEnvelope<T> {
  data: T;
  meta: ApiMeta;
}

export interface ApiErrorBody {
  code: string;
  message: string;
  retryable: boolean;
  details: Record<string, unknown>;
  request_id: string;
}

export interface AuthStatus {
  require_auth: boolean;
  deployment_mode: 'local' | 'cloud';
  owner_initialized: boolean;
}

export interface AuthPrincipalInfo {
  user_id: string;
  username: string;
  device: DeviceRecord | null;
  auth_session_id: string | null;
  scopes: string[];
}

export interface DeviceRecord {
  id: string;
  user_id: string;
  name: string;
  device_type: 'browser' | 'cli' | 'mobile' | 'api_client';
  scopes: string[];
  user_agent: string | null;
  last_seen_at: string | null;
  revoked_at: string | null;
  created_at: string;
}

export interface IssuedDeviceSession {
  token?: string;
  token_type: string;
  expires_at: string;
  device: DeviceRecord;
  auth_session_id: string;
}

export interface PairingCodeIssued {
  id: string;
  code: string;
  device_name: string;
  device_type: 'browser' | 'cli' | 'mobile' | 'api_client';
  scopes: string[];
  expires_at: string;
}

export interface AgentRecord {
  id: string;
  name: string;
  role_id: string;
  workspace_id: string | null;
  permission_profile_id: string;
  preferred_model_id: string | null;
  status: 'idle' | 'running' | 'paused' | 'waiting' | 'failed' | 'disabled';
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface SessionRecord {
  id: string;
  title: string | null;
  agent_id: string;
  workspace_id: string | null;
  compaction_summary: string | null;
  status: 'active' | 'paused' | 'archived';
  created_at: string;
  updated_at: string;
}

export interface MessageRecord {
  id: string;
  session_id: string;
  task_id: string | null;
  seq_no: number;
  role: 'user' | 'assistant' | 'system' | 'tool';
  content_redacted: string;
  attachments_json?: Record<string, unknown> | null;
  metadata_json?: Record<string, unknown> | null;
  created_at: string;
}

export interface TaskRecord {
  id: string;
  session_id: string | null;
  agent_id: string;
  workspace_id: string | null;
  status:
    | 'CREATED'
    | 'PLANNING'
    | 'RUNNING'
    | 'AWAITING_APPROVAL'
    | 'WAITING_FOR_INPUT'
    | 'PAUSED'
    | 'COMPLETED'
    | 'FAILED'
    | 'CANCELLED';
  prompt_redacted: string;
  result_summary: string | null;
  iteration_count: number;
  correlation_id: string;
  created_at: string;
  updated_at: string;
  completed_at: string | null;
}

export interface TaskEventRecord {
  id: string;
  task_id: string;
  seq_no: number;
  event_type: string;
  from_status: string | null;
  to_status: string | null;
  payload_json: string;
  correlation_id: string;
  created_at: string;
}

export interface ApprovalRecord {
  id: string;
  task_id: string;
  tool_execution_id: string | null;
  action_type: string;
  risk_tier: 'medium' | 'high' | string;
  summary: string;
  payload_redacted_json: Record<string, unknown>;
  status: 'pending' | 'approved' | 'denied' | 'expired' | 'cancelled';
  decision_note: string | null;
  decided_at: string | null;
  created_at: string;
}

export interface WorkspaceRecord {
  id: string;
  name: string;
  root_path: string;
  description: string | null;
  default_profile_id: string | null;
  accessible: boolean;
  created_at: string;
  updated_at: string;
}

export interface WorkspaceFileEntry {
  path: string;
  name: string;
  is_dir: boolean;
  size_bytes: number;
}

export interface ArtifactRecord {
  id: string;
  task_id: string | null;
  session_id: string | null;
  workspace_id: string | null;
  filename: string;
  mime_type: string;
  size_bytes: number;
  checksum_sha256: string;
  version: number;
  title: string | null;
  description: string | null;
  file_exists: boolean;
  created_at: string;
}

export interface ProviderRecord {
  id: string;
  name: string;
  provider_type: 'openai' | 'anthropic' | 'openai_compatible' | 'ollama' | 'custom';
  base_url: string | null;
  enabled: boolean;
  health_status: string;
}

export interface ModelRecord {
  id: string;
  provider_id: string;
  model_name: string;
  display_name: string | null;
  context_window: number;
  supports_streaming: boolean;
  supports_tools: boolean;
  supports_vision: boolean;
  enabled: boolean;
}

export interface ChannelConnectionRecord {
  id: string;
  channel_type: 'telegram' | 'discord' | 'whatsapp';
  name: string | null;
  external_chat_id: string;
  session_id: string | null;
  default_agent_id: string | null;
  masked_secret_preview: string | null;
  masked_webhook_secret_preview: string | null;
  allowlist: string[];
  config: {
    mode: 'webhook' | 'polling' | 'gateway';
    api_base_url?: string | null;
    gateway_url?: string | null;
    discord_public_key_hex?: string | null;
    whatsapp_phone_number_id?: string | null;
    allowed_guild_channel_ids?: string[];
  };
  enabled: boolean;
  health_status: string;
  last_error: string | null;
  last_activity_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface NotificationRecord {
  id: string;
  category: 'task' | 'approval' | 'input' | 'system' | 'budget';
  severity: 'info' | 'warning' | 'error';
  title: string;
  body: string;
  target_ref: string | null;
  action_url: string | null;
  read_at: string | null;
  created_at: string;
}

export interface NotificationPreferences {
  quiet_mode: boolean;
  min_severity: 'info' | 'warning' | 'error';
  muted_categories: string[];
  channel_forwarding_enabled: boolean;
  channel_min_severity: 'info' | 'warning' | 'error';
  forward_categories: string[];
  dedup_window_secs: number;
}

export interface SystemStatus {
  version: string;
  overall_status?: 'healthy' | 'degraded' | 'unhealthy' | string;
  degraded_components?: string[];
  checked_at?: string;
  uptime_sec: number;
  database: string;
  write_queue_depth: number;
  active_tasks: number;
  active_subagents: number;
  active_processes: number;
  active_browser_sessions: number;
  ws_clients?: number;
  process_memory_rss_bytes?: number | null;
  recent_errors_1h?: number;
  active_scheduled_jobs: number;
  unread_notifications: number;
  providers: Array<{ id: string; name: string; provider_type: string; health: string; enabled: boolean }>;
  mcp_servers: Array<{ id: string; name: string; transport_type: string; trust_approved: boolean; health: string; enabled: boolean }>;
  channels: Array<{ id: string; channel_type: string; name: string | null; enabled: boolean; health_status: string }>;
}

export interface RuntimeMetricsSnapshot {
  active_tasks: number;
  running_tasks_db: number;
  paused_or_waiting_tasks: number;
  active_subagents: number;
  active_processes: number;
  active_browser_sessions: number;
  ws_clients: number;
  write_queue_depth: number;
  event_bus_subscribers: number;
  recent_errors_1h: number;
  uptime_sec: number;
  process_memory_rss_bytes: number | null;
  cpu_cores: number | null;
  collected_at: string;
}

export interface UsageBreakdownItem {
  id: string;
  label: string;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  estimated_cost_micro_usd: number;
  call_count: number;
}

export interface UsageRecordView {
  id: string;
  task_id: string | null;
  session_id: string | null;
  agent_id: string | null;
  provider_id: string | null;
  model_id: string | null;
  model_name: string | null;
  input_tokens: number;
  output_tokens: number;
  estimated_cost_micro_usd: number;
  is_estimated: boolean;
  created_at: string;
}

export interface UsageReport {
  total_input_tokens: number;
  total_output_tokens: number;
  total_tokens: number;
  estimated_cost_micro_usd: number;
  record_count: number;
  estimated_record_count: number;
  by_provider: UsageBreakdownItem[];
  by_model: UsageBreakdownItem[];
  by_agent: UsageBreakdownItem[];
  records: UsageRecordView[];
}

export interface StructuredLogEntry {
  id: string;
  timestamp: string;
  level: string;
  target: string;
  task_id: string | null;
  correlation_id: string | null;
  agent_id: string | null;
  message: string;
  fields_json: Record<string, unknown>;
}

export interface ErrorRecordView {
  id: string;
  fingerprint: string;
  category: string;
  subcategory: string;
  error_code: string;
  severity: string;
  message_redacted: string;
  recovery_action: string;
  task_id: string | null;
  agent_id: string | null;
  session_id: string | null;
  provider_id: string | null;
  model_id: string | null;
  tool_name: string | null;
  correlation_id: string | null;
  causation_id: string | null;
  context_redacted_json: Record<string, unknown>;
  created_at: string;
}

export interface ErrorGroupSummary {
  fingerprint: string;
  category: string;
  subcategory: string;
  error_code: string;
  severity: string;
  recovery_action: string;
  occurrences: number;
  latest_message_redacted: string;
  last_seen_at: string;
  sample_task_id: string | null;
  sample_correlation_id: string | null;
}

export interface ToolExecutionLogEntry {
  id: string;
  task_id: string;
  agent_id: string;
  tool_id: string;
  tool_name: string;
  args_redacted_json: unknown;
  output_redacted: string | null;
  error_text: string | null;
  status: string;
  duration_ms: number | null;
  correlation_id: string;
  created_at: string;
}

export interface TraceSpanRecord {
  id: string;
  correlation_id: string;
  causation_id: string | null;
  parent_span_id: string | null;
  task_id: string | null;
  agent_id: string | null;
  span_name: string;
  span_kind: string;
  status: string;
  started_at: string;
  ended_at: string;
  duration_ms: number;
  attributes_redacted_json: Record<string, unknown>;
}

export interface TraceSummaryItem {
  task_id: string;
  agent_id: string;
  session_id: string | null;
  status: string;
  correlation_id: string;
  prompt_redacted: string;
  event_count: number;
  span_count: number;
  tool_count: number;
  subagent_count: number;
  error_count: number;
  total_tokens: number;
  total_cost_micro_usd: number;
  created_at: string;
  updated_at: string;
  completed_at: string | null;
}

export interface TraceTimelineItem {
  timestamp: string;
  source: string;
  kind: string;
  status: string;
  task_id: string | null;
  correlation_id: string;
  duration_ms: number | null;
  summary: string;
  details: unknown;
}

export interface TaskTraceReport {
  task: TaskRecord;
  root_correlation_id: string;
  related_task_ids: string[];
  subagent_runs: Array<Record<string, unknown>>;
  spans: TraceSpanRecord[];
  events: TaskEventRecord[];
  tool_executions: ToolExecutionLogEntry[];
  errors: ErrorRecordView[];
  usage_rollup: {
    task_id: string;
    direct_input_tokens: number;
    direct_output_tokens: number;
    direct_cost_micro_usd: number;
    subagent_input_tokens: number;
    subagent_output_tokens: number;
    subagent_cost_micro_usd: number;
    total_input_tokens: number;
    total_output_tokens: number;
    total_cost_micro_usd: number;
  };
  usage_records: UsageRecordView[];
  system_events: Array<Record<string, unknown>>;
  logs: StructuredLogEntry[];
  timeline: TraceTimelineItem[];
}

export interface WsServerEnvelope {
  id: string;
  protocol_version: number;
  type: 'event' | 'error' | 'pong';
  event: string;
  timestamp: string;
  correlation_id: string;
  sequence: number;
  payload: Record<string, unknown>;
}

export interface SystemConfigSnapshot {
  deployment_mode: 'local' | 'cloud' | string;
  ui_mode: 'beginner' | 'advanced' | string;
  default_risk_policy: 'auto_low' | 'ask_medium' | 'ask_all' | 'deny_all' | string;
  animations_enabled: boolean;
  config: Record<string, unknown>;
  settings: Record<string, unknown>;
  openai_compatible: {
    enabled: boolean;
    models_endpoint: string;
    chat_completions_endpoint: string;
  };
}

export interface PluginRecord {
  id: string;
  name: string;
  version: string;
  sdk_version: string;
  manifest: {
    name: string;
    version: string;
    sdk_version: string;
    description: string;
    permissions: string[];
    runtime: Record<string, unknown>;
    tools: Array<Record<string, unknown>>;
  };
  lifecycle_state: 'installed' | 'validated' | 'active' | 'disabled' | 'failed' | 'removed' | string;
  approval_status: 'pending' | 'approved' | 'rejected' | string;
  approved_permissions: string[];
  validation_errors?: unknown;
  last_error?: string | null;
  enabled: boolean;
  installed_at: string;
  updated_at: string;
}

export interface PortableBundle {
  bundle_kind: string;
  bundle_version: string;
  craftoria_version: string;
  exported_at: string;
  checksum_sha256: string;
  permission_profiles: Array<Record<string, unknown>>;
  agent_roles: Array<Record<string, unknown>>;
  agents: Array<Record<string, unknown>>;
  skills: Array<Record<string, unknown>>;
  workflows: Array<Record<string, unknown>>;
  settings: Array<{ key: string; value: unknown }>;
}

export interface SdkContractsInfo {
  current_sdk_version: string;
  supported_sdk_versions: string[];
  permission_taxonomy: string[];
  runtime_types: string[];
  risk_tiers: string[];
  provider_adapter_capabilities: string[];
  reserved_builtin_tool_count: number;
  docs_path: string;
}

export interface GoalProgressSummary {
  total_tasks: number;
  completed_tasks: number;
  failed_tasks: number;
  cancelled_tasks: number;
  blocked_or_waiting_tasks: number;
  running_tasks: number;
  pending_tasks: number;
  progress_percent: number;
  has_failures: boolean;
  is_blocked: boolean;
}

export interface GoalTaskSummary {
  id: string;
  agent_id: string;
  prompt_redacted: string;
  status: string;
  result_summary: string | null;
  updated_at: string;
}

export interface GoalRecord {
  id: string;
  workspace_id: string | null;
  title: string;
  description: string | null;
  priority: number;
  status: 'active' | 'paused' | 'completed' | 'cancelled';
  progress: GoalProgressSummary;
  tasks: GoalTaskSummary[];
  created_at: string;
  updated_at: string;
}

export interface BatchRecord {
  id: string;
  name: string | null;
  agent_id: string | null;
  workspace_id: string | null;
  total_items: number;
  succeeded_items: number;
  failed_items: number;
  pending_items: number;
  fail_fast: boolean;
  concurrency_limit: number;
  max_retries: number;
  paused_reason: string | null;
  status: 'running' | 'paused' | 'completed' | 'failed' | 'cancelled';
  created_at: string;
  completed_at: string | null;
}

export interface WorkflowRecord {
  id: string;
  name: string;
  version: number;
  description: string | null;
  definition_json: { steps: Array<Record<string, unknown>> };
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface WorkflowRunRecord {
  id: string;
  workflow_id: string;
  trigger_source: string;
  status: string;
  step_states_json: Record<string, Record<string, unknown>>;
  inputs_json: Record<string, unknown>;
  outputs_json: Record<string, unknown>;
  error_json: Record<string, unknown> | null;
  pending_approval_id: string | null;
  correlation_id: string;
  started_at: string;
  completed_at: string | null;
}

export interface DataExportOutcome {
  format: 'json' | 'csv' | 'markdown';
  entities: string[];
  row_counts: Record<string, number>;
  total_rows: number;
  body: string;
  generated_at: string;
}

export interface BackupRecordRow {
  id: string;
  label: string | null;
  archive_path: string;
  checksum_sha256: string;
  craftoria_version: string;
  schema_version: number;
  includes_secrets_encrypted: boolean;
  components: string[];
  status: 'created' | 'verified' | 'restored' | 'failed';
  created_at: string;
}
