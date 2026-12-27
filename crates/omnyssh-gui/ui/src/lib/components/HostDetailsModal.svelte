<script lang="ts">
  // Full host monitor, modal form (dashboard card info button): header plus
  // the shared monitor body. The live dock (HostMonitorDock) shows the same
  // body pinned to the right of a session.
  import Modal from '$lib/components/Modal.svelte';
  import HostMonitorBody from '$lib/components/HostMonitorBody.svelte';
  import { t } from '$lib/i18n';
  import { streamerMode, displayHostname } from '$lib/stores/streamer';
  import type { HostDto } from '$lib/bindings';

  let {
    host,
    hostName,
    onClose
  }: {
    /** Undefined when the host was deleted while a session to it stays open. */
    host: HostDto | undefined;
    hostName: string;
    onClose: () => void;
  } = $props();
</script>

<Modal label={$t('hostDetails.aria', { name: hostName })} onClose={onClose} wide>
  <!-- 36rem with the wide Modal's max-w-2xl cap: the curves and the disk rows
       were designed for it, and the old max-w-lg cap silently took 4rem away. -->
  <div class="flex min-h-0 w-[36rem] max-w-full flex-col">
    <header class="border-b border-default px-5 py-3.5">
      <h2 class="truncate text-sm font-semibold">{hostName}</h2>
      <p class="mt-0.5 truncate font-mono text-xs text-faint">
        {#if host}
          {host.user}@{displayHostname(host.hostname, $streamerMode)}:{host.port}
        {:else}
          {$t('hostDetails.hostGone')}
        {/if}
      </p>
      {#if host?.tags.length}
        <div class="mt-1.5 flex flex-wrap gap-1">
          {#each host.tags as tag (tag)}<span class="text-[10px] text-faint">#{tag}</span>{/each}
        </div>
      {/if}
    </header>

    <div class="max-h-[68vh] min-h-0 flex-1 overflow-y-auto px-5 py-4">
      <HostMonitorBody {hostName} />
    </div>

    <footer class="flex justify-end border-t border-default px-5 py-3">
      <button
        type="button"
        class="rounded-lg px-3 py-1.5 text-sm text-muted transition hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
        onclick={onClose}
      >
        {$t('common.close')}
      </button>
    </footer>
  </div>
</Modal>
