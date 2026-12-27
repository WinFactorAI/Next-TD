<script lang="ts">
  // The host-to-host relay dialog (the core's SftpCommand::Relay): sends the
  // marked remote entries of this tab's host into a directory on another host,
  // the bytes streaming through the app without landing on local disk. The
  // destination is browsed over a hidden SFTP session of its own — separate
  // from the transfer's connection, so this dialog can close at any time while
  // a relay keeps running in the tab's own strip.
  import { onDestroy } from 'svelte';
  import { Button, Icon } from '$lib/theme';
  import Modal from '$lib/components/Modal.svelte';
  import Select from '$lib/components/Select.svelte';
  import type { FileEntryDto } from '$lib/bindings';
  import { hosts, firstOfEachName } from '$lib/stores/hosts';
  import { sftp, clashCount, repeatedName, transferState, CANCELLED } from '$lib/stores/sftp';
  import { sftpOpen, sftpList, sftpClose, sftpRelay, sftpCancel } from '$lib/ipc/commands';
  import { lastError } from '$lib/stores/notifications';
  import { maskText } from '$lib/stores/streamer';
  import { t, translate } from '$lib/i18n';

  let {
    sourceId,
    hostName,
    items,
    onClose
  }: {
    /** The source tab's backend session id — relays run on it and report to it. */
    sourceId: number;
    /** The source host's name, to keep it out of the destination choices. */
    hostName: string;
    items: FileEntryDto[];
    onClose: () => void;
  } = $props();

  // --- The destination host and its hidden browse session ------------------------
  let dstHost = $state('');
  let dstId = $state<number | undefined>(undefined);
  let dstError = $state<string | undefined>(undefined);
  let dead = false;

  const choices = $derived(firstOfEachName($hosts).filter((h) => h.name !== hostName));
  const dstView = $derived(dstId != null ? $sftp.get(dstId) : undefined);
  const dstPane = $derived(dstView?.remote);
  const parentEntry = $derived(dstPane?.entries.find((e) => e.name === '..'));
  const dstFolders = $derived((dstPane?.entries ?? []).filter((e) => e.isDir && e.name !== '..'));

  const srcView = $derived($sftp.get(sourceId));
  const transfer = $derived(srcView ? transferState(srcView) : undefined);

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  // The session closeDst last ended, in a plain variable on purpose: Svelte
  // discards writes to a destroyed component's $state, so the onDestroy pass
  // cannot clear `dstId` — this still reads true there and keeps the close from
  // firing twice.
  let dstClosedId: number | undefined;

  function closeDst(): void {
    const id = dstId;
    dstId = undefined;
    dstError = undefined;
    if (id != null && id !== dstClosedId) {
      dstClosedId = id;
      sftp.remove(id);
      void sftpClose(id).catch(() => {});
    }
  }

  async function openDst(name: string): Promise<void> {
    closeDst();
    dstError = translate('sftp.relayConnecting');
    try {
      const id = await sftpOpen(name);
      if (dead) {
        void sftpClose(id).catch(() => {});
        return;
      }
      dstId = id;
      sftp.open(id, name);
      sftp.beginLoading(id, 'remote');
      void sftpList(id, '.').catch((err) => {
        if (dstId === id) sftp.paneError(id, 'remote', errMsg(err));
      });
    } catch (err) {
      if (!dead) dstError = errMsg(err);
    }
  }

  function enter(path: string): void {
    const id = dstId;
    if (id == null) return;
    sftp.beginLoading(id, 'remote');
    void sftpList(id, path).catch((err) => {
      if (dstId != null) sftp.paneError(dstId, 'remote', errMsg(err));
    });
  }

  onDestroy(() => {
    dead = true;
    closeDst();
  });

  // --- Dispatch and the batch result ----------------------------------------------
  interface RelayBatch {
    total: number;
    ok: number;
    failed: Array<{ name: string; reason: string }>;
    cancelled: boolean;
  }
  let batch = $state<RelayBatch | null>(null);
  let summary = $state<RelayBatch | null>(null);
  // A transfer held back until the user agrees to replace what is there.
  let replace = $state<{ count: number; dir: string } | null>(null);
  let seenHistory = 0;

  function send(): void {
    const dir = dstPane?.path;
    const host = dstHost;
    if (!dir || !host) return;
    summary = null;
    seenHistory = srcView?.history.length ?? 0;
    batch = { total: items.length, ok: 0, failed: [], cancelled: false };
    for (const item of items) {
      sftp.pushOp(sourceId, { kind: 'relay', name: item.name, refresh: 'remote' });
      void sftpRelay(sourceId, item.path, host, dir).catch((err) => {
        // A rejected enqueue still reports, or the op-done FIFO would wedge.
        lastError.set(errMsg(err));
        sftp.opDone(sourceId, false, errMsg(err));
      });
    }
  }

  /** Sends, asking first when the browsed destination already holds some of the names. */
  function confirmSend(): void {
    const pane = dstPane;
    if (!pane?.path) return;
    const names = items.map((item) => item.name);
    const twice = repeatedName(names, false);
    if (twice) {
      lastError.set(translate('sftp.err.twice', { name: twice, dir: pane.path }));
      return;
    }
    const count = clashCount(names, pane.entries, false);
    if (count > 0) replace = { count, dir: pane.path };
    else send();
  }

  function cancel(): void {
    void sftpCancel(sourceId).catch((err) => lastError.set(errMsg(err)));
  }

  // Attribute each finished op to the batch, and close the batch once the source
  // session's queue drains — the tab's strip tells the same story all the while.
  $effect(() => {
    const view = srcView;
    const history = view?.history ?? [];
    // A new session (or none): nothing to attribute yet.
    if (history.length < seenHistory) seenHistory = history.length;
    const active = batch;
    if (!active) {
      seenHistory = history.length;
      return;
    }
    for (const r of history.slice(seenHistory)) {
      if (r.kind !== 'relay') continue;
      if (r.ok) active.ok += 1;
      else if (r.error === CANCELLED) active.cancelled = true;
      else active.failed.push({ name: r.name ?? '', reason: r.error ?? '' });
    }
    seenHistory = history.length;
    const running = view != null && view.pending.some((op) => op.kind === 'relay');
    if (!running && (active.ok > 0 || active.failed.length > 0 || active.cancelled)) {
      batch = null;
      summary = active;
    }
  });

  function close(): void {
    // The transfer (if any) keeps running in the tab's strip; only the browse
    // connection is this dialog's to end.
    closeDst();
    onClose();
  }
