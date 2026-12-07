<script lang="ts">
  import { dataStore, prefStore } from '../../services/stores.svelte';

  let { onNavigate }: { onNavigate: (path: string) => void } = $props();

  let runningTasks = $derived(
    dataStore.tasks.filter((t) =>
      ['RUNNING', 'PLANNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT'].includes(t.status),
    ),
  );
  let pendingApprovals = $derived(dataStore.approvals.filter((a) => a.status === 'pending'));
</script>

<div class="col" style="gap: 16px;">
  <div class="row" style="justify-content: space-between;">
    <div>
      <h1 style="margin: 0; font-size: 20px;">Control Overview</h1>
      <p class="muted" style="margin: 4px 0 0;">
        Live operational view of agents, tasks, workspaces, approvals, and external channels.
      </p>
    </div>
    <div class="row">
      <button class="btn" type="button" onclick={() => onNavigate('/')}>Open World View</button>
      <button class="btn btn-primary" type="button" onclick={() => onNavigate('/dashboard/chat')}>
        New / Active Chat
      </button>
    </div>
  </div>

  {#if dataStore.providers.length === 0}
    <div class="banner banner-warn">
      <div>
        <strong>Running in Offline / Zero-Provider Mode.</strong>
        <span class="muted"> All workspace, session, channel, security, and UI workflows remain operational.</span>
      </div>
      <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/providers')}>
        Configure Provider
      </button>
    </div>
  {/if}

  {#if pendingApprovals.length > 0}
    <div class="banner banner-danger">
      <div>
        <strong>{pendingApprovals.length} pending approval{pendingApprovals.length === 1 ? '' : 's'}</strong>
        require your decision before blocked tasks can continue.
      </div>
      <button class="btn btn-sm btn-danger" type="button" onclick={() => onNavigate('/dashboard/approvals')}>
        Review Approvals
      </button>
    </div>
  {/if}

  <div class="grid-cards">
    <div class="card">
      <div class="muted">Active Tasks</div>
      <div style="font-size: 24px; font-weight: 700; margin-top: 4px;">{runningTasks.length}</div>
      <div class="muted">{dataStore.tasks.length} recent total</div>
    </div>
    <div class="card">
      <div class="muted">Registered Agents</div>
      <div style="font-size: 24px; font-weight: 700; margin-top: 4px;">{dataStore.agents.length}</div>
      <div class="muted">Primary controls synchronized</div>
    </div>
    <div class="card">
      <div class="muted">Workspaces</div>
      <div style="font-size: 24px; font-weight: 700; margin-top: 4px;">{dataStore.workspaces.length}</div>
      <div class="muted">{dataStore.artifacts.length} tracked artifacts</div>
    </div>
    <div class="card">
      <div class="muted">System &amp; Health (K8)</div>
      <div style="font-size: 20px; font-weight: 700; margin-top: 4px;">
        <span class="badge {dataStore.systemStatus?.overall_status === 'degraded' ? 'badge-warning' : dataStore.systemStatus?.overall_status === 'unhealthy' ? 'badge-danger' : 'badge-success'}">
          {dataStore.systemStatus?.overall_status || 'healthy'}
        </span>
      </div>
      <div class="muted">
        {dataStore.systemStatus?.ws_clients ?? 0} WS client{(dataStore.systemStatus?.ws_clients ?? 0) === 1 ? '' : 's'} ·
        <button class="btn btn-sm" style="padding: 1px 6px; font-size: 11px;" type="button" onclick={() => onNavigate('/dashboard/observability')}>
          Debug
        </button>
      </div>
    </div>
    <div class="card">
      <div class="muted">Unread Notifications</div>
      <div style="font-size: 24px; font-weight: 700; margin-top: 4px;">{dataStore.unreadCount}</div>
      <div class="muted">{dataStore.channels.length} messaging channels</div>
    </div>
  </div>

  <div class="grid-cards" style="grid-template-columns: repeat(auto-fit, minmax(320px, 1fr));">
    <div class="card col">
      <div class="row" style="justify-content: space-between;">
        <strong>Recent Tasks</strong>
        <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/tasks')}>
          Manage
        </button>
      </div>
      {#each dataStore.tasks.slice(0, 5) as task}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
          <span style="max-width: 70%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">
            {task.prompt_redacted}
          </span>
          <span class="badge">{task.status}</span>
        </div>
      {:else}
        <div class="muted">No tasks recorded yet.</div>
      {/each}
    </div>

    <div class="card col">
      <div class="row" style="justify-content: space-between;">
        <strong>Messaging Channels & Alerts</strong>
        <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/channels')}>
          Configure
        </button>
      </div>
      {#each dataStore.channels as ch}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
          <span>
            <strong>{ch.name || ch.channel_type}</strong>
            {#if prefStore.uiMode === 'advanced'}
              <span class="mono muted"> ({ch.config.mode})</span>
            {/if}
          </span>
          <span class="badge {ch.health_status === 'connected' ? 'badge-success' : 'badge-warning'}">
            {ch.enabled ? ch.health_status : 'disabled'}
          </span>
        </div>
      {:else}
        <div class="muted">Optional Telegram, Discord, and WhatsApp channels can be linked here.</div>
      {/each}
    </div>
  </div>
</div>
