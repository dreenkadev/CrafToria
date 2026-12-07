<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';

  let { initialTab = 'approvals' }: { initialTab?: 'approvals' | 'devices' } = $props();

  let tab = $state<'approvals' | 'devices'>('approvals');
  $effect(() => {
    tab = initialTab;
  });

  let pairingDeviceName = $state('Remote CLI / Tablet');
  let pairingDeviceType = $state<'cli' | 'mobile' | 'browser' | 'api_client'>('cli');
  let selectedScopes = $state<string[]>([
    'sessions:read',
    'sessions:write',
    'tasks:read',
    'tasks:write',
    'notifications:read',
    'world:read',
  ]);
  let issuedCode = $state<string | null>(null);
  let issuedToken = $state<string | null>(null);
  let includeRevoked = $state(false);
  let auditLogs = $state<Array<Record<string, unknown>>>([]);
  let statusMsg = $state<string | null>(null);

  const ALL_SCOPES = [
    'sessions:read',
    'sessions:write',
    'tasks:read',
    'tasks:write',
    'agents:read',
    'agents:write',
    'providers:read',
    'providers:write',
    'skills:read',
    'skills:write',
    'tools:read',
    'tools:write',
    'memories:read',
    'memories:write',
    'approvals:read',
    'approvals:decide',
    'permissions:read',
    'permissions:write',
    'secrets:read',
    'secrets:write',
    'workspaces:read',
    'workspaces:write',
    'artifacts:read',
    'artifacts:write',
    'automation:read',
    'automation:write',
    'integrations:read',
    'integrations:write',
    'notifications:read',
    'notifications:write',
    'observability:read',
    'audit:read',
    'config:read',
    'config:write',
    'plugins:read',
    'plugins:write',
    'workflows:read',
    'workflows:write',
    'backups:read',
    'backups:write',
    'openai_api:use',
    'devices:read',
    'devices:write',
    'system:read',
    'world:read',
    '*',
  ];

  function toggleScope(sc: string) {
    if (selectedScopes.includes(sc)) {
      selectedScopes = selectedScopes.filter((s) => s !== sc);
    } else {
      selectedScopes = [...selectedScopes, sc];
    }
  }

  async function decide(id: string, decision: 'approved' | 'denied') {
    await api.decideApproval(id, decision);
    await dataStore.refreshApprovals();
    await dataStore.refreshTasks();
  }

  async function generatePairing() {
    issuedCode = null;
    try {
      const res = await api.createPairingCode({
        device_name: pairingDeviceName.trim() || 'Paired Device',
        device_type: pairingDeviceType,
        scopes: selectedScopes,
        ttl_secs: 600,
      });
      issuedCode = res.data.code;
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to generate pairing code';
    }
  }

  async function issueDirectToken() {
    issuedToken = null;
    try {
      const res = await api.createDevice({
        name: pairingDeviceName.trim() || 'API Device',
        device_type: pairingDeviceType,
        scopes: selectedScopes,
        ttl_hours: 168,
      });
      issuedToken = res.data.token || null;
      await dataStore.refreshDevices(includeRevoked);
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to issue token';
    }
  }

  async function revoke(id: string) {
    await api.revokeDevice(id);
    statusMsg = 'Device revoked immediately across HTTP & WebSocket sessions.';
    await dataStore.refreshDevices(includeRevoked);
  }

  onMount(async () => {
    await Promise.allSettled([
      dataStore.refreshDevices(includeRevoked),
      api.listAuditLogs(30).then((r) => (auditLogs = r.data)),
    ]);
  });
</script>

