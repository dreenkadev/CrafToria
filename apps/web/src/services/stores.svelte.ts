import { api, ApiClientError, setUnauthorizedHandler } from './api';
import { wsClient, type WsConnectionStatus } from './ws';
import type {
  AgentRecord,
  ApprovalRecord,
  ArtifactRecord,
  AuthPrincipalInfo,
  AuthStatus,
  ChannelConnectionRecord,
  DeviceRecord,
  ModelRecord,
  NotificationPreferences,
  NotificationRecord,
  ProviderRecord,
  SessionRecord,
  SystemStatus,
  TaskRecord,
  WorkspaceRecord,
  WsServerEnvelope,
} from '../types/api';

export type ThemeMode = 'light' | 'dark';
export type UiMode = 'beginner' | 'advanced';

export interface LiveSessionStream {
  taskId: string;
  text: string;
  toolActivity: string | null;
  active: boolean;
}

function readStorage(key: string): string | null {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function writeStorage(key: string, val: string): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(key, val);
  } catch {
    // ignore storage quota / private mode failures
  }
}

class PrefStore {
  theme = $state<ThemeMode>('light');
  uiMode = $state<UiMode>('beginner');
  reducedMotion = $state<boolean>(false);

  constructor() {
    const savedTheme = readStorage('craftoria.theme');
    if (savedTheme === 'light' || savedTheme === 'dark') {
      this.theme = savedTheme;
    } else if (typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches) {
      this.theme = 'dark';
    }

    const savedMode = readStorage('craftoria.uiMode');
    if (savedMode === 'beginner' || savedMode === 'advanced') {
      this.uiMode = savedMode;
    }

    const savedMotion = readStorage('craftoria.reducedMotion');
    if (savedMotion === 'true' || savedMotion === 'false') {
      this.reducedMotion = savedMotion === 'true';
    } else if (
      typeof window !== 'undefined' &&
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
    ) {
      this.reducedMotion = true;
    }
    this.applyToDocument();
  }

  setTheme(next: ThemeMode): void {
    this.theme = next;
    writeStorage('craftoria.theme', next);
    this.applyToDocument();
  }

  toggleTheme(): void {
    this.setTheme(this.theme === 'dark' ? 'light' : 'dark');
  }

  setUiMode(next: UiMode): void {
    this.uiMode = next;
    writeStorage('craftoria.uiMode', next);
    void api.updateSystemConfig({ ui_mode: next }).catch(() => {
      // keep local preference even when offline / unauthenticated
    });
  }

  toggleUiMode(): void {
    this.setUiMode(this.uiMode === 'beginner' ? 'advanced' : 'beginner');
  }

  setReducedMotion(next: boolean): void {
    this.reducedMotion = next;
    writeStorage('craftoria.reducedMotion', String(next));
    this.applyToDocument();
    void api.updateSystemConfig({ animations_enabled: !next }).catch(() => {
      // keep local preference even when offline / unauthenticated
    });
  }

  applyToDocument(): void {
    if (typeof document === 'undefined') return;
    document.documentElement.dataset.theme = this.theme;
    document.documentElement.classList.toggle('reduced-motion', this.reducedMotion);
  }
}

class AuthStore {
  status = $state<AuthStatus | null>(null);
  principal = $state<AuthPrincipalInfo | null>(null);
  checked = $state<boolean>(false);
  revokedNotice = $state<string | null>(null);

  get authenticated(): boolean {
    if (!this.status) return false;
    if (!this.status.require_auth) return true;
    return this.principal !== null;
  }

  async init(): Promise<void> {
    try {
      const statusEnv = await api.authStatus();
      this.status = statusEnv.data;
      try {
        const meEnv = await api.authMe();
        this.principal = meEnv.data;
      } catch {
        this.principal = null;
      }
    } catch {
      this.status = null;
      this.principal = null;
    } finally {
      this.checked = true;
    }
  }

  async login(username: string, password: string, deviceName?: string): Promise<void> {
    await api.login({ username, password, device_name: deviceName, device_type: 'browser' });
    this.revokedNotice = null;
    await this.init();
  }

  async redeemPairing(code: string, deviceName?: string): Promise<void> {
    await api.redeemPairingCode({ code, device_name: deviceName, device_type: 'browser' });
    this.revokedNotice = null;
    await this.init();
  }

  async logout(): Promise<void> {
    try {
      await api.logout();
    } catch {
      // Clear local auth view even if session already expired
    }
    this.principal = null;
    wsClient.disconnect();
    await this.init();
  }

  handleRevoked(message = 'Your device session was revoked or expired. Please sign in again.'): void {
    this.principal = null;
    this.revokedNotice = message;
    wsClient.disconnect();
  }
}

