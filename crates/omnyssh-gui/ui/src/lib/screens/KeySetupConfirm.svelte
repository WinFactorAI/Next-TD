<script lang="ts">
  // Asks before a key setup (tech-gui.md §4.3 note, 2026-10-09): it changes this
  // computer and, with sudo, the server's login for everyone. `rerun` is the "Password
  // on" badge's second try, which reuses the key Next-TD made before.
  import { onMount } from 'svelte';
  import type { HostDto } from '$lib/bindings';
  import Modal from '$lib/components/Modal.svelte';
  import { Button } from '$lib/theme';
  import { keyFilePath } from '$lib/stores/keySetup';
  import { streamerMode, displayHostname } from '$lib/stores/streamer';
  import { isWindows } from '$lib/platform';
  import { t } from '$lib/i18n';

  let {
    host,
    rerun,
    onConfirm,
    onCancel
  }: { host: HostDto; rerun: boolean; onConfirm: () => void; onCancel: () => void } = $props();

  const keyPath = $derived(keyFilePath(host.name, isWindows));

  // Cancel is first in `actions`. Focused by hand: Modal sets no initial focus, and
  // `autofocus` is skipped while the opening button still holds focus.
  let actions = $state<HTMLElement>();
  onMount(() => actions?.querySelector('button')?.focus());
</script>

<Modal label={rerun ? $t('keySetup.confirm.turnOff') : $t('keySetup.confirm.setUp')} onClose={onCancel}>
  <div class="space-y-3 px-5 py-4">
    <h2 class="text-sm font-semibold">
      {rerun
        ? $t('keySetup.confirm.titleTurnOff', { name: host.name })
        : $t('keySetup.confirm.titleSetUp', { name: host.name })}
    </h2>
    <ul class="list-disc space-y-1.5 pl-5 text-sm text-muted">
      {#if rerun}
        <li>
          {$t('keySetup.confirm.reuseKey')}
          <span class="break-all font-mono text-xs">{keyPath}</span>
        </li>
      {:else}
        <li>
          {$t('keySetup.confirm.createKey')}
          <span class="break-all font-mono text-xs">{keyPath}</span> {$t('keySetup.confirm.noPassphrase')}
        </li>
      {/if}
      <li>
        {$t('keySetup.confirm.addTo')}
        <span class="break-all font-mono text-xs">{host.user}@{displayHostname(host.hostname, $streamerMode)}</span>{$t('keySetup.confirm.noPassword')}
      </li>
      <li>
        {$t('keySetup.confirm.sudoBullet')}
      </li>
    </ul>
    <p class="text-xs text-faint">
      {$t('keySetup.confirm.footer')}
    </p>
    <div class="flex justify-end gap-2 pt-1" bind:this={actions}>
      <Button variant="ghost" onclick={onCancel}>{$t('common.cancel')}</Button>
      <Button variant="primary" onclick={onConfirm}>
        {rerun ? $t('keySetup.confirm.turnOff') : $t('keySetup.confirm.setUp')}
      </Button>
    </div>
  </div>
</Modal>