<div class="col" style="gap: 14px;">
  <div class="row" style="justify-content: space-between;">
    <h1 style="margin: 0; font-size: 20px;">Security, Approvals & Authorized Devices</h1>
    <div class="row">
      <button class="btn btn-sm {tab === 'approvals' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'approvals')}>
        Approvals & Audit
      </button>
      <button class="btn btn-sm {tab === 'devices' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'devices')}>
        Devices & Pairing ({dataStore.devices.length})
      </button>
    </div>
  </div>

  {#if statusMsg}
    <div class="banner">{statusMsg}</div>
  {/if}

  {#if tab === 'approvals'}
    <div class="card col">
      <strong>Approval Queue ({dataStore.approvals.length})</strong>
      {#each dataStore.approvals as ap}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
          <div>
            <strong>{ap.summary}</strong>
            <div class="muted mono">{ap.action_type} | tier: {ap.risk_tier} | status: {ap.status}</div>
          </div>
          {#if ap.status === 'pending'}
            <div class="row">
              <button class="btn btn-sm btn-primary" type="button" onclick={() => decide(ap.id, 'approved')}>
                Approve
              </button>
              <button class="btn btn-sm btn-danger" type="button" onclick={() => decide(ap.id, 'denied')}>
                Deny
              </button>
            </div>
          {/if}
        </div>
      {:else}
        <div class="muted">No approvals recorded.</div>
      {/each}
    </div>

    <div class="card col">
      <strong>Recent Security Audit Log ({auditLogs.length})</strong>
      {#each auditLogs.slice(0, 15) as log}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 6px;">
          <span class="mono">{String(log.event_type || log.action)}</span>
          <span class="badge">{String(log.outcome || log.severity || 'info')}</span>
        </div>
      {:else}
        <div class="muted">No audit log events loaded.</div>
      {/each}
    </div>
  {:else}
    <div class="card col">
      <strong>Pair New Device or Issue Scoped Token</strong>
      <div class="row">
        <input class="input" style="max-width: 240px;" bind:value={pairingDeviceName} placeholder="Device Name" />
        <select class="select" style="max-width: 160px;" bind:value={pairingDeviceType}>
          <option value="cli">CLI</option>
          <option value="mobile">Mobile</option>
          <option value="browser">Browser</option>
          <option value="api_client">API Client</option>
        </select>
        <button class="btn btn-primary" type="button" onclick={generatePairing}>Generate Pairing Code</button>
        <button class="btn" type="button" onclick={issueDirectToken}>Issue Scoped Token</button>
      </div>

      <div class="row">
        {#each ALL_SCOPES as sc}
          <label class="badge" style="cursor: pointer;">
            <input
              type="checkbox"
              checked={selectedScopes.includes(sc)}
              onchange={() => toggleScope(sc)}
            />
            <span class="mono">{sc}</span>
          </label>
        {/each}
      </div>

      {#if issuedCode}
        <div class="banner banner-warn">
          <div>
            <strong>One-Time Pairing Code (valid 10 min):</strong>
            <span class="mono" style="font-size: 16px; margin-left: 8px;">{issuedCode}</span>
          </div>
          <span class="muted">Shown once. Stored hashed on server.</span>
        </div>
      {/if}

      {#if issuedToken}
        <div class="banner banner-warn">
          <div>
            <strong>Issued Bearer Token (copy now, shown once):</strong>
            <div class="mono" style="word-break: break-all;">{issuedToken}</div>
          </div>
        </div>
      {/if}
    </div>

    <div class="card col">
      <div class="row" style="justify-content: space-between;">
        <strong>Registered Devices</strong>
        <label class="row">
          <input
            type="checkbox"
            bind:checked={includeRevoked}
            onchange={() => dataStore.refreshDevices(includeRevoked)}
          />
          <span class="muted">Show revoked</span>
        </label>
      </div>

      <div class="table-wrap">
        <table>
          <thead>
            <tr><th>Name</th><th>Type</th><th>Scopes</th><th>Last Seen</th><th>Action</th></tr>
          </thead>
          <tbody>
            {#each dataStore.devices as dev}
              <tr>
                <td><strong>{dev.name}</strong></td>
                <td>{dev.device_type}</td>
                <td class="mono muted">{dev.scopes.join(', ')}</td>
                <td class="muted">{dev.last_seen_at ? new Date(dev.last_seen_at).toLocaleString() : 'Never'}</td>
                <td>
                  {#if dev.revoked_at}
                    <span class="badge badge-danger">Revoked</span>
                  {:else}
                    <button class="btn btn-sm btn-danger" type="button" onclick={() => revoke(dev.id)}>
                      Revoke
                    </button>
                  {/if}
                </td>
              </tr>
            {:else}
              <tr><td colspan="5" class="muted">No devices found.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    </div>
  {/if}
</div>
