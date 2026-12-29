<script lang="ts">
  // The SQL client screen (next-dbm's DBEditor in miniature, on this app's own
  // stack): explorer rail + editor + results, driven by the sqlClient stores.
  // This component owns the orchestration (connect, run, format, history) and
  // the dialogs; the pure transitions live in the store for unit tests, the
  // IPC wrappers stay the only invoke path (the project's §3.5 rule).
  import { onMount } from 'svelte';
  import { get } from 'svelte/store';
  import Modal from '$lib/components/Modal.svelte';
  import Select from '$lib/components/Select.svelte';
  import CodeEditor from '$lib/components/CodeEditor.svelte';
  import { Button, Icon } from '$lib/theme';
  import { languageFor } from '$lib/editorLanguages';
  import { t } from '$lib/i18n';
  import { lastError } from '$lib/stores/notifications';
  import { activeEntity } from '$lib/stores/activeEntity';
  import type { SqlConnectionDto, SqlConnectionInputDto } from '$lib/bindings';
  import {
    sqlConnect,
    sqlDeleteConnection,
    sqlDisconnect,
    sqlExecute,
    sqlListConnections,
    sqlListDatabases,
    sqlSaveConnection,
    sqlUseDatabase
  } from '$lib/ipc/commands';
  import {
    allocateResultId,
    clearResults,
    resetSession,
    sqlConnections,
    sqlDatabases,
    sqlDraft,
    sqlExecuting,
    sqlLive,
    sqlResults,
    sqlActiveResult,
    sqlSelectedDatabase
  } from '$lib/stores/sqlClient';
  import { sqlHistory } from '$lib/stores/sqlHistory';
  import { sqlExplorerWidth, sqlResultsHeight } from '$lib/stores/sqlLayout';
  import { splitSqlStatements } from './sqlStatementSplit';
  import SqlExplorer from './SqlExplorer.svelte';
  import SqlConnectionModal from './SqlConnectionModal.svelte';
  import SqlResults from './SqlResults.svelte';

  type Dialog =
    | { kind: 'edit'; connection: SqlConnectionDto | null }
    | { kind: 'delete'; connection: SqlConnectionDto };

  let dialog = $state<Dialog | null>(null);
  let historyOpen = $state(false);
  let connecting = $state(false);
  // The database select's value: a bindable mirror of the store selection,
  // written by the store (connect/reset) and by the user's own change.
  let dbSelect = $state('');

  // The sql loader exists in editorLanguages (the file viewer already opens
  // .sql files); resolve it once here.
  const sqlLanguage = languageFor('sql');

  // Compact toolbar button: the shared Button's paddings are form-sized; the
  // toolbar wants row-sized controls like the status bar's.
  const toolBtn =
    'inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium text-muted transition ' +
    'hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-50';

  async function refreshConnections(): Promise<void> {
    try {
      sqlConnections.set(await sqlListConnections());
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  onMount(refreshConnections);

  // The store is the source of truth; the select mirrors it so `bind:value`
  // has a writable target (the Select wrapper's contract).
  $effect(() => {
    dbSelect = $sqlSelectedDatabase ?? '';
  });

  async function saveConnection(input: SqlConnectionInputDto): Promise<void> {
    await sqlSaveConnection(input);
    await refreshConnections();
    dialog = null;
  }

  async function deleteConnection(): Promise<void> {
    if (dialog?.kind !== 'delete') return;
    const id = dialog.connection.id;
    dialog = null;
    try {
      await sqlDeleteConnection(id);
      // Deleting the saved entry leaves a live handle alone (the backend
      // contract) — an open session stays usable until the user disconnects.
      await refreshConnections();
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  async function connect(id: number): Promise<void> {
    if (get(sqlLive)) await disconnect();
    connecting = true;
    try {
      const connected = await sqlConnect(id);
      const connection = get(sqlConnections).find((c) => c.id === id);
      // A fresh session starts clean: new database list, empty tree caches, no
      // results from the previous connection.
      clearResults();
      sqlLive.set({
        handle: connected.handle,
        connectionId: id,
        name: connection?.name ?? '',
        kind: connection?.kind ?? 'mySql',
        version: connected.version
      });
      sqlDatabases.set(await sqlListDatabases(connected.handle));
      // The saved default database is the natural starting selection.
      const preferred = connection?.defaultDb;
      if (preferred && get(sqlDatabases).includes(preferred)) {
        await selectDatabase(preferred);
      }
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    } finally {
      connecting = false;
    }
  }

  async function disconnect(): Promise<void> {
    const live = get(sqlLive);
    if (!live) return;
    resetSession();
    try {
      await sqlDisconnect(live.handle);
    } catch {
      // Already gone server-side — the desired end state holds.
    }
  }

  async function selectDatabase(db: string): Promise<void> {
    const live = get(sqlLive);
    if (!live) return;
    try {
      await sqlUseDatabase(live.handle, db);
      sqlSelectedDatabase.set(db);
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  // Split → run sequentially → one result tab per statement; the run stops at
  // the first failure, the way a terminal session would abort a script.
  async function run(): Promise<void> {
    const live = get(sqlLive);
    if (!live || get(sqlExecuting)) return;
    const statements = splitSqlStatements(get(sqlDraft), live.kind);
    if (statements.length === 0) return;

    clearResults();
    sqlExecuting.set(true);
    sqlHistory.record(get(sqlDraft));
    try {
      for (const statement of statements) {
        const tab = {
          id: allocateResultId(),
          sql: statement,
          durationMs: 0,
          error: ''
        };
        try {
          const result = await sqlExecute(live.handle, statement);
          sqlResults.update((list) => [
            ...list,
            {
              ...tab,
              status: 'ok' as const,
              columns: result.columns,
              rows: result.rows,
              rowsAffected: result.rowsAffected ?? null,
              durationMs: result.durationMs,
              truncated: result.truncated
            }
          ]);
        } catch (e) {
          sqlResults.update((list) => [
            ...list,
            {
              ...tab,
              status: 'error' as const,
              columns: [],
              rows: [],
              rowsAffected: null,
              truncated: false,
              error: e instanceof Error ? e.message : String(e)
            }
          ]);
          sqlActiveResult.set(tab.id);
          break;
        }
        sqlActiveResult.set(tab.id);
      }
    } finally {
      sqlExecuting.set(false);
    }
  }

  // Format with the running connection's dialect; without one, MySQL is the
  // default the editor started in. Lazy import: the formatter is only ever
  // needed on a click, never on first paint.
  async function format(): Promise<void> {
    const language = get(sqlLive)?.kind === 'postgres' ? 'postgresql' : 'mysql';
    try {
      const { format } = await import('sql-formatter');
      sqlDraft.set(format(get(sqlDraft), { language }));
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  // --- The two drag separators (the HostMonitorDock's handle pattern) ----------
  // Pointer-captured drags: the far edge anchors, each move becomes a size,
  // the pointer-up commits once. Arrows step from the keyboard.

  let explorerRoot = $state<HTMLElement>();

  function startExplorerResize(e: PointerEvent): void {
    if (e.button !== 0 || !explorerRoot) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    // The left edge is fixed while dragging: width = pointer - left.
    const anchor = explorerRoot.getBoundingClientRect().left;
    const move = (ev: PointerEvent) => sqlExplorerWidth.setSize(ev.clientX - anchor);
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      sqlExplorerWidth.commitSize();
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  function onExplorerHandleKey(e: KeyboardEvent): void {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    const step = e.shiftKey ? 96 : 24;
    sqlExplorerWidth.nudge(e.key === 'ArrowRight' ? step : -step);
  }

  let resultsRoot = $state<HTMLElement>();

  function startResultsResize(e: PointerEvent): void {
    if (e.button !== 0 || !resultsRoot) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    // The bottom edge is fixed while dragging: height = bottom - pointer.
    const anchor = resultsRoot.getBoundingClientRect().bottom;
    const move = (ev: PointerEvent) => sqlResultsHeight.setSize(anchor - ev.clientY);
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      sqlResultsHeight.commitSize();
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  function onResultsHandleKey(e: KeyboardEvent): void {
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
    e.preventDefault();
    const step = e.shiftKey ? 96 : 24;
    sqlResultsHeight.nudge(e.key === 'ArrowUp' ? step : -step);
  }
</script>

<svelte:window
  onkeydown={(e) => {
    // The Run chord works from anywhere on this screen (editor unfocused,
    // results pane focused), like ⌘B/⌘K elsewhere — but never fires for
    // another screen or above an open dialog.
    if (
      (e.metaKey || e.ctrlKey) &&
      e.key === 'Enter' &&
      !dialog &&
      get(activeEntity).kind === 'sql'
    ) {
      e.preventDefault();
      void run();
    }
  }}
/>

<div class="flex h-full min-h-0" data-testid="sql-screen">
  <!-- The explorer rail: fixed-width per the drag store, handle on its right edge. -->
  <div bind:this={explorerRoot} class="relative flex h-full shrink-0" style="width: {$sqlExplorerWidth}px;">
    <div class="min-w-0 flex-1">
      <SqlExplorer
        onAdd={() => (dialog = { kind: 'edit', connection: null })}
        onEdit={(connection) => (dialog = { kind: 'edit', connection })}
        onDelete={(connection) => (dialog = { kind: 'delete', connection })}
        onConnect={(id) => void connect(id)}
      />
    </div>
    <button
      type="button"
      aria-label={$t('sql.resizeExplorer')}
      class="absolute right-0 top-0 z-10 h-full w-1 cursor-col-resize touch-none transition-colors
        hover:bg-accent focus-visible:bg-accent focus-visible:outline-none"
      onpointerdown={startExplorerResize}
      onkeydown={onExplorerHandleKey}
    ></button>
  </div>

  <div class="flex min-w-0 flex-1 flex-col">
    <!-- Toolbar: connection context on the left, actions on the right. -->
    <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-default bg-surface px-3 py-2">
      <Select
        class="rounded-lg bg-surface-inset px-3 py-1.5 text-sm text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus"
        bind:value={dbSelect}
        disabled={!$sqlLive}
        aria-label={$t('sql.databases')}
        onchange={(e) => void selectDatabase(e.currentTarget.value)}
      >
        {#if !$sqlLive}
          <option value="">{$t('sql.databases.none')}</option>
        {:else}
          <option value="">{$t('sql.databases')}</option>
          {#each $sqlDatabases as db (db)}
            <option value={db}>{db}</option>
          {/each}
        {/if}
      </Select>

      {#if $sqlLive}
        <span class="truncate text-xs text-faint">
          {$t('sql.connectedAs', { name: $sqlLive.name, version: $sqlLive.version })}
        </span>
        <button type="button" class={toolBtn} onclick={() => void disconnect()}>
          {$t('sql.disconnect')}
        </button>
      {:else if connecting}
        <span class="text-xs text-faint">{$t('sql.connecting')}</span>
      {/if}

      <div class="ml-auto flex items-center gap-1">
        <!-- History dropdown -->
        <div class="relative">
          <button
            type="button"
            class={toolBtn}
            title={$t('sql.history')}
            onclick={() => (historyOpen = !historyOpen)}
          >
            <Icon name="wrap" size={14} />
            {$t('sql.history')}
          </button>
          {#if historyOpen}
            <div class="absolute right-0 top-full z-20 mt-1 w-80 rounded-lg border border-default bg-surface p-1 shadow-lg">
              {#if $sqlHistory.length === 0}
                <p class="px-3 py-2 text-xs text-faint">{$t('sql.historyEmpty')}</p>
              {:else}
                <ul class="max-h-64 overflow-y-auto">
                  {#each $sqlHistory as entry (entry.at)}
                    <li>
                      <button
                        type="button"
                        class="w-full truncate rounded px-2 py-1.5 text-left font-mono text-xs text-fg hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                        title={entry.sql}
                        onclick={() => {
                          sqlDraft.set(entry.sql);
                          historyOpen = false;
                        }}
                      >
                        {entry.sql}
                      </button>
                    </li>
                  {/each}
                </ul>
                <button
                  type="button"
                  class="w-full rounded px-2 py-1.5 text-left text-xs text-muted hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  onclick={() => sqlHistory.clear()}
                >
                  {$t('sql.clearHistory')}
                </button>
              {/if}
            </div>
          {/if}
        </div>

        <button type="button" class={toolBtn} onclick={() => void format()}>
          {$t('sql.format')}
        </button>
        <button type="button" class={toolBtn} onclick={() => sqlDraft.set('')}>
          {$t('sql.clear')}
        </button>
        <Button
          variant="primary"
          disabled={!$sqlLive || $sqlExecuting || connecting}
          title={$t('sql.execute')}
          onclick={() => void run()}
        >
          <Icon name="play" size={14} />
          {$sqlExecuting ? '…' : $t('sql.execute')}
        </Button>
      </div>
    </div>

    <!-- Editor above results, next-dbm's split. CodeEditor's doc effect no-ops
         when the text is unchanged, so onDoc's echo never resets the cursor. -->
    <div class="min-h-0 flex-1 overflow-hidden">
      <CodeEditor doc={$sqlDraft} language={sqlLanguage} onDoc={(text) => sqlDraft.set(text)} />
    </div>

    <!-- The results pane: fixed-height per the drag store, handle on its top edge. -->
    <div bind:this={resultsRoot} class="relative shrink-0" style="height: {$sqlResultsHeight}px;">
      <button
        type="button"
        aria-label={$t('sql.resizeResults')}
        class="absolute inset-x-0 top-0 z-10 h-1 w-full cursor-row-resize touch-none transition-colors
          hover:bg-accent focus-visible:bg-accent focus-visible:outline-none"
        onpointerdown={startResultsResize}
        onkeydown={onResultsHandleKey}
      ></button>
      <SqlResults />
    </div>
  </div>
</div>

{#if dialog?.kind === 'edit'}
  <SqlConnectionModal
    connection={dialog.connection}
    onSubmit={saveConnection}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'delete'}
  <Modal label={$t('sql.deleteConfirmTitle')} onClose={() => (dialog = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sql.deleteConfirmTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('sql.deleteConfirmBody', { name: dialog.connection.name })}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (dialog = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => void deleteConnection()}>
          {$t('common.delete')}
        </Button>
      </div>
    </div>
  </Modal>
{/if}
