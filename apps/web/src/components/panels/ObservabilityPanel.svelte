<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type {
    ErrorGroupSummary,
    ErrorRecordView,
    RuntimeMetricsSnapshot,
    StructuredLogEntry,
    TaskTraceReport,
    ToolExecutionLogEntry,
    TraceSummaryItem,
    UsageReport,
  } from '../../types/api';

  type DebugTab = 'runtime' | 'costs' | 'traces' | 'logs' | 'errors' | 'tools';

  let {
    initialTaskId = '',
  }: {
    initialTaskId?: string;
  } = $props();

  let tab = $state<DebugTab>('runtime');
  let loading = $state(false);
  let errorBanner = $state<string | null>(null);

  let metrics = $state<RuntimeMetricsSnapshot | null>(null);
  let usage = $state<UsageReport | null>(null);
  let traces = $state<TraceSummaryItem[]>([]);
  let activeTrace = $state<TaskTraceReport | null>(null);
  let logs = $state<StructuredLogEntry[]>([]);
  let errors = $state<ErrorRecordView[]>([]);
  let groupedErrors = $state<ErrorGroupSummary[]>([]);
  let toolExecs = $state<ToolExecutionLogEntry[]>([]);

  // Filters
  let traceCorrFilter = $state('');
  let traceTaskFilter = $state('');
  let logLevelFilter = $state('');
  let logTaskFilter = $state('');
  let logCorrFilter = $state('');
  let logQueryFilter = $state('');
  let errCatFilter = $state('');
  let errTaskFilter = $state('');
  let showGroupedErrors = $state(false);
  let toolTaskFilter = $state('');
  let toolStatusFilter = $state('');
  let usageAgentFilter = $state('');
  let expandedItemKey = $state<string | null>(null);

  function formatUsd(microUsd: number): string {
    return `$${(microUsd / 1_000_000).toFixed(4)}`;
  }

  function formatRss(bytes: number | null | undefined): string {
    if (bytes == null) return 'N/A';
    return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  }

  async function refreshCurrentTab(probeProviders = false) {
    loading = true;
    errorBanner = null;
    try {
      if (tab === 'runtime') {
        const [sysRes, metRes] = await Promise.all([
          api.systemStatus(probeProviders),
          api.runtimeMetrics(),
        ]);
        dataStore.systemStatus = sysRes.data;
        metrics = metRes.data;
      } else if (tab === 'costs') {
        const res = await api.usageSummary({
          agentId: usageAgentFilter || undefined,
        });
        usage = res.data;
      } else if (tab === 'traces') {
        const res = await api.listTraces({
          taskId: traceTaskFilter || undefined,
          correlationId: traceCorrFilter || undefined,
          limit: 30,
        });
        traces = res.data;
      } else if (tab === 'logs') {
        const res = await api.listLogs({
          level: logLevelFilter || undefined,
          taskId: logTaskFilter || undefined,
          correlationId: logCorrFilter || undefined,
          q: logQueryFilter || undefined,
          limit: 60,
        });
        logs = res.data;
      } else if (tab === 'errors') {
        if (showGroupedErrors) {
          const res = await api.listGroupedErrors({
            category: errCatFilter || undefined,
            taskId: errTaskFilter || undefined,
            limit: 50,
          });
          groupedErrors = res.data;
        } else {
          const res = await api.listErrors({
            category: errCatFilter || undefined,
            taskId: errTaskFilter || undefined,
            limit: 50,
          });
          errors = res.data;
        }
      } else if (tab === 'tools') {
        const res = await api.listToolExecutions({
          taskId: toolTaskFilter || undefined,
          status: toolStatusFilter || undefined,
          limit: 50,
        });
        toolExecs = res.data;
      }
    } catch (e) {
      errorBanner = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  async function inspectTaskTrace(taskId: string) {
    loading = true;
    errorBanner = null;
    tab = 'traces';
    try {
      const res = await api.taskTrace(taskId);
      activeTrace = res.data;
    } catch (e) {
      errorBanner = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  function switchTab(next: DebugTab) {
    tab = next;
    void refreshCurrentTab(false);
  }

  $effect(() => {
    if (initialTaskId) {
      traceTaskFilter = initialTaskId;
      void inspectTaskTrace(initialTaskId);
    }
  });

  onMount(() => {
    if (!initialTaskId) {
      void refreshCurrentTab(false);
    }
  });
</script>

<div class="col" style="gap: 16px;">
  <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px;">
    <div>
      <h1 style="margin: 0; font-size: 20px;">Observability, Costs &amp; Debugging (K1–K9)</h1>
      <p class="muted" style="margin: 4px 0 0;">
        Live runtime health, token &amp; cost accounting, secret-redacted logs, categorized errors, and correlation trace timelines.
      </p>
    </div>
    <div class="row" style="gap: 6px; flex-wrap: wrap;">
      <button class="btn btn-sm {tab === 'runtime' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('runtime')}>
        Runtime &amp; Health
      </button>
      <button class="btn btn-sm {tab === 'costs' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('costs')}>
        Costs &amp; Usage
      </button>
      <button class="btn btn-sm {tab === 'traces' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('traces')}>
        Traces
      </button>
      <button class="btn btn-sm {tab === 'logs' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('logs')}>
        Structured Logs
      </button>
      <button class="btn btn-sm {tab === 'errors' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('errors')}>
        Errors
      </button>
      <button class="btn btn-sm {tab === 'tools' ? 'btn-primary' : ''}" type="button" onclick={() => switchTab('tools')}>
        Tool Calls
      </button>
      <button class="btn btn-sm" type="button" disabled={loading} onclick={() => refreshCurrentTab(false)}>
        {loading ? 'Refreshing...' : 'Refresh'}
      </button>
    </div>
  </div>

  {#if errorBanner}
    <div class="banner banner-danger">{errorBanner}</div>
  {/if}

  {#if tab === 'runtime'}
    {@const sys = dataStore.systemStatus}
    <div class="card col" style="gap: 12px;">
      <div class="row" style="justify-content: space-between;">
        <strong>Subsystem Readiness &amp; Probes (K8)</strong>
        <button class="btn btn-sm" type="button" disabled={loading} onclick={() => refreshCurrentTab(true)}>
          Probe Providers Now
        </button>
      </div>
      {#if sys}
        <div class="grid-cards">
          <div class="card">
            <div class="muted">Overall Status</div>
            <div style="margin-top: 4px;">
              <span class="badge {sys.overall_status === 'healthy' ? 'badge-success' : sys.overall_status === 'unhealthy' ? 'badge-danger' : 'badge-warning'}">
                {sys.overall_status || 'healthy'}
              </span>
            </div>
          </div>
          <div class="card">
            <div class="muted">SQLite Database</div>
            <div style="margin-top: 4px;"><strong>{sys.database}</strong></div>
          </div>
          <div class="card">
            <div class="muted">Providers Configured</div>
            <div style="margin-top: 4px;"><strong>{sys.providers.length}</strong></div>
          </div>
          <div class="card">
            <div class="muted">MCP / Channels</div>
            <div style="margin-top: 4px;"><strong>{sys.mcp_servers.length} / {sys.channels.length}</strong></div>
          </div>
        </div>
        {#if sys.degraded_components && sys.degraded_components.length > 0}
          <div class="banner banner-warn">
            Degraded subsystems: {sys.degraded_components.join(', ')}
          </div>
        {/if}
      {/if}
    </div>

    {#if metrics}
      <div class="card col" style="gap: 12px;">
        <strong>Live Runtime Metrics (K4)</strong>
        <div class="grid-cards">
          <div class="card"><div class="muted">Active / DB Running Tasks</div><strong>{metrics.active_tasks} / {metrics.running_tasks_db}</strong></div>
          <div class="card"><div class="muted">Paused / Waiting Tasks</div><strong>{metrics.paused_or_waiting_tasks}</strong></div>
          <div class="card"><div class="muted">Active Subagents</div><strong>{metrics.active_subagents}</strong></div>
          <div class="card"><div class="muted">WS Clients Connected</div><strong>{metrics.ws_clients}</strong></div>
          <div class="card"><div class="muted">Active Processes / Browsers</div><strong>{metrics.active_processes} / {metrics.active_browser_sessions}</strong></div>
          <div class="card"><div class="muted">DB Write Queue / Sub Count</div><strong>{metrics.write_queue_depth} / {metrics.event_bus_subscribers}</strong></div>
          <div class="card"><div class="muted">Process Memory RSS</div><strong>{formatRss(metrics.process_memory_rss_bytes)}</strong></div>
          <div class="card"><div class="muted">Recent Errors (1h)</div><strong>{metrics.recent_errors_1h}</strong></div>
        </div>
      </div>
    {/if}

  {:else if tab === 'costs'}
    <div class="card row" style="gap: 8px; flex-wrap: wrap;">
      <select class="select" style="max-width: 220px;" bind:value={usageAgentFilter}>
        <option value="">All Agents</option>
        {#each dataStore.agents as ag}
          <option value={ag.id}>{ag.name}</option>
        {/each}
      </select>
      <button class="btn btn-sm btn-primary" type="button" onclick={() => refreshCurrentTab(false)}>Apply</button>
    </div>

    {#if usage}
      <div class="grid-cards">
        <div class="card"><div class="muted">Total Input Tokens</div><strong>{usage.total_input_tokens}</strong></div>
        <div class="card"><div class="muted">Total Output Tokens</div><strong>{usage.total_output_tokens}</strong></div>
        <div class="card"><div class="muted">Estimated Total Spend</div><strong>{formatUsd(usage.estimated_cost_micro_usd)}</strong></div>
        <div class="card"><div class="muted">Model Calls (Estimated)</div><strong>{usage.record_count} ({usage.estimated_record_count})</strong></div>
      </div>

      <div class="grid-cards" style="grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));">
        <div class="card table-wrap">
          <strong>By Provider</strong>
          <table>
            <thead><tr><th>Provider</th><th>Tokens</th><th>Est. Cost</th></tr></thead>
            <tbody>
              {#each usage.by_provider as row}
                <tr><td>{row.label}</td><td>{row.total_tokens}</td><td>{formatUsd(row.estimated_cost_micro_usd)}</td></tr>
              {:else}
                <tr><td colspan="3" class="muted">No provider usage recorded yet.</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
        <div class="card table-wrap">
          <strong>By Model</strong>
          <table>
            <thead><tr><th>Model</th><th>Calls</th><th>Est. Cost</th></tr></thead>
            <tbody>
              {#each usage.by_model as row}
                <tr><td>{row.label}</td><td>{row.call_count}</td><td>{formatUsd(row.estimated_cost_micro_usd)}</td></tr>
              {:else}
                <tr><td colspan="3" class="muted">No model usage recorded yet.</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}

  {:else if tab === 'traces'}
    <div class="card row" style="gap: 8px; flex-wrap: wrap;">
      <input class="input" style="max-width: 220px;" placeholder="Filter task_id..." bind:value={traceTaskFilter} />
      <input class="input" style="max-width: 240px;" placeholder="Filter correlation_id..." bind:value={traceCorrFilter} />
      <button class="btn btn-sm btn-primary" type="button" onclick={() => refreshCurrentTab(false)}>Search Traces</button>
      {#if activeTrace}
        <button class="btn btn-sm" type="button" onclick={() => (activeTrace = null)}>Back to Trace List</button>
      {/if}
    </div>

    {#if activeTrace}
      <div class="card col" style="gap: 10px;">
        <div class="row" style="justify-content: space-between; flex-wrap: wrap;">
          <div>
            <strong>Task Trace: <span class="mono">{activeTrace.task.id}</span></strong>
            <div class="mono muted">Correlation: {activeTrace.root_correlation_id}</div>
          </div>
          <div class="row">
            <span class="badge">{activeTrace.task.status}</span>
            <span class="badge">Tokens: {activeTrace.usage_rollup.total_input_tokens + activeTrace.usage_rollup.total_output_tokens}</span>
            <span class="badge">Cost: {formatUsd(activeTrace.usage_rollup.total_cost_micro_usd)}</span>
          </div>
        </div>
        {#if activeTrace.subagent_runs.length > 0}
          <div>
            <strong>Subagent Delegations ({activeTrace.subagent_runs.length})</strong>
            {#each activeTrace.subagent_runs as sr}
              <div class="mono muted" style="font-size: 12px; margin-top: 4px;">
                depth {String(sr.depth)} · {String(sr.id)} · child={String(sr.child_task_id)} · {String(sr.status)}
              </div>
            {/each}
          </div>
        {/if}
        <strong>Chronological Trace Timeline ({activeTrace.timeline.length})</strong>
        <div class="col" style="gap: 6px;">
          {#each activeTrace.timeline as item, idx}
            {@const itemKey = `tl_${idx}`}
            <div class="col" style="border-top: 1px solid var(--border-default); padding-top: 6px;">
              <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap;">
                <div class="row" style="gap: 6px;">
                  <span class="badge">{item.source}</span>
                  <strong>{item.kind}</strong>
                  <span class="badge {item.status === 'error' || item.status === 'failed' ? 'badge-danger' : 'badge-info'}">{item.status}</span>
                  {#if item.duration_ms != null}
                    <span class="mono muted">{item.duration_ms}ms</span>
                  {/if}
                </div>
                <div class="row">
                  <span class="mono muted" style="font-size: 11px;">{item.timestamp}</span>
                  <button
                    class="btn btn-sm"
                    type="button"
                    onclick={() => (expandedItemKey = expandedItemKey === itemKey ? null : itemKey)}
                  >
                    {expandedItemKey === itemKey ? 'Hide' : 'Details'}
                  </button>
                </div>
              </div>
              <div class="muted">{item.summary}</div>
              {#if expandedItemKey === itemKey}
                <pre class="mono" style="font-size: 11px; white-space: pre-wrap; margin: 4px 0 0;">{JSON.stringify(item.details, null, 2)}</pre>
              {/if}
            </div>
          {:else}
            <div class="muted">No timeline items recorded for this task.</div>
          {/each}
        </div>
      </div>
    {:else}
      <div class="card table-wrap">
        <table>
          <thead>
            <tr>
              <th>Task</th>
              <th>Status</th>
              <th>Correlation ID</th>
              <th>Events / Spans / Tools / Errors</th>
              <th>Tokens</th>
              <th>Inspect</th>
            </tr>
          </thead>
          <tbody>
            {#each traces as tr}
              <tr>
                <td>
                  <div class="mono" style="font-size: 12px;">{tr.task_id}</div>
                  <div class="muted" style="max-width: 260px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{tr.prompt_redacted}</div>
                </td>
                <td><span class="badge">{tr.status}</span></td>
                <td class="mono" style="font-size: 12px;">{tr.correlation_id}</td>
                <td>{tr.event_count} / {tr.span_count} / {tr.tool_count} / {tr.error_count}</td>
                <td>{tr.total_tokens} ({formatUsd(tr.total_cost_micro_usd)})</td>
                <td><button class="btn btn-sm btn-primary" type="button" onclick={() => inspectTaskTrace(tr.task_id)}>Open Trace</button></td>
              </tr>
            {:else}
              <tr><td colspan="6" class="muted">No task traces recorded yet.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}

  {:else if tab === 'logs'}
    <div class="card row" style="gap: 8px; flex-wrap: wrap;">
      <select class="select" style="max-width: 140px;" bind:value={logLevelFilter}>
        <option value="">All Levels</option>
        <option value="TRACE">TRACE</option>
        <option value="DEBUG">DEBUG</option>
        <option value="INFO">INFO</option>
        <option value="WARN">WARN</option>
        <option value="ERROR">ERROR</option>
      </select>
      <input class="input" style="max-width: 190px;" placeholder="task_id..." bind:value={logTaskFilter} />
      <input class="input" style="max-width: 190px;" placeholder="correlation_id..." bind:value={logCorrFilter} />
      <input class="input" style="max-width: 220px;" placeholder="Search message/module..." bind:value={logQueryFilter} />
      <button class="btn btn-sm btn-primary" type="button" onclick={() => refreshCurrentTab(false)}>Filter Logs</button>
    </div>

    <div class="card table-wrap">
      <table>
        <thead>
          <tr><th>Time</th><th>Level</th><th>Module</th><th>IDs</th><th>Message</th></tr>
        </thead>
        <tbody>
          {#each logs as log}
            <tr>
              <td class="mono" style="font-size: 11px;">{log.timestamp}</td>
              <td><span class="badge {log.level === 'ERROR' ? 'badge-danger' : log.level === 'WARN' ? 'badge-warning' : 'badge-info'}">{log.level}</span></td>
              <td class="mono" style="font-size: 11px;">{log.target}</td>
              <td class="mono" style="font-size: 11px;">
                {#if log.task_id}tsk={log.task_id.slice(0, 12)} {/if}
                {#if log.correlation_id}cor={log.correlation_id.slice(0, 12)}{/if}
              </td>
              <td>{log.message}</td>
            </tr>
          {:else}
            <tr><td colspan="5" class="muted">No structured logs matching current filters.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

  {:else if tab === 'errors'}
    <div class="card row" style="gap: 8px; flex-wrap: wrap;">
      <select class="select" style="max-width: 160px;" bind:value={errCatFilter}>
        <option value="">All Categories</option>
        <option value="provider">provider</option>
        <option value="tool">tool</option>
        <option value="permission">permission</option>
        <option value="validation">validation</option>
        <option value="storage">storage</option>
        <option value="network">network</option>
        <option value="internal">internal</option>
      </select>
      <input class="input" style="max-width: 200px;" placeholder="task_id..." bind:value={errTaskFilter} />
      <label class="row">
        <input type="checkbox" bind:checked={showGroupedErrors} />
        <span>Grouped view</span>
      </label>
      <button class="btn btn-sm btn-primary" type="button" onclick={() => refreshCurrentTab(false)}>Filter Errors</button>
    </div>

    <div class="card table-wrap">
      {#if showGroupedErrors}
        <table>
          <thead><tr><th>Category</th><th>Code</th><th>Recovery</th><th>Count</th><th>Latest Message</th></tr></thead>
          <tbody>
            {#each groupedErrors as g}
              <tr>
                <td>{g.category}/{g.subcategory}</td>
                <td class="mono">{g.error_code}</td>
                <td><span class="badge">{g.recovery_action}</span></td>
                <td><strong>{g.occurrences}</strong></td>
                <td>{g.latest_message_redacted}</td>
              </tr>
            {:else}
              <tr><td colspan="5" class="muted">No error groups recorded.</td></tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <table>
          <thead><tr><th>Category</th><th>Code</th><th>Recovery</th><th>Task / Corr</th><th>Message</th></tr></thead>
          <tbody>
            {#each errors as er}
              <tr>
                <td>{er.category}/{er.subcategory}</td>
                <td class="mono">{er.error_code}</td>
                <td><span class="badge">{er.recovery_action}</span></td>
                <td class="mono" style="font-size: 11px;">
                  {#if er.task_id}tsk={er.task_id.slice(0, 12)} {/if}
                  {#if er.correlation_id}cor={er.correlation_id.slice(0, 12)}{/if}
                </td>
                <td>{er.message_redacted}</td>
              </tr>
            {:else}
              <tr><td colspan="5" class="muted">No errors matching filters.</td></tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>

  {:else if tab === 'tools'}
    <div class="card row" style="gap: 8px; flex-wrap: wrap;">
      <input class="input" style="max-width: 210px;" placeholder="task_id..." bind:value={toolTaskFilter} />
      <select class="select" style="max-width: 150px;" bind:value={toolStatusFilter}>
        <option value="">All Statuses</option>
        <option value="succeeded">succeeded</option>
        <option value="failed">failed</option>
        <option value="denied">denied</option>
        <option value="timed_out">timed_out</option>
      </select>
      <button class="btn btn-sm btn-primary" type="button" onclick={() => refreshCurrentTab(false)}>Filter Tools</button>
    </div>

    <div class="col" style="gap: 8px;">
      {#each toolExecs as te}
        <div class="card col" style="gap: 6px;">
          <div class="row" style="justify-content: space-between; flex-wrap: wrap;">
            <div class="row" style="gap: 8px;">
              <strong>{te.tool_name}</strong>
              <span class="badge {te.status === 'succeeded' ? 'badge-success' : 'badge-danger'}">{te.status}</span>
              {#if te.duration_ms != null}<span class="mono muted">{te.duration_ms}ms</span>{/if}
            </div>
            <button
              class="btn btn-sm"
              type="button"
              onclick={() => (expandedItemKey = expandedItemKey === te.id ? null : te.id)}
            >
              {expandedItemKey === te.id ? 'Hide Payloads' : 'Inspect Redacted Payloads'}
            </button>
          </div>
          <div class="mono muted" style="font-size: 11px;">task={te.task_id} · corr={te.correlation_id}</div>
          {#if expandedItemKey === te.id}
            <pre class="mono" style="font-size: 11px; white-space: pre-wrap;">Args: {JSON.stringify(te.args_redacted_json, null, 2)}</pre>
            {#if te.output_redacted}
              <pre class="mono" style="font-size: 11px; white-space: pre-wrap;">Output: {te.output_redacted}</pre>
            {/if}
            {#if te.error_text}
              <pre class="mono" style="font-size: 11px; white-space: pre-wrap; color: var(--danger, #e11d48);">Error: {te.error_text}</pre>
            {/if}
          {/if}
        </div>
      {:else}
        <div class="card muted">No tool execution records found.</div>
      {/each}
    </div>
  {/if}
</div>
