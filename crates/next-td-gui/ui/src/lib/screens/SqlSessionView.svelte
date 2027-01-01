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
  import { sessionRestore } from '$lib/stores/sessionRestore';
  import { sqlConnections, allocateResultId, closeResult, type SqlStatementResult } from '$lib/stores/sqlClient';
  import { sqlHistory } from '$lib/stores/sqlHistory';
  import { sqlScripts, refreshSqlScripts } from '$lib/stores/sqlScripts';
  import { apiServers } from '$lib/stores/apiServers';
  import { sqlEditorPrefs, sqlEditorFontCss } from '$lib/stores/sqlEditorPrefs';
  import { sqlExplorerWidth, sqlResultsHeight } from '$lib/stores/sqlLayout';
  import {
    sqlConnect,
    sqlDeleteScript,
    sqlDisconnect,
    sqlExecute,
    sqlListColumns,
    sqlListDatabases,
    sqlListTables,
    sqlUseDatabase
  } from '$lib/ipc/commands';
  import type { SqlConnectionDto, SqlColumnDto, SqlTableDto } from '$lib/bindings';
  import { splitSqlStatements } from './sqlStatementSplit';
  import { filterSqlScripts } from './snippetForm';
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
  let executing = $state(false);
  let historyOpen = $state(false);
  // The Scripts dropdown's open state, and the row whose trash button is in
  // its two-step delete confirm (a second click deletes, anything else resets).
  // Position, not name: a mirrored set can hold the same name twice, and the
  // armed confirm must light up only the row it belongs to.
  let scriptsOpen = $state(false);
  let deletingScript = $state<number | null>(null);
  // The dropdown's search box: name and SQL text, the snippets screen's
  // twin — the same filter, the same empty-query-keeps-everything contract.
  let scriptQuery = $state('');
  const shownScripts = $derived(filterSqlScripts($sqlScripts, scriptQuery));

  // Takes focus when the dropdown opens, so the search is typeable at once —
  // the SnippetRunner's autofocus pattern, on a dropdown instead of a modal.
  function focusOnMount(node: HTMLInputElement): void {
    node.focus();
  }

  // --- Query tabs ---------------------------------------------------------------
  // One connection, many queries: each tab carries its own editor draft and
  // its own result run (the DBeaver model). The connection, database and tree
  // are shared — a USE on one tab is a USE for all, exactly like tabs in one
  // terminal session share the shell.
  interface QueryTab {
    id: number;
    draft: string;
    results: SqlStatementResult[];
    activeResult: number | null;
  }

  let nextQueryId = 1;
  let queryTabs = $state<QueryTab[]>([{ id: 0, draft: '', results: [], activeResult: null }]);
  let activeQueryId = $state(0);

  const activeQuery = $derived(queryTabs.find((q) => q.id === activeQueryId) ?? queryTabs[0]);

  function newQueryTab(): void {
    const tab: QueryTab = { id: nextQueryId++, draft: '', results: [], activeResult: null };
    queryTabs = [...queryTabs, tab];
    activeQueryId = tab.id;
  }

  function closeQueryTab(id: number): void {
    // Closing the last tab opens a fresh one — a query window without a tab
    // has nothing to show, and an empty draft is the natural blank slate.
    if (queryTabs.length === 1) {
      queryTabs = [{ id: nextQueryId++, draft: '', results: [], activeResult: null }];
      activeQueryId = queryTabs[0].id;
      return;
    }
    const index = queryTabs.findIndex((q) => q.id === id);
    queryTabs = queryTabs.filter((q) => q.id !== id);
    if (activeQueryId === id) {
      activeQueryId = queryTabs[Math.min(index, queryTabs.length - 1)].id;
    }
  }

  /** Immutable per-tab field update: keeps the $state proxy assignment plain. */
  function patchQuery(patch: Partial<QueryTab>): void {
    if (!activeQuery) return;
    queryTabs = queryTabs.map((q) => (q.id === activeQuery.id ? { ...q, ...patch } : q));
  }

  /** Delete one synced script and refresh the library. A failure surfaces on
   *  the status bar (`lastError`) instead of throwing into a click handler. */
  async function removeScript(name: string): Promise<void> {
    try {
      await sqlDeleteScript(name);
      await refreshSqlScripts();
    } catch (e) {
      lastError.set(e instanceof Error ? e.message : String(e));
    }
    deletingScript = null;
    scriptsOpen = false;
  }

  /** Strip reorder (the sessions.move pattern, local): splice the dragged tab
   *  to its drop index; ids never change, so numbering stays with its tab. */
  function moveQueryTab(id: number, toIndex: number): void {
    const from = queryTabs.findIndex((q) => q.id === id);
    if (from === -1 || toIndex === from) return;
    const next = [...queryTabs];
    const [moved] = next.splice(from, 1);
    next.splice(toIndex, 0, moved);
    queryTabs = next;
  }

  // --- Tab-strip drag reorder ------------------------------------------------------
  // The whole tab is the handle (a separate grip would crowd a strip this
  // small). A press becomes a drag only once it crosses a small slop — below
  // that it lands as the tab's ordinary click. The pointer's nearest tab is
  // the drop target, drawn as the sidebar's accent line, rotated upright.
  const DRAG_SLOP = 5;
  let tabStripEl = $state<HTMLDivElement>();
  let tabDrag = $state<{ id: number; fromIndex: number; toIndex: number } | null>(null);
  let suppressTabClick = false;

  function startTabDrag(e: PointerEvent, id: number, index: number): void {
    if (e.button !== 0) return;
    suppressTabClick = false;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    const startX = e.clientX;
    const startY = e.clientY;
    let dragging = false;
    let toIndex = index;

    // Nearest tab by center: works dropping left, right, and past either end
    // of the strip, where containment hit-testing would come up empty.
    const tabAt = (x: number): number => {
      const strip = tabStripEl;
      if (!strip) return -1;
      const tabs = [...strip.querySelectorAll<HTMLElement>('[data-tab]')];
      let best = -1;
      let bestDist = Infinity;
      tabs.forEach((el, at) => {
        const r = el.getBoundingClientRect();
        const dist = Math.abs(x - (r.left + r.right) / 2);
        if (dist < bestDist) {
          bestDist = dist;
          best = at;
        }
      });
      return best;
    };
    const move = (ev: PointerEvent) => {
      if (!dragging) {
        if (Math.abs(ev.clientX - startX) < DRAG_SLOP && Math.abs(ev.clientY - startY) < DRAG_SLOP) return;
        dragging = true;
        tabDrag = { id, fromIndex: index, toIndex: index };
      }
      const target = tabAt(ev.clientX);
      if (target !== -1 && target !== toIndex) {
        toIndex = target;
        tabDrag = { id, fromIndex: index, toIndex: target };
      }
    };
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      if (dragging) {
        // The drag gesture swallows the activation click that follows it.
        suppressTabClick = true;
        if (toIndex !== index) moveQueryTab(id, toIndex);
      }
      tabDrag = null;
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  function activateQueryTab(id: number): void {
    if (suppressTabClick) {
      suppressTabClick = false;
      return;
    }
    activeQueryId = id;
  }

  // --- Query-tab persistence -------------------------------------------------------
  // The strip's shape (tabs in order, which one active, every draft) follows
  // the session-restore snapshot, so a reopened SQL session reopens with its
  // queries. Notes are debounced: the draft changes per keystroke and each
  // note rewrites the snapshot to disk — a burst should land as one write.
  let noteTimer: ReturnType<typeof setTimeout> | null = null;

  $effect(() => {
    const drafts = queryTabs.map((q) => q.draft);
    const activeIndex = Math.max(0, queryTabs.findIndex((q) => q.id === activeQueryId));
    if (noteTimer) clearTimeout(noteTimer);
    noteTimer = setTimeout(() => {
      noteTimer = null;
      sessionRestore.noteQueries(session.id, { drafts, activeIndex });
    }, 300);
  });

  $effect(() => {
    dbSelect = selectedDatabase ?? '';
  });

  /** The session's connection, waiting briefly for the page-level load: a
   *  restored session mounts before the connections IPC lands, so an empty
   *  store at mount means "in flight", not "missing". The wait is bounded —
   *  a genuinely failed load still reaches the missing-connection error
   *  instead of hanging the connecting dot. */
  async function findConnection(name: string): Promise<SqlConnectionDto | undefined> {
    const list = get(sqlConnections);
    if (list.length > 0) return list.find((c) => c.name === name);
    return new Promise((resolve) => {
      let settled = false;
      const finish = (): void => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        off();
        resolve(get(sqlConnections).find((c) => c.name === name));
      };
      const off = sqlConnections.subscribe((current) => {
        if (current.length > 0) finish();
      });
      const timer = setTimeout(finish, 3000);
    });
  }

  // Close-during-wait guard: the awaits below (connection wait, connect IPC)
  // can straddle the user closing the tab — a late result must not leak a
  // backend handle the destroy below never saw.
  let disposed = false;

  onMount(async () => {
    // The script library lives in a global store, loaded app-wide — refresh
    // here too so the dropdown is current even if this is the first SQL
    // surface opened since a sync elsewhere added scripts.
    void refreshSqlScripts().catch(() => {});
    // Remembered tabs first, so the first paint already shows them: drafts in
    // strip order, the remembered tab active, results empty (they need a rerun).
    // Ids mint from 0 so the labels read 1..n in strip order — within a session
    // labels track creation identity, but across a restart that identity is
    // gone and sequential numbering is the only stable reading left.
    const remembered = sessionRestore.takeQueries(session.id);
    if (remembered && remembered.drafts.length > 0) {
      nextQueryId = 0;
      const restored = remembered.drafts.map(
        (draft): QueryTab => ({ id: nextQueryId++, draft, results: [], activeResult: null })
      );
      queryTabs = restored;
      activeQueryId = restored[Math.min(remembered.activeIndex, restored.length - 1)].id;
    }

    const connection = await findConnection(session.hostName);
    if (disposed) return;
    if (!connection) {
      openError = translate('sql.connectionMissing', { name: session.hostName });
      sessions.setStatus(session.id, 'failed');
      return;
    }
    try {
      const connected = await sqlConnect(connection.id);
      if (disposed) {
        void sqlDisconnect(connected.handle);
        return;
      }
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
    disposed = true;
    // Forget this session's query tabs before anything else: a pending note
    // timer must not resurrect them after the close, and the map is keyed by
    // a live-session id that never returns (a later spawn of the same
    // connection starts blank unless the snapshot remembers it again).
    if (noteTimer) clearTimeout(noteTimer);
    sessionRestore.noteQueries(session.id, null);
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
    if (!live || !activeQuery || executing) return;
    const draft = activeQuery.draft;
    const statements = splitSqlStatements(draft, live.connection.kind);
    if (statements.length === 0) return;

    const collected: SqlStatementResult[] = [];
    patchQuery({ results: [], activeResult: null });
    executing = true;
    sqlHistory.record(draft);
    try {
      for (const statement of statements) {
        const id = allocateResultId();
        try {
          const result = await sqlExecute(live.handle, statement);
          collected.push({
            id,
            sql: statement,
            status: 'ok' as const,
            columns: result.columns,
            rows: result.rows,
            rowsAffected: result.rowsAffected ?? null,
            durationMs: result.durationMs,
            truncated: result.truncated,
            error: ''
          });
        } catch (e) {
          collected.push({
            id,
            sql: statement,
            status: 'error' as const,
            columns: [],
            rows: [],
            rowsAffected: null,
            durationMs: 0,
            truncated: false,
            error: e instanceof Error ? e.message : String(e)
          });
          patchQuery({ results: [...collected], activeResult: id });
          break;
        }
        patchQuery({ results: [...collected], activeResult: id });
      }
    } finally {
      executing = false;
    }
  }

  function closeResultTab(id: number): void {
    if (!activeQuery) return;
    const { list, fallbackActive } = closeResult(activeQuery.results, id);
    patchQuery({ results: list, activeResult: fallbackActive });
  }

  // Format with the running connection's dialect; without one, MySQL is the
  // default the editor started in. Lazy import: the formatter is only ever
  // needed on a click, never on first paint.
  async function format(): Promise<void> {
    if (!activeQuery) return;
    const language = live?.connection.kind === 'postgres' ? 'postgresql' : 'mysql';
    try {
      const { format } = await import('sql-formatter');
      patchQuery({ draft: format(activeQuery.draft, { language }) });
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
          <!-- Scripts dropdown: the synced SQL script library (sqlscripts.toml).
               Clicking a script loads its content into the query draft — the
               db-side twin of the history entries below. -->
          <div class="relative">
            <button
              type="button"
              class={toolBtn}
              title={$t('sql.scripts')}
              onclick={() => {
                // A fresh search box every time the dropdown opens.
                scriptQuery = '';
                scriptsOpen = !scriptsOpen;
                historyOpen = false;
              }}
            >
              <Icon name="snippets" size={14} />
              {$t('sql.scripts')}
            </button>
            {#if scriptsOpen}
              <div class="absolute right-0 top-full z-20 mt-1 w-96 rounded-lg border border-default bg-surface p-1 shadow-soft">
                {#if $sqlScripts.length === 0}
                  <p class="px-3 py-2 text-xs text-faint">{$t('sql.scriptsEmpty')}</p>
                {:else}
                  <input
                    use:focusOnMount
                    bind:value={scriptQuery}
                    class="mb-1 w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint"
                    placeholder={$t('sql.scriptsSearch')}
                    aria-label={$t('sql.scriptsSearch')}
                  />
                  {#if shownScripts.length === 0}
                    <p class="px-3 py-2 text-xs text-faint">
                      {$t('sql.scriptsNoMatch', { query: scriptQuery })}
                    </p>
                  {:else}
                  <ul class="max-h-64 overflow-y-auto">
                    {#each shownScripts as script, i (i)}
                      {@const origin = $apiServers.find((s) => s.id === script.origin)?.name}
                      <li class="flex items-center gap-1">
                        <button
                          type="button"
                          class="min-w-0 flex-1 rounded px-2 py-1.5 text-left text-sm text-fg hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                          title={script.content}
                          onclick={() => {
                            patchQuery({ draft: script.content });
                            scriptsOpen = false;
                          }}
                        >
                          <div class="flex items-baseline gap-2">
                            <span class="min-w-0 truncate font-medium">{script.name}</span>
                            {#if origin}
                              <!-- The importing server — the tab this script rides —
                                   as the snippets screen shows it. -->
                              <span class="ml-auto shrink-0 text-[10px] text-faint">{origin}</span>
                            {/if}
                          </div>
                          <!-- The SQL itself, two clamped lines: enough to tell
                               same-named rows apart, which is the point of the
                               preview; the hover title carries it whole. -->
                          <span class="mt-0.5 line-clamp-2 whitespace-pre-line font-mono text-xs text-muted">
                            {script.content}
                          </span>
                        </button>
                        {#if deletingScript === i}
                          <button
                            type="button"
                            class="shrink-0 rounded px-1.5 py-1 text-xs text-status-crit hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                            onclick={() => void removeScript(script.name)}
                          >
                            {$t('sql.scriptsDeleteConfirm')}
                          </button>
                        {:else}
                          <button
                            type="button"
                            class="shrink-0 rounded p-1 text-muted hover:text-status-crit focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                            title={$t('sql.scriptsDelete')}
                            aria-label={$t('sql.scriptsDelete')}
                            onclick={() => (deletingScript = i)}
                          >
                            <Icon name="trash" size={12} />
                          </button>
                        {/if}
                      </li>
                    {/each}
                  </ul>
                  {/if}
                {/if}
              </div>
            {/if}
          </div>

          <!-- History dropdown -->
          <div class="relative">
            <button
              type="button"
              class={toolBtn}
              title={$t('sql.history')}
              onclick={() => {
                historyOpen = !historyOpen;
                scriptsOpen = false;
              }}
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
                            patchQuery({ draft: entry.sql });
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
          <button type="button" class={toolBtn} onclick={() => patchQuery({ draft: '' })}>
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

      <!-- Query tabs: one editor + result run each, the DBeaver model. The
           strip hides while a single empty tab is all there is — a fresh
           window should look like a fresh window, not a tab bar. Each tab is
           also its own drag handle: press, slop, then drop on the nearest tab
           (accent line) to reorder; the strip's order is remembered. -->
      {#if queryTabs.length > 1 || (activeQuery && (activeQuery.draft !== '' || activeQuery.results.length > 0))}
        <div
          bind:this={tabStripEl}
          class="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-default bg-surface px-2 py-1.5"
        >
          {#each queryTabs as tab, i (tab.id)}
            <button
              type="button"
              data-tab
              class="group relative flex shrink-0 touch-none items-center gap-1.5 rounded-md px-2.5 py-1 text-xs transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {tab.id ===
              activeQueryId
                ? 'bg-surface-inset text-fg'
                : 'text-muted hover:bg-surface-inset hover:text-fg'} {tabDrag?.id === tab.id
                ? 'opacity-40'
                : ''}"
              aria-current={tab.id === activeQueryId ? 'true' : undefined}
              title={$t('sql.reorderQuery', { n: tab.id + 1 })}
              onclick={() => activateQueryTab(tab.id)}
              onpointerdown={(e) => startTabDrag(e, tab.id, i)}
            >
              {#if tabDrag && tabDrag.toIndex === i && tabDrag.fromIndex !== i}
                <span class="absolute -left-0.5 bottom-0.5 top-0.5 z-10 w-0.5 rounded bg-accent"></span>
              {/if}
              <span class="max-w-40 truncate">{$t('sql.queryTab', { n: tab.id + 1 })}</span>
              <span
                class="rounded p-0.5 text-faint opacity-0 transition hover:text-fg group-hover:opacity-100"
                role="button"
                tabindex="-1"
                aria-label={$t('sql.closeQueryTab', { n: tab.id + 1 })}
                onclick={(e) => {
                  e.stopPropagation();
                  if (suppressTabClick) {
                    suppressTabClick = false;
                    return;
                  }
                  closeQueryTab(tab.id);
                }}
                onkeydown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.stopPropagation();
                    closeQueryTab(tab.id);
                  }
                }}
              >
                <Icon name="close" size={11} />
              </span>
            </button>
          {/each}
          <button
            type="button"
            class="shrink-0 rounded-md p-1 text-muted transition hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
            title={$t('sql.newQuery')}
            aria-label={$t('sql.newQuery')}
            onclick={newQueryTab}
          >
            <Icon name="plus" size={13} />
          </button>
        </div>
      {/if}

      <!-- Editor above results, next-dbm's split. CodeEditor's doc effect no-ops
           when the text is unchanged, so onDoc's echo never resets the cursor.
           Font/size/contrast come from the Settings card and retheme in place. -->
      <div class="min-h-0 flex-1 overflow-hidden">
        <CodeEditor
          doc={activeQuery?.draft ?? ''}
          language={sqlLanguage}
          onDoc={(text) => patchQuery({ draft: text })}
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
          results={activeQuery?.results ?? []}
          activeResultId={activeQuery?.activeResult ?? null}
          onActivate={(id) => patchQuery({ activeResult: id })}
          onClose={closeResultTab}
        />
      </div>
    </div>
  {/if}
</div>
