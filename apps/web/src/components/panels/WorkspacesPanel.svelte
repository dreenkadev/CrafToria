<script lang="ts">
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type { WorkspaceFileEntry, WorkspaceRecord } from '../../types/api';

  let name = $state('');
  let rootPath = $state('');
  let description = $state('');
  let selectedWs = $state<WorkspaceRecord | null>(null);
  let currentPath = $state('');
  let entries = $state<WorkspaceFileEntry[]>([]);
  let previewPath = $state<string | null>(null);
  let previewContent = $state('');
  let checkpoints = $state<Array<Record<string, unknown>>>([]);
  let feedback = $state<string | null>(null);

  async function selectWorkspace(ws: WorkspaceRecord, path = '') {
    selectedWs = ws;
    currentPath = path;
    previewPath = null;
    try {
      const [filesRes, cpRes] = await Promise.all([
        api.listWorkspaceFiles(ws.id, path),
        api.listCheckpoints(ws.id),
      ]);
      entries = filesRes.data;
      checkpoints = cpRes.data;
    } catch (err) {
      feedback = err instanceof Error ? err.message : 'Failed to inspect workspace';
    }
  }

  async function openEntry(e: WorkspaceFileEntry) {
    if (!selectedWs) return;
    if (e.is_dir) {
      await selectWorkspace(selectedWs, e.path);
    } else {
      previewPath = e.path;
      const res = await api.readWorkspaceFile(selectedWs.id, e.path);
      previewContent = res.data.content;
    }
  }

  async function registerWorkspace(ev: SubmitEvent) {
    ev.preventDefault();
    feedback = null;
    try {
      const res = await api.createWorkspace({
        name: name.trim(),
        root_path: rootPath.trim(),
        description: description.trim() || undefined,
      });
      name = '';
      rootPath = '';
      description = '';
      await dataStore.refreshWorkspaces();
      await selectWorkspace(res.data);
    } catch (err) {
      feedback = err instanceof Error ? err.message : 'Failed to register workspace';
    }
  }

  async function rollback(cpId: string, force = false) {
    if (!selectedWs) return;
    feedback = null;
    try {
      await api.rollbackCheckpoint(cpId, force);
      feedback = force ? 'Checkpoint force-rolled back.' : 'Checkpoint rolled back.';
      await selectWorkspace(selectedWs, currentPath);
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Rollback failed';
      if (!force && msg.toLowerCase().includes('conflict')) {
        if (window.confirm(`${msg}\n\nExternal file changes detected. Force rollback anyway?`)) {
          return rollback(cpId, true);
        }
      }
      feedback = msg;
    }
  }

  async function removeArtifact(id: string) {
    await api.deleteArtifact(id);
    await dataStore.refreshWorkspaces();
  }
</script>

<div class="col" style="gap: 16px;">
  <h1 style="margin: 0; font-size: 20px;">Workspaces, Checkpoints & Artifacts</h1>
  {#if feedback}
    <div class="banner">{feedback}</div>
  {/if}

  <form class="card row" onsubmit={registerWorkspace}>
    <input class="input" style="max-width: 180px;" placeholder="Workspace name" bind:value={name} required />
    <input class="input" style="flex: 1; min-width: 220px;" placeholder="/path/to/project" bind:value={rootPath} required />
    <input class="input" style="max-width: 220px;" placeholder="Description (optional)" bind:value={description} />
    <button class="btn btn-primary" type="submit">Register Workspace</button>
  </form>

  <div class="grid-cards">
    {#each dataStore.workspaces as ws}
      <button
        type="button"
        class="card col"
        style="text-align: left; cursor: pointer; color: var(--text-primary);"
        onclick={() => selectWorkspace(ws)}
      >
        <div class="row" style="justify-content: space-between; width: 100%;">
          <strong>{ws.name}</strong>
          <span class="badge {ws.accessible ? 'badge-success' : 'badge-danger'}">
            {ws.accessible ? 'Ready' : 'Inaccessible'}
          </span>
        </div>
        <span class="mono muted">{ws.root_path}</span>
      </button>
    {:else}
      <div class="card muted">No workspaces registered yet.</div>
    {/each}
  </div>

  {#if selectedWs}
    <div class="card col">
      <div class="row" style="justify-content: space-between;">
        <strong>Files in {selectedWs.name} ({currentPath || '/'})</strong>
        {#if currentPath}
          <button
            class="btn btn-sm"
            type="button"
            onclick={() => {
              const parent = currentPath.split('/').slice(0, -1).join('/');
              void selectWorkspace(selectedWs!, parent);
            }}
          >
            Up
          </button>
        {/if}
      </div>
      <div class="row">
        {#each entries as entry}
          <button class="btn btn-sm" type="button" onclick={() => openEntry(entry)}>
            {entry.is_dir ? '📁' : '📄'} {entry.name}
          </button>
        {:else}
          <span class="muted">Directory is empty.</span>
        {/each}
      </div>

      {#if previewPath}
        <div>
          <div class="muted" style="margin-bottom: 4px;">Preview: <span class="mono">{previewPath}</span></div>
          <pre style="max-height: 280px;">{previewContent}</pre>
        </div>
      {/if}

      {#if checkpoints.length > 0}
        <div>
          <strong>Checkpoints ({checkpoints.length})</strong>
          <div class="row" style="margin-top: 6px;">
            {#each checkpoints.slice(0, 6) as cp}
              <div class="badge">
                <span class="mono">{String(cp.id || '').slice(0, 8)}</span>
                <button
                  class="btn btn-sm"
                  type="button"
                  onclick={() => rollback(String(cp.id))}
                >
                  Rollback
                </button>
              </div>
            {/each}
          </div>
        </div>
      {/if}
    </div>
  {/if}

  <div class="card col">
    <strong>Artifacts ({dataStore.artifacts.length})</strong>
    <div class="table-wrap">
      <table>
        <thead>
          <tr><th>Filename</th><th>Size</th><th>Version</th><th>Action</th></tr>
        </thead>
        <tbody>
          {#each dataStore.artifacts as art}
            <tr>
              <td class="mono">{art.filename}</td>
              <td>{art.size_bytes} B</td>
              <td>v{art.version}</td>
              <td>
                <button class="btn btn-sm btn-danger" type="button" onclick={() => removeArtifact(art.id)}>
                  Delete
                </button>
              </td>
            </tr>
          {:else}
            <tr><td colspan="4" class="muted">No artifacts created yet.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  </div>
</div>
