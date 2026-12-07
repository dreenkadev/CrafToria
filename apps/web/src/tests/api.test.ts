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

  it('calls Category K observability endpoints with proper query parameters', async () => {
    const fetchMock = vi.fn().mockImplementation(async () =>
      new Response(
        JSON.stringify({
          data: {},
          meta: { request_id: 'req_k', timestamp: '2026-12-07T00:00:00Z' },
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    await api.runtimeMetrics();
    await api.usageSummary({ agentId: 'ag_1' });
    await api.listLogs({ level: 'ERROR', taskId: 'tsk_1' });
    await api.listErrors({ category: 'provider' });
    await api.taskTrace('tsk_1');

    const urls = fetchMock.mock.calls.map((c) => c[0]);
    expect(urls).toEqual([
      '/api/v1/metrics',
      '/api/v1/usage?agent_id=ag_1',
      '/api/v1/logs?level=ERROR&task_id=tsk_1&limit=50',
      '/api/v1/errors?category=provider&limit=50',
      '/api/v1/tasks/tsk_1/trace',
    ]);
  });

  it('calls Category L system config, plugins, import/export, and SDK endpoints', async () => {
    const fetchMock = vi.fn().mockImplementation(async () =>
      new Response(
        JSON.stringify({
          data: {},
          meta: { request_id: 'req_l', timestamp: '2026-12-07T00:00:00Z' },
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    await api.systemConfig();
    await api.updateSystemConfig({ ui_mode: 'advanced' });
    await api.listPlugins('active');
    await api.validatePlugin('plg_1');
    await api.exportBundle(['agents', 'skills']);
    await api.sdkContracts();

    const urls = fetchMock.mock.calls.map((c) => c[0]);
    expect(urls).toEqual([
      '/api/v1/system/config',
      '/api/v1/system/config',
      '/api/v1/plugins?state=active',
      '/api/v1/plugins/plg_1/validate',
      '/api/v1/export',
      '/api/v1/sdk/contracts',
    ]);
  });

  it('calls Category M goals, batches, workflows, data-exports, backups, and learning endpoints', async () => {
    const fetchMock = vi.fn().mockImplementation(async () =>
      new Response(
        JSON.stringify({
          data: {},
          meta: { request_id: 'req_m', timestamp: '2026-12-08T00:00:00Z' },
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    await api.listGoals({ status: 'active' });
    await api.createGoal({ title: 'Ship M' });
    await api.listBatches();
    await api.createBatch({ agent_id: 'ag_1', items: ['a', 'b'], fail_fast: false });
    await api.listWorkflows();
    await api.executeWorkflow('wf_1', { repo: 'craftoria' });
    await api.exportOperationalData({ entities: ['tasks', 'audit_logs'], format: 'csv' });
    await api.listBackups();
    await api.createBackup('pre-upgrade');
    await api.restoreBackup('bak_1', true);
    await api.listLearningPatterns();

    const urls = fetchMock.mock.calls.map((c) => c[0]);
    expect(urls).toEqual([
      '/api/v1/goals?status=active',
      '/api/v1/goals',
      '/api/v1/batches',
      '/api/v1/batches',
      '/api/v1/workflows',
      '/api/v1/workflows/wf_1/execute',
      '/api/v1/data-exports',
      '/api/v1/backups',
      '/api/v1/backups',
      '/api/v1/backups/bak_1/restore',
      '/api/v1/skills/learning-patterns',
    ]);
  });
});
