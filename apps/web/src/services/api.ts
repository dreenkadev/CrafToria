import type {
  AgentRecord,
  ApiEnvelope,
  ApiErrorBody,
  ApprovalRecord,
  ArtifactRecord,
  AuthPrincipalInfo,
  AuthStatus,
  BackupRecordRow,
  BatchRecord,
  ChannelConnectionRecord,
  DataExportOutcome,
  DeviceRecord,
  ErrorGroupSummary,
  ErrorRecordView,
  GoalRecord,
  IssuedDeviceSession,
  MessageRecord,
  ModelRecord,
  NotificationPreferences,
  NotificationRecord,
  PairingCodeIssued,
  PluginRecord,
  PortableBundle,
  ProviderRecord,
  RuntimeMetricsSnapshot,
  SdkContractsInfo,
  SessionRecord,
  StructuredLogEntry,
  SystemConfigSnapshot,
  SystemStatus,
  TaskEventRecord,
  TaskRecord,
  TaskTraceReport,
  ToolExecutionLogEntry,
  TraceSummaryItem,
  UsageReport,
  WorkflowRecord,
  WorkflowRunRecord,
  WorkspaceFileEntry,
  WorkspaceRecord,
} from '../types/api';

export class ApiClientError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryable: boolean;
  readonly requestId: string;
  readonly details: Record<string, unknown>;

  constructor(status: number, body: Partial<ApiErrorBody>, fallbackMsg: string) {
    super(body.message || fallbackMsg);
    this.status = status;
    this.code = body.code || `HTTP_${status}`;
    this.retryable = Boolean(body.retryable);
    this.requestId = body.request_id || '';
    this.details = body.details || {};
  }
}

function makeUuid(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `${Date.now().toString(16)}_${Math.random().toString(16).slice(2)}`;
}

let unauthorizedHandler: (() => void) | null = null;

export function setUnauthorizedHandler(fn: (() => void) | null): void {
  unauthorizedHandler = fn;
}

export interface RequestOptions {
  method?: string;
  body?: unknown;
  idempotencyKey?: string;
  signal?: AbortSignal;
  skipUnauthorizedRedirect?: boolean;
}

export async function apiRequest<T>(path: string, opts: RequestOptions = {}): Promise<ApiEnvelope<T>> {
  const headers: Record<string, string> = {
    'X-Request-Id': `req_${makeUuid()}`,
    'X-Correlation-Id': `cor_${makeUuid()}`,
  };
  if (opts.idempotencyKey) {
    headers['Idempotency-Key'] = opts.idempotencyKey;
  }
  const init: RequestInit = {
    method: opts.method || 'GET',
    credentials: 'include',
    headers,
    signal: opts.signal,
  };
  if (opts.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(opts.body);
  }

  const resp = await fetch(path, init);
  if (resp.status === 204) {
    return {
      data: undefined as T,
      meta: { request_id: headers['X-Request-Id'], timestamp: new Date().toISOString() },
    };
  }

  let parsed: unknown = null;
  const ct = resp.headers.get('content-type') || '';
  if (ct.includes('application/json')) {
    try {
      parsed = await resp.json();
    } catch {
      parsed = null;
    }
  } else {
    const text = await resp.text().catch(() => '');
    parsed = text ? { error: { code: `HTTP_${resp.status}`, message: text, retryable: false } } : null;
  }

  if (!resp.ok) {
    if (resp.status === 401 && !opts.skipUnauthorizedRedirect && unauthorizedHandler) {
      unauthorizedHandler();
    }
    const errObj = (parsed as { error?: Partial<ApiErrorBody> } | null)?.error || {};
    throw new ApiClientError(resp.status, errObj, resp.statusText || 'Request failed');
  }

  return parsed as ApiEnvelope<T>;
}

