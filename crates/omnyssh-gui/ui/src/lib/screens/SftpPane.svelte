<script lang="ts">
  // One side of the dual-pane SFTP browser (tech-gui.md §3.2): a current-path header
  // with a parent-supplied toolbar, then the entry list. Clicking a directory (or the
  // `..` row) navigates; clicking a file previews; the leading checkbox marks it for a
  // batch transfer/delete. A press on a row may start a drag (the parent owns the drag
  // and marks the pane `dropActive` while it is the target); `data-pane` and
  // `data-dir-path` are how the parent finds the pane and folder under the pointer.
  // A listing on its way dims the current one: a remote one can wait behind a transfer.
  // Semantic tokens only — no colour literals (§5.1).
  import type { Snippet } from 'svelte';
  import { Icon } from '$lib/theme';
  import type { FileEntryDto } from '$lib/bindings';
  import { formatBytes, formatDate, type Pane, type PaneSide } from '$lib/stores/sftp';
  import { maskText } from '$lib/stores/streamer';
  import { t } from '$lib/i18n';
  import { fuzzyFilter } from '$lib/fuzzy';
  import SearchResults from '$lib/components/SearchResults.svelte';

  let {
    title,
    side,
    pane,
    dropActive = false,
    dropDir,
    onNavigate,
    onToggleMark,
    onPreview,
    onDragStart,
    toolbar,
    search,
    onDeepSearch
  }: {
    title: string;
    side: PaneSide;
    pane: Pane;
    /** The pane is the target of a drag in progress. */
    dropActive?: boolean;
    /** The folder row under the pointer while this pane is the drop target. */
    dropDir?: string;
    onNavigate: (entry: FileEntryDto) => void;
    onToggleMark: (path: string) => void;
    onPreview: (entry: FileEntryDto) => void;
    onDragStart?: (entry: FileEntryDto, event: PointerEvent) => void;
    toolbar?: Snippet;
    /** A deep search in flight over this pane's root; `hits: null` = none. */
    search?: { hits: FileEntryDto[] | null; searching: boolean; error: string | null };
    /** Present only where a deep search can run (the remote side). */
    onDeepSearch?: (fragment: string) => void;
  } = $props();

  // The instant filter: typed characters narrow the listing in place. It is
  // pane-local state, dropped the moment the listing moves elsewhere.
  let filter = $state('');
  let lastPath: string | null | undefined;
  $effect(() => {
    if (pane.path !== lastPath) {
      lastPath = pane.path;
      filter = '';
    }
  });
  const shown = $derived(
    filter.trim() ? fuzzyFilter(filter, pane.entries, (e) => e.name) : pane.entries
  );

  const rowBase =
    'flex w-full min-w-0 items-center gap-2 rounded px-2 py-1.5 text-left text-sm transition ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  // The date column appears once the pane is wide enough to keep names readable. It
  // never wraps: under GDK_DPI_SCALE the rem it is sized in can shrink below its text.
  const modifiedCol = 'hidden min-w-36 shrink-0 whitespace-nowrap text-right lg:inline';
</script>

<section
  aria-label={title}
  aria-busy={pane.loading}
  data-pane={side}
  class="flex min-h-0 min-w-0 flex-1 flex-col transition
    {dropActive ? 'bg-surface-inset ring-2 ring-inset ring-accent' : ''}"
