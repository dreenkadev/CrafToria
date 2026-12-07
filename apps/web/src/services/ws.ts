import type { WsServerEnvelope } from '../types/api';

export type WsConnectionStatus = 'disconnected' | 'connecting' | 'connected' | 'reconnecting';
export type WsListener = (frame: WsServerEnvelope) => void;
export type StatusListener = (status: WsConnectionStatus) => void;

/**
 * Single shared WebSocket client (`H4`, `FRONTEND-ARCHITECTURE` §13).
 * Uses browser `HttpOnly` session cookies (`wss://` or `ws://`), never `?token=` URL parameters,
 * deduplicates incoming frames, coalesces world updates at 20 Hz, handles `4401` revocation,
 * and reconnects with bounded exponential backoff + REST reconciliation callback.
 */
export class CraftoriaWsClient {
  private socket: WebSocket | null = null;
  private status: WsConnectionStatus = 'disconnected';
  private topics = new Set<string>(['tasks', 'notifications', 'system']);
  private listeners = new Set<WsListener>();
  private statusListeners = new Set<StatusListener>();
  private seenIds = new Set<string>();
  private seenOrder: string[] = [];
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private worldRafPending = false;
  private queuedWorld = new Map<string, WsServerEnvelope>();
  private backoffMs = 1000;
  private intentionalClose = false;
  private onRevoked: (() => void) | null = null;
  private onReconnect: (() => void) | null = null;

  configureCallbacks(opts: { onRevoked?: () => void; onReconnect?: () => void }): void {
    this.onRevoked = opts.onRevoked || null;
    this.onReconnect = opts.onReconnect || null;
  }

  connect(): void {
    if (typeof window === 'undefined' || typeof WebSocket === 'undefined') {
      return;
    }
    if (this.socket && (this.socket.readyState === WebSocket.OPEN || this.socket.readyState === WebSocket.CONNECTING)) {
      return;
    }
    this.intentionalClose = false;
    this.setStatus(this.backoffMs > 1000 ? 'reconnecting' : 'connecting');

    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${proto}//${window.location.host}/api/v1/ws`;
    const ws = new WebSocket(wsUrl);
    this.socket = ws;

    ws.onopen = () => {
      const wasReconnect = this.backoffMs > 1000;
      this.backoffMs = 1000;
      this.setStatus('connected');
      this.sendJson({ type: 'subscribe', topics: Array.from(this.topics) });
      this.startHeartbeat();
      if (wasReconnect && this.onReconnect) {
        this.onReconnect();
      }
    };

    ws.onmessage = (ev) => {
      if (typeof ev.data !== 'string') return;
      let frame: WsServerEnvelope;
      try {
        frame = JSON.parse(ev.data) as WsServerEnvelope;
      } catch {
        return;
      }
      if (!frame || typeof frame.event !== 'string') return;
      if (frame.event === 'pong') return;
      if (frame.id && !this.markSeen(frame.id)) return;

      if (frame.event.startsWith('world.') || frame.event.startsWith('progression.')) {
        const key = `${frame.event}:${String(frame.payload?.id || frame.payload?.task_id || '')}`;
        this.queuedWorld.set(key, frame);
        this.scheduleWorldFlush();
        return;
      }

      this.dispatch(frame);
    };

    ws.onclose = (ev) => {
      this.stopHeartbeat();
      this.socket = null;
      if (ev.code === 4401) {
        this.intentionalClose = true;
        this.setStatus('disconnected');
        if (this.onRevoked) this.onRevoked();
        return;
      }
      if (!this.intentionalClose) {
        this.setStatus('reconnecting');
        this.scheduleReconnect();
      } else {
        this.setStatus('disconnected');
      }
    };

    ws.onerror = () => {
      // Close handler manages reconnect cleanly
    };
  }

  disconnect(): void {
    this.intentionalClose = true;
    this.stopHeartbeat();
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.socket) {
      this.socket.close();
      this.socket = null;
    }
    this.setStatus('disconnected');
  }

  subscribeTopics(nextTopics: string[]): void {
    const added: string[] = [];
    for (const t of nextTopics) {
      if (!this.topics.has(t)) {
        this.topics.add(t);
        added.push(t);
      }
    }
    if (added.length > 0 && this.socket?.readyState === WebSocket.OPEN) {
      this.sendJson({ type: 'subscribe', topics: added });
    }
  }

  unsubscribeTopics(removeTopics: string[]): void {
    const removed: string[] = [];
    for (const t of removeTopics) {
      if (this.topics.delete(t)) {
        removed.push(t);
      }
    }
    if (removed.length > 0 && this.socket?.readyState === WebSocket.OPEN) {
      this.sendJson({ type: 'unsubscribe', topics: removed });
    }
  }

  sendCommand(event: 'task.cancel' | 'session.steer', payload: Record<string, unknown>): void {
    this.sendJson({ type: 'command', event, payload });
  }

  onMessage(fn: WsListener): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  onStatusChange(fn: StatusListener): () => void {
    this.statusListeners.add(fn);
    fn(this.status);
    return () => this.statusListeners.delete(fn);
  }

  private sendJson(obj: unknown): void {
    if (this.socket?.readyState === WebSocket.OPEN) {
      this.socket.send(JSON.stringify(obj));
    }
  }

  private dispatch(frame: WsServerEnvelope): void {
    for (const fn of this.listeners) {
      fn(frame);
    }
  }

  private markSeen(id: string): boolean {
    if (this.seenIds.has(id)) return false;
    this.seenIds.add(id);
    this.seenOrder.push(id);
    if (this.seenOrder.length > 500) {
      const oldest = this.seenOrder.shift();
      if (oldest) this.seenIds.delete(oldest);
    }
    return true;
  }

  private scheduleWorldFlush(): void {
    if (this.worldRafPending) return;
    this.worldRafPending = true;
    setTimeout(() => {
      this.worldRafPending = false;
      for (const frame of this.queuedWorld.values()) {
        this.dispatch(frame);
      }
      this.queuedWorld.clear();
    }, 50);
  }

  private startHeartbeat(): void {
    this.stopHeartbeat();
    this.pingTimer = setInterval(() => {
      this.sendJson({ type: 'ping' });
    }, 30_000);
  }

  private stopHeartbeat(): void {
    if (this.pingTimer) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer) return;
    const jitter = Math.floor(Math.random() * 400);
    const delay = this.backoffMs + jitter;
    this.backoffMs = Math.min(this.backoffMs * 2, 30_000);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private setStatus(next: WsConnectionStatus): void {
    this.status = next;
    for (const fn of this.statusListeners) {
      fn(next);
    }
  }
}

export const wsClient = new CraftoriaWsClient();
