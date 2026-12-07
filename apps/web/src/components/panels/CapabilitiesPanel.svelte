<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';
  import type { PluginRecord } from '../../types/api';

  let { initialTab = 'providers' }: { initialTab?: 'providers' | 'capabilities' } = $props();

  let tab = $state<'providers' | 'capabilities'>('providers');
  $effect(() => {
    tab = initialTab;
  });

  let name = $state('');
  let providerType = $state<'openai' | 'anthropic' | 'openai_compatible' | 'ollama' | 'custom'>('ollama');
  let baseUrl = $state('http://127.0.0.1:11434');
  let apiKey = $state('');
  let authHeader = $state('');
  let statusMsg = $state<string | null>(null);

  let modelProviderId = $state('');
  let modelName = $state('');
  let modelCtx = $state(128000);
  let capStreaming = $state(true);
  let capTools = $state(true);
  let capVision = $state(false);
  let capAudio = $state(false);
  let capImageGen = $state(false);

  let skills = $state<Array<Record<string, unknown>>>([]);
  let tools = $state<Array<Record<string, unknown>>>([]);
  let memories = $state<Array<Record<string, unknown>>>([]);
  let plugins = $state<PluginRecord[]>([]);
  let manifestJsonText = $state('');

  async function refreshPlugins() {
    try {
      const res = await api.listPlugins();
      plugins = res.data;
    } catch {
      // ignore if user lacks plugins:read scope
    }
  }

  async function addProvider(ev: SubmitEvent) {
    ev.preventDefault();
    statusMsg = null;
    try {
      const config_json = authHeader.trim() ? { auth_header: authHeader.trim() } : {};
      await api.createProvider({
        name: name.trim(),
        provider_type: providerType,
        base_url: baseUrl.trim() || null,
        api_key: apiKey.trim() || null,
        config_json,
        enabled: true,
      });
      name = '';
      apiKey = '';
      authHeader = '';
      statusMsg = 'Provider saved.';
      await dataStore.refreshProviders();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to create provider';
    }
  }

  async function addModel(ev: SubmitEvent) {
    ev.preventDefault();
    statusMsg = null;
    try {
      const pid = modelProviderId || dataStore.providers[0]?.id;
      if (!pid) {
        statusMsg = 'Select or create a provider first.';
        return;
      }
      await api.createModel({
        provider_id: pid,
        model_name: modelName.trim(),
        context_window: Number(modelCtx) || 128000,
        supports_streaming: capStreaming,
        supports_tools: capTools,
        supports_vision: capVision,
        supports_audio: capAudio,
        supports_image_generation: capImageGen,
        enabled: true,
      });
      modelName = '';
      statusMsg = 'Model registered.';
      await dataStore.refreshProviders();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to register model';
    }
  }

  async function installPluginManifest(ev: SubmitEvent) {
    ev.preventDefault();
    statusMsg = null;
    try {
      const manifest = JSON.parse(manifestJsonText);
      const res = await api.installPlugin(manifest);
      manifestJsonText = '';
      statusMsg = `Plugin '${res.data.name}' installed (${res.data.lifecycle_state}, enabled=${res.data.enabled}). Validate and approve before activating.`;
      await refreshPlugins();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to install plugin';
    }
  }

  async function pluginAction(
    id: string,
    action: 'validate' | 'approve' | 'activate' | 'deactivate' | 'delete',
  ) {
    statusMsg = null;
    try {
      if (action === 'validate') await api.validatePlugin(id);
      else if (action === 'approve') await api.approvePlugin(id, true, 'Approved via Control Dashboard');
      else if (action === 'activate') await api.activatePlugin(id, false);
      else if (action === 'deactivate') await api.deactivatePlugin(id);
      else if (action === 'delete') await api.deletePlugin(id);
      await refreshPlugins();
      const t = await api.listTools().catch(() => null);
      if (t) tools = t.data;
      statusMsg = `Plugin ${action} completed.`;
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : `Plugin ${action} failed`;
    }
  }

  async function testProvider(id: string) {
    statusMsg = null;
    try {
      const res = await api.testProvider(id);
      statusMsg = `Provider health: ${JSON.stringify(res.data)}`;
      await dataStore.refreshProviders();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Provider test failed';
    }
  }

  onMount(async () => {
    const [s, t, m] = await Promise.allSettled([
      api.listSkills(),
      api.listTools(),
      api.listMemories(),
    ]);
    if (s.status === 'fulfilled') skills = s.value.data;
    if (t.status === 'fulfilled') tools = t.value.data;
    if (m.status === 'fulfilled') memories = m.value.data;
    await refreshPlugins();
  });
</script>

