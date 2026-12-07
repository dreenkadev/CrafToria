<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import type { WorldMountHandle } from '../world/engine';
  import type { AgentRecord } from '../types/api';
  import { dataStore, prefStore } from '../services/stores.svelte';

  let {
    onNavigate,
    onOpenQuickControl,
  }: {
    onNavigate: (path: string) => void;
    onOpenQuickControl: () => void;
  } = $props();

  let canvasContainer: HTMLDivElement | undefined = $state();
  let mountHandle: WorldMountHandle | null = null;
  let canvasError = $state<string | null>(null);
  let textMode = $state<boolean>(false);
  let selectedAgent = $state<AgentRecord | null>(null);

  let mainAgent = $derived(
    selectedAgent ?? dataStore.agents[0] ?? null,
  );
  let activeTasksCount = $derived(
    dataStore.tasks.filter(
      (t) => t.status === 'RUNNING' || t.status === 'PLANNING' || t.status === 'AWAITING_APPROVAL' || t.status === 'WAITING_FOR_INPUT',
    ).length,
  );
  let pendingApprovals = $derived(
    dataStore.approvals.filter((a) => a.status === 'pending').length,
  );

  async function initWorld() {
    if (textMode || !canvasContainer) return;
    canvasError = null;
    try {
      const { mountWorldCanvas } = await import('../world/engine');
      mountHandle = await mountWorldCanvas(
        canvasContainer,
        {
          agents: dataStore.agents,
          tasks: dataStore.tasks,
          workspaces: dataStore.workspaces,
          artifacts: dataStore.artifacts,
          livePositions: dataStore.livePositions,
          reducedMotion: prefStore.reducedMotion,
        },
        (agent) => {
          selectedAgent = agent;
          onOpenQuickControl();
        },
      );
    } catch (err) {
      canvasError = err instanceof Error ? err.message : 'WebGL/Canvas unavailable';
      textMode = true;
    }
  }

  $effect(() => {
    const snap = {
      agents: dataStore.agents,
      tasks: dataStore.tasks,
      workspaces: dataStore.workspaces,
      artifacts: dataStore.artifacts,
      livePositions: dataStore.livePositions,
      reducedMotion: prefStore.reducedMotion,
    };
    if (mountHandle && !textMode) {
      mountHandle.update(snap);
    }
  });

  function toggleTextMode() {
    if (!textMode) {
      mountHandle?.destroy();
      mountHandle = null;
      textMode = true;
    } else {
      textMode = false;
      queueMicrotask(() => void initWorld());
    }
  }

  onMount(() => {
    void initWorld();
  });

  onDestroy(() => {
    mountHandle?.destroy();
    mountHandle = null;
  });
</script>

