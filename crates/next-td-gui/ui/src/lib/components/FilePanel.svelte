<script lang="ts">
  // The docked remote-file panel: browse the active terminal tab's host and
  // open files in the viewer/editor without leaving the terminal. It rides the
  // tab's hidden SFTP session (terminalFiles' registry — the same one
  // uploads/downloads use), so no new connection beyond what that already
  // costs. Two dock shapes share this one component: a column left of the
  // terminals, or a row under them — the inner edge carries the resize handle,
  // pointer-dragged live and persisted once on release.
  import { Icon } from '$lib/theme';
  import FileViewer from '$lib/components/FileViewer.svelte';
  import type { FileEntryDto } from '$lib/bindings';
  import { sftp, formatBytes } from '$lib/stores/sftp';
  import { terminalFiles } from '$lib/stores/terminalFiles';
  import { filePanel, type FilePanelDock } from '$lib/stores/filePanel';
  import { sftpWrite, sftpList, sftpSearch } from '$lib/ipc/commands';
  import { fuzzyFilter } from '$lib/fuzzy';
  import SearchResults from '$lib/components/SearchResults.svelte';
  import { lastError } from '$lib/stores/notifications';
  import { t } from '$lib/i18n';

  let { tabId, hostName, dock }: { tabId: number; hostName: string; dock: FilePanelDock } =
    $props();

  const backendId = $derived($terminalFiles.get(tabId));
  const view = $derived(backendId != null ? $sftp.get(backendId) : undefined);
  const pane = $derived(view?.remote);
  const entries = $derived(pane?.entries ?? []);

  // The instant filter narrows the listing in place; a deep search (the 🔍
  // button) runs `find` under the current folder and takes the stage until
  // the panel moves or the listing refreshes.
  let filter = $state('');
  let lastPath: string | null | undefined;
  $effect(() => {
    if (pane?.path !== lastPath) {
      lastPath = pane?.path;
      filter = '';
      search = { hits: null, searching: false, error: null };
    }
  });
  const shown = $derived(
    filter.trim() ? fuzzyFilter(filter, entries, (e) => e.name) : entries
  );
  let search = $state<{ hits: FileEntryDto[] | null; searching: boolean; error: string | null }>({
    hits: null,
    searching: false,
    error: null
  });
  let searchSeq = 0;

  async function deepSearch(fragment: string): Promise<void> {
    const id = backendId;
    const root = pane?.path;
    if (id == null || !root || !fragment) return;
    const seq = ++searchSeq;
    search = { hits: null, searching: true, error: null };
    try {
      const hits = await sftpSearch(id, root, fragment);
      if (seq !== searchSeq) return;
      search = {
        hits: hits.map((h) => ({ name: h.name, path: h.path, size: 0, isDir: h.isDir, modified: null })),
        searching: false,
        error: null
      };
    } catch (err) {
      if (seq !== searchSeq) return;
      search = { hits: [], searching: false, error: errMsg(err) };
    }
  }

  // Being visible is the ask: open the hidden session if the tab lacks one.
  // Memoized in the store, so re-runs while it connects cost nothing.
  $effect(() => {
    if (backendId == null) void terminalFiles.ensure(tabId, hostName);
  });

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  function enter(path: string): void {
    const id = backendId;
    if (id == null) return;
    sftp.beginLoading(id, 'remote');
    void sftpList(id, path).catch((err) => {
      if (backendId != null) sftp.paneError(backendId, 'remote', errMsg(err));
    });
  }

  function refresh(): void {
    if (pane?.path != null) enter(pane.path);
  }

  // --- The file open in the viewer, and its save -------------------------------------
  let openFile = $state<FileEntryDto | null>(null);

  // The write queue: the panel's own mini-pump, so a save waits for the
  // session's pending FIFO to drain (one command outstanding — the same
  // discipline as the terminal's transfer outbox; the two queues can briefly
  // overlap, which the 64-slot command channel and the op-done FIFO absorb).
  let writes = $state<Array<() => void>>([]);
  $effect(() => {
    if (!view || view.pending.length > 0 || writes.length === 0) return;
    const [next, ...rest] = writes;
    writes = rest;
    next();
  });

  function saveFile(content: string): void {
    const id = backendId;
    const target = openFile;
    if (id == null || !target) return;
    writes = [
      ...writes,
      () => {
        sftp.pushOp(id, { kind: 'write', name: target.name, refresh: 'remote' });
        void sftpWrite(id, target.path, content).catch((err) => {
          // A rejected enqueue still reports, or the op-done FIFO would wedge.
          lastError.set(errMsg(err));
          sftp.opDone(id, false, errMsg(err));
        });
      }
    ];
  }

  // --- The resize handle ---------------------------------------------------------------
  let root = $state<HTMLElement>();

  function startResize(e: PointerEvent): void {
    if (e.button !== 0 || !root) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    // The outer edge is fixed while dragging (left dock's left, bottom dock's
    // bottom), so the start rectangle turns each pointer move into a size.
    const rect = root.getBoundingClientRect();
    const anchor = dock === 'left' ? rect.left : rect.bottom;
    const move = (ev: PointerEvent) => {
      filePanel.setSize(dock === 'left' ? ev.clientX - anchor : anchor - ev.clientY);
    };
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      filePanel.commitSize();
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  function onHandleKey(e: KeyboardEvent): void {
    const step = e.shiftKey ? 96 : 24;
    const grows =
      dock === 'left'
        ? e.key === 'ArrowRight' || e.key === 'ArrowLeft'
        : e.key === 'ArrowUp' || e.key === 'ArrowDown';
    if (!grows) return;
    e.preventDefault();
    const delta =
      dock === 'left'
        ? e.key === 'ArrowRight'
          ? step
          : -step
        : e.key === 'ArrowUp'
          ? step
          : -step;
    filePanel.nudge(delta);
  }

  const iconBtn =
    'shrink-0 rounded p-1 text-faint transition hover:text-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const rowBtn =
    'flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-fg ' +
    'transition hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 ' +
    'focus-visible:ring-focus';
</script>

<aside
  bind:this={root}
  class="relative flex shrink-0 flex-col bg-surface {dock === 'left'
    ? 'h-full border-r border-default'
    : 'border-t border-default'}"
  style={dock === 'left'
    ? `width: ${$filePanel.size}px; max-width: 45vw;`
    : `height: ${$filePanel.size}px; max-height: 70vh;`}
  aria-label={$t('terminal.files.title', { host: hostName })}