class DataStore {
  systemStatus = $state<SystemStatus | null>(null);
  agents = $state<AgentRecord[]>([]);
  sessions = $state<SessionRecord[]>([]);
  tasks = $state<TaskRecord[]>([]);
  approvals = $state<ApprovalRecord[]>([]);
  workspaces = $state<WorkspaceRecord[]>([]);
  artifacts = $state<ArtifactRecord[]>([]);
  providers = $state<ProviderRecord[]>([]);
  models = $state<ModelRecord[]>([]);
  channels = $state<ChannelConnectionRecord[]>([]);
  notifications = $state<NotificationRecord[]>([]);
  unreadCount = $state<number>(0);
  notificationPrefs = $state<NotificationPreferences | null>(null);
  devices = $state<DeviceRecord[]>([]);
  wsStatus = $state<WsConnectionStatus>('disconnected');
  loading = $state<boolean>(false);
  lastError = $state<string | null>(null);

  livePositions = $state<Record<string, { x: number; y: number; activity?: string }>>({});
  liveStreamBySession = $state<Record<string, LiveSessionStream>>({});

  private wsBound = false;
  private onUnauthorizedCallback: (() => void) | null = null;
  private onSessionUpdateCallback: ((sessionId: string) => void) | null = null;

  configureHooks(opts: {
    onUnauthorized?: () => void;
    onSessionUpdate?: (sessionId: string) => void;
  }): void {
    this.onUnauthorizedCallback = opts.onUnauthorized || null;
    this.onSessionUpdateCallback = opts.onSessionUpdate || null;
    setUnauthorizedHandler(() => {
      authStore.handleRevoked();
      if (this.onUnauthorizedCallback) this.onUnauthorizedCallback();
    });
  }

  startRealtime(): void {
    if (!this.wsBound) {
      this.wsBound = true;
      wsClient.configureCallbacks({
        onRevoked: () => {
          authStore.handleRevoked('Device session revoked (4401). Please authenticate again.');
          if (this.onUnauthorizedCallback) this.onUnauthorizedCallback();
        },
        onReconnect: () => {
          void this.refreshAll();
        },
      });
      wsClient.onStatusChange((s) => {
        this.wsStatus = s;
      });
      wsClient.onMessage((frame) => {
        this.handleWsFrame(frame);
      });
      wsClient.subscribeTopics(['tasks', 'notifications', 'system', 'world']);
    }
    wsClient.connect();
  }

  stopRealtime(): void {
    wsClient.disconnect();
  }

  async refreshAll(): Promise<void> {
    this.loading = true;
    this.lastError = null;
    try {
      const results = await Promise.allSettled([
        api.systemStatus().then((r) => (this.systemStatus = r.data)),
        api.listAgents().then((r) => (this.agents = r.data)),
        api.listSessions(50).then((r) => (this.sessions = r.data)),
        api.listTasks(50).then((r) => (this.tasks = r.data)),
        api.listApprovals().then((r) => (this.approvals = r.data)),
        api.listWorkspaces().then((r) => (this.workspaces = r.data)),
        api.listArtifacts().then((r) => (this.artifacts = r.data)),
        api.listProviders().then((r) => (this.providers = r.data)),
        api.listModels().then((r) => (this.models = r.data)),
        api.listChannels().then((r) => (this.channels = r.data)),
        this.refreshNotifications(),
        api.getNotificationPreferences().then((r) => (this.notificationPrefs = r.data)),
      ]);
      const rejected = results.find((r) => r.status === 'rejected') as PromiseRejectedResult | undefined;
      if (rejected && !(rejected.reason instanceof ApiClientError && rejected.reason.status === 403)) {
        this.lastError = rejected.reason instanceof Error ? rejected.reason.message : String(rejected.reason);
      }
    } finally {
      this.loading = false;
    }
  }

  async refreshNotifications(): Promise<void> {
    const res = await api.listNotifications({ limit: 50 });
    this.notifications = res.data;
    this.unreadCount = res.unread_count;
  }

  async refreshApprovals(): Promise<void> {
    const res = await api.listApprovals();
    this.approvals = res.data;
  }

  async refreshSessions(): Promise<void> {
    const res = await api.listSessions(50);
    this.sessions = res.data;
  }

  async refreshTasks(): Promise<void> {
    const res = await api.listTasks(50);
    this.tasks = res.data;
  }

  async refreshWorkspaces(): Promise<void> {
    const [wsRes, artRes] = await Promise.all([api.listWorkspaces(), api.listArtifacts()]);
    this.workspaces = wsRes.data;
    this.artifacts = artRes.data;
  }

