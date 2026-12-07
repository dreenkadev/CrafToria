<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';

  let { initialTab = 'providers' }: { initialTab?: 'providers' | 'capabilities' } = $props();

  let tab = $state<'providers' | 'capabilities'>('providers');
  $effect(() => {
    tab = initialTab;
  });

  let name = $state('');
  let providerType = $state<'openai' | 'anthropic' | 'openai_compatible' | 'ollama'>('ollama');
  let baseUrl = $state('http://127.0.0.1:11434');
  let apiKey = $state('');
  let statusMsg = $state<string | null>(null);

  let skills = $state<Array<Record<string, unknown>>>([]);
  let tools = $state<Array<Record<string, unknown>>>([]);
  let memories = $state<Array<Record<string, unknown>>>([]);

  async function addProvider(ev: SubmitEvent) {
    ev.preventDefault();
    statusMsg = null;
    try {
      await api.createProvider({
        name: name.trim(),
        provider_type: providerType,
        base_url: baseUrl.trim() || null,
        api_key: apiKey.trim() || null,
        enabled: true,
      });
      name = '';
      apiKey = '';
      statusMsg = 'Provider saved.';
      await dataStore.refreshProviders();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to create provider';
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
      </select>
      <input class="input" style="flex: 1; min-width: 200px;" placeholder="Base URL" bind:value={baseUrl} />
      <input class="input" type="password" style="max-width: 180px;" placeholder="API Key (optional)" bind:value={apiKey} />
      <button class="btn btn-primary" type="submit">Add Provider</button>
    </form>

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
        <strong>Tools ({tools.length})</strong>
        {#each tools.slice(0, 12) as t}
          <div class="mono muted">{String(t.name || t.id)}</div>
        {:else}
          <div class="muted">No tools returned.</div>
        {/each}
      </div>
      <div class="card col">
        <strong>Skills ({skills.length})</strong>
        {#each skills.slice(0, 12) as s}
          <div>{String(s.name || s.id)}</div>
        {:else}
          <div class="muted">No skills installed.</div>
        {/each}
      </div>
      <div class="card col">
        <strong>Memory Entries ({memories.length})</strong>
        {#each memories.slice(0, 10) as mem}
          <div class="muted">{String(mem.summary || mem.key || mem.id)}</div>
        {:else}
          <div class="muted">No stored user memories yet.</div>
        {/each}
      </div>
    </div>
  {/if}
</div>
