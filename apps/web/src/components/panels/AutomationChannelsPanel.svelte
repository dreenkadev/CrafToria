<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../services/api';
  import { dataStore } from '../../services/stores.svelte';

  let channelType = $state<'telegram' | 'discord' | 'whatsapp'>('telegram');
  let name = $state('');
  let externalChatId = $state('');
  let botToken = $state('');
  let webhookSecret = $state('');
  let discordPubKey = $state('');
  let waPhoneId = $state('');
  let mode = $state<'webhook' | 'polling' | 'gateway'>('polling');
  let allowlistRaw = $state('');
  let selectedSessionId = $state('');
  let statusMsg = $state<string | null>(null);
  let testMessageById = $state<Record<string, string>>({});
  let jobs = $state<Array<Record<string, unknown>>>([]);

  async function createChannel(ev: SubmitEvent) {
    ev.preventDefault();
    statusMsg = null;
    const allowlist = allowlistRaw
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);

    try {
      await api.createChannel({
        channel_type: channelType,
        name: name.trim() || null,
        external_chat_id: externalChatId.trim(),
        session_id: selectedSessionId || null,
        bot_token: botToken.trim() || null,
        webhook_secret: webhookSecret.trim() || null,
        allowlist,
        config: {
          mode: channelType === 'whatsapp' ? 'webhook' : mode,
          discord_public_key_hex: discordPubKey.trim() || null,
          whatsapp_phone_number_id: waPhoneId.trim() || null,
        },
        enabled: true,
      });
      name = '';
      botToken = '';
      webhookSecret = '';
      externalChatId = '';
      allowlistRaw = '';
      statusMsg = 'Channel created.';
      await dataStore.refreshChannels();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Failed to create channel';
    }
  }

  async function testConn(id: string) {
    try {
      const res = await api.testChannel(id);
      statusMsg = `${res.data.health_status}: ${res.data.detail}`;
      await dataStore.refreshChannels();
    } catch (err) {
      statusMsg = err instanceof Error ? err.message : 'Channel probe failed';
    }
  }

  async function bindSession(channelId: string, sessionId: string) {
    await api.updateChannel(channelId, { session_id: sessionId || null });
    await dataStore.refreshChannels();
  }

  async function toggleEnabled(channelId: string, enabled: boolean) {
    await api.updateChannel(channelId, { enabled: !enabled });
    await dataStore.refreshChannels();
  }

  async function sendManual(channelId: string) {
    const text = (testMessageById[channelId] || '').trim();
    if (!text) return;
    await api.sendChannelMessage(channelId, text);
    testMessageById = { ...testMessageById, [channelId]: '' };
    statusMsg = 'Message sent to channel.';
  }

  async function deleteChannel(id: string) {
    await api.deleteChannel(id);
    await dataStore.refreshChannels();
  }

  onMount(async () => {
    try {
      const res = await api.listJobs();
      jobs = res.data;
    } catch {
      // ignore if jobs unavailable
    }
  });
</script>

