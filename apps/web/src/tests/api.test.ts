import { afterEach, describe, expect, it, vi } from 'vitest';
import { api, ApiClientError, setUnauthorizedHandler } from '../services/api';

describe('API client headers and error normalization', () => {
  afterEach(() => {
    setUnauthorizedHandler(null);
    vi.unstubAllGlobals();
  });

  it('sends credentials, request/correlation headers, and Idempotency-Key on postMessage', async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({
          data: { message_id: 'm1', task_id: 't1', status: 'CREATED' },
          meta: { request_id: 'r1', timestamp: '2026-01-01T00:00:00Z' },
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    const res = await api.postMessage('sess-1', { content: 'hi' }, 'idem-123');
    expect(res.data.task_id).toBe('t1');

    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/api/v1/sessions/sess-1/messages');
    expect(init.credentials).toBe('include');
    const hdrs = init.headers as Record<string, string>;
    expect(hdrs['Idempotency-Key']).toBe('idem-123');
    expect(hdrs['X-Request-Id']).toMatch(/^req_/);
    expect(hdrs['X-Correlation-Id']).toMatch(/^cor_/);
  });

  it('triggers unauthorized handler and throws ApiClientError on 401', async () => {
    const onUnauth = vi.fn();
    setUnauthorizedHandler(onUnauth);
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            error: {
              code: 'UNAUTHORIZED',
              message: 'Token revoked',
              retryable: false,
              details: {},
              request_id: 'req_401',
            },
          }),
          { status: 401, headers: { 'content-type': 'application/json' } },
        ),
      ),
    );

    await expect(api.listSessions()).rejects.toMatchObject({
      name: 'Error',
      status: 401,
      code: 'UNAUTHORIZED',
      requestId: 'req_401',
    } satisfies Partial<ApiClientError>);
    expect(onUnauth).toHaveBeenCalledTimes(1);
  });
});
