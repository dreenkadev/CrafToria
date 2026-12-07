<script lang="ts">
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type { TaskEventRecord, TaskRecord } from '../../types/api';

  let { initialTab = 'agents' }: { initialTab?: 'agents' | 'tasks' } = $props();

  let tab = $state<'agents' | 'tasks'>('agents');
  $effect(() => {
    tab = initialTab;
  });

  let inspectedTask = $state<TaskRecord | null>(null);
  let taskEvents = $state<TaskEventRecord[]>([]);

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
    </div>
  </div>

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
  {:else}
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
          <strong>Task Event Log ({inspectedTask.id.slice(0, 12)})</strong>
          <button class="btn btn-sm" type="button" onclick={() => (inspectedTask = null)}>Close</button>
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
  {/if}
</div>
