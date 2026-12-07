<script lang="ts">
  import { authStore, dataStore, prefStore } from '../../services/stores.svelte';

  let { onLoggedOut }: { onLoggedOut: () => void } = $props();

  async function signOut() {
    await authStore.logout();
    onLoggedOut();
  }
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
