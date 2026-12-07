<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { authStore, dataStore, prefStore } from '../../services/stores.svelte';
  import type { BackupRecordRow, SystemConfigSnapshot } from '../../types/api';

  let { onLoggedOut }: { onLoggedOut: () => void } = $props();

  let sysConfig = $state<SystemConfigSnapshot | null>(null);
  let riskPolicy = $state<string>('ask_medium');
  let configMsg = $state<string | null>(null);

  let exportJson = $state<string>('');
  let importJson = $state<string>('');
  let conflictPolicy = $state<'skip' | 'rename' | 'overwrite'>('skip');
  let confirmPermissions = $state<boolean>(false);
  let bundleMsg = $state<string | null>(null);

  let dataExportFormat = $state<'json' | 'csv' | 'markdown'>('json');
  let dataExportEntities = $state<string>('tasks,messages,audit_logs');
  let dataExportOutput = $state<string>('');
  let dataExportMsg = $state<string | null>(null);

  let backups = $state<BackupRecordRow[]>([]);
  let backupLabel = $state<string>('');
  let confirmRestore = $state<boolean>(false);
  let backupMsg = $state<string | null>(null);

  async function signOut() {
    await authStore.logout();
    onLoggedOut();
  }

  async function loadConfig() {
    try {
      const res = await api.systemConfig();
      sysConfig = res.data;
      riskPolicy = res.data.default_risk_policy;
    } catch {
      // ignore if user lacks config:read scope
    }
  }

  async function saveRiskPolicy() {
    configMsg = null;
    try {
      const res = await api.updateSystemConfig({ default_risk_policy: riskPolicy });
      sysConfig = res.data;
      configMsg = 'Runtime system config saved.';
    } catch (err) {
      configMsg = err instanceof Error ? err.message : 'Failed updating config';
    }
  }

  async function runExport() {
    bundleMsg = null;
    try {
      const res = await api.exportBundle(['all']);
      exportJson = JSON.stringify(res.data, null, 2);
      bundleMsg = `Exported secret-free bundle (${res.data.skills.length} skills, ${res.data.agents.length} agents).`;
    } catch (err) {
      bundleMsg = err instanceof Error ? err.message : 'Export failed';
    }
  }

  async function runImport() {
    bundleMsg = null;
    try {
      const bundle = JSON.parse(importJson);
      const res = await api.importBundle({
        bundle,
        conflict_policy: conflictPolicy,
        confirm_permissions: confirmPermissions,
      });
      bundleMsg = `Imported cleanly: ${JSON.stringify(res.data)}`;
      await dataStore.refreshAll();
    } catch (err) {
      bundleMsg = err instanceof Error ? err.message : 'Import failed';
    }
  }

  async function runDataExport() {
    dataExportMsg = null;
    try {
      const entities = dataExportEntities
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await api.exportOperationalData({
        entities: entities.length ? entities : ['all'],
        format: dataExportFormat,
      });
      dataExportOutput = res.data.body;
      dataExportMsg = `Exported ${res.data.total_rows} redacted records (${res.data.format}).`;
    } catch (err) {
      dataExportMsg = err instanceof Error ? err.message : 'Data export failed';
    }
  }

  async function refreshBackups() {
    try {
      const res = await api.listBackups();
      backups = res.data;
    } catch {
      // ignore if user lacks backups:read scope
    }
  }

  async function runBackup() {
    backupMsg = null;
    try {
      await api.createBackup(backupLabel.trim() || undefined);
      backupLabel = '';
      backupMsg = 'Verified WAL-safe backup created (excludes secrets).';
      await refreshBackups();
    } catch (err) {
      backupMsg = err instanceof Error ? err.message : 'Backup creation failed';
    }
  }

  async function runRestore(id: string) {
    backupMsg = null;
    try {
      await api.restoreBackup(id, confirmRestore);
      backupMsg = `Restored backup ${id}.`;
      confirmRestore = false;
      await refreshBackups();
      await dataStore.refreshAll();
    } catch (err) {
      backupMsg = err instanceof Error ? err.message : 'Restore failed';
    }
  }

  onMount(() => {
    void loadConfig();
    void refreshBackups();
  });
</script>