<div class="col" style="gap: 14px;">
  <div class="row" style="justify-content: space-between;">
    <h1 style="margin: 0; font-size: 20px;">AI Providers, Skills, Tools & Memory</h1>
    <div class="row">
      <button class="btn btn-sm {tab === 'providers' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'providers')}>
        Providers & Models
      </button>
      <button class="btn btn-sm {tab === 'capabilities' ? 'btn-primary' : ''}" type="button" onclick={() => (tab = 'capabilities')}>
        Skills, Tools & Memory
      </button>
    </div>
  </div>

  {#if statusMsg}
    <div class="banner">{statusMsg}</div>
  {/if}

  {#if tab === 'providers'}
    <form class="card row" onsubmit={addProvider}>
      <input class="input" style="max-width: 170px;" placeholder="Provider name" bind:value={name} required />
      <select class="select" style="max-width: 170px;" bind:value={providerType}>
        <option value="ollama">Ollama (Local)</option>
        <option value="openai">OpenAI</option>
        <option value="anthropic">Anthropic</option>
        <option value="openai_compatible">OpenAI-Compatible</option>
        <option value="custom">Custom Provider</option>
      </select>
      <input class="input" style="flex: 1; min-width: 200px;" placeholder="Base URL" bind:value={baseUrl} />
      <input class="input" style="max-width: 150px;" placeholder="Auth header (optional)" bind:value={authHeader} />
      <input class="input" type="password" style="max-width: 170px;" placeholder="API Key (optional)" bind:value={apiKey} />
      <button class="btn btn-primary" type="submit">Add Provider</button>
    </form>

    {#if dataStore.providers.length > 0}
      <form class="card row" onsubmit={addModel}>
        <select class="select" style="max-width: 170px;" bind:value={modelProviderId}>
          {#each dataStore.providers as p}
            <option value={p.id}>{p.name}</option>
          {/each}
        </select>
        <input class="input" style="max-width: 180px;" placeholder="Model ID (e.g. gpt-4o)" bind:value={modelName} required />
        <input class="input" type="number" style="max-width: 110px;" bind:value={modelCtx} />
        <label class="row"><input type="checkbox" bind:checked={capStreaming} /><span>Stream</span></label>
        <label class="row"><input type="checkbox" bind:checked={capTools} /><span>Tools</span></label>
        <label class="row"><input type="checkbox" bind:checked={capVision} /><span>Vision</span></label>
        <label class="row"><input type="checkbox" bind:checked={capAudio} /><span>Audio</span></label>
        <label class="row"><input type="checkbox" bind:checked={capImageGen} /><span>Image</span></label>
        <button class="btn btn-sm" type="submit">Add Model</button>
      </form>
    {/if}

    <div class="card col">
      <strong>Configured Providers ({dataStore.providers.length})</strong>
      {#each dataStore.providers as p}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
          <div>
            <strong>{p.name}</strong> <span class="badge">{p.provider_type}</span>
            <span class="muted mono">{p.base_url || 'Default URL'}</span>
          </div>
          <div class="row">
            <span class="badge">{p.health_status}</span>
            <button class="btn btn-sm" type="button" onclick={() => testProvider(p.id)}>Test Connection</button>
          </div>
        </div>
      {:else}
        <div class="muted">No AI providers configured yet. Self-hosted CrafToria works fine without one until you're ready.</div>
      {/each}
    </div>

    <div class="card col">
      <strong>Available Models ({dataStore.models.length})</strong>
      <div class="row">
        {#each dataStore.models as m}
          <span class="badge">{m.display_name || m.model_name} ({m.context_window} ctx)</span>
        {:else}
          <span class="muted">No models discovered yet.</span>
        {/each}
      </div>
    </div>
  {:else}
    <div class="grid-cards">
      <div class="card col">
        <strong>Tools & Schemas ({tools.length}) — M7</strong>
        {#each tools.slice(0, 14) as t}
          <div class="row" style="justify-content: space-between;">
            <span class="mono">{String(t.name || t.id)}</span>
            <span class="badge">{String(t.risk_tier || 'low')} · {String(t.source_type || 'builtin')}</span>
          </div>
        {:else}
          <div class="muted">No tools returned.</div>
        {/each}
      </div>
      <div class="card col">
        <strong>Skills ({skills.length}) — M1 Approval Gated</strong>
        {#each skills.slice(0, 14) as s}
          <div class="row" style="justify-content: space-between;">
            <span>{String(s.name || s.id)}</span>
            <span class="badge">{String(s.source_type || 'custom')} · {String(s.approval_status || 'approved')}</span>
          </div>
        {:else}
          <div class="muted">No skills installed.</div>
        {/each}
      </div>
      <div class="card col">
        <strong>Memory Entries ({memories.length})</strong>
        {#each memories.slice(0, 10) as mem}
          <div class="muted">{String(mem.content || mem.summary || mem.key || mem.id)}</div>
        {:else}
          <div class="muted">No stored user memories yet.</div>
        {/each}
      </div>
    </div>

    <div class="card col">
      <strong>Plugins ({plugins.length}) — Untrusted Staged Lifecycle (L1)</strong>
      <form class="row" onsubmit={installPluginManifest}>
        <textarea
          class="input"
          rows="2"
          style="flex: 1;"
          placeholder="Paste PluginManifest JSON to install (never auto-activates)..."
          bind:value={manifestJsonText}
        ></textarea>
        <button class="btn btn-sm" type="submit">Install Plugin</button>
      </form>
      {#each plugins as pl}
        <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 8px;">
          <div>
            <strong>{pl.name}</strong> <span class="muted mono">v{pl.version}</span>
            <span class="badge">{pl.lifecycle_state}</span>
            <span class="badge">{pl.approval_status}</span>
            <span class="muted">perms: {pl.manifest.permissions.join(', ') || 'none'}</span>
          </div>
          <div class="row">
            <button class="btn btn-sm" type="button" onclick={() => pluginAction(pl.id, 'validate')}>Validate</button>
            <button class="btn btn-sm" type="button" onclick={() => pluginAction(pl.id, 'approve')}>Approve</button>
            {#if pl.enabled}
              <button class="btn btn-sm" type="button" onclick={() => pluginAction(pl.id, 'deactivate')}>Deactivate</button>
            {:else}
              <button class="btn btn-sm btn-primary" type="button" onclick={() => pluginAction(pl.id, 'activate')}>Activate</button>
            {/if}
            <button class="btn btn-sm btn-danger" type="button" onclick={() => pluginAction(pl.id, 'delete')}>Remove</button>
          </div>
        </div>
      {:else}
        <div class="muted">No plugins installed.</div>
      {/each}
    </div>
  {/if}
</div>
