<script lang="ts">
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type { NotificationPreferences } from '../../types/api';

  let { onNavigate }: { onNavigate: (path: string) => void } = $props();

  let unreadOnly = $state(false);
  let categoryFilter = $state('');
  let severityFilter = $state('');
  let savedBanner = $state<string | null>(null);

  let filteredNotifications = $derived(
    dataStore.notifications.filter((n) => {
      if (unreadOnly && n.read_at) return false;
      if (categoryFilter && n.category !== categoryFilter) return false;
      if (severityFilter && n.severity !== severityFilter) return false;
      return true;
    }),
  );

  async function markRead(id: string) {
    await api.markNotificationRead(id);
    await dataStore.refreshNotifications();
  }

  async function markAllRead() {
    await api.markAllNotificationsRead();
    await dataStore.refreshNotifications();
  }

  async function savePrefs(prefs: NotificationPreferences) {
    savedBanner = null;
    const res = await api.updateNotificationPreferences(prefs);
    dataStore.notificationPrefs = res.data;
    savedBanner = 'Notification preferences updated.';
  }
</script>

<div class="col" style="gap: 16px;">
  <div class="row" style="justify-content: space-between;">
    <h1 style="margin: 0; font-size: 20px;">Notifications ({dataStore.unreadCount} unread)</h1>
    <button class="btn btn-sm" type="button" onclick={markAllRead}>Mark All Read</button>
  </div>

  {#if savedBanner}
    <div class="banner">{savedBanner}</div>
  {/if}

  <div class="card row">
    <label class="row">
      <input type="checkbox" bind:checked={unreadOnly} />
      <span>Unread only</span>
    </label>
    <select class="select" style="max-width: 170px;" bind:value={categoryFilter}>
      <option value="">All categories</option>
      <option value="task">Task</option>
      <option value="approval">Approval</option>
      <option value="input">Input Requested</option>
      <option value="system">System</option>
      <option value="budget">Budget</option>
    </select>
    <select class="select" style="max-width: 170px;" bind:value={severityFilter}>
      <option value="">All severities</option>
      <option value="info">Info</option>
      <option value="warning">Warning</option>
      <option value="error">Error</option>
    </select>
  </div>

  <div class="col">
    {#each filteredNotifications as n}
      <div class="card row" style="justify-content: space-between;">
        <div class="col" style="gap: 4px;">
          <div class="row">
            <span class="badge {n.severity === 'error' ? 'badge-danger' : n.severity === 'warning' ? 'badge-warning' : 'badge-info'}">
              {n.severity}
            </span>
            <span class="badge">{n.category}</span>
            <strong>{n.title}</strong>
            {#if !n.read_at}
              <span class="badge badge-info">Unread</span>
            {/if}
          </div>
          <div class="muted">{n.body}</div>
        </div>
        <div class="row">
          {#if n.action_url}
            <button class="btn btn-sm" type="button" onclick={() => onNavigate(n.action_url!)}>Open</button>
          {/if}
          {#if !n.read_at}
            <button class="btn btn-sm btn-primary" type="button" onclick={() => markRead(n.id)}>Mark Read</button>
          {/if}
        </div>
      </div>
    {:else}
      <div class="card muted">No notifications matching filters.</div>
    {/each}
  </div>

  {#if dataStore.notificationPrefs}
    {@const prefs = dataStore.notificationPrefs}
    <div class="card col">
      <strong>Notification Preferences</strong>
      <div class="row">
        <label class="row">
          <input
            type="checkbox"
            checked={prefs.quiet_mode}
            onchange={(e) => savePrefs({ ...prefs, quiet_mode: (e.target as HTMLInputElement).checked })}
          />
          <span>Quiet Mode (suppress low-priority alerts)</span>
        </label>
        <label class="row">
          <input
            type="checkbox"
            checked={prefs.channel_forwarding_enabled}
            onchange={(e) =>
              savePrefs({ ...prefs, channel_forwarding_enabled: (e.target as HTMLInputElement).checked })}
          />
          <span>Forward critical notifications to enabled messaging channels</span>
        </label>
      </div>
      <div class="row">
        <label class="col">
          <span class="muted">Minimum Severity</span>
          <select
            class="select"
            value={prefs.min_severity}
            onchange={(e) =>
              savePrefs({
                ...prefs,
                min_severity: (e.target as HTMLSelectElement).value as 'info' | 'warning' | 'error',
              })}
          >
            <option value="info">Info & above</option>
            <option value="warning">Warning & Error</option>
            <option value="error">Error only</option>
          </select>
        </label>
        <label class="col">
          <span class="muted">Channel Forward Min Severity</span>
          <select
            class="select"
            value={prefs.channel_min_severity}
            onchange={(e) =>
              savePrefs({
                ...prefs,
                channel_min_severity: (e.target as HTMLSelectElement).value as 'info' | 'warning' | 'error',
              })}
          >
            <option value="info">Info & above</option>
            <option value="warning">Warning & Error</option>
            <option value="error">Error only</option>
          </select>
        </label>
      </div>
    </div>
  {/if}
</div>