<div class="col" style="gap: 16px;">
  <h1 style="margin: 0; font-size: 20px;">System & Interface Settings</h1>

  <div class="card col">
    <strong>Interface Preferences</strong>
    <div class="row">
      <button class="btn" type="button" onclick={() => prefStore.toggleTheme()}>
        Theme: {prefStore.theme === 'dark' ? 'Dark' : 'Light'}
      </button>
      <button class="btn" type="button" onclick={() => prefStore.toggleUiMode()}>
        UI Mode: {prefStore.uiMode === 'beginner' ? 'Beginner (Simplified)' : 'Advanced (Technical)'}
      </button>
      <label class="row">
        <input
          type="checkbox"
          checked={prefStore.reducedMotion}
          onchange={(e) => prefStore.setReducedMotion((e.target as HTMLInputElement).checked)}
        />
        <span>Reduced Motion</span>
      </label>
    </div>
  </div>

  {#if sysConfig}
    <div class="card col">
      <strong>Runtime Configuration & OpenAI-Compatible Gateway (L3, L5)</strong>
      {#if configMsg}
        <div class="banner">{configMsg}</div>
      {/if}
      <div class="grid-cards">
        <div><span class="muted">Deployment Mode:</span> <strong>{sysConfig.deployment_mode}</strong></div>
        <div><span class="muted">UI Mode Setting:</span> <strong>{sysConfig.ui_mode}</strong></div>
        <div><span class="muted">OpenAI Models API:</span> <span class="mono">{sysConfig.openai_compatible.models_endpoint}</span></div>
        <div><span class="muted">OpenAI Chat API:</span> <span class="mono">{sysConfig.openai_compatible.chat_completions_endpoint}</span></div>
      </div>
      <div class="row">
        <span class="muted">Default Risk Policy:</span>
        <select class="select" style="max-width: 180px;" bind:value={riskPolicy}>
          <option value="auto_low">auto_low</option>
          <option value="ask_medium">ask_medium</option>
          <option value="ask_all">ask_all</option>
          <option value="deny_all">deny_all</option>
        </select>
        <button class="btn btn-sm" type="button" onclick={saveRiskPolicy}>Save Policy</button>
      </div>
    </div>
  {/if}

  <div class="card col">
    <strong>Portable Import & Export (L6 — Never Embeds Secrets)</strong>
    {#if bundleMsg}
      <div class="banner">{bundleMsg}</div>
    {/if}
    <div class="row">
      <button class="btn btn-sm btn-primary" type="button" onclick={runExport}>Export Portable Bundle (JSON)</button>
    </div>
    {#if exportJson}
      <textarea class="input mono" rows="6" readonly value={exportJson}></textarea>
    {/if}
    <textarea
      class="input mono"
      rows="4"
      placeholder="Paste exported Craftoria PortableBundle JSON here to import..."
      bind:value={importJson}
    ></textarea>
    <div class="row">
      <select class="select" style="max-width: 150px;" bind:value={conflictPolicy}>
        <option value="skip">Conflict: skip</option>
        <option value="rename">Conflict: rename</option>
        <option value="overwrite">Conflict: overwrite</option>
      </select>
      <label class="row">
        <input type="checkbox" bind:checked={confirmPermissions} />
        <span>Confirm elevated permissions / overwrites</span>
      </label>
      <button class="btn btn-sm" type="button" onclick={runImport}>Import Bundle</button>
    </div>
  </div>

  <div class="card col">
    <strong>Operational Data Export (M8 — Strictly I4 Redacted)</strong>
    {#if dataExportMsg}
      <div class="banner">{dataExportMsg}</div>
    {/if}
    <div class="row">
      <input
        class="input"
        style="flex: 1;"
        placeholder="Entities (comma-separated, e.g. tasks,messages,audit_logs,usage_records)"
        bind:value={dataExportEntities}
      />
      <select class="select" style="max-width: 140px;" bind:value={dataExportFormat}>
        <option value="json">JSON</option>
        <option value="csv">CSV</option>
        <option value="markdown">Markdown</option>
      </select>
      <button class="btn btn-sm btn-primary" type="button" onclick={runDataExport}>Export Data</button>
    </div>
    {#if dataExportOutput}
      <textarea class="input mono" rows="6" readonly value={dataExportOutput}></textarea>
    {/if}
  </div>

  <div class="card col">
    <strong>Backup & Verified Restore (M9 — Never Includes Plaintext Secrets)</strong>
    {#if backupMsg}
      <div class="banner">{backupMsg}</div>
    {/if}
    <div class="row">
      <input class="input" style="max-width: 240px;" placeholder="Optional backup label" bind:value={backupLabel} />
      <button class="btn btn-sm btn-primary" type="button" onclick={runBackup}>Create Backup</button>
      <label class="row">
        <input type="checkbox" bind:checked={confirmRestore} />
        <span>Confirm destructive restore</span>
      </label>
    </div>
    {#each backups as b}
      <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
        <div>
          <strong>{b.label || b.id}</strong>
          <span class="badge">{b.status}</span>
          <span class="mono muted">schema v{b.schema_version} · {b.components.join(', ')}</span>
          <div class="mono muted" style="font-size: 11px;">sha256: {b.checksum_sha256.slice(0, 16)}...</div>
        </div>
        <button class="btn btn-sm btn-danger" type="button" disabled={!confirmRestore} onclick={() => runRestore(b.id)}>
          Restore
        </button>
      </div>
    {:else}
      <div class="muted">No backup records recorded yet.</div>
    {/each}
  </div>

  {#if dataStore.systemStatus}
    {@const sys = dataStore.systemStatus}
    <div class="card col">
      <strong>Backend Runtime Status (v{sys.version})</strong>
      <div class="grid-cards">
        <div><span class="muted">Database:</span> <strong>{sys.database}</strong></div>
        <div><span class="muted">Uptime:</span> <strong>{sys.uptime_sec}s</strong></div>
        <div><span class="muted">Active Tasks:</span> <strong>{sys.active_tasks}</strong></div>
        <div><span class="muted">Scheduled Jobs:</span> <strong>{sys.active_scheduled_jobs}</strong></div>
        <div><span class="muted">Write Queue Depth:</span> <strong>{sys.write_queue_depth}</strong></div>
        <div><span class="muted">Active Channels:</span> <strong>{sys.channels.length}</strong></div>
      </div>
    </div>
  {/if}

  <div class="card col">
    <strong>Authentication Session</strong>
    {#if authStore.principal}
      <div>
        Signed in as <strong>{authStore.principal.username}</strong>
        {#if authStore.principal.device}
          via <strong>{authStore.principal.device.name}</strong> ({authStore.principal.device.device_type})
        {/if}
      </div>
      <div class="mono muted">Scopes: {authStore.principal.scopes.join(', ')}</div>
      {#if authStore.status?.require_auth}
        <div>
          <button class="btn btn-danger" type="button" onclick={signOut}>Sign Out</button>
        </div>
      {/if}
    {:else}
      <div class="muted">Local unauthenticated mode (`require_auth = false`).</div>
    {/if}
  </div>
</div>
