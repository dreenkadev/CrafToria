<script lang="ts">
  import { authStore } from '../../services/stores.svelte';

  let { onSuccess }: { onSuccess: () => void } = $props();

  let tab = $state<'password' | 'pairing'>('password');
  let username = $state('owner');
  let password = $state('');
  let pairingCode = $state('');
  let deviceName = $state('Craftoria Browser');
  let error = $state<string | null>(null);
  let busy = $state(false);

  async function handleSubmit(ev: SubmitEvent) {
    ev.preventDefault();
    error = null;
    busy = true;
    try {
      if (tab === 'password') {
        await authStore.login(username.trim(), password, deviceName.trim() || 'Craftoria Browser');
      } else {
        await authStore.redeemPairing(pairingCode.trim(), deviceName.trim() || 'Paired Browser');
      }
      onSuccess();
    } catch (err) {
      error = err instanceof Error ? err.message : 'Authentication failed';
    } finally {
      busy = false;
    }
  }
</script>

<div class="login-wrap">
  <div class="card login-card">
    <h1 style="margin: 0 0 4px; font-size: 20px;">Sign in to CrafToria</h1>
    <p class="muted" style="margin: 0 0 16px;">
      Authenticate this device to access your Control Dashboard and World View.
    </p>

    {#if authStore.revokedNotice}
      <div class="banner banner-warn" style="margin-bottom: 12px;">
        <span>{authStore.revokedNotice}</span>
      </div>
    {/if}

    <div class="row" style="margin-bottom: 14px;">
      <button
        type="button"
        class="btn btn-sm {tab === 'password' ? 'btn-primary' : ''}"
        onclick={() => (tab = 'password')}
      >
        Password Login
      </button>
      <button
        type="button"
        class="btn btn-sm {tab === 'pairing' ? 'btn-primary' : ''}"
        onclick={() => (tab = 'pairing')}
      >
        Pairing Code
      </button>
    </div>

    {#if error}
      <div class="banner banner-danger" style="margin-bottom: 12px;">{error}</div>
    {/if}

    <form class="col" onsubmit={handleSubmit}>
      {#if tab === 'password'}
        <label class="col">
          <span>Username</span>
          <input class="input" bind:value={username} autocomplete="username" required />
        </label>
        <label class="col">
          <span>Password</span>
          <input
            class="input"
            type="password"
            bind:value={password}
            autocomplete="current-password"
            required
          />
        </label>
      {:else}
        <label class="col">
          <span>Device Pairing Code</span>
          <input
            class="input mono"
            bind:value={pairingCode}
            placeholder="cpair_..."
            required
          />
        </label>
      {/if}

      <label class="col">
        <span>Device Name</span>
        <input class="input" bind:value={deviceName} />
      </label>

      <button class="btn btn-primary" type="submit" disabled={busy}>
        {busy ? 'Authenticating...' : tab === 'password' ? 'Sign In' : 'Pair Device'}
      </button>
    </form>
  </div>
</div>

<style>
  .login-wrap {
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }

  .login-card {
    width: min(420px, 100%);
  }
</style>