<div class="world-shell">
  <header class="world-hud">
    <div class="row">
      <strong class="brand">CrafToria</strong>
      <span class="badge">{prefStore.uiMode === 'beginner' ? 'Beginner' : 'Advanced'}</span>
      <span class="badge">{activeTasksCount} active task{activeTasksCount === 1 ? '' : 's'}</span>
      {#if dataStore.providers.length === 0}
        <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/providers')}>
          Offline / No AI Provider
        </button>
      {/if}
    </div>

    <div class="row">
      <button
        class="btn btn-sm"
        type="button"
        aria-label="Notifications"
        onclick={() => onNavigate('/dashboard/notifications')}
      >
        Alerts ({dataStore.unreadCount})
      </button>
      {#if pendingApprovals > 0}
        <button
          class="btn btn-sm btn-danger"
          type="button"
          onclick={() => onNavigate('/dashboard/approvals')}
        >
          Approvals ({pendingApprovals})
        </button>
      {/if}
      <button class="btn btn-sm" type="button" onclick={toggleTextMode}>
        {textMode ? 'Canvas Mode' : 'Text Mode'}
      </button>
      <button class="btn btn-sm" type="button" onclick={onOpenQuickControl}>
        Quick Control (Ctrl+.)
      </button>
      <button
        class="btn btn-sm btn-primary"
        type="button"
        onclick={() => onNavigate('/dashboard')}
      >
        Open Control Dashboard →
      </button>
    </div>
  </header>

  <main class="world-stage">
    {#if textMode}
      <section class="text-world card" aria-label="Accessible Text Mode World">
        <div class="row" style="justify-content: space-between; margin-bottom: 12px;">
          <div>
            <h1 style="margin: 0; font-size: 18px;">CrafToria World — Text Mode</h1>
            <p class="muted" style="margin: 4px 0 0;">
              {#if canvasError}
                Graphics renderer unavailable ({canvasError}). Operating in accessible Text Mode.
              {:else}
                Live world state overview without GPU rendering.
              {/if}
            </p>
          </div>
          <div class="row">
            <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/chat')}>
              Open Chat
            </button>
            <button class="btn btn-sm btn-primary" type="button" onclick={onOpenQuickControl}>
              Quick Control
            </button>
          </div>
        </div>

        <div class="grid-cards">
          {#each dataStore.agents as ag}
            <button
              class="card agent-card"
              type="button"
              onclick={() => {
                selectedAgent = ag;
                onOpenQuickControl();
              }}
            >
              <div class="row" style="justify-content: space-between;">
                <strong>{ag.name}</strong>
                <span class="badge">{ag.status}</span>
              </div>
              <div class="muted" style="margin-top: 6px; text-align: left;">
                Model: {ag.preferred_model_id || 'Provider default'}
              </div>
            </button>
          {:else}
            <div class="card">No agents registered yet.</div>
          {/each}
        </div>

        <h2 style="margin: 18px 0 8px; font-size: 15px;">Workspaces ({dataStore.workspaces.length})</h2>
        <div class="grid-cards">
          {#each dataStore.workspaces as ws}
            <div class="card">
              <div class="row" style="justify-content: space-between;">
                <strong>{ws.name}</strong>
                <span class="badge {ws.accessible ? 'badge-success' : 'badge-danger'}">
                  {ws.accessible ? 'Ready' : 'Offline'}
                </span>
              </div>
              <div class="mono muted" style="margin-top: 6px;">{ws.root_path}</div>
            </div>
          {:else}
            <div class="muted">No workspaces registered yet. Add one in Workspaces & Artifacts.</div>
          {/each}
        </div>
      </section>
    {:else}
      <div class="world-canvas" bind:this={canvasContainer} aria-label="CrafToria 2D Pixel World"></div>
    {/if}
  </main>

  <footer class="world-footer">
    <div class="row">
      <span class="badge {dataStore.wsStatus === 'connected' ? 'badge-success' : 'badge-warning'}">
        WS: {dataStore.wsStatus}
      </span>
      {#if mainAgent}
        <span>
          Agent: <strong>{mainAgent.name}</strong> ({mainAgent.status})
        </span>
      {/if}
    </div>
    <div class="row">
      <button class="btn btn-sm" type="button" onclick={() => prefStore.toggleUiMode()}>
        Mode: {prefStore.uiMode}
      </button>
      <button class="btn btn-sm" type="button" onclick={() => prefStore.toggleTheme()}>
        Theme: {prefStore.theme}
      </button>
      <button class="btn btn-sm" type="button" onclick={() => onNavigate('/dashboard/chat')}>
        Chat
      </button>
    </div>
  </footer>
</div>

<style>
  .world-shell {
    display: flex;
    flex-direction: column;
    height: 100vh;
    width: 100%;
    background: #101713;
    color: #f0f2f5;
  }

  .world-hud,
  .world-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px;
    padding: 10px 14px;
    background: var(--world-hud-bg);
    border-bottom: 1px solid #2e343b;
    z-index: 2;
  }

  .world-footer {
    border-top: 1px solid #2e343b;
    border-bottom: none;
  }

  .brand {
    font-size: 16px;
    letter-spacing: 0.4px;
  }

  .world-stage {
    flex: 1;
    min-height: 0;
    position: relative;
    overflow: auto;
  }

  .world-canvas {
    width: 100%;
    height: 100%;
    min-height: 360px;
  }

  .text-world {
    margin: 20px;
    color: var(--text-primary);
  }

  .agent-card {
    text-align: left;
    cursor: pointer;
    color: var(--text-primary);
  }
</style>