</script>

<Modal label={$t('sftp.relayTitle')} onClose={close}>
  <header class="border-b border-default px-5 py-3.5">
    <h2 class="text-sm font-semibold">{$t('sftp.relayTitle')}</h2>
    <p class="mt-0.5 text-xs text-muted">
      {$t('sftp.relayItems', { count: items.length })}
      <span class="font-mono">{hostName}</span>
      {$t('sftp.relayTo')}
    </p>
  </header>

  {#if summary}
    <div class="space-y-2 px-5 py-4" role="status">
      <p class="flex items-center gap-2 text-sm">
        {#if summary.failed.length}
          <span class="text-status-crit"><Icon name="close" size={13} /></span>
        {:else}
          <span class="text-status-ok"><Icon name="check" size={13} /></span>
        {/if}
        {$t('sftp.relayDone', { count: summary.ok })}
        {#if summary.cancelled}· {$t('terminal.transfer.done.cancelled')}{/if}
        {#if summary.failed.length}· {$t('terminal.transfer.done.failed', { count: summary.failed.length })}{/if}
      </p>
      {#if summary.failed.length}
        <p class="text-xs text-status-crit">
          <span class="font-mono" title={summary.failed.map((f) => `${f.name}: ${f.reason}`).join('\n')}>
            {summary.failed[0].name}
          </span>
        </p>
      {/if}
    </div>
  {:else if batch}
    <!-- The tab's strip shows the same progress; this is the dialog's own copy. -->
    <div class="space-y-2 px-5 py-4 text-xs text-muted">
      <p class="flex items-center justify-between gap-3">
        <span class="min-w-0 truncate">
          {transfer?.preparing ? $t('sftp.preparing') : $t('sftp.relaying')}
          <span class="font-mono text-fg">{transfer?.name ?? ''}</span>
        </span>
        <Button variant="ghost" onclick={cancel}>{$t('common.cancel')}</Button>
      </p>
      <div class="h-1.5 overflow-hidden rounded-full bg-surface-inset">
        {#if transfer && !transfer.preparing && transfer.total > 0}
          <div
            class="h-full rounded-full bg-accent transition-[width]"
            style="width: {Math.min(100, (transfer.done / transfer.total) * 100)}%"
          ></div>
        {:else}
          <div class="h-full w-1/3 rounded-full bg-accent motion-safe:animate-pulse"></div>
        {/if}
      </div>
    </div>
  {:else}
    <div class="space-y-3 px-5 py-4">
      <label class="block space-y-1.5">
        <span class="text-xs text-muted">{$t('sftp.relayHost')}</span>
        {#if choices.length}
          <Select
            bind:value={dstHost}
            class="w-full rounded-lg bg-surface-inset px-3 py-2 text-xs text-fg"
            aria-label={$t('sftp.relayHost')}
            onchange={(e) => void openDst(e.currentTarget.value)}
          >
            <option value="" disabled>{$t('sftp.relayPickHost')}</option>
            {#each choices as host (host.name)}
              <option value={host.name}>{host.name}</option>
            {/each}
          </Select>
        {:else}
          <p class="text-xs text-muted">{$t('sftp.relayNoHost')}</p>
        {/if}
      </label>

      {#if dstPane}
        <div class="space-y-1.5">
          <span class="text-xs text-muted">{$t('sftp.relayDir')}</span>
          <!-- The destination's directories, browsed over the hidden session. -->
          <div class="max-h-56 overflow-y-auto rounded-lg bg-surface-inset p-1.5">
            {#if dstPane.loading}
              <p class="px-2 py-4 text-center text-xs text-muted">{$t('sftp.loading')}</p>
            {:else if dstPane.error}
              <p class="px-2 py-4 text-center text-xs text-status-crit">
                {$maskText(dstPane.error)}
              </p>
            {:else if !parentEntry && !dstFolders.length}
              <p class="px-2 py-4 text-center text-xs text-muted">{$t('sftp.relayNoFolders')}</p>
            {:else}
              {#if parentEntry}
                <button
                  type="button"
                  class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  onclick={() => enter(parentEntry.path)}
                >
                  <Icon name="folder" size={13} />
                  <span class="font-mono text-muted">..</span>
                </button>
              {/if}
              {#each dstFolders as folder (folder.path)}
                <button
                  type="button"
                  class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  onclick={() => enter(folder.path)}
                >
                  <Icon name="folder" size={13} />
                  <span class="truncate font-mono" title={folder.name}>{folder.name}</span>
                </button>
              {/each}
            {/if}
          </div>
          <p class="truncate font-mono text-[11px] text-faint" title={dstPane.path}>
            {dstPane.path}
          </p>
        </div>
      {:else if dstError}
        <p class="text-xs text-status-crit">{$maskText(dstError)}</p>
      {/if}
    </div>
  {/if}

  <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
    <Button variant="ghost" onclick={close}>{$t('common.close')}</Button>
    {#if !batch && !summary}
      <Button
        variant="primary"
        disabled={!dstHost || !dstPane?.path || (dstPane?.loading ?? false)}
        onclick={confirmSend}
      >
        <Icon name="sync" size={13} />
        {$t('sftp.relaySend')}
      </Button>
    {/if}
  </footer>
</Modal>

{#if replace}
  <Modal label={$t('sftp.replaceTitle')} onClose={() => (replace = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sftp.replaceTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('sftp.replace.pre', { count: replace.count })}
        <span class="font-mono">{replace.dir}</span>{$t('sftp.replace.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (replace = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => { replace = null; send(); }}>
          {$t('sftp.replace')}
        </Button>
      </div>
    </div>
  </Modal>
{/if}
