<script lang="ts">
  // Auto SSH-key setup progress panel (tech-gui.md §4.2). Renders the active run from
  // the keySetup store: a stepped progress bar while running, then the terminal
  // outcome (full or partial success / failure / rollback), each saying what happened
  // to the server's password login. On the first 'complete', or a failure that may
  // have left password login off, it reloads the host list once — the backend already
  // wrote hosts.toml, so the card must refresh to reflect the new hasKey /
  // passwordAuthDisabled, and "Open terminal" must use the saved key. Mounted globally
  // (AppShell) so it survives navigating away from the Dashboard mid-run.
  import Modal from '$lib/components/Modal.svelte';
  import { Button, Icon, StatusDot } from '$lib/theme';
  import { keySetup, dismissKeySetup } from '$lib/stores/keySetup';
  import { reloadHosts } from '$lib/ipc/commands';
  import { spawnSession } from '$lib/stores/navigation';
  import { lastError } from '$lib/stores/notifications';
  import { maskText } from '$lib/stores/streamer';
  import { t } from '$lib/i18n';

  const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

  // Reload hosts once per run that may have saved a key. Cleared while a run has not, so
  // re-running setup on the same host reloads again.
  let reloadedFor = $state<string | null>(null);
  // The terminal waits for it, so it connects with the key the backend just saved.
  let reloaded: Promise<unknown> = Promise.resolve();
  const BACKUP = '/etc/ssh/sshd_config.next_td_backup.*';

  async function openTerminal(hostName: string): Promise<void> {
    await reloaded;
    spawnSession('terminal', hostName);
    dismissKeySetup();
  }

  $effect(() => {
    const run = $keySetup;
    if (!run) return;
    const phase = run.phase;
    if (phase.kind === 'complete' || (phase.kind === 'failed' && phase.passwordMayBeOff)) {
      if (reloadedFor !== run.hostName) {
        reloadedFor = run.hostName;
        reloaded = reloadHosts().catch((e) => lastError.set(message(e)));
      }
    } else if (reloadedFor === run.hostName) {
      reloadedFor = null;
    }
  });
</script>

{#if $keySetup}
  {@const run = $keySetup}
  {@const phase = run.phase}
  <Modal label={$t('keySetup.progress.aria')} onClose={dismissKeySetup}>
    <div class="space-y-4 px-5 py-4">
      <div class="flex items-center gap-2.5">
        <Icon name="key" size={16} />
        <h2 class="min-w-0 truncate text-sm font-semibold">
          {$t('keySetup.progress.title', { host: run.hostName })}
        </h2>
      </div>

      {#if phase.kind === 'running'}
        {@const index = phase.step?.index ?? 0}
        {@const total = phase.step?.total ?? 6}
        <div class="space-y-2">
          <div class="flex items-center justify-between gap-3 text-xs">
            <!-- `description` is the backend's English step text; only the fallback is ours. -->
            <span class="min-w-0 truncate text-muted">{phase.step?.description ?? $t('keySetup.progress.connecting')}</span>
            <span class="shrink-0 tabular-nums text-faint">{index}/{total}</span>
          </div>
          <div class="h-1.5 overflow-hidden rounded-full bg-surface-inset">
            <div
              class="h-full rounded-full bg-accent transition-[width] duration-300"
              style="width: {total ? Math.round((index / total) * 100) : 0}%"
            ></div>
          </div>
        </div>
        <p class="text-xs text-faint">
          {$t('keySetup.progress.runningHint')}
        </p>
      {:else if phase.kind === 'complete'}
        <div class="flex items-start gap-2.5">
          <span class="mt-0.5 shrink-0"><StatusDot status={phase.passwordOff ? 'ok' : 'warn'} size={9} /></span>
          <div class="min-w-0 space-y-1">
            {#if phase.passwordOff}
              <p class="text-sm font-medium">{$t('keySetup.progress.fullSuccess')}</p>
              <p class="break-all font-mono text-xs text-muted">{phase.keyPath}</p>
              <p class="text-xs text-faint">
                {$t('keySetup.progress.settingsChanged')}
                <span class="break-all font-mono">{BACKUP}</span>{$t('keySetup.progress.settingsChangedEnd')}
              </p>
              <p class="text-xs text-faint">{$t('keySetup.progress.passwordRemoved')}</p>
            {:else}
              <p class="text-sm font-medium">
                {$t('keySetup.progress.partial')}
              </p>
              <p class="break-all font-mono text-xs text-muted">{phase.keyPath}</p>
              <p class="text-xs text-faint">{$t('keySetup.progress.passwordKept')}</p>
            {/if}
          </div>
        </div>
        <div class="flex justify-end">
          <Button variant="primary" onclick={dismissKeySetup}>{$t('keySetup.progress.done')}</Button>
        </div>
      {:else if phase.kind === 'failed'}
        <div class="flex items-start gap-2.5">
          <span class="mt-0.5 shrink-0"><StatusDot status="crit" size={9} /></span>
          <div class="min-w-0 space-y-1">
            {#if phase.passwordMayBeOff}
              <p class="text-sm font-medium">{$t('keySetup.progress.failedMayBeOff')}</p>
              <p class="text-xs text-muted">
                {$t('keySetup.progress.mayBeOffBody')}
              </p>
              <p class="text-xs text-muted">
                {$t('keySetup.progress.toSee')}
                <span class="break-all font-mono">sudo sshd -T | grep -i passwordauthentication</span>{$t('keySetup.progress.toSeeEnd')}
              </p>
              <p class="text-xs text-muted">
                {$t('keySetup.progress.toRestore.pre')}
                <span class="font-mono">/etc/ssh/sshd_config</span> {$t('keySetup.progress.toRestore.mid')}
                <span class="break-all font-mono">{BACKUP}</span> {$t('keySetup.progress.toRestore.post')}
              </p>
            {:else}
              <p class="text-sm font-medium">{$t('keySetup.progress.failed')}</p>
            {/if}
            <p class="break-words text-xs text-muted">{$maskText(phase.error)}</p>
            {#if !phase.passwordMayBeOff}
              <p class="text-xs text-faint">{$t('keySetup.progress.notChanged')}</p>
            {/if}
          </div>
        </div>
        <div class="flex justify-end gap-2">
          {#if phase.passwordMayBeOff}
            <Button variant="secondary" onclick={() => openTerminal(run.hostName)}>
              {$t('keySetup.progress.openTerminal')}
            </Button>
          {/if}
          <Button variant="ghost" onclick={dismissKeySetup}>{$t('common.close')}</Button>
        </div>
      {:else}
        <div class="flex items-start gap-2.5">
          <span class="mt-0.5 shrink-0"><StatusDot status="warn" size={9} /></span>
          <div class="min-w-0 space-y-1">
            <p class="text-sm font-medium">{$t('keySetup.progress.rolledBack')}</p>
            <p class="text-xs text-muted">
              {$t('keySetup.progress.rolledBackBody')}
            </p>
            <p class="break-words text-xs text-faint">{$t('keySetup.progress.cause', { result: $maskText(phase.result) })}</p>
          </div>
        </div>
        <div class="flex justify-end">
          <Button variant="ghost" onclick={dismissKeySetup}>{$t('common.close')}</Button>
        </div>
      {/if}
    </div>
  </Modal>
{/if}
