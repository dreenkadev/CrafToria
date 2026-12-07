<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { authStore, dataStore } from './services/stores.svelte';
  import LoginView from './components/panels/LoginView.svelte';
  import DashboardLayout from './components/DashboardLayout.svelte';
  import QuickControlPopup from './components/QuickControlPopup.svelte';

  let currentPath = $state(
    typeof window !== 'undefined' ? window.location.pathname || '/' : '/',
  );
  let redirectAfterLogin = $state<string>('/');
  let quickControlOpen = $state(false);

  function syncUrlFromLocation() {
    if (typeof window === 'undefined') return;
    const url = new URL(window.location.href);
    currentPath = url.pathname || '/';
    const redir = url.searchParams.get('redirect');
    if (redir && redir.startsWith('/') && !redir.startsWith('//')) {
      redirectAfterLogin = redir;
    }
  }

  function navigate(path: string) {
    if (typeof window === 'undefined') return;
    const target = path.startsWith('/') ? path : `/${path}`;
    if (window.location.pathname + window.location.search !== target) {
      window.history.pushState({}, '', target);
    }
    currentPath = new URL(target, window.location.origin).pathname;
    enforceAuthGuard();
  }

  function enforceAuthGuard() {
    if (!authStore.checked) return;
    if (authStore.status?.require_auth && !authStore.authenticated) {
      if (currentPath !== '/login') {
        redirectAfterLogin = currentPath;
        const encoded = encodeURIComponent(currentPath);
        window.history.replaceState({}, '', `/login?redirect=${encoded}`);
        currentPath = '/login';
      }
      dataStore.stopRealtime();
    } else if (currentPath === '/login' && authStore.authenticated) {
      const dest = redirectAfterLogin && redirectAfterLogin !== '/login' ? redirectAfterLogin : '/';
      window.history.replaceState({}, '', dest);
      currentPath = dest;
    }
  }

  async function onAuthenticated() {
    await dataStore.refreshAll();
    dataStore.startRealtime();
    const dest =
      redirectAfterLogin && redirectAfterLogin !== '/login' ? redirectAfterLogin : '/';
    navigate(dest);
  }

  function onGlobalKeydown(ev: KeyboardEvent) {
    if ((ev.ctrlKey || ev.metaKey) && ev.key === '.') {
      ev.preventDefault();
      quickControlOpen = !quickControlOpen;
    } else if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === 'd') {
      ev.preventDefault();
      navigate(currentPath.startsWith('/dashboard') ? '/' : '/dashboard');
    }
  }

  function onPopState() {
    syncUrlFromLocation();
    enforceAuthGuard();
  }

  onMount(async () => {
    syncUrlFromLocation();
    dataStore.configureHooks({
      onUnauthorized: () => enforceAuthGuard(),
    });
    await authStore.init();
    enforceAuthGuard();
    if (authStore.authenticated) {
      await dataStore.refreshAll();
      dataStore.startRealtime();
    }
  });

  onDestroy(() => {
    dataStore.stopRealtime();
  });
</script>

<svelte:window onkeydown={onGlobalKeydown} onpopstate={onPopState} />

{#if !authStore.checked}
  <div style="display: flex; align-items: center; justify-content: center; height: 100vh;">
    <span class="muted">Loading CrafToria...</span>
  </div>
{:else if currentPath === '/login' || (authStore.status?.require_auth && !authStore.authenticated)}
  <LoginView onSuccess={onAuthenticated} />
{:else if currentPath.startsWith('/dashboard')}
  <DashboardLayout
    routePath={currentPath}
    onNavigate={navigate}
    onOpenQuickControl={() => (quickControlOpen = true)}
  />
{:else}
  {#await import('./components/WorldView.svelte')}
    <div style="display: flex; align-items: center; justify-content: center; height: 100vh; background: #101713; color: #f0f2f5;">
      Loading World View...
    </div>
  {:then mod}
    <mod.default
      onNavigate={navigate}
      onOpenQuickControl={() => (quickControlOpen = true)}
    />
  {/await}
{/if}

<QuickControlPopup
  open={quickControlOpen}
  onClose={() => (quickControlOpen = false)}
  onNavigate={navigate}
/>
