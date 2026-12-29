<script lang="ts">
  // One SQL query window per saved connection — the SftpView's lifecycle shape
  // (tech-gui.md §3.5): the view owns its backend handle, opens it on mount,
  // closes it on destroy, and mirrors connection state onto the session row's
  // dot. Every per-session state (databases, tree caches, results, the editor
  // draft) lives here as local $state, so two SQL tabs never see each other's
  // data; the shared prefs (editor appearance, pane sizes, run history) stay
  // in their global stores. Views mount once into the persistent layer
  // (+page.svelte), so switching tabs never drops a draft or a result grid.
  import { onDestroy, onMount } from 'svelte';
  import { get } from 'svelte/store';
  import Select from '$lib/components/Select.svelte';
  import CodeEditor from '$lib/components/CodeEditor.svelte';
  import { Button, Icon } from '$lib/theme';
  import { languageFor } from '$lib/editorLanguages';
  import { t, translate } from '$lib/i18n';
  import { lastError } from '$lib/stores/notifications';
  import { sessions, type Session } from '$lib/stores/sessions';
  import { sqlConnections, allocateResultId, closeResult, type SqlStatementResult } from '$lib/stores/sqlClient';
  import { sqlHistory } from '$lib/stores/sqlHistory';
  import { sqlEditorPrefs, sqlEditorFontCss } from '$lib/stores/sqlEditorPrefs';
  import { sqlExplorerWidth, sqlResultsHeight } from '$lib/stores/sqlLayout';
  import {
    sqlConnect,
    sqlDisconnect,
    sqlExecute,
    sqlListColumns,
    sqlListDatabases,
    sqlListTables,
    sqlUseDatabase
  } from '$lib/ipc/commands';
  import type { SqlConnectionDto, SqlColumnDto, SqlTableDto } from '$lib/bindings';
  import { splitSqlStatements } from './sqlStatementSplit';
  import SqlExplorer from './SqlExplorer.svelte';
  import SqlResults from './SqlResults.svelte';

  let { session, active }: { session: Session; active: boolean } = $props();

  const sqlLanguage = languageFor('sql');

  // --- Connection lifecycle (the SftpView pattern) ------------------------------
  interface Live {
    handle: number;
    connection: SqlConnectionDto;
    version: string;
  }

  let live = $state<Live | null>(null);
  let openError = $state('');

  // --- Per-session state ---------------------------------------------------------
  let databases = $state<string[]>([]);
  let selectedDatabase = $state<string | null>(null);
  let dbSelect = $state('');
  let tablesByDb = $state<Record<string, SqlTableDto[]>>({});
  let columnsByTable = $state<Record<string, SqlColumnDto[]>>({});
  let loadingDb = $state<string | null>(null);
  let loadingTable = $state<string | null>(null);
  let results = $state<SqlStatementResult[]>([]);
  let activeResult = $state<number | null>(null);
  let draft = $state('');
  let executing = $state(false);
  let historyOpen = $state(false);

  $effect(() => {
    dbSelect = selectedDatabase ?? '';
  });

  onMount(async () => {
    const connection = get(sqlConnections).find((c) => c.name === session.hostName);
    if (!connection) {
      openError = translate('sql.connectionMissing', { name: session.hostName });
      sessions.setStatus(session.id, 'failed');
      return;
    }
    try {
      const connected = await sqlConnect(connection.id);
      live = { handle: connected.handle, connection, version: connected.version };
      sessions.setStatus(session.id, 'connected');
      databases = await sqlListDatabases(connected.handle);
      const preferred = connection.defaultDb;
      if (preferred && databases.includes(preferred)) {
        await selectDatabase(preferred);
      }
    } catch (e) {
      openError = e instanceof Error ? e.message : String(e);
      sessions.setStatus(session.id, 'failed');
    }
  });

  onDestroy(() => {
    // The close-confirm's Cancel keeps the component (and connection) alive;
    // this runs only for a real close, so a query still running finishes first
    // (the backend drops the last Arc once it does).
    if (live) void sqlDisconnect(live.handle);
  });

  // --- The database select + tree ------------------------------------------------
  async function selectDatabase(db: string): Promise<void> {
    if (!live) return;
    try {
      await sqlUseDatabase(live.handle, db);
      selectedDatabase = db;
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  async function toggleDb(db: string): Promise<void> {
    if (!live || tablesByDb[db]) return;
    loadingDb = db;
    try {
      const tables = await sqlListTables(live.handle, db);
      tablesByDb = { ...tablesByDb, [db]: tables };
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    } finally {
      loadingDb = null;
    }
  }

  async function toggleTable(db: string, table: string): Promise<void> {
    if (!live || columnsByTable[`${db}\u0000${table}`]) return;
    const key = `${db}\u0000${table}`;
    loadingTable = key;
    try {
      const columns = await sqlListColumns(live.handle, db, table);
      columnsByTable = { ...columnsByTable, [key]: columns };
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    } finally {
      loadingTable = null;
    }
  }

  // --- Run ------------------------------------------------------------------------
  // Split → run sequentially → one result tab per statement; the run stops at
  // the first failure, the way a terminal session would abort a script.
  async function run(): Promise<void> {
    if (!live || executing) return;
    const statements = splitSqlStatements(draft, live.connection.kind);
    if (statements.length === 0) return;

    results = [];
    activeResult = null;
    executing = true;
    sqlHistory.record(draft);
    try {
      for (const statement of statements) {
        const id = allocateResultId();
        try {
          const result = await sqlExecute(live.handle, statement);
          results = [
            ...results,
            {
              id,
              sql: statement,
              status: 'ok' as const,
              columns: result.columns,
              rows: result.rows,
              rowsAffected: result.rowsAffected ?? null,
              durationMs: result.durationMs,
              truncated: result.truncated,
              error: ''
            }
          ];
        } catch (e) {
          results = [
            ...results,
            {
              id,
              sql: statement,
              status: 'error' as const,
              columns: [],
              rows: [],
              rowsAffected: null,
              durationMs: 0,
              truncated: false,
              error: e instanceof Error ? e.message : String(e)
            }
          ];
          activeResult = id;
          break;
        }
        activeResult = id;
      }
    } finally {
      executing = false;
    }
  }

  function closeResultTab(id: number): void {
    const { list, fallbackActive } = closeResult(results, id);
    results = list;
    if (activeResult === id || !list.some((r) => r.id === activeResult)) {
      activeResult = fallbackActive;
    }
  }

  // Format with the running connection's dialect; without one, MySQL is the
  // default the editor started in. Lazy import: the formatter is only ever
  // needed on a click, never on first paint.
  async function format(): Promise<void> {
    const language = live?.connection.kind === 'postgres' ? 'postgresql' : 'mysql';
    try {
      const { format } = await import('sql-formatter');
      draft = format(draft, { language });
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
  }

  // The Run chord works from anywhere on this tab (editor unfocused, results
  // pane focused), like ⌘B/⌘K elsewhere — but never fires on another tab.
  function onWindowKeydown(e: KeyboardEvent): void {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter' && active) {
      e.preventDefault();
      void run();
    }
  }

  // --- The two drag separators (the HostMonitorDock's handle pattern) -------------
  let explorerRoot = $state<HTMLElement>();

  function startExplorerResize(e: PointerEvent): void {
    if (e.button !== 0 || !explorerRoot) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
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

  // Compact toolbar button: the shared Button's paddings are form-sized; the
  // toolbar wants row-sized controls like the status bar's.
  const toolBtn =
    'inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium text-muted transition ' +
    'hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-50';
</script>

<svelte:window onkeydown={onWindowKeydown} />

<div class="absolute inset-0 flex min-h-0 {active ? '' : 'hidden'}" data-testid="sql-session">
  {#if openError}
    <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6">
      <p class="max-w-lg break-all text-center font-mono text-sm" role="alert">{openError}</p>
    </div>
  {:else}
    <!-- The explorer rail: fixed-width per the drag store, handle on its right edge. -->
    <div
      bind:this={explorerRoot}
      class="relative flex h-full shrink-0"
      style="width: {$sqlExplorerWidth}px;"
    >
      <div class="min-w-0 flex-1">
        <SqlExplorer
          connected={live !== null}
          databases={databases}
          selectedDatabase={selectedDatabase}
          tablesByDb={tablesByDb}
          columnsByTable={columnsByTable}
          loadingDb={loadingDb}
          loadingTable={loadingTable}
          onToggleDb={(db) => void toggleDb(db)}
          onToggleTable={(db, table) => void toggleTable(db, table)}
          onSelectDb={(db) => void selectDatabase(db)}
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
          disabled={!live}
          aria-label={$t('sql.databases')}
          onchange={(e) => void selectDatabase(e.currentTarget.value)}
        >
          {#if !live}
            <option value="">{$t('sql.databases.none')}</option>
          {:else}
            <option value="">{$t('sql.databases')}</option>
            {#each databases as db (db)}
              <option value={db}>{db}</option>
            {/each}
          {/if}
        </Select>

        {#if live}
          <span class="truncate text-xs text-faint">
            {$t('sql.connectedAs', { name: live.connection.name, version: live.version })}
          </span>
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
              <div class="absolute right-0 top-full z-20 mt-1 w-80 rounded-lg border border-default bg-surface p-1 shadow-soft">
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
                            draft = entry.sql;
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
          <button type="button" class={toolBtn} onclick={() => (draft = '')}>
            {$t('sql.clear')}
          </button>
          <Button
            variant="primary"
            disabled={!live || executing}
            title={$t('sql.execute')}
            onclick={() => void run()}
          >
            <Icon name="play" size={14} />
            {executing ? '…' : $t('sql.execute')}
          </Button>
        </div>
      </div>

      <!-- Editor above results, next-dbm's split. CodeEditor's doc effect no-ops
           when the text is unchanged, so onDoc's echo never resets the cursor.
           Font/size/contrast come from the Settings card and retheme in place. -->
      <div class="min-h-0 flex-1 overflow-hidden">
        <CodeEditor
          doc={draft}
          language={sqlLanguage}
          onDoc={(text) => (draft = text)}
          font={sqlEditorFontCss($sqlEditorPrefs)}
          fontSize={$sqlEditorPrefs.fontSize}
          contrast={$sqlEditorPrefs.colorScheme}
        />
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
        <SqlResults
          results={results}
          activeResultId={activeResult}
          onActivate={(id) => (activeResult = id)}
          onClose={closeResultTab}
        />
      </div>
    </div>
  {/if}
</div>
