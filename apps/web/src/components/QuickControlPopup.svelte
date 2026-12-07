<script lang="ts">
  import { api } from '../services/api';
  import { dataStore, prefStore } from '../services/stores.svelte';

  let {
    open,
    onClose,
    onNavigate,
  }: {
    open: boolean;
    onClose: () => void;
    onNavigate: (path: string) => void;
  } = $props();

  let quickPrompt = $state('');
  let clarifyText = $state('');
  let busy = $state(false);
  let feedback = $state<string | null>(null);

  let mainAgent = $derived(dataStore.agents[0] ?? null);
  let activeTask = $derived(
    dataStore.tasks.find(
      (t) =>
        t.status === 'RUNNING' ||
        t.status === 'PLANNING' ||
        t.status === 'PAUSED' ||
        t.status === 'AWAITING_APPROVAL' ||
        t.status === 'WAITING_FOR_INPUT',
    ) ?? null,
  );
  let pendingApprovals = $derived(dataStore.approvals.filter((a) => a.status === 'pending'));

  async function submitPrompt() {
    const content = quickPrompt.trim();
    if (!content || !mainAgent) return;
    busy = true;
    feedback = null;
    try {
      let sessionId = dataStore.sessions.find((s) => s.agent_id === mainAgent.id && s.status === 'active')?.id;
      if (!sessionId) {
        const created = await api.createSession({
          agent_id: mainAgent.id,
          workspace_id: dataStore.workspaces[0]?.id ?? null,
          title: content.slice(0, 48),
        });
        sessionId = created.data.id;
      }
      await api.postMessage(sessionId, { content });
      quickPrompt = '';
      feedback = 'Dispatched prompt.';
      await dataStore.refreshSessions();
      await dataStore.refreshTasks();
    } catch (err) {
      feedback = err instanceof Error ? err.message : 'Failed to send prompt';
    } finally {
      busy = false;
    }
  }

  async function sendClarification() {
    if (!activeTask?.session_id || !clarifyText.trim()) return;
    busy = true;
    feedback = null;
    try {
      await api.steerSession(activeTask.session_id, 'clarify', clarifyText.trim());
      clarifyText = '';
      feedback = 'Clarification delivered.';
      await dataStore.refreshTasks();
    } catch (err) {
      feedback = err instanceof Error ? err.message : 'Failed to submit clarification';
    } finally {
      busy = false;
    }
  }

  async function handleModelChange(ev: Event) {
    if (!mainAgent) return;
    const modelId = (ev.target as HTMLSelectElement).value || null;
    await api.updateAgent(mainAgent.id, { preferred_model_id: modelId });
    const res = await api.listAgents();
    dataStore.agents = res.data;
  }

  async function decide(id: string, decision: 'approved' | 'denied') {
    await api.decideApproval(id, decision);
    await dataStore.refreshApprovals();
    await dataStore.refreshTasks();
  }

  async function taskAction(action: 'pause' | 'resume' | 'cancel') {
    if (!activeTask) return;
    if (action === 'pause') await api.pauseTask(activeTask.id);
    if (action === 'resume') await api.resumeTask(activeTask.id);
    if (action === 'cancel') await api.cancelTask(activeTask.id);
    await dataStore.refreshTasks();
  }

  function handleKeydown(ev: KeyboardEvent) {
    if (open && ev.key === 'Escape') {
      ev.preventDefault();
      onClose();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="qc-backdrop"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) onClose();
    }}
  >
    <div class="qc-dialog card" role="dialog" aria-modal="true" aria-label="Quick Control Popup">
      <div class="row" style="justify-content: space-between; margin-bottom: 10px;">
        <strong>Quick Control</strong>
        <div class="row">
          <button class="btn btn-sm" type="button" onclick={() => prefStore.toggleUiMode()}>
            Mode: {prefStore.uiMode}
          </button>
          <button class="btn btn-sm" type="button" onclick={onClose}>Close</button>
        </div>
      </div>

      {#if feedback}
        <div class="banner" style="margin-bottom: 10px;">{feedback}</div>
      {/if}

      {#if mainAgent}
        <div class="card" style="margin-bottom: 12px;">
          <div class="row" style="justify-content: space-between;">
            <span><strong>{mainAgent.name}</strong></span>
            <span class="badge">{mainAgent.status}</span>
          </div>
          <label class="col" style="margin-top: 8px;">
            <span class="muted">Preferred Model</span>
            <select
              class="select"
              value={mainAgent.preferred_model_id || ''}
              onchange={handleModelChange}
            >
              <option value="">Provider default</option>
              {#each dataStore.models as m}
                <option value={m.id}>{m.display_name || m.model_name}</option>
              {/each}
            </select>
          </label>
        </div>
      {/if}

      {#if activeTask}
        <div class="card" style="margin-bottom: 12px;">
          <div class="row" style="justify-content: space-between;">
            <strong>Active Task</strong>
            <span class="badge badge-info">{activeTask.status}</span>
          </div>
          <p class="muted" style="margin: 6px 0;">{activeTask.prompt_redacted}</p>
          <div class="row">
            {#if activeTask.status === 'PAUSED'}
              <button class="btn btn-sm btn-primary" type="button" onclick={() => taskAction('resume')}>
                Resume
              </button>
            {:else}
              <button class="btn btn-sm" type="button" onclick={() => taskAction('pause')}>
                Pause
              </button>
            {/if}
            <button class="btn btn-sm btn-danger" type="button" onclick={() => taskAction('cancel')}>
              Cancel
            </button>
          </div>

          {#if activeTask.status === 'WAITING_FOR_INPUT'}
            <div class="col" style="margin-top: 10px;">
              <span class="badge badge-warning">Input Requested</span>
              <div class="row">
                <input
                  class="input"
                  placeholder="Provide clarification..."
                  bind:value={clarifyText}
                />
                <button class="btn btn-sm btn-primary" type="button" disabled={busy} onclick={sendClarification}>
                  Reply
                </button>
              </div>
            </div>
          {/if}
        </div>
      {/if}

      {#if pendingApprovals.length > 0}
        <div class="card" style="margin-bottom: 12px;">
          <strong>Pending Approvals ({pendingApprovals.length})</strong>
          {#each pendingApprovals.slice(0, 2) as ap}
            <div style="margin-top: 8px; padding-top: 8px; border-top: 1px solid var(--border-default);">
              <div class="row" style="justify-content: space-between;">
                <span>{ap.summary}</span>
                <span class="badge badge-warning">{ap.risk_tier}</span>
              </div>
              <div class="row" style="margin-top: 6px;">
                <button class="btn btn-sm btn-primary" type="button" onclick={() => decide(ap.id, 'approved')}>
                  Approve
                </button>
                <button class="btn btn-sm btn-danger" type="button" onclick={() => decide(ap.id, 'denied')}>
                  Deny
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}

      <div class="col" style="margin-bottom: 12px;">
        <label for="qc-prompt" class="muted">Quick Prompt</label>
        <div class="row">
          <input
            id="qc-prompt"
            class="input"
            placeholder="Ask Main Agent to do something..."
            bind:value={quickPrompt}
            onkeydown={(ev) => {
              if (ev.key === 'Enter') void submitPrompt();
            }}
          />
          <button class="btn btn-primary" type="button" disabled={busy || !quickPrompt.trim()} onclick={submitPrompt}>
            Send
          </button>
        </div>
      </div>

      <div class="row" style="justify-content: space-between;">
        <button
          class="btn btn-sm"
          type="button"
          onclick={() => {
            onClose();
            onNavigate('/dashboard/notifications');
          }}
        >
          Notifications ({dataStore.unreadCount})
        </button>
        <button
          class="btn btn-sm btn-primary"
          type="button"
          onclick={() => {
            onClose();
            onNavigate('/dashboard/chat');
          }}
        >
          Open Full Chat →
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .qc-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.55);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    z-index: 50;
  }

  .qc-dialog {
    width: min(520px, 100%);
    max-height: 90vh;
    overflow-y: auto;
  }

  @media (max-width: 767px) {
    .qc-backdrop {
      align-items: flex-end;
      padding: 0;
    }
    .qc-dialog {
      width: 100%;
      border-bottom-left-radius: 0;
      border-bottom-right-radius: 0;
    }
  }
</style>
