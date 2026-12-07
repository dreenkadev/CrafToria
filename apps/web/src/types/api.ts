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
  uptime_sec: number;
  database: string;
  write_queue_depth: number;
  active_tasks: number;
  active_subagents: number;
  active_processes: number;
  active_browser_sessions: number;
  active_scheduled_jobs: number;
  unread_notifications: number;
  providers: Array<{ id: string; name: string; provider_type: string; health: string; enabled: boolean }>;
  mcp_servers: Array<{ id: string; name: string; transport_type: string; trust_approved: boolean; health: string; enabled: boolean }>;
  channels: Array<{ id: string; channel_type: string; name: string | null; enabled: boolean; health_status: string }>;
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
