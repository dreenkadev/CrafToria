<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type {
    BatchRecord,
    GoalRecord,
    TaskEventRecord,
    TaskRecord,
    WorkflowRecord,
    WorkflowRunRecord,
  } from '../../types/api';

  let { initialTab = 'agents' }: { initialTab?: 'agents' | 'tasks' | 'goals' | 'batches' | 'workflows' } = $props();

  let tab = $state<'agents' | 'tasks' | 'goals' | 'batches' | 'workflows'>('agents');
  $effect(() => {
    tab = initialTab;
  });

  let inspectedTask = $state<TaskRecord | null>(null);
  let taskEvents = $state<TaskEventRecord[]>([]);

  let goals = $state<GoalRecord[]>([]);
  let newGoalTitle = $state('');
  let newGoalPriority = $state(1);

  let batches = $state<BatchRecord[]>([]);
  let batchAgentId = $state('');
  let batchItemsText = $state('');
  let batchFailFast = $state(false);

  let workflows = $state<WorkflowRecord[]>([]);
  let workflowRuns = $state<WorkflowRunRecord[]>([]);
  let capStatusMsg = $state<string | null>(null);

  async function refreshMViews() {
    try {
      const [gRes, bRes, wRes, wrRes] = await Promise.all([
        api.listGoals(),
        api.listBatches(),
        api.listWorkflows(),
        api.listWorkflowRuns(),
      ]);
      goals = gRes.data;
      batches = bRes.data;
      workflows = wRes.data;
      workflowRuns = wrRes.data;
    } catch {
      // ignore if user lacks read scope on M resources
    }
  }

  async function submitGoal(ev: SubmitEvent) {
    ev.preventDefault();
    if (!newGoalTitle.trim()) return;
    capStatusMsg = null;
    try {
      await api.createGoal({ title: newGoalTitle.trim(), priority: Number(newGoalPriority) || 0 });
      newGoalTitle = '';
      await refreshMViews();
    } catch (err) {
      capStatusMsg = err instanceof Error ? err.message : 'Failed creating goal';
    }
  }

  async function submitBatch(ev: SubmitEvent) {
    ev.preventDefault();
    const aid = batchAgentId || dataStore.agents[0]?.id;
    const items = batchItemsText.split('\n').map((s) => s.trim()).filter(Boolean);
    if (!aid || items.length === 0) return;
    capStatusMsg = null;
    try {
      await api.createBatch({ agent_id: aid, items, fail_fast: batchFailFast });
      batchItemsText = '';
      await refreshMViews();
    } catch (err) {
      capStatusMsg = err instanceof Error ? err.message : 'Failed starting batch';
    }
  }

  async function runWorkflow(id: string) {
    capStatusMsg = null;
    try {
      await api.executeWorkflow(id, {});
      await refreshMViews();
    } catch (err) {
      capStatusMsg = err instanceof Error ? err.message : 'Workflow start failed';
    }
  }

  onMount(() => {
    void refreshMViews();
  });

  async function inspect(t: TaskRecord) {
    inspectedTask = t;
    const res = await api.taskEvents(t.id);
    taskEvents = res.data;
  }

  async function runAction(id: string, action: 'pause' | 'resume' | 'cancel' | 'retry') {
    if (action === 'pause') await api.pauseTask(id);
    if (action === 'resume') await api.resumeTask(id);
    if (action === 'cancel') await api.cancelTask(id);
    if (action === 'retry') await api.retryTask(id);
    await dataStore.refreshTasks();
  }

  async function changeAgentModel(agentId: string, modelId: string) {
    await api.updateAgent(agentId, { preferred_model_id: modelId || null });
    const res = await api.listAgents();
    dataStore.agents = res.data;
  }
</script>

