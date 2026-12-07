<script lang="ts">
  import { dataStore, prefStore } from '../services/stores.svelte';
  import OverviewPanel from './panels/OverviewPanel.svelte';
  import ChatPanel from './panels/ChatPanel.svelte';
  import AgentsTasksPanel from './panels/AgentsTasksPanel.svelte';
  import WorkspacesPanel from './panels/WorkspacesPanel.svelte';
  import CapabilitiesPanel from './panels/CapabilitiesPanel.svelte';
  import AutomationChannelsPanel from './panels/AutomationChannelsPanel.svelte';
  import SecurityDevicesPanel from './panels/SecurityDevicesPanel.svelte';
  import ObservabilityNotificationsPanel from './panels/ObservabilityNotificationsPanel.svelte';
  import ObservabilityPanel from './panels/ObservabilityPanel.svelte';
  import SystemPanel from './panels/SystemPanel.svelte';

  let {
    routePath,
    onNavigate,
    onOpenQuickControl,
  }: {
    routePath: string;
    onNavigate: (path: string) => void;
    onOpenQuickControl: () => void;
  } = $props();

  let mobileNavOpen = $state(false);
  let paletteOpen = $state(false);
  let paletteQuery = $state('');

  interface NavItem {
    group: string;
    label: string;
    path: string;
    advancedOnly?: boolean;
  }

  const NAV_ITEMS: NavItem[] = [
    { group: 'Overview & Chat', label: 'Overview', path: '/dashboard' },
    { group: 'Overview & Chat', label: 'Chat', path: '/dashboard/chat' },
    { group: 'Agents & Execution', label: 'Agents', path: '/dashboard/agents' },
    { group: 'Agents & Execution', label: 'Tasks', path: '/dashboard/tasks' },
    { group: 'Agents & Execution', label: 'Workspaces & Artifacts', path: '/dashboard/workspaces' },
    { group: 'Capabilities & Integrations', label: 'Providers & Models', path: '/dashboard/providers' },
    { group: 'Capabilities & Integrations', label: 'Skills, Tools & Memory', path: '/dashboard/capabilities', advancedOnly: true },
    { group: 'Capabilities & Integrations', label: 'Channels & Automation', path: '/dashboard/channels' },
    { group: 'Security & Governance', label: 'Approvals & Audit', path: '/dashboard/approvals' },
    { group: 'Security & Governance', label: 'Devices & Pairing', path: '/dashboard/devices' },
    { group: 'Observability & System', label: 'Observability & Logs', path: '/dashboard/observability' },
    { group: 'Observability & System', label: 'Notifications', path: '/dashboard/notifications' },
    { group: 'Observability & System', label: 'System & Settings', path: '/dashboard/system' },
  ];

  const GROUPS = [
    'Overview & Chat',
    'Agents & Execution',
    'Capabilities & Integrations',
    'Security & Governance',
    'Observability & System',
  ];

  let visibleNav = $derived(
    NAV_ITEMS.filter((i) => !i.advancedOnly || prefStore.uiMode === 'advanced'),
  );

  let paletteResults = $derived(
    NAV_ITEMS.filter((i) =>
      i.label.toLowerCase().includes(paletteQuery.trim().toLowerCase()) ||
      i.path.toLowerCase().includes(paletteQuery.trim().toLowerCase()),
    ),
  );

  function go(path: string) {
    mobileNavOpen = false;
    paletteOpen = false;
    onNavigate(path);
  }

  function handleKeydown(ev: KeyboardEvent) {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
      ev.preventDefault();
      paletteOpen = !paletteOpen;
      paletteQuery = '';
    } else if (ev.key === 'Escape' && paletteOpen) {
      paletteOpen = false;
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="dash-shell">
  <aside class="dash-sidebar {mobileNavOpen ? 'open' : ''}" aria-label="Control Navigation">
    <div class="row" style="justify-content: space-between; margin-bottom: 14px;">
      <strong style="font-size: 16px;">CrafToria</strong>
      <button class="btn btn-sm" type="button" onclick={() => go('/')}>World →</button>
    </div>

    <nav class="col" style="gap: 14px;">
      {#each GROUPS as grp}
        {@const items = visibleNav.filter((n) => n.group === grp)}
        {#if items.length > 0}
          <div class="col" style="gap: 4px;">
            <div class="nav-group">{grp}</div>
            {#each items as item}
              <button
                type="button"
                class="btn nav-item {routePath === item.path ? 'btn-primary' : ''}"
                onclick={() => go(item.path)}
              >
                {item.label}
              </button>
            {/each}
          </div>
        {/if}
      {/each}
    </nav>
  </aside>

  <div class="dash-main">
    <header class="dash-topbar">
      <div class="row">
        <button
          class="btn btn-sm mobile-menu-btn"
          type="button"
          aria-label="Toggle menu"
          onclick={() => (mobileNavOpen = !mobileNavOpen)}
        >
          Menu
        </button>
        <button class="btn btn-sm" type="button" onclick={() => (paletteOpen = true)}>
          Command Search (Ctrl+K)
        </button>
        <button class="btn btn-sm" type="button" onclick={onOpenQuickControl}>
          Quick Control (Ctrl+.)
        </button>
      </div>

      <div class="row">
        <span class="badge {dataStore.wsStatus === 'connected' ? 'badge-success' : 'badge-warning'}">
          WS: {dataStore.wsStatus}
        </span>
        <button class="btn btn-sm" type="button" onclick={() => prefStore.toggleUiMode()}>
          {prefStore.uiMode === 'beginner' ? 'Beginner' : 'Advanced'}
        </button>
        <button class="btn btn-sm" type="button" onclick={() => prefStore.toggleTheme()}>
          {prefStore.theme === 'dark' ? 'Dark' : 'Light'}
        </button>
        <button class="btn btn-sm" type="button" onclick={() => go('/dashboard/notifications')}>
          Alerts ({dataStore.unreadCount})
        </button>
      </div>
    </header>

    <main class="dash-content">
      {#if dataStore.wsStatus === 'reconnecting'}
        <div class="banner banner-warn" style="margin-bottom: 12px;">
          <span>Live WebSocket connection interrupted — reconnecting and resyncing...</span>
          <button class="btn btn-sm" type="button" onclick={() => dataStore.refreshAll()}>
            Refresh Now
          </button>
        </div>
      {/if}

      {#if routePath === '/dashboard/chat'}
        <ChatPanel />
      {:else if routePath === '/dashboard/agents'}
        <AgentsTasksPanel initialTab="agents" />
      {:else if routePath === '/dashboard/tasks'}
        <AgentsTasksPanel initialTab="tasks" />
      {:else if routePath === '/dashboard/workspaces'}
        <WorkspacesPanel />
      {:else if routePath === '/dashboard/providers'}
        <CapabilitiesPanel initialTab="providers" />
      {:else if routePath === '/dashboard/capabilities'}
        <CapabilitiesPanel initialTab="capabilities" />
      {:else if routePath === '/dashboard/channels'}
        <AutomationChannelsPanel />
      {:else if routePath === '/dashboard/approvals'}
        <SecurityDevicesPanel initialTab="approvals" />
      {:else if routePath === '/dashboard/devices'}
        <SecurityDevicesPanel initialTab="devices" />
      {:else if routePath === '/dashboard/observability'}
        <ObservabilityPanel
          initialTaskId={typeof window !== 'undefined' ? new URLSearchParams(window.location.search).get('task_id') || '' : ''}
        />
      {:else if routePath === '/dashboard/notifications'}
        <ObservabilityNotificationsPanel onNavigate={go} />
      {:else if routePath === '/dashboard/system'}
        <SystemPanel onLoggedOut={() => go('/login')} />
      {:else}
        <OverviewPanel onNavigate={go} />
      {/if}
    </main>
  </div>
</div>

{#if paletteOpen}
  <div
    class="palette-backdrop"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) paletteOpen = false;
    }}
  >
    <div class="card col palette-box" role="dialog" aria-modal="true" aria-label="Command Palette">
      <input
        class="input"
        placeholder="Jump to page (chat, channels, devices, notifications...)"
        bind:value={paletteQuery}
      />
      <div class="col" style="gap: 4px; max-height: 280px; overflow-y: auto;">
        {#each paletteResults as item}
          <button type="button" class="btn nav-item" onclick={() => go(item.path)}>
            <span>{item.label}</span>
            <span class="mono muted" style="margin-left: auto;">{item.path}</span>
          </button>
        {/each}
        <button type="button" class="btn nav-item" onclick={() => go('/')}>
          <span>2D World View</span>
          <span class="mono muted" style="margin-left: auto;">/</span>
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .dash-shell {
    display: flex;
    min-height: 100vh;
  }

  .dash-sidebar {
    width: 245px;
    flex-shrink: 0;
    background: var(--bg-surface);
    border-right: 1px solid var(--border-default);
    padding: 14px;
    overflow-y: auto;
  }

  .nav-group {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.4px;
    color: var(--text-secondary);
    padding: 0 4px;
  }

  .nav-item {
    justify-content: flex-start;
    width: 100%;
  }

  .dash-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .dash-topbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px;
    padding: 10px 18px;
    background: var(--bg-surface);
    border-bottom: 1px solid var(--border-default);
  }

  .dash-content {
    flex: 1;
    padding: 18px;
    max-width: 1280px;
    width: 100%;
    margin: 0 auto;
  }

  .mobile-menu-btn {
    display: none;
  }

  .palette-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.5);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: 80px;
    z-index: 60;
  }

  .palette-box {
    width: min(520px, 92vw);
  }

  @media (max-width: 900px) {
    .mobile-menu-btn {
      display: inline-flex;
    }
    .dash-sidebar {
      display: none;
      position: fixed;
      top: 0;
      bottom: 0;
      left: 0;
      z-index: 40;
    }
    .dash-sidebar.open {
      display: block;
    }
  }
</style>