>
  <header
    class="flex shrink-0 items-center gap-2 border-b border-default px-3 pb-2
      {dock === 'left' ? 'pt-[max(var(--titlebar-h),0.75rem)]' : 'pt-2'}"
  >
    <div class="min-w-0 flex-1">
      <p class="truncate text-xs font-semibold text-fg">{hostName}</p>
      {#if pane?.path}
        <p class="truncate font-mono text-[10px] text-faint" title={pane.path}>
          {pane.path === '.' ? '~' : pane.path}
        </p>
      {/if}
    </div>
    <button
      type="button"
      class={iconBtn}
      title={dock === 'left' ? $t('terminal.files.dockBottom') : $t('terminal.files.dockLeft')}
      aria-label={dock === 'left' ? $t('terminal.files.dockBottom') : $t('terminal.files.dockLeft')}
      onclick={() => filePanel.setDock(dock === 'left' ? 'bottom' : 'left')}
    >
      <Icon name={dock === 'left' ? 'panel-bottom' : 'panel-left'} size={13} />
    </button>
    <button
      type="button"
      class={iconBtn}
      title={$t('sftp.refresh')}
      aria-label={$t('sftp.refresh')}
      onclick={refresh}
    >
      <Icon name="refresh" size={13} />
    </button>
    <button
      type="button"
      class={iconBtn}
      title={$t('terminal.files.hide')}
      aria-label={$t('terminal.files.hide')}
      onclick={() => filePanel.close()}
    >
      <Icon name="collapse" size={13} />
    </button>
  </header>

  <div class="flex shrink-0 items-center gap-1.5 border-b border-default px-2.5 pb-1.5 pt-1.5">
    <input
      bind:value={filter}
      class="min-w-0 flex-1 rounded bg-surface-inset px-2 py-1 font-mono text-xs text-fg outline-none
        focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint"
      placeholder={$t('sftp.search.placeholder')}
      aria-label={$t('terminal.files.title', { host: hostName })}
    />
    <button
      type="button"
      class="{iconBtn} disabled:opacity-50"
      disabled={!filter.trim() || search.searching}
      title={$t('sftp.search.deep')}
      aria-label={$t('sftp.search.deep')}
      onclick={() => void deepSearch(filter.trim())}
    >
      <Icon name="search" size={13} />
    </button>
  </div>

  <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain p-1.5">
    {#if search.searching || search.hits !== null}
      {@const hits = search.hits ?? []}
      <p class="px-2 pb-2 text-center text-xs text-muted">
        {#if search.searching}
          {$t('sftp.search.searching')}
        {:else if hits.length === 0}
          {$t('sftp.search.none')}
        {:else}
          {$t('sftp.search.results', { n: hits.length, path: pane?.path ?? '' })}
        {/if}
      </p>
      {#if search.error}
        <p class="px-2 pb-2 text-center text-xs text-status-crit">{search.error}</p>
      {/if}
      {#if !search.searching && hits.length > 0}
        <SearchResults hits={hits} onPick={(e) => (e.isDir ? enter(e.path) : (openFile = e))} />
      {/if}
    {:else if !pane || pane.loading}
      <p class="px-2 py-4 text-center text-xs text-muted">{$t('sftp.loading')}</p>
    {:else if pane.error}
      <p class="px-2 py-4 text-center text-xs text-status-crit">{pane.error}</p>
    {:else if entries.length === 0}
      <p class="px-2 py-4 text-center text-xs text-faint">{$t('sftp.emptyDir')}</p>
    {:else}
      {#each shown as entry (entry.path)}
        <button
          type="button"
          class={rowBtn}
          title={entry.name}
          onclick={() => (entry.isDir ? enter(entry.path) : (openFile = entry))}
        >
          <Icon name={entry.isDir ? 'folder' : 'file'} size={13} />
          <span class="min-w-0 truncate font-mono">{entry.name}</span>
          {#if !entry.isDir && entry.size != null}
            <span class="ml-auto shrink-0 text-[10px] text-faint">
              {formatBytes(entry.size)}
            </span>
          {/if}
        </button>
      {/each}
    {/if}
  </div>

  <!-- The inner edge: drag to resize (live in memory, persisted on release);
       a button so it is focusable for the keyboard — the arrows nudge. -->
  <button
    type="button"
    aria-label={dock === 'left'
      ? $t('terminal.files.resizeWidth')
      : $t('terminal.files.resizeHeight')}
    class="absolute z-10 touch-none transition-colors hover:bg-accent focus-visible:bg-accent
      focus-visible:outline-none {dock === 'left'
        ? 'right-0 top-0 h-full w-1 cursor-col-resize'
        : 'left-0 top-0 h-1 w-full cursor-row-resize'}"
    onpointerdown={startResize}
    onkeydown={onHandleKey}
  ></button>
</aside>

{#if openFile && backendId != null}
  <FileViewer
    sourceId={backendId}
    entry={openFile}
    onSave={saveFile}
    onClose={() => (openFile = null)}
  />
{/if}