<div class="col" style="gap: 16px;">
  <h1 style="margin: 0; font-size: 20px;">Messaging Channels & Automation</h1>
  {#if statusMsg}
    <div class="banner">{statusMsg}</div>
  {/if}

  <form class="card col" onsubmit={createChannel}>
    <strong>Connect Optional Channel (Telegram, Discord, WhatsApp)</strong>
    <div class="row">
      <select class="select" style="max-width: 150px;" bind:value={channelType}>
        <option value="telegram">Telegram</option>
        <option value="discord">Discord</option>
        <option value="whatsapp">WhatsApp</option>
      </select>
      <input class="input" style="max-width: 180px;" placeholder="Friendly name" bind:value={name} />
      <select class="select" style="max-width: 150px;" bind:value={mode}>
        {#if channelType === 'telegram'}
          <option value="polling">Polling</option>
          <option value="webhook">Webhook</option>
        {:else if channelType === 'discord'}
          <option value="gateway">Gateway WS</option>
          <option value="webhook">Interactions Webhook</option>
        {:else}
          <option value="webhook">Cloud API Webhook</option>
        {/if}
      </select>
      <input
        class="input"
        style="flex: 1; min-width: 180px;"
        placeholder={channelType === 'whatsapp' ? 'Target E.164 phone or group' : 'Chat / Channel ID'}
        bind:value={externalChatId}
        required
      />
    </div>

    <div class="row">
      <input
        class="input"
        type="password"
        style="flex: 1; min-width: 200px;"
        placeholder="Bot Token / Access Token"
        bind:value={botToken}
      />
      <input
        class="input"
        type="password"
        style="flex: 1; min-width: 200px;"
        placeholder={channelType === 'whatsapp' ? 'App Secret (or verify_token:app_secret)' : 'Webhook Secret'}
        bind:value={webhookSecret}
      />
    </div>

    {#if channelType === 'discord'}
      <input class="input mono" placeholder="Discord Ed25519 Public Key (64-hex)" bind:value={discordPubKey} />
    {/if}
    {#if channelType === 'whatsapp'}
      <input class="input mono" placeholder="WhatsApp Phone Number ID" bind:value={waPhoneId} />
    {/if}

    <div class="row">
      <input
        class="input"
        style="flex: 1;"
        placeholder="Sender Allowlist (comma-separated external user IDs or E.164 phones)"
        bind:value={allowlistRaw}
      />
      <select class="select" style="max-width: 220px;" bind:value={selectedSessionId}>
        <option value="">Auto-create session per chat</option>
        {#each dataStore.sessions as s}
          <option value={s.id}>{s.title || s.id.slice(0, 12)}</option>
        {/each}
      </select>
      <button class="btn btn-primary" type="submit">Add Channel</button>
    </div>
  </form>

  <div class="col">
    {#each dataStore.channels as ch}
      <div class="card col">
        <div class="row" style="justify-content: space-between;">
          <div class="row">
            <strong>{ch.name || ch.channel_type}</strong>
            <span class="badge">{ch.channel_type} ({ch.config.mode})</span>
            <span class="badge {ch.health_status === 'connected' ? 'badge-success' : 'badge-warning'}">
              {ch.health_status}
            </span>
          </div>
          <div class="row">
            <button class="btn btn-sm" type="button" onclick={() => testConn(ch.id)}>Test</button>
            <button class="btn btn-sm" type="button" onclick={() => toggleEnabled(ch.id, ch.enabled)}>
              {ch.enabled ? 'Disable' : 'Enable'}
            </button>
            <button class="btn btn-sm btn-danger" type="button" onclick={() => deleteChannel(ch.id)}>
              Delete
            </button>
          </div>
        </div>

        <div class="muted mono">
          Webhook: /webhooks/channels/{ch.channel_type}/{ch.id}
          | Token: {ch.masked_secret_preview || 'unset'}
          | Allowlist: {ch.allowlist.length ? ch.allowlist.join(', ') : 'none (fail-closed)'}
        </div>
        {#if ch.last_error}
          <div class="badge badge-danger">{ch.last_error}</div>
        {/if}

        <div class="row">
          <select
            class="select"
            style="max-width: 260px;"
            aria-label="Bound session"
            value={ch.session_id || ''}
            onchange={(e) => bindSession(ch.id, (e.target as HTMLSelectElement).value)}
          >
            <option value="">No fixed session bound</option>
            {#each dataStore.sessions as s}
              <option value={s.id}>{s.title || s.id.slice(0, 12)}</option>
            {/each}
          </select>
          <input
            class="input"
            style="flex: 1;"
            placeholder="Send message to channel..."
            value={testMessageById[ch.id] || ''}
            oninput={(e) =>
              (testMessageById = { ...testMessageById, [ch.id]: (e.target as HTMLInputElement).value })}
          />
          <button class="btn btn-sm btn-primary" type="button" onclick={() => sendManual(ch.id)}>Send</button>
        </div>
      </div>
    {:else}
      <div class="card muted">No messaging channels configured. External channels are completely optional.</div>
    {/each}
  </div>

  <div class="card col">
    <strong>Scheduled Automation Jobs ({jobs.length})</strong>
    {#each jobs as job}
      <div class="row" style="justify-content: space-between; border-top: 1px solid var(--border-default); padding-top: 6px;">
        <span>{String(job.name || job.id)}</span>
        <span class="badge">{String(job.trigger_type || 'cron')}</span>
      </div>
    {:else}
      <div class="muted">No scheduled automation jobs registered.</div>
    {/each}
  </div>
</div>
