import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CraftoriaWsClient } from '../services/ws';

class MockWebSocket {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSED = 3;
  static instances: MockWebSocket[] = [];

  url: string;
  readyState = MockWebSocket.CONNECTING;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: ((ev: { code: number }) => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(url: string) {
    this.url = url;
    MockWebSocket.instances.push(this);
  }

  send(data: string) {
    this.sent.push(data);
  }

  close() {
    this.readyState = MockWebSocket.CLOSED;
  }

  emitOpen() {
    this.readyState = MockWebSocket.OPEN;
    this.onopen?.();
  }

  emitMessage(obj: unknown) {
    this.onmessage?.({ data: JSON.stringify(obj) });
  }

  emitClose(code: number) {
    this.readyState = MockWebSocket.CLOSED;
    this.onclose?.({ code });
  }
}

describe('CraftoriaWsClient security and protocol', () => {
  beforeEach(() => {
    MockWebSocket.instances = [];
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket as unknown as typeof WebSocket);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('connects to /api/v1/ws without token query parameters', () => {
    const client = new CraftoriaWsClient();
    client.connect();
    expect(MockWebSocket.instances).toHaveLength(1);
    const url = MockWebSocket.instances[0].url;
    expect(url).toMatch(/\/api\/v1\/ws$/);
    expect(url).not.toContain('token=');
    client.disconnect();
  });

  it('deduplicates frames by event id and coalesces world updates at 20Hz', () => {
    const client = new CraftoriaWsClient();
    const received: string[] = [];
    client.onMessage((f) => received.push(`${f.id}:${f.event}:${String(f.payload.x ?? '')}`));

    client.connect();
    const ws = MockWebSocket.instances[0];
    ws.emitOpen();

    ws.emitMessage({
      id: 'evt-1',
      protocol_version: 1,
      type: 'event',
      event: 'task.started',
      timestamp: '',
      correlation_id: 'c1',
      sequence: 1,
      payload: {},
    });
    ws.emitMessage({
      id: 'evt-1',
      protocol_version: 1,
      type: 'event',
      event: 'task.started',
      timestamp: '',
      correlation_id: 'c1',
      sequence: 1,
      payload: {},
    });

    expect(received).toEqual(['evt-1:task.started:']);

    ws.emitMessage({
      id: 'w1',
      protocol_version: 1,
      type: 'event',
      event: 'world.agent.moved',
      timestamp: '',
      correlation_id: 'c2',
      sequence: 2,
      payload: { id: 'a1', x: 1 },
    });
    ws.emitMessage({
      id: 'w2',
      protocol_version: 1,
      type: 'event',
      event: 'world.agent.moved',
      timestamp: '',
      correlation_id: 'c2',
      sequence: 3,
      payload: { id: 'a1', x: 9 },
    });

    vi.advanceTimersByTime(60);
    expect(received).toEqual(['evt-1:task.started:', 'w2:world.agent.moved:9']);
    client.disconnect();
  });

  it('halts reconnect and fires onRevoked on close code 4401', () => {
    const client = new CraftoriaWsClient();
    const onRevoked = vi.fn();
    client.configureCallbacks({ onRevoked });
    client.connect();
    const ws = MockWebSocket.instances[0];
    ws.emitOpen();
    ws.emitClose(4401);

    expect(onRevoked).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(60_000);
    expect(MockWebSocket.instances).toHaveLength(1);
  });
});