<div class="col" style="gap: 14px;">
  <div class="row" style="justify-content: space-between;">
    <h1 style="margin: 0; font-size: 20px;">Agents & Task Execution</h1>
    <div class="row">
      <button class="btn btn-sm {tab === 'agents' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'agents')}>
        Agents ({dataStore.agents.length})
      </button>
      <button class="btn btn-sm {tab === 'tasks' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'tasks')}>
        Tasks ({dataStore.tasks.length})
      </button>
      <button class="btn btn-sm {tab === 'goals' ? 'btn-primary' : ''}" type="button" onclick={() => { tab = 'goals'; void refreshMViews(); }}>
        Goals ({goals.length})
      </button>
      <button class="btn btn-sm {tab === 'batches' ? 'btn-primary' : ''}" type="button" onclick={() => { tab = 'batches'; void refreshMViews(); }}>
        Batches ({batches.length})
      </button>
      <button class="btn btn-sm {tab === 'workflows' ? 'btn-primary' : ''}" type="button" onclick={() => { tab = 'workflows'; void refreshMViews(); }}>
        Workflows ({workflows.length})
      </button>
    </div>
  </div>

  {#if capStatusMsg}
    <div class="banner">{capStatusMsg}</div>
  {/if}

  {#if tab === 'agents'}
    <div class="card table-wrap">
      <table>
        <thead>
          <tr>
            <th>Name</th>
            <th>Role</th>
            <th>Status</th>
            <th>Preferred Model</th>
          </tr>
        </thead>
        <tbody>
          {#each dataStore.agents as ag}
            <tr>
              <td><strong>{ag.name}</strong></td>
              <td class="mono">{ag.role_id}</td>
              <td><span class="badge">{ag.status}</span></td>
              <td>
                <select
                  class="select"
                  value={ag.preferred_model_id || ''}
                  onchange={(e) => changeAgentModel(ag.id, (e.target as HTMLSelectElement).value)}
                >
                  <option value="">Provider default</option>
                  {#each dataStore.models as m}
                    <option value={m.id}>{m.display_name || m.model_name}</option>
                  {/each}
                </select>
              </td>
            </tr>
          {:else}
            <tr><td colspan="4" class="muted">No agents registered.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else if tab === 'tasks'}
    <div class="card table-wrap">
      <table>
        <thead>
          <tr>
            <th>Prompt</th>
            <th>Status</th>
            <th>Iterations</th>
            <th>Actions</th>
          </tr>
        </thead>
        <tbody>
          {#each dataStore.tasks as t}
            <tr>
              <td>{t.prompt_redacted}</td>
              <td><span class="badge">{t.status}</span></td>
              <td>{t.iteration_count}</td>
              <td class="row">
                <button class="btn btn-sm" type="button" onclick={() => inspect(t)}>Events</button>
                {#if t.status === 'PAUSED'}
                  <button class="btn btn-sm btn-primary" type="button" onclick={() => runAction(t.id, 'resume')}>Resume</button>
                {:else if t.status === 'RUNNING' || t.status === 'PLANNING'}
                  <button class="btn btn-sm" type="button" onclick={() => runAction(t.id, 'pause')}>Pause</button>
                {/if}
                {#if !['COMPLETED', 'FAILED', 'CANCELLED'].includes(t.status)}
                  <button class="btn btn-sm btn-danger" type="button" onclick={() => runAction(t.id, 'cancel')}>Cancel</button>
                {:else if t.status === 'FAILED' || t.status === 'CANCELLED'}
                  <button class="btn btn-sm" type="button" onclick={() => runAction(t.id, 'retry')}>Retry</button>
                {/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan="4" class="muted">No tasks found.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if inspectedTask}
      <div class="card col">
        <div class="row" style="justify-content: space-between;">
          <div>
            <strong>Task Event Log ({inspectedTask.id.slice(0, 12)})</strong>
            <div class="mono muted" style="font-size: 11px;">corr={inspectedTask.correlation_id}</div>
          </div>
          <div class="row">
            <button
              class="btn btn-sm btn-primary"
              type="button"
              onclick={() => {
                if (typeof window !== 'undefined' && inspectedTask) {
                  window.history.pushState({}, '', `/dashboard/observability?task_id=${encodeURIComponent(inspectedTask.id)}`);
                  window.dispatchEvent(new PopStateEvent('popstate'));
                }
              }}
            >
              Open Full Trace
            </button>
            <button class="btn btn-sm" type="button" onclick={() => (inspectedTask = null)}>Close</button>
          </div>
        </div>
        {#each taskEvents as ev}
          <div class="row" style="border-top: 1px solid var(--border-default); padding-top: 6px;">
            <span class="badge">#{ev.seq_no}</span>
            <strong>{ev.event_type}</strong>
            <span class="muted">{ev.from_status || ''} → {ev.to_status || ''}</span>
          </div>
        {:else}
          <div class="muted">No events logged yet.</div>
        {/each}
      </div>
    {/if}
  {:else if tab === 'goals'}
    <form class="card row" onsubmit={submitGoal}>
      <input class="input" style="flex: 1;" placeholder="New objective title..." bind:value={newGoalTitle} required />
      <input class="input" style="max-width: 90px;" type="number" bind:value={newGoalPriority} />
      <button class="btn btn-sm btn-primary" type="submit">Create Goal</button>
    </form>
    {#each goals as g}
      <div class="card col">
        <div class="row" style="justify-content: space-between;">
          <div>
            <strong>{g.title}</strong>
            <span class="badge">{g.status}</span>
            <span class="badge">P{g.priority}</span>
          </div>
          <div class="row">
            <span class="mono muted">
              {g.progress.completed_tasks}/{g.progress.total_tasks} tasks ({Math.round(g.progress.progress_percent)}%)
              {g.progress.has_failures ? ` · ${g.progress.failed_tasks} failed` : ''}
              {g.progress.is_blocked ? ` · ${g.progress.blocked_or_waiting_tasks} blocked` : ''}
            </span>
            {#if g.status === 'active'}
              <button class="btn btn-sm" type="button" onclick={async () => { await api.updateGoal(g.id, { status: 'paused' }); await refreshMViews(); }}>Pause</button>
            {:else if g.status === 'paused'}
              <button class="btn btn-sm" type="button" onclick={async () => { await api.updateGoal(g.id, { status: 'active' }); await refreshMViews(); }}>Resume</button>
            {/if}
          </div>
        </div>
      </div>
    {:else}
      <div class="card muted">No goals defined yet.</div>
    {/each}
  {:else if tab === 'batches'}
    <form class="card col" onsubmit={submitBatch}>
      <strong>Launch Batch Execution (M5)</strong>
      <textarea class="input" rows="3" placeholder="One item prompt per line..." bind:value={batchItemsText}></textarea>
      <div class="row">
        <select class="select" bind:value={batchAgentId}>
          {#each dataStore.agents as ag}
            <option value={ag.id}>{ag.name}</option>
          {/each}
        </select>
        <label class="row"><input type="checkbox" bind:checked={batchFailFast} /><span>Fail fast</span></label>
        <button class="btn btn-sm btn-primary" type="submit">Start Batch</button>
      </div>
    </form>
    {#each batches as b}
      <div class="card row" style="justify-content: space-between;">
        <div>
          <strong>{b.name || b.id}</strong>
          <span class="badge">{b.status}</span>
          <span class="mono muted">ok={b.succeeded_items} fail={b.failed_items} pending={b.pending_items} total={b.total_items}</span>
          {#if b.paused_reason}
            <div class="muted">Paused: {b.paused_reason}</div>
          {/if}
        </div>
        <div class="row">
          {#if b.status === 'paused'}
            <button class="btn btn-sm btn-primary" type="button" onclick={async () => { await api.resumeBatch(b.id); await refreshMViews(); }}>Resume</button>
          {/if}
          {#if b.status === 'running' || b.status === 'paused'}
            <button class="btn btn-sm btn-danger" type="button" onclick={async () => { await api.cancelBatch(b.id); await refreshMViews(); }}>Cancel</button>
          {/if}
        </div>
      </div>
    {:else}
      <div class="card muted">No batch jobs yet.</div>
    {/each}
  {:else if tab === 'workflows'}
    <div class="col" style="gap: 10px;">
      {#each workflows as wf}
        <div class="card row" style="justify-content: space-between;">
          <div>
            <strong>{wf.name}</strong> <span class="badge">v{wf.version}</span>
            <span class="badge">{wf.enabled ? 'enabled' : 'disabled'}</span>
            <span class="mono muted">{wf.definition_json?.steps?.length || 0} steps</span>
          </div>
          <button class="btn btn-sm btn-primary" type="button" disabled={!wf.enabled} onclick={() => runWorkflow(wf.id)}>
            Execute
          </button>
        </div>
      {:else}
        <div class="card muted">No workflow pipelines registered yet.</div>
      {/each}
      {#if workflowRuns.length > 0}
        <div class="card col">
          <strong>Recent Workflow Runs</strong>
          {#each workflowRuns.slice(0, 10) as wr}
            <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 6px;">
              <span class="mono">{wr.id}</span>
              <span class="badge">{wr.status}</span>
              <span class="muted">{wr.trigger_source}</span>
              {#if wr.status === 'running' || wr.status === 'awaiting_approval'}
                <button class="btn btn-sm btn-danger" type="button" onclick={async () => { await api.cancelWorkflowRun(wr.id); await refreshMViews(); }}>Cancel</button>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</div>