export const api = {
  health: async (): Promise<{ status: string; database: string }> => {
    const res = await fetch('/health', { credentials: 'include' });
    return res.json();
  },

  authStatus: () => apiRequest<AuthStatus>('/api/v1/auth/status', { skipUnauthorizedRedirect: true }),
  authMe: () => apiRequest<AuthPrincipalInfo>('/api/v1/auth/me', { skipUnauthorizedRedirect: true }),
  login: (payload: { username: string; password: string; device_name?: string; device_type?: string }) =>
    apiRequest<IssuedDeviceSession>('/api/v1/auth/login', {
      method: 'POST',
      body: {
        device_name: 'Craftoria Web UI',
        device_type: 'browser',
        ...payload,
      },
      skipUnauthorizedRedirect: true,
    }),
  logout: () => apiRequest<void>('/api/v1/auth/logout', { method: 'POST', skipUnauthorizedRedirect: true }),

  listDevices: (includeRevoked = false) =>
    apiRequest<DeviceRecord[]>(`/api/v1/devices?include_revoked=${includeRevoked}`),
  createDevice: (payload: { name: string; device_type: string; scopes: string[]; ttl_hours?: number }) =>
    apiRequest<IssuedDeviceSession>('/api/v1/devices', { method: 'POST', body: payload }),
  createPairingCode: (payload: { device_name: string; device_type: string; scopes: string[]; ttl_secs?: number }) =>
    apiRequest<PairingCodeIssued>('/api/v1/devices/pairing-codes', { method: 'POST', body: payload }),
  redeemPairingCode: (payload: { code: string; device_name?: string; device_type?: string }) =>
    apiRequest<IssuedDeviceSession>('/api/v1/devices/pair', {
      method: 'POST',
      body: payload,
      skipUnauthorizedRedirect: true,
    }),
  revokeDevice: (id: string) =>
    apiRequest<DeviceRecord>(`/api/v1/devices/${encodeURIComponent(id)}/revoke`, { method: 'POST' }),

  systemStatus: (probe = false) =>
    apiRequest<SystemStatus>(`/api/v1/system/status${probe ? '?probe=true' : ''}`),
  systemConfig: () => apiRequest<SystemConfigSnapshot>('/api/v1/system/config'),
  updateSystemConfig: (settings: Record<string, unknown>) =>
    apiRequest<SystemConfigSnapshot>('/api/v1/system/config', {
      method: 'PATCH',
      body: { settings },
    }),
  sdkContracts: () => apiRequest<SdkContractsInfo>('/api/v1/sdk/contracts'),
  exportBundle: (resources: string[] = []) =>
    apiRequest<PortableBundle>('/api/v1/export', { method: 'POST', body: { resources } }),
  importBundle: (payload: {
    bundle: PortableBundle;
    conflict_policy?: 'skip' | 'rename' | 'overwrite';
    confirm_permissions?: boolean;
  }) => apiRequest<Record<string, unknown>>('/api/v1/import', { method: 'POST', body: payload }),
  createModel: (payload: {
    provider_id: string;
    model_name: string;
    display_name?: string | null;
    context_window: number;
    supports_streaming?: boolean;
    supports_tools?: boolean;
    supports_vision?: boolean;
    supports_audio?: boolean;
    supports_image_generation?: boolean;
    supports_stt?: boolean;
    supports_tts?: boolean;
    enabled?: boolean;
  }) => apiRequest<ModelRecord>('/api/v1/models', { method: 'POST', body: payload }),
  listPlugins: (state?: string) => {
    const q = state ? `?state=${encodeURIComponent(state)}` : '';
    return apiRequest<PluginRecord[]>(`/api/v1/plugins${q}`);
  },
  installPlugin: (manifest: Record<string, unknown>) =>
    apiRequest<PluginRecord>('/api/v1/plugins', { method: 'POST', body: { manifest } }),
  validatePlugin: (id: string) =>
    apiRequest<{ plugin: PluginRecord; report: Record<string, unknown> }>(
      `/api/v1/plugins/${encodeURIComponent(id)}/validate`,
      { method: 'POST' },
    ),
  approvePlugin: (id: string, approved: boolean, note?: string) =>
    apiRequest<PluginRecord>(`/api/v1/plugins/${encodeURIComponent(id)}/approve`, {
      method: 'POST',
      body: { approved, note: note || null },
    }),
  activatePlugin: (id: string, confirm_permissions = false) =>
    apiRequest<PluginRecord>(`/api/v1/plugins/${encodeURIComponent(id)}/activate`, {
      method: 'POST',
      body: { confirm_permissions },
    }),
  deactivatePlugin: (id: string) =>
    apiRequest<PluginRecord>(`/api/v1/plugins/${encodeURIComponent(id)}/deactivate`, { method: 'POST' }),
  deletePlugin: (id: string, purge = false) =>
    apiRequest<Record<string, unknown>>(
      `/api/v1/plugins/${encodeURIComponent(id)}${purge ? '?purge=true' : ''}`,
      { method: 'DELETE' },
    ),
  runtimeMetrics: () => apiRequest<RuntimeMetricsSnapshot>('/api/v1/metrics'),
  usageSummary: (params: { taskId?: string; agentId?: string; providerId?: string; from?: string; to?: string } = {}) => {
    const q = new URLSearchParams();
    if (params.taskId) q.set('task_id', params.taskId);
    if (params.agentId) q.set('agent_id', params.agentId);
    if (params.providerId) q.set('provider_id', params.providerId);
    if (params.from) q.set('from', params.from);
    if (params.to) q.set('to', params.to);
    const qs = q.toString();
    return apiRequest<UsageReport>(`/api/v1/usage${qs ? `?${qs}` : ''}`);
  },
  listLogs: (params: { level?: string; target?: string; taskId?: string; correlationId?: string; q?: string; limit?: number } = {}) => {
    const q = new URLSearchParams();
    if (params.level) q.set('level', params.level);
    if (params.target) q.set('target', params.target);
    if (params.taskId) q.set('task_id', params.taskId);
    if (params.correlationId) q.set('correlation_id', params.correlationId);
    if (params.q) q.set('q', params.q);
    q.set('limit', String(params.limit || 50));
    return apiRequest<StructuredLogEntry[]>(`/api/v1/logs?${q}`);
  },
  listErrors: <T = ErrorRecordView[]>(params: { category?: string; taskId?: string; correlationId?: string; grouped?: boolean; limit?: number } = {}) => {
    const q = new URLSearchParams();
    if (params.category) q.set('category', params.category);
    if (params.taskId) q.set('task_id', params.taskId);
    if (params.correlationId) q.set('correlation_id', params.correlationId);
    if (params.grouped) q.set('grouped', 'true');
    q.set('limit', String(params.limit || 50));
    return apiRequest<T>(`/api/v1/errors?${q}`);
  },
  listGroupedErrors: (params: { category?: string; taskId?: string; correlationId?: string; limit?: number } = {}) =>
    api.listErrors<ErrorGroupSummary[]>({ ...params, grouped: true }),
  listToolExecutions: (params: { taskId?: string; status?: string; limit?: number } = {}) => {
    const q = new URLSearchParams();
    if (params.taskId) q.set('task_id', params.taskId);
    if (params.status) q.set('status', params.status);
    q.set('limit', String(params.limit || 50));
    return apiRequest<ToolExecutionLogEntry[]>(`/api/v1/tool-executions?${q}`);
  },
  listTraces: (params: { taskId?: string; correlationId?: string; status?: string; limit?: number } = {}) => {
    const q = new URLSearchParams();
    if (params.taskId) q.set('task_id', params.taskId);
    if (params.correlationId) q.set('correlation_id', params.correlationId);
    if (params.status) q.set('status', params.status);
    q.set('limit', String(params.limit || 30));
    return apiRequest<TraceSummaryItem[]>(`/api/v1/traces?${q}`);
  },
  taskTrace: (taskId: string) =>
    apiRequest<TaskTraceReport>(`/api/v1/tasks/${encodeURIComponent(taskId)}/trace`),

  listAgents: () => apiRequest<AgentRecord[]>('/api/v1/agents'),
  updateAgent: (id: string, patch: Record<string, unknown>) =>
    apiRequest<AgentRecord>(`/api/v1/agents/${encodeURIComponent(id)}`, { method: 'PATCH', body: patch }),

  listSessions: (limit = 50) => apiRequest<SessionRecord[]>(`/api/v1/sessions?limit=${limit}`),
  createSession: (payload: { agent_id: string; workspace_id?: string | null; title?: string | null }) =>
    apiRequest<SessionRecord>('/api/v1/sessions', { method: 'POST', body: payload }),
  listMessages: (sessionId: string, cursor?: string, limit = 50) => {
    const q = new URLSearchParams({ limit: String(limit) });
    if (cursor) q.set('cursor', cursor);
    return apiRequest<MessageRecord[]>(`/api/v1/sessions/${encodeURIComponent(sessionId)}/messages?${q}`);
  },
  postMessage: (
    sessionId: string,
    payload: {
      content: string;
      attachments?: Array<{ type: string; path?: string; start_line?: number; end_line?: number; mime_type?: string; url?: string }>;
      model_id?: string | null;
      planning_mode?: string;
    },
    idempotencyKey?: string,
  ) =>
    apiRequest<{ message_id: string; task_id: string; status: string }>(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages`,
      { method: 'POST', body: payload, idempotencyKey: idempotencyKey || `idem_${makeUuid()}` },
    ),
  steerSession: (sessionId: string, action: 'redirect' | 'cancel' | 'clarify', content?: string) =>
    apiRequest<{ session_id: string; task_id: string; status: string }>(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/steer`,
      { method: 'POST', body: { action, content } },
    ),

  listTasks: (limit = 50) => apiRequest<TaskRecord[]>(`/api/v1/tasks?limit=${limit}`),
  taskEvents: (taskId: string) =>
    apiRequest<TaskEventRecord[]>(`/api/v1/tasks/${encodeURIComponent(taskId)}/events`),
  pauseTask: (taskId: string) =>
    apiRequest<TaskRecord>(`/api/v1/tasks/${encodeURIComponent(taskId)}/pause`, { method: 'POST' }),
  resumeTask: (taskId: string) =>
    apiRequest<TaskRecord>(`/api/v1/tasks/${encodeURIComponent(taskId)}/resume`, { method: 'POST' }),
  cancelTask: (taskId: string) =>
    apiRequest<TaskRecord>(`/api/v1/tasks/${encodeURIComponent(taskId)}/cancel`, { method: 'POST' }),
  retryTask: (taskId: string) =>
    apiRequest<TaskRecord>(`/api/v1/tasks/${encodeURIComponent(taskId)}/retry`, { method: 'POST' }),

  listApprovals: (status?: string) => {
    const q = status ? `?status=${encodeURIComponent(status)}` : '';
    return apiRequest<ApprovalRecord[]>(`/api/v1/approvals${q}`);
  },
  decideApproval: (id: string, decision: 'approved' | 'denied', note?: string) =>
    apiRequest<ApprovalRecord>(`/api/v1/approvals/${encodeURIComponent(id)}/decide`, {
      method: 'POST',
      body: { decision, note: note || null },
    }),
  listProfiles: () => apiRequest<Array<Record<string, unknown>>>('/api/v1/permission-profiles'),
  listAuditLogs: (limit = 50) => apiRequest<Array<Record<string, unknown>>>(`/api/v1/audit-logs?limit=${limit}`),

  listWorkspaces: () => apiRequest<WorkspaceRecord[]>('/api/v1/workspaces'),
  createWorkspace: (payload: { name: string; root_path: string; description?: string }) =>
    apiRequest<WorkspaceRecord>('/api/v1/workspaces', { method: 'POST', body: payload }),
  listWorkspaceFiles: (id: string, path = '') =>
    apiRequest<WorkspaceFileEntry[]>(
      `/api/v1/workspaces/${encodeURIComponent(id)}/files?path=${encodeURIComponent(path)}`,
    ),
  readWorkspaceFile: (id: string, path: string) =>
    apiRequest<{ content: string; truncated: boolean }>(
      `/api/v1/workspaces/${encodeURIComponent(id)}/files/content?path=${encodeURIComponent(path)}`,
    ),
  listCheckpoints: (id: string) =>
    apiRequest<Array<Record<string, unknown>>>(`/api/v1/workspaces/${encodeURIComponent(id)}/checkpoints`),
  rollbackCheckpoint: (id: string, force = false) =>
    apiRequest<Record<string, unknown>>(`/api/v1/checkpoints/${encodeURIComponent(id)}/rollback`, {
      method: 'POST',
      body: { force },
    }),

  listArtifacts: () => apiRequest<ArtifactRecord[]>('/api/v1/artifacts'),
  deleteArtifact: (id: string) =>
    apiRequest<void>(`/api/v1/artifacts/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  listProviders: () => apiRequest<ProviderRecord[]>('/api/v1/providers'),
  createProvider: (payload: Record<string, unknown>) =>
    apiRequest<ProviderRecord>('/api/v1/providers', { method: 'POST', body: payload }),
  testProvider: (id: string) =>
    apiRequest<Record<string, unknown>>(`/api/v1/providers/${encodeURIComponent(id)}/test`, { method: 'POST' }),
  listModels: () => apiRequest<ModelRecord[]>('/api/v1/models'),
  listSkills: () => apiRequest<Array<Record<string, unknown>>>('/api/v1/skills'),
  listTools: () => apiRequest<Array<Record<string, unknown>>>('/api/v1/tools'),
  listMemories: () => apiRequest<Array<Record<string, unknown>>>('/api/v1/memories?scope_type=user&scope_id=default'),

  listJobs: () => apiRequest<Array<Record<string, unknown>>>('/api/v1/jobs'),
  listChannels: () => apiRequest<ChannelConnectionRecord[]>('/api/v1/channels'),
  createChannel: (payload: Record<string, unknown>) =>
    apiRequest<ChannelConnectionRecord>('/api/v1/channels', { method: 'POST', body: payload }),
  updateChannel: (id: string, payload: Record<string, unknown>) =>
    apiRequest<ChannelConnectionRecord>(`/api/v1/channels/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: payload,
    }),
  deleteChannel: (id: string) =>
    apiRequest<void>(`/api/v1/channels/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  testChannel: (id: string) =>
    apiRequest<{ channel_id: string; health_status: string; detail: string }>(
      `/api/v1/channels/${encodeURIComponent(id)}/test`,
      { method: 'POST' },
    ),
  sendChannelMessage: (id: string, text: string) =>
    apiRequest<Record<string, unknown>>(`/api/v1/channels/${encodeURIComponent(id)}/send`, {
      method: 'POST',
      body: { text },
    }),

  listNotifications: async (opts: { unreadOnly?: boolean; category?: string; severity?: string; limit?: number } = {}) => {
    const q = new URLSearchParams();
    if (opts.unreadOnly) q.set('unread_only', 'true');
    if (opts.category) q.set('category', opts.category);
    if (opts.severity) q.set('severity', opts.severity);
    q.set('limit', String(opts.limit || 50));
    const resp = await fetch(`/api/v1/notifications?${q}`, { credentials: 'include' });
    if (resp.status === 401 && unauthorizedHandler) {
      unauthorizedHandler();
    }
    if (!resp.ok) {
      const errBody = await resp.json().catch(() => ({}));
      const errObj = (errBody as { error?: Partial<ApiErrorBody> }).error || {};
      throw new ApiClientError(resp.status, errObj, resp.statusText || 'Failed to load notifications');
    }
    const env = (await resp.json()) as ApiEnvelope<NotificationRecord[]>;
    const unreadHeader = Number(resp.headers.get('x-unread-count') || '0');
    return { ...env, unread_count: Number.isFinite(unreadHeader) ? unreadHeader : 0 };
  },
  markNotificationRead: (id: string) =>
    apiRequest<NotificationRecord>(`/api/v1/notifications/${encodeURIComponent(id)}/read`, { method: 'POST' }),
  markAllNotificationsRead: () =>
    apiRequest<{ marked_count: number }>('/api/v1/notifications/read-all', { method: 'POST' }),
  getNotificationPreferences: () =>
    apiRequest<NotificationPreferences>('/api/v1/notifications/preferences'),
  updateNotificationPreferences: (prefs: NotificationPreferences) =>
    apiRequest<NotificationPreferences>('/api/v1/notifications/preferences', {
      method: 'PUT',
      body: prefs,
    }),

  listLearningPatterns: () =>
    apiRequest<Array<Record<string, unknown>>>('/api/v1/skills/learning-patterns'),

  listGoals: (params?: { workspace_id?: string; status?: string }) => {
    const q = new URLSearchParams();
    if (params?.workspace_id) q.set('workspace_id', params.workspace_id);
    if (params?.status) q.set('status', params.status);
    const qs = q.toString();
    return apiRequest<GoalRecord[]>(qs ? `/api/v1/goals?${qs}` : '/api/v1/goals');
  },
  createGoal: (payload: {
    title: string;
    description?: string | null;
    workspace_id?: string | null;
    priority?: number;
    tasks?: Array<{ agent_id: string; prompt: string; auto_dispatch?: boolean }>;
  }) => apiRequest<GoalRecord>('/api/v1/goals', { method: 'POST', body: payload }),
  updateGoal: (id: string, payload: Record<string, unknown>) =>
    apiRequest<GoalRecord>(`/api/v1/goals/${encodeURIComponent(id)}`, { method: 'PATCH', body: payload }),
  deleteGoal: (id: string) =>
    apiRequest<void>(`/api/v1/goals/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  decomposeGoal: (id: string, tasks: Array<{ agent_id: string; prompt: string; auto_dispatch?: boolean }>) =>
    apiRequest<TaskRecord[]>(`/api/v1/goals/${encodeURIComponent(id)}/decompose`, {
      method: 'POST',
      body: { tasks },
    }),

  listBatches: () => apiRequest<BatchRecord[]>('/api/v1/batches'),
  createBatch: (payload: {
    name?: string | null;
    agent_id: string;
    workspace_id?: string | null;
    items: Array<string | { prompt: string; workspace_id?: string; goal_id?: string }>;
    fail_fast?: boolean;
    concurrency_limit?: number;
    max_retries?: number;
  }) => apiRequest<BatchRecord>('/api/v1/batches', { method: 'POST', body: payload }),
  getBatch: (id: string) => apiRequest<BatchRecord>(`/api/v1/batches/${encodeURIComponent(id)}`),
  cancelBatch: (id: string) =>
    apiRequest<BatchRecord>(`/api/v1/batches/${encodeURIComponent(id)}/cancel`, { method: 'POST' }),
  resumeBatch: (id: string) =>
    apiRequest<BatchRecord>(`/api/v1/batches/${encodeURIComponent(id)}/resume`, { method: 'POST' }),

  listWorkflows: () => apiRequest<WorkflowRecord[]>('/api/v1/workflows'),
  createWorkflow: (payload: {
    name: string;
    description?: string | null;
    definition_json: Record<string, unknown>;
    enabled?: boolean;
  }) => apiRequest<WorkflowRecord>('/api/v1/workflows', { method: 'POST', body: payload }),
  executeWorkflow: (id: string, inputs: Record<string, unknown> = {}) =>
    apiRequest<{ workflow_run_id: string; status: string }>(
      `/api/v1/workflows/${encodeURIComponent(id)}/execute`,
      { method: 'POST', body: { inputs } },
    ),
  listWorkflowRuns: (workflowId?: string) =>
    apiRequest<WorkflowRunRecord[]>(
      workflowId
        ? `/api/v1/workflow-runs?workflow_id=${encodeURIComponent(workflowId)}`
        : '/api/v1/workflow-runs',
    ),
  cancelWorkflowRun: (id: string) =>
    apiRequest<WorkflowRunRecord>(`/api/v1/workflow-runs/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
    }),

  exportOperationalData: (payload: {
    entities?: string[];
    format?: 'json' | 'csv' | 'markdown';
    session_id?: string;
    agent_id?: string;
    from?: string;
    to?: string;
  }) => apiRequest<DataExportOutcome>('/api/v1/data-exports', { method: 'POST', body: payload }),

  listBackups: () => apiRequest<BackupRecordRow[]>('/api/v1/backups'),
  createBackup: (label?: string) =>
    apiRequest<Record<string, unknown>>('/api/v1/backups', {
      method: 'POST',
      body: label ? { label } : {},
    }),
  restoreBackup: (id: string, confirm: boolean) =>
    apiRequest<Record<string, unknown>>(`/api/v1/backups/${encodeURIComponent(id)}/restore`, {
      method: 'POST',
      body: { confirm },
    }),
};