>
  <header class="shrink-0 border-b border-default px-3 py-2.5">
    <div class="flex items-center justify-between gap-2">
      <h2
        title={title}
        class="label-caps truncate text-xs font-semibold uppercase tracking-[0.14em] text-muted"
      >
        {title}
      </h2>
      <div class="flex shrink-0 items-center gap-1">
        {@render toolbar?.()}
      </div>
    </div>
    <div class="mt-1 flex items-center gap-2 text-xs text-faint">
      <span class="min-w-0 truncate font-mono" title={pane.path}>{pane.path || '—'}</span>
      {#if pane.loading && pane.entries.length > 0}
        <span class="shrink-0">{$t('sftp.loading')}</span>
      {/if}
    </div>
    <div class="mt-1.5 flex items-center gap-1.5">
      <input
        bind:value={filter}
        class="min-w-0 flex-1 rounded bg-surface-inset px-2 py-1 text-xs text-fg outline-none
          focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint"
        placeholder={$t('sftp.search.placeholder')}
        aria-label={title}
      />
      {#if onDeepSearch}
        <button
          type="button"
          class="shrink-0 rounded p-1 text-faint transition hover:text-fg
            focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus
            disabled:opacity-50"
          disabled={!filter.trim() || search?.searching}
          title={$t('sftp.search.deep')}
          onclick={() => onDeepSearch(filter.trim())}
        >
          <Icon name="search" size={13} />
        </button>
      {/if}
    </div>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto px-1.5 py-1.5">
    {#if search && (search.searching || search.hits !== null)}
      {@const hits = search.hits ?? []}
      <div class="flex items-center justify-between gap-2 px-2 pb-2">
        <p class="min-w-0 truncate text-xs text-muted">
          {#if search.searching}
            {$t('sftp.search.searching')}
          {:else if hits.length === 0}
            {$t('sftp.search.none')}
          {:else}
            {$t('sftp.search.results', { n: hits.length, path: pane.path })}
          {/if}
        </p>
        {#if search.error}
          <p class="shrink-0 text-xs text-status-crit">{$maskText(search.error)}</p>
        {/if}
      </div>
      {#if !search.searching && hits.length > 0}
        <SearchResults hits={hits} onPick={(e) => (e.isDir ? onNavigate(e) : onPreview(e))} />
      {/if}
    {:else if pane.error}
      <p class="px-2 py-6 text-center text-sm text-status-crit">{$maskText(pane.error)}</p>
    {:else if pane.loading && pane.entries.length === 0}
      <p class="px-2 py-6 text-center text-sm text-faint">{$t('sftp.loading')}</p>
    {:else if pane.entries.length === 0}
      <p class="px-2 py-6 text-center text-sm text-faint">{$t('sftp.emptyDir')}</p>
    {:else}
      <div
        class="flex items-center gap-2 px-2 pb-1 pl-[2.125rem] text-[0.65rem] font-semibold uppercase
          tracking-[0.12em] text-faint label-caps"
        aria-hidden="true"
      >
        <span class="min-w-0 flex-1 pl-[1.4rem]">{$t('sftp.col.name')}</span>
        <span class="shrink-0">{$t('sftp.col.size')}</span>
        <span class={modifiedCol}>{$t('sftp.col.modified')}</span>
      </div>
      <ul class="space-y-0.5 transition-opacity {pane.loading ? 'opacity-50' : ''}">
        {#each shown as entry, i (i)}
          {@const isParent = entry.name === '..'}
          {@const marked = pane.marked.has(entry.path)}
          {@const dropHere = dropActive && entry.isDir && dropDir === entry.path}
          <li
            class="flex items-center gap-1.5 rounded {dropHere ? 'ring-2 ring-accent' : ''}"
            data-dir-path={entry.isDir ? entry.path : undefined}
          >
            {#if isParent}
              <span class="h-4 w-4 shrink-0"></span>
            {:else}
              <button
                type="button"
                role="checkbox"
                aria-checked={marked}
                aria-label={$t('sftp.markAria', { name: entry.name })}
                class="grid h-4 w-4 shrink-0 place-items-center rounded border transition
                  focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus
                  {marked ? 'border-accent bg-accent text-accent-fg' : 'border-strong text-transparent'}"
                onclick={() => onToggleMark(entry.path)}
              >
                {#if marked}<Icon name="check" size={11} />{/if}
              </button>
            {/if}
            <button
              type="button"
              class="{rowBase} text-muted hover:bg-surface-inset hover:text-fg"
              title={entry.name}
              onclick={() => (entry.isDir ? onNavigate(entry) : onPreview(entry))}
              onpointerdown={(e) => onDragStart?.(entry, e)}
            >
              <Icon name={entry.isDir ? 'folder' : 'file'} size={15} />
              <span class="min-w-0 flex-1 truncate {entry.isDir ? 'font-medium text-fg' : ''}">
                {entry.name}
              </span>
              {#if !entry.isDir}
                <span class="shrink-0 tabular-nums text-xs text-faint">{formatBytes(entry.size)}</span>
              {/if}
              {#if !isParent}
                <span
                  class="{modifiedCol} tabular-nums text-xs text-faint"
                  title={entry.modified != null
                    ? $t('sftp.modifiedTitle', { date: formatDate(entry.modified, true) })
                    : undefined}
                >
                  {formatDate(entry.modified)}
                </span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</section>