  async refreshProviders(): Promise<void> {
    const [pRes, mRes] = await Promise.all([api.listProviders(), api.listModels()]);
    this.providers = pRes.data;
    this.models = mRes.data;
  }

  async refreshChannels(): Promise<void> {
    const res = await api.listChannels();
    this.channels = res.data;
  }

  async refreshDevices(includeRevoked = false): Promise<void> {
    const res = await api.listDevices(includeRevoked);
    this.devices = res.data;
  }

  private handleWsFrame(frame: WsServerEnvelope): void {
    const p = frame.payload || {};
    const ev = frame.event;

    if (ev.startsWith('world.')) {
      const agentId = String(p.agent_id || p.id || '');
      if (agentId) {
        this.livePositions = {
          ...this.livePositions,
          [agentId]: {
            x: typeof p.x === 'number' ? p.x : (this.livePositions[agentId]?.x ?? 4),
            y: typeof p.y === 'number' ? p.y : (this.livePositions[agentId]?.y ?? 4),
            activity: typeof p.activity === 'string' ? p.activity : undefined,
          },
        };
      }
      return;
    }

    if (ev === 'notification.created' || ev === 'system.notification_created') {
      void this.refreshNotifications();
      return;
    }

    if (ev === 'system.health_changed' || ev === 'error.recorded') {
      void api.systemStatus().then((r) => (this.systemStatus = r.data)).catch(() => {});
      return;
    }

    if (ev === 'approval.requested' || ev === 'approval.resolved') {
      void this.refreshApprovals();
      void this.refreshNotifications();
      void this.refreshTasks();
      return;
    }

    if (ev === 'stream.started') {
      const sessionId = String(p.session_id || '');
      const taskId = String(p.task_id || '');
      if (sessionId) {
        this.liveStreamBySession = {
          ...this.liveStreamBySession,
          [sessionId]: { taskId, text: '', toolActivity: null, active: true },
        };
      }
      return;
    }

    if (ev === 'stream.text_delta' || ev === 'task.stream.delta' || ev === 'task.delta') {
      const sessionId = String(p.session_id || '');
      const taskId = String(p.task_id || '');
      const delta = String(p.delta || p.content || '');
      if (sessionId) {
        const cur = this.liveStreamBySession[sessionId] || {
          taskId,
          text: '',
          toolActivity: null,
          active: true,
        };
        this.liveStreamBySession = {
          ...this.liveStreamBySession,
          [sessionId]: { ...cur, taskId: taskId || cur.taskId, text: cur.text + delta, active: true },
        };
      }
      return;
    }

    if (ev === 'stream.tool_call_started' || ev === 'tool.execution_started') {
      const sessionId = String(p.session_id || '');
      if (sessionId) {
        const cur = this.liveStreamBySession[sessionId] || {
          taskId: String(p.task_id || ''),
          text: '',
          toolActivity: null,
          active: true,
        };
        this.liveStreamBySession = {
          ...this.liveStreamBySession,
          [sessionId]: { ...cur, toolActivity: String(p.tool_name || 'Running tool...'), active: true },
        };
      }
      return;
    }

    if (ev === 'stream.completed' || ev === 'stream.error' || ev === 'stream.cancelled') {
      const sessionId = String(p.session_id || '');
      if (sessionId) {
        const next = { ...this.liveStreamBySession };
        delete next[sessionId];
        this.liveStreamBySession = next;
        if (this.onSessionUpdateCallback) this.onSessionUpdateCallback(sessionId);
      }
      return;
    }

    if (ev.startsWith('task.')) {
      const sessionId = typeof p.session_id === 'string' ? p.session_id : '';
      if (sessionId) {
        if (ev === 'task.completed' || ev === 'task.failed' || ev === 'task.cancelled') {
          const next = { ...this.liveStreamBySession };
          delete next[sessionId];
          this.liveStreamBySession = next;
          if (this.onSessionUpdateCallback) this.onSessionUpdateCallback(sessionId);
        }
      }
      void this.refreshTasks();
      void api.listAgents().then((r) => (this.agents = r.data)).catch(() => {});
    }

    if (ev === 'conversation.message_added' || ev === 'session.message.created' || ev === 'session.updated') {
      const sessionId = typeof p.session_id === 'string' ? p.session_id : '';
      void this.refreshSessions();
      if (sessionId && this.onSessionUpdateCallback) {
        this.onSessionUpdateCallback(sessionId);
      }
    }
  }
}

export const prefStore = new PrefStore();
export const authStore = new AuthStore();
export const dataStore = new DataStore();
