<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { api } from '../../services/api';
  import { renderSafeMarkdown } from '../../services/markdown';
  import { dataStore } from '../../services/stores.svelte';
  import { wsClient } from '../../services/ws';
  import type { MessageRecord, WorkspaceFileEntry } from '../../types/api';

  let selectedSessionId = $state<string | null>(null);
  let searchFilter = $state('');
  let messages = $state<MessageRecord[]>([]);
  let loadingMsgs = $state(false);
  let composerText = $state('');
  let selectedModelId = $state('');
  let planningMode = $state<'auto' | 'required'>('auto');
  let attachments = $state<Array<{ type: 'file_ref'; path: string }>>([]);
  let showFilePicker = $state(false);
  let pickerPath = $state('');
  let pickerFiles = $state<WorkspaceFileEntry[]>([]);
  let newAgentId = $state('');
  let newWorkspaceId = $state('');
  let clarifyInput = $state('');
  let actionError = $state<string | null>(null);
  let sending = $state(false);

  let filteredSessions = $derived(
    dataStore.sessions.filter((s) => {
      if (!searchFilter.trim()) return true;
      const q = searchFilter.toLowerCase();
      return (s.title || s.id).toLowerCase().includes(q);
    }),
  );

  let activeSession = $derived(
    dataStore.sessions.find((s) => s.id === selectedSessionId) ?? dataStore.sessions[0] ?? null,
  );

  let sessionTasks = $derived(
    activeSession ? dataStore.tasks.filter((t) => t.session_id === activeSession.id) : [],
  );

  let runningTask = $derived(
    sessionTasks.find((t) =>
      ['RUNNING', 'PLANNING', 'PAUSED', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT'].includes(t.status),
    ) ?? null,
  );

  let sessionApprovals = $derived(
    dataStore.approvals.filter(
      (a) => a.status === 'pending' && sessionTasks.some((t) => t.id === a.task_id),
    ),
  );

  let boundChannels = $derived(
    activeSession ? dataStore.channels.filter((c) => c.session_id === activeSession.id) : [],
  );

  let liveStream = $derived(
    activeSession ? dataStore.liveStreamBySession[activeSession.id] ?? null : null,
  );

  async function loadMessages(sessionId: string) {
    loadingMsgs = true;
    actionError = null;
    try {
      const res = await api.listMessages(sessionId, undefined, 100);
      messages = res.data;
    } catch (err) {
      actionError = err instanceof Error ? err.message : 'Failed to load messages';
    } finally {
      loadingMsgs = false;
    }
  }

  $effect(() => {
    const sid = activeSession?.id;
    if (sid) {
      wsClient.subscribeTopics([`session:${sid}`]);
      void loadMessages(sid);
    } else {
      messages = [];
    }
  });

  async function handleNewSession() {
    actionError = null;
    const agentId = newAgentId || dataStore.agents[0]?.id;
    if (!agentId) {
      actionError = 'No agent available to start a session.';
      return;
    }
    try {
      const res = await api.createSession({
        agent_id: agentId,
        workspace_id: newWorkspaceId || dataStore.workspaces[0]?.id || null,
        title: `Session ${new Date().toLocaleTimeString()}`,
      });
      await dataStore.refreshSessions();
      selectedSessionId = res.data.id;
    } catch (err) {
      actionError = err instanceof Error ? err.message : 'Failed to create session';
    }
  }

  async function sendMessage() {
    const content = composerText.trim();
    if (!content) return;
    sending = true;
    actionError = null;
    try {
      let sid = activeSession?.id;
      if (!sid) {
        const agentId = newAgentId || dataStore.agents[0]?.id;
        if (!agentId) throw new Error('No agent configured');
        const created = await api.createSession({
          agent_id: agentId,
          workspace_id: newWorkspaceId || dataStore.workspaces[0]?.id || null,
          title: content.slice(0, 48),
        });
        sid = created.data.id;
        selectedSessionId = sid;
        await dataStore.refreshSessions();
      }
      await api.postMessage(sid, {
        content,
        attachments: attachments.length ? attachments : undefined,
        model_id: selectedModelId || null,
        planning_mode: planningMode,
      });
      composerText = '';
      attachments = [];
      await loadMessages(sid);
      await dataStore.refreshTasks();
    } catch (err) {
      actionError = err instanceof Error ? err.message : 'Failed to send message';
    } finally {
      sending = false;
    }
  }

  async function openPicker(path = '') {
    const wsId = activeSession?.workspace_id || newWorkspaceId || dataStore.workspaces[0]?.id;
    if (!wsId) {
      actionError = 'Select or register a workspace first to attach files.';
      return;
    }
    pickerPath = path;
    showFilePicker = true;
    const res = await api.listWorkspaceFiles(wsId, path);
    pickerFiles = res.data;
  }

  function attachFile(entry: WorkspaceFileEntry) {
    if (entry.is_dir) {
      void openPicker(entry.path);
      return;
    }
    if (!attachments.some((a) => a.path === entry.path)) {
      attachments = [...attachments, { type: 'file_ref', path: entry.path }];
    }
    showFilePicker = false;
  }

  async function submitClarification() {
    if (!activeSession || !clarifyInput.trim()) return;
    await api.steerSession(activeSession.id, 'clarify', clarifyInput.trim());
    clarifyInput = '';
    await loadMessages(activeSession.id);
    await dataStore.refreshTasks();
  }

  async function decideApproval(id: string, decision: 'approved' | 'denied') {
    await api.decideApproval(id, decision);
    await dataStore.refreshApprovals();
    await dataStore.refreshTasks();
  }

  async function controlTask(action: 'pause' | 'resume' | 'cancel') {
    if (!runningTask) return;
    if (action === 'pause') await api.pauseTask(runningTask.id);
    if (action === 'resume') await api.resumeTask(runningTask.id);
    if (action === 'cancel') await api.cancelTask(runningTask.id);
    await dataStore.refreshTasks();
  }

  let unsubWs: (() => void) | null = null;
  onMount(() => {
    newAgentId = dataStore.agents[0]?.id ?? '';
    newWorkspaceId = dataStore.workspaces[0]?.id ?? '';
    unsubWs = wsClient.onMessage((frame) => {
      const sid = String(frame.payload?.session_id || '');
      if (
        sid &&
        sid === activeSession?.id &&
        (frame.event.startsWith('session.') ||
          frame.event === 'conversation.message_added' ||
          frame.event === 'task.completed' ||
          frame.event === 'task.failed')
      ) {
        void loadMessages(sid);
      }
    });
  });
  onDestroy(() => {
    unsubWs?.();
  });
</script>

<div class="chat-grid">
  <aside class="card col chat-sessions">
    <div class="row" style="justify-content: space-between;">
      <strong>Sessions</strong>
      <button class="btn btn-sm btn-primary" type="button" onclick={handleNewSession}>+ New</button>
    </div>
    <input class="input" placeholder="Search sessions..." bind:value={searchFilter} />

    {#if dataStore.workspaces.length > 0}
      <select class="select" aria-label="Workspace for new session" bind:value={newWorkspaceId}>
        <option value="">No workspace binding</option>
        {#each dataStore.workspaces as ws}
          <option value={ws.id}>{ws.name}</option>
        {/each}
      </select>
    {/if}

    <div class="col session-list">
      {#each filteredSessions as sess}
        <button
          type="button"
          class="btn session-btn {activeSession?.id === sess.id ? 'btn-primary' : ''}"
          onclick={() => (selectedSessionId = sess.id)}
        >
          <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">
            {sess.title || sess.id.slice(0, 12)}
          </span>
        </button>
      {:else}
        <div class="muted">No sessions yet. Click + New to start chatting.</div>
      {/each}
    </div>
  </aside>

  <section class="card col chat-main">
    <div class="row" style="justify-content: space-between; border-bottom: 1px solid var(--border-default); padding-bottom: 10px;">
      <div>
        <strong>{activeSession ? activeSession.title || 'Active Session' : 'Start a Conversation'}</strong>
        {#if boundChannels.length > 0}
          <span class="badge badge-info" style="margin-left: 8px;">
            Synced with {boundChannels.map((c) => c.channel_type).join(', ')}
          </span>
        {/if}
      </div>
      <div class="row">
        <select class="select" style="width: auto;" aria-label="Model override" bind:value={selectedModelId}>
          <option value="">Agent default model</option>
          {#each dataStore.models as m}
            <option value={m.id}>{m.display_name || m.model_name}</option>
          {/each}
        </select>
        <button
          type="button"
          class="btn btn-sm {planningMode === 'required' ? 'btn-primary' : ''}"
          onclick={() => (planningMode = planningMode === 'required' ? 'auto' : 'required')}
        >
          {planningMode === 'required' ? 'Plan Mode: ON' : 'Plan Mode'}
        </button>
      </div>
    </div>

    {#if actionError}
      <div class="banner banner-danger">{actionError}</div>
    {/if}

    {#if runningTask}
      <div class="banner">
        <div class="row">
          <span class="badge badge-info">{runningTask.status}</span>
          <span class="muted">Iteration {runningTask.iteration_count}</span>
        </div>
        <div class="row">
          {#if runningTask.status === 'PAUSED'}
            <button class="btn btn-sm btn-primary" type="button" onclick={() => controlTask('resume')}>Resume</button>
          {:else}
            <button class="btn btn-sm" type="button" onclick={() => controlTask('pause')}>Pause</button>
          {/if}
          <button class="btn btn-sm btn-danger" type="button" onclick={() => controlTask('cancel')}>Cancel</button>
        </div>
      </div>
    {/if}

    {#each sessionApprovals as ap}
      <div class="banner banner-warn">
        <div>
          <strong>Approval Required ({ap.risk_tier}):</strong> {ap.summary}
        </div>
        <div class="row">
          <button class="btn btn-sm btn-primary" type="button" onclick={() => decideApproval(ap.id, 'approved')}>
            Approve
          </button>
          <button class="btn btn-sm btn-danger" type="button" onclick={() => decideApproval(ap.id, 'denied')}>
            Deny
          </button>
        </div>
      </div>
    {/each}

    {#if runningTask?.status === 'WAITING_FOR_INPUT'}
      <div class="banner banner-warn">
        <input class="input" placeholder="Agent requests clarification..." bind:value={clarifyInput} />
        <button class="btn btn-sm btn-primary" type="button" onclick={submitClarification}>Send Answer</button>
      </div>
    {/if}

    <div class="chat-messages">
      {#if loadingMsgs && messages.length === 0}
        <div class="muted">Loading history...</div>
      {:else}
        {#each messages as msg}
          <article class="msg msg-{msg.role}">
            <div class="row" style="justify-content: space-between; margin-bottom: 4px;">
              <strong style="text-transform: capitalize;">{msg.role}</strong>
              <span class="muted">{new Date(msg.created_at).toLocaleTimeString()}</span>
            </div>
            <div class="msg-body">
              {@html renderSafeMarkdown(msg.content_redacted)}
            </div>
          </article>
        {:else}
          <div class="muted">No messages in this session yet.</div>
        {/each}

        {#if liveStream?.active}
          <article class="msg msg-assistant">
            <div class="row" style="justify-content: space-between;">
              <strong>Assistant (streaming)</strong>
              {#if liveStream.toolActivity}
                <span class="badge badge-info">{liveStream.toolActivity}</span>
              {/if}
            </div>
            <div class="msg-body">
              {@html renderSafeMarkdown(liveStream.text || '...')}
            </div>
          </article>
        {/if}
      {/if}
    </div>

    {#if attachments.length > 0}
      <div class="row">
        {#each attachments as att, idx}
          <span class="badge">
            @{att.path}
            <button
              type="button"
              style="background: none; border: none; color: inherit; cursor: pointer;"
              onclick={() => (attachments = attachments.filter((_, i) => i !== idx))}
            >
              ×
            </button>
          </span>
        {/each}
      </div>
    {/if}

    <div class="col" style="border-top: 1px solid var(--border-default); padding-top: 10px;">
      <textarea
        class="textarea"
        rows="3"
        placeholder="Type a message (Enter to send, Shift+Enter for newline)..."
        bind:value={composerText}
        onkeydown={(ev) => {
          if (ev.key === 'Enter' && !ev.shiftKey) {
            ev.preventDefault();
            void sendMessage();
          }
        }}
      ></textarea>
      <div class="row" style="justify-content: space-between;">
        <button class="btn btn-sm" type="button" onclick={() => openPicker('')}>
          @ Attach Workspace File
        </button>
        <button class="btn btn-primary" type="button" disabled={sending || !composerText.trim()} onclick={sendMessage}>
          {sending ? 'Sending...' : 'Send Message'}
        </button>
      </div>
    </div>

    {#if showFilePicker}
      <div class="card col">
        <div class="row" style="justify-content: space-between;">
          <strong>Workspace Files ({pickerPath || '/'})</strong>
          <button class="btn btn-sm" type="button" onclick={() => (showFilePicker = false)}>Close</button>
        </div>
        <div class="row">
          {#each pickerFiles as entry}
            <button class="btn btn-sm" type="button" onclick={() => attachFile(entry)}>
              {entry.is_dir ? '📁' : '📄'} {entry.name}
            </button>
          {:else}
            <span class="muted">Empty directory</span>
          {/each}
        </div>
      </div>
    {/if}
  </section>
</div>

<style>
  .chat-grid {
    display: grid;
    grid-template-columns: 260px 1fr;
    gap: 14px;
    height: calc(100vh - 110px);
    min-height: 480px;
  }

  .chat-sessions,
  .chat-main {
    min-height: 0;
  }

  .session-list {
    overflow-y: auto;
    flex: 1;
  }

  .session-btn {
    justify-content: flex-start;
    width: 100%;
  }

  .chat-messages {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding-right: 4px;
  }

  .msg {
    padding: 10px 12px;
    border-radius: 8px;
    border: 1px solid var(--border-default);
    background: var(--bg-subtle);
  }

  .msg-user {
    background: color-mix(in srgb, var(--accent-primary) 10%, var(--bg-surface));
  }

  @media (max-width: 900px) {
    .chat-grid {
      grid-template-columns: 1fr;
      height: auto;
    }
  }
</style>
