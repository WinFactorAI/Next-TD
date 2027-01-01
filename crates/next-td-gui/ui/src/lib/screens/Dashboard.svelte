<script lang="ts">
  // Server-card grid (tech-gui.md §2, 2.1): one card per host with live health and
  // detected services. Colour is reserved for semantic state — the header dot and
  // the metric fills read from `statusToken`; everything else is ink-on-paper. The
  // per-card `sh`/`files` buttons are the host-first spawn path (§2). Host management
  // (add/edit/delete, §4.1) lives here — there is no separate Hosts screen (§2).
  // Editing an SSH-config host adopts it into hosts.toml; the file itself is never
  // written, so only Delete stays manual-only.
  import { onDestroy, tick } from 'svelte';
  import { get } from 'svelte/store';
  import type { HostDto, HostInputDto, SqlConnectionDto, SqlConnectionInputDto } from '$lib/bindings';
  import { Surface, Chip, StatusDot, Icon, Button, MetricBar, statusToken } from '$lib/theme';
  import {
    serverCards,
    filterHosts,
    filterByServer,
    groupByTag,
    groupConnectionsByTag,
    sortCards,
    moveCard,
    orderKeys,
    forwardListen,
    forwardTarget,
    QUICK_ACTIONS,
    type ServerCard
  } from './serverCard';
  import { dashboardView, type CardSort } from '$lib/stores/dashboardView';
  import { spawnSession } from '$lib/stores/navigation';
  import { streamerMode, displayHostname } from '$lib/stores/streamer';
  import { hosts } from '$lib/stores/hosts';
  import { snippets } from '$lib/stores/snippets';
  import { apiServers } from '$lib/stores/apiServers';
  import { serverTabs, LOCAL_TAB } from '$lib/stores/serverTabs';
  import { sqlConnections } from '$lib/stores/sqlClient';
  import { refreshSqlScripts } from '$lib/stores/sqlScripts';
  import { lastError } from '$lib/stores/notifications';
  import {
    saveHost,
    deleteHost,
    reloadHosts,
    startKeySetup,
    refreshMetrics,
    tunnelStart,
    tunnelStop,
    fetchApiAssets,
    saveSyncedKey,
    fetchApiCommands,
    importApiData,
    listSnippets,
    sqlSaveConnection,
    sqlDeleteConnection,
    sqlListConnections,
    sqlMirrorScripts
  } from '$lib/ipc/commands';
  import { buildAssetRows, buildSyncDbInputs, buildSyncInputs, materializeKeys, syncSnippets, syncSqlScripts } from '$lib/apiImport';
  import type { ImportSummaryDto } from '$lib/bindings';
  import { isGroupHotkey, isRefreshHotkey } from '$lib/stores/ui';
  import { beginKeySetup, dismissKeySetup } from '$lib/stores/keySetup';
  import { emptyForm, formFromHost } from './hostForm';
  import { clampToScroller, dropTarget, scrollParent, scrollStep, swallowClick } from './cardDrag';
  import HostDetailsModal from '$lib/components/HostDetailsModal.svelte';
  import HostEditor from './HostEditor.svelte';
  import SqlConnectionModal from './SqlConnectionModal.svelte';
  import KeySetupConfirm from './KeySetupConfirm.svelte';
  import Modal from '$lib/components/Modal.svelte';
  import { t, translate, type MessageKey } from '$lib/i18n';

  type Dialog =
    | { kind: 'add' }
    | { kind: 'edit'; host: HostDto }
    | { kind: 'delete'; host: HostDto }
    | { kind: 'keySetup'; host: HostDto; rerun: boolean }
    | { kind: 'add-db' }
    | { kind: 'edit-db'; connection: SqlConnectionDto }
    | { kind: 'delete-db'; connection: SqlConnectionDto };

  let dialog = $state<Dialog | null>(null);
  // Host details popover (card info button): null = closed.
  let detailsHost = $state<HostDto | null>(null);

  // Host search (task 6): a round toggle slides a filter field out to its left and the
  // grid filters live. Frontend-only, like the snippet search — the core stays untouched.
  let query = $state('');
  let searchOpen = $state(false);
  let searchInput = $state<HTMLInputElement>();
  // A search unfolds every section until it clears, so no match hides behind a fold.
  const searching = $derived(query.trim() !== '');

  // One-click full sync from the configured API servers: every SSH asset and
  // command upserts by name — existing names update in place, new ones are
  // added. Local-only hosts, secrets and tunnels are untouched; nothing is
  // ever deleted by a sync. Each server syncs on its own: one being down
  // costs its own line in the result, never the servers after it.
  type SyncState =
    | { kind: 'idle' }
    | { kind: 'syncing' }
    | { kind: 'done'; summary: ImportSummaryDto; failures?: string[] }
    | { kind: 'error'; message: string };
  let sync = $state<SyncState>({ kind: 'idle' });
  let syncToast: ReturnType<typeof setTimeout> | undefined;

  function armSyncToast(): void {
    clearTimeout(syncToast);
    // The result popover self-dismisses; the button stays for the next run.
    syncToast = setTimeout(() => (sync = { kind: 'idle' }), 8000);
  }

  async function runSync(): Promise<void> {
    if (sync.kind === 'syncing') return;
    sync = { kind: 'syncing' };
    try {
      // Local login users are the fallback for assets that carry none and no
      // server default — a sync never regresses a working user.
      const existing = new Map($hosts.map((h) => [h.name, h.user]));
      const summary: ImportSummaryDto = {
        hostsAdded: 0,
        hostsUpdated: 0,
        snippetsAdded: 0,
        snippetsUpdated: 0,
        dbsAdded: 0,
        dbsUpdated: 0,
        scriptsAdded: 0,
        scriptsUpdated: 0,
        scriptsRemoved: 0
      };
      const failures: string[] = [];
      for (const server of $apiServers) {
        try {
          const [assets, commands] = await Promise.all([
            fetchApiAssets(server.url, server.token, server.secretKey),
            fetchApiCommands(server.url, server.token)
          ]);
          const rows = buildAssetRows(assets.items, new Set(existing.keys()), server.defaultUser);
          const keyPaths = await materializeKeys(
            rows.filter((r) => r.importable),
            saveSyncedKey
          );
          // Hosts, snippets and db connections still ride the pick cargo: an
          // ssh-kind server's commands are shell for the runner, and its
          // assets upsert by name whatever the kind. A db-kind server's
          // commands ride the mirror below instead — its scripts cargo
          // stays empty here.
          const hostInputs = buildSyncInputs(
            assets.items,
            existing,
            server.defaultUser,
            server.id,
            keyPaths
          );
          const snippetInputs =
            server.kind === 'db' ? [] : syncSnippets(commands.items, server.id);
          // Database-protocol assets ride the same batch: saved SQL
          // connections attributed to this server, upserted by name.
          const dbInputs = buildSyncDbInputs(
            assets.items,
            new Set($sqlConnections.map((c) => c.name)),
            server.defaultUser,
            server.id
          );
          // `import_api_data` refuses an all-empty cargo, so a server whose
          // only freight is its script set skips straight to the mirror.
          if (hostInputs.length + snippetInputs.length + dbInputs.length > 0) {
            const res = await importApiData(hostInputs, snippetInputs, dbInputs, []);
            summary.hostsAdded += res.hostsAdded;
            summary.hostsUpdated += res.hostsUpdated;
            summary.snippetsAdded += res.snippetsAdded;
            summary.snippetsUpdated += res.snippetsUpdated;
            summary.dbsAdded += res.dbsAdded ?? 0;
            summary.dbsUpdated += res.dbsUpdated ?? 0;
            summary.scriptsAdded += res.scriptsAdded ?? 0;
            summary.scriptsUpdated += res.scriptsUpdated ?? 0;
          }
          // The db-kind server's script set mirrors: its tab reflects what
          // the server holds right now — a re-sync updates in place and a
          // server-side delete drops out here (the pick cargo never removes).
          if (server.kind === 'db') {
            const counts = await sqlMirrorScripts(
              server.id,
              syncSqlScripts(commands.items, server.id)
            );
            summary.scriptsAdded += counts.added;
            summary.scriptsUpdated += counts.updated;
            summary.scriptsRemoved += counts.removed;
          }
        } catch (e) {
          // This server only: the rest still sync, and the result says which
          // ones made it and which did not.
          const reason = e instanceof Error ? e.message : String(e);
          failures.push(`${server.name}: ${reason}`);
        }
      }
      // The same refresh paths the import dialog uses: hosts arrive via the
      // `hosts-loaded` event, snippets from their own list command, db
      // connections and SQL scripts from theirs.
      await reloadHosts().catch(() => {});
      await listSnippets().then(snippets.set).catch(() => {});
      await refreshConnections();
      await refreshSqlScripts().catch(() => {});
      sync = { kind: 'done', summary, failures: failures.length ? failures : undefined };
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      sync = { kind: 'error', message };
      lastError.set(message);
    }
    armSyncToast();
  }

  // Sort, group-by-tag (mirrors the TUI's `g`) and the folded sections, persisted in
  // `dashboardView` so they survive leaving the dashboard and restarts. Grouping keeps
  // the sort inside each section. While a drag runs, the grid holds the order it started
  // in (`frozen`), so a live status sort can't reshuffle cards under the pointer and a
  // cancelled drag saves nothing. It holds hosts, not names, which can repeat; raw, since
  // a deep proxy would break the identity match.
  let frozen = $state.raw<HostDto[] | null>(null);
  const keyOf = $derived(orderKeys($hosts));
  // Per-server tabs: '' is All, LOCAL_TAB the not-imported, else an ApiServerEntry
  // id. A remembered tab whose server was deleted reads as All — no dangling
  // selection, and its imports simply fall under Local.
  const serverIds = $derived($apiServers.map((s) => s.id));
  const activeTab = $derived(
    $serverTabs.dashboard === '' ||
      $serverTabs.dashboard === LOCAL_TAB ||
      serverIds.includes($serverTabs.dashboard)
      ? $serverTabs.dashboard
      : ''
  );
  const visibleCards = $derived(
    onScreen(filterHosts(filterByServer($serverCards, activeTab, serverIds), query))
  );
  const groups = $derived($dashboardView.groupByTag ? groupByTag(visibleCards) : []);

  function onScreen(cards: ServerCard[]): ServerCard[] {
    if (!frozen) return sortCards(cards, $dashboardView.sort, $dashboardView.order, keyOf);
    const rank = new Map(frozen.map((host, i) => [host, i]));
    const at = (c: ServerCard): number => rank.get(c.host) ?? rank.size;
    return [...cards].sort((a, b) => at(a) - at(b));
  }

  // View options popover. Focus moves in on open and back to the trigger on Escape or a
  // press outside; the dot keeps a changed view from going unnoticed.
  let viewOpen = $state(false);
  let viewButton = $state<HTMLButtonElement>();
  let viewPanel = $state<HTMLElement>();
  const viewChanged = $derived($dashboardView.groupByTag || $dashboardView.sort !== 'custom');

  // Derived, so the labels re-resolve when the locale flips.
  const SORTS: { id: CardSort; label: string }[] = $derived([
    { id: 'custom', label: $t('dashboard.sort.custom') },
    { id: 'name', label: $t('dashboard.sort.name') },
    { id: 'status', label: $t('dashboard.sort.status') }
  ]);

  // Label ids → dictionary keys for the metric rows, reachability, tunnel states
  // and quick actions that `serverCard.ts` emits as stable ids.
  const METRIC_LABELS: Record<'cpu' | 'ram' | 'disk', MessageKey> = {
    cpu: 'dashboard.metric.cpu',
    ram: 'dashboard.metric.ram',
    disk: 'dashboard.metric.disk'
  };
  const REACHABILITY_LABELS: Record<'reachable' | 'unreachable' | 'checking', MessageKey> = {
    reachable: 'dashboard.reach.reachable',
    unreachable: 'dashboard.reach.unreachable',
    checking: 'dashboard.reach.checking'
  };
  const TUNNEL_LABELS: Record<'connecting' | 'active' | 'retrying' | 'failed' | 'off', MessageKey> = {
    connecting: 'dashboard.tunnel.connecting',
    active: 'dashboard.tunnel.active',
    retrying: 'dashboard.tunnel.retrying',
    failed: 'dashboard.tunnel.failed',
    off: 'dashboard.tunnel.off'
  };

  // Radio group keys: arrows pick the previous/next option and move focus with it.
  async function onSortKey(e: KeyboardEvent): Promise<void> {
    const step = ({ ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 } as Record<string, number>)[e.key];
    if (!step) return;
    e.preventDefault();
    const group = e.currentTarget as HTMLElement;
    const at = SORTS.findIndex((o) => o.id === $dashboardView.sort);
    dashboardView.setSort(SORTS[(at + step + SORTS.length) % SORTS.length].id);
    await tick();
    group.querySelector<HTMLElement>('[aria-checked="true"]')?.focus();
  }

  async function openView(): Promise<void> {
    viewOpen = true;
    await tick();
    viewPanel?.querySelector<HTMLElement>('button')?.focus();
  }

  function closeView(refocus: boolean): void {
    viewOpen = false;
    if (refocus) viewButton?.focus();
  }

  function onPointerDown(e: PointerEvent): void {
    const target = e.target as Node;
    if (viewOpen && !viewPanel?.contains(target) && !viewButton?.contains(target)) closeView(true);
  }

  // Drag to reorder, by a card's grip. Pointer events with capture, not HTML5 drag and
  // drop, which Tauri's native file-drop handler swallows on Windows. A card moves only
  // within its run (its section, or the whole grid). A move under a name or status sort
  // turns it into the custom order, seeded from the screen, so the move is relative to
  // what the user sees.
  type Drag = {
    run: ServerCard[];
    grid: string | null;
    from: number;
    pointerId: number;
    handle: HTMLElement;
    cards: HTMLElement;
    scroller: HTMLElement;
    x0: number;
    y0: number;
    scroll0: number;
    x: number;
    y: number;
    started: boolean;
    to: number | null;
  };
  let drag: Drag | null = null;
  let frame = 0;
  // `grid` names the run: a section's tag key, or null for the ungrouped grid.
  let lifted = $state<{ grid: string | null; index: number; dx: number; dy: number } | null>(null);
  let marker = $state<{ left: number; top: number; width: number; height: number } | null>(null);
  let announcement = $state('');

  function gripDown(e: PointerEvent, run: ServerCard[], from: number, grid: string | null): void {
    const handle = e.currentTarget as HTMLElement;
    const cards = handle.closest<HTMLElement>('[data-cards]');
    if (e.button !== 0 || drag || !cards) return;
    e.preventDefault(); // no text selection
    handle.setPointerCapture(e.pointerId);
    const scroller = scrollParent(cards);
    drag = {
      run,
      grid,
      from,
      pointerId: e.pointerId,
      handle,
      cards,
      scroller,
      x0: e.clientX,
      y0: e.clientY,
      scroll0: scroller.scrollTop,
      x: e.clientX,
      y: e.clientY,
      started: false,
      to: null
    };
  }

  function gripMove(e: PointerEvent): void {
    if (e.pointerId !== drag?.pointerId) return;
    drag.x = e.clientX;
    drag.y = e.clientY;
    if (!drag.started) {
      // A small threshold keeps a plain press from lifting the card.
      if (Math.hypot(drag.x - drag.x0, drag.y - drag.y0) < 4) return;
      drag.started = true;
      frozen = onScreen($serverCards).map((c) => c.host);
      frame = requestAnimationFrame(edgeScroll);
    }
    track();
  }

  function gripUp(e: PointerEvent): void {
    if (e.pointerId !== drag?.pointerId) return;
    if (drag.started) {
      drag.x = e.clientX;
      drag.y = e.clientY;
      track();
      swallowClick();
      const { run, from, to } = drag;
      if (to !== null && to !== from) commitMove(run, from, to);
    }
    endDrag();
  }

  function endDrag(): void {
    if (!drag) return;
    cancelAnimationFrame(frame);
    if (drag.handle.hasPointerCapture(drag.pointerId)) drag.handle.releasePointerCapture(drag.pointerId);
    drag = null;
    frozen = null;
    lifted = null;
    marker = null;
  }

  // The lifted card follows the pointer, scroll included; the marker shows the landing gap.
  function track(): void {
    if (!drag) return;
    const d = drag;
    lifted = { grid: d.grid, index: d.from, dx: d.x - d.x0, dy: d.y - d.y0 + d.scroller.scrollTop - d.scroll0 };
    const drop = dropTarget(d.cards, d.from, d.x, clampToScroller(d.scroller, d.y));
    d.to = drop?.to ?? null;
    marker = drop && drop.to !== d.from ? drop.marker : null;
  }

  function edgeScroll(): void {
    if (!drag) return;
    if (!drag.handle.isConnected) return endDrag();
    const step = scrollStep(drag.scroller, drag.cards, drag.y);
    if (step) {
      drag.scroller.scrollTop += step;
      track();
    }
    frame = requestAnimationFrame(edgeScroll);
  }

  function commitMove(run: ServerCard[], from: number, to: number): void {
    dashboardView.setOrder(moveCard(onScreen($serverCards), run, from, to, keyOf));
    announcement = translate('dashboard.movedTo', {
      name: run[from].host.name,
      position: to + 1,
      total: run.length
    });
  }

  // Keyboard reorder on the grip; focus follows the card to its new place.
  async function gripKey(e: KeyboardEvent, run: ServerCard[], from: number): Promise<void> {
    const last = run.length - 1;
    const keys: Record<string, number> = {
      ArrowUp: from - 1,
      ArrowLeft: from - 1,
      ArrowDown: from + 1,
      ArrowRight: from + 1,
      Home: 0,
      End: last
    };
    const to = keys[e.key];
    if (to === undefined || drag) return;
    e.preventDefault();
    if (to < 0 || to > last || to === from) return;
    const cards = (e.currentTarget as HTMLElement).closest('[data-cards]');
    commitMove(run, from, to);
    await tick();
    cards?.querySelectorAll<HTMLElement>('[data-grip]')[to]?.focus();
  }

  onDestroy(endDrag);
  onDestroy(() => clearTimeout(syncToast));

  function toggleSearch(): void {
    searchOpen = !searchOpen;
    if (searchOpen) requestAnimationFrame(() => searchInput?.focus());
    else query = '';
  }

  const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

  // Force an immediate metric poll of every host (tech-gui.md §4.2), shared by the
  // refresh button and the `r` hotkey (mirrors the TUI). The command returns before the
  // fresh metrics arrive (they land via `metrics-updated` events), so a short minimum
  // spin gives the click/keypress visible feedback.
  let refreshing = $state(false);
  async function refresh(): Promise<void> {
    if (refreshing) return;
    refreshing = true;
    try {
      await refreshMetrics();
    } catch (e) {
      lastError.set(message(e));
    }
    setTimeout(() => (refreshing = false), 500);
  }

  // Dashboard hotkeys (tech-gui.md §2): `r` refreshes metrics, `g` toggles group-by-tag.
  // This listener only exists while the dashboard is mounted (the selector unmounts when
  // a session is active), so it never reaches terminal input.
  function onKeydown(e: KeyboardEvent): void {
    if (drag) {
      if (e.key === 'Escape') {
        e.preventDefault();
        endDrag();
      }
      return;
    }
    if (viewOpen && e.key === 'Escape') {
      closeView(true);
    } else if (isRefreshHotkey(e)) {
      e.preventDefault();
      void refresh();
    } else if (isGroupHotkey(e)) {
      e.preventDefault();
      void toggleGrouping();
    }
  }

  // Regrouping rebuilds every card, so put focus back on the same control of the same
  // host. Cards sit in the DOM in screen order, folded sections included.
  async function toggleGrouping(): Promise<void> {
    const shown = (): ServerCard[] => ($dashboardView.groupByTag ? groups.flatMap((g) => g.cards) : visibleCards);
    const cardEls = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>('[data-card]')];
    const focused = document.activeElement;
    const cardEl = focused?.closest<HTMLElement>('[data-card]');
    const host = cardEl && shown()[cardEls().indexOf(cardEl)]?.host;
    const control = cardEl ? [...cardEl.querySelectorAll('button')].indexOf(focused as HTMLButtonElement) : -1;
    dashboardView.toggleGroupByTag();
    if (!host) return;
    await tick();
    const next = cardEls()[shown().findIndex((c) => c.host === host)];
    const target = next?.querySelectorAll('button')[control];
    target?.focus();
    // A folded section hides the card: land on its header instead.
    if (target && document.activeElement !== target) {
      next?.closest('section')?.querySelector<HTMLElement>('h2 button')?.focus();
    }
  }

  // Persist an add/edit, then reload so the merged cache + pollers pick it up
  // (`reload_hosts` broadcasts `hosts-loaded`). Throws propagate to the editor so a
  // failed save surfaces inline and keeps the form open.
  async function submit(input: HostInputDto, previousName: string | undefined): Promise<void> {
    // Adding: refuse a name already taken (a save would silently overwrite it). An
    // edit keeps its name (the name field is immutable, §4.1), so it can't collide.
    if (!previousName && get(hosts).some((h) => h.name === input.name)) {
      throw new Error(translate('dashboard.duplicate', { name: input.name }));
    }
    await saveHost(input);
    await reloadHosts();
    dialog = null;
  }

  // --- DB connections (the dashboard's second card kind) -------------------------
  // Same CRUD shape as hosts: the editor throws keep the form open, deletes are
  // confirmed, the list refreshes from disk after every mutation.

  async function refreshConnections(): Promise<void> {
    try {
      sqlConnections.set(await sqlListConnections());
    } catch (e) {
      lastError.set(message(e));
    }
  }

  async function submitDb(input: SqlConnectionInputDto): Promise<void> {
    if (
      input.id === null &&
      get(sqlConnections).some((c) => c.name === input.name.trim())
    ) {
      throw new Error(translate('dashboard.duplicate', { name: input.name }));
    }
    await sqlSaveConnection(input);
    await refreshConnections();
    dialog = null;
  }

  async function confirmDeleteDb(): Promise<void> {
    if (dialog?.kind !== 'delete-db') return;
    const id = dialog.connection.id;
    dialog = null;
    try {
      await sqlDeleteConnection(id);
      await refreshConnections();
    } catch (e) {
      lastError.set(message(e));
    }
  }

  // Search applies to db cards the way it does to hosts: name/host/user tokens.
  const dbCards = $derived(
    query
      ? $sqlConnections.filter((c) =>
          `${c.name} ${c.host} ${c.username} ${c.kind === 'mySql' ? 'mysql' : 'postgres'}`
            .toLowerCase()
            .includes(query.toLowerCase())
        )
      : $sqlConnections
  );

  // Db cards scope by the server tab the way host cards do (`filterByServer`'s
  // twin): All shows every connection, a server tab the ones its assets
  // imported (`apiServer` attribution), Local the hand-added ones — a source
  // whose server entry is gone falls back to Local, like hosts do.
  const dbShown = $derived(
    activeTab === ''
      ? dbCards
      : activeTab === LOCAL_TAB
        ? dbCards.filter((c) => !c.apiServer || !serverIds.includes(c.apiServer))
        : dbCards.filter((c) => c.apiServer === activeTab)
  );

  // Group-by-tag covers db cards too (`groupByTag`'s twin): the connection's
  // first non-blank tag names its section, the `g` toggle driving both kinds.
  const dbGroups = $derived($dashboardView.groupByTag ? groupConnectionsByTag(dbShown) : null);

  // Host-first auto key-setup (tech-gui.md §4.2), once the confirm dialog is accepted.
  // Open the progress panel immediately, then kick the backend flow; its progress/outcome arrive as `key-setup-*` events.
  // A synchronous reject (unknown host) closes the panel and surfaces the error.
  async function setupKey(host: HostDto): Promise<void> {
    beginKeySetup(host.name);
    try {
      await startKeySetup(host.name);
    } catch (e) {
      dismissKeySetup();
      lastError.set(message(e));
    }
  }

  function confirmKeySetup(host: HostDto): void {
    dialog = null;
    void setupKey(host);
  }

  // The outcome arrives as `tunnel-status-changed`; only a rejected command lands here.
  async function toggleTunnel(name: string, running: boolean): Promise<void> {
    try {
      await (running ? tunnelStop(name) : tunnelStart(name));
    } catch (e) {
      lastError.set(message(e));
    }
  }

  async function confirmDelete(name: string): Promise<void> {
    try {
      await deleteHost(name);
      await reloadHosts();
    } catch (e) {
      lastError.set(message(e));
    }
    dialog = null;
  }

  // Shared pill used by the header/empty-state "Add host" and the per-card quick actions.
  const pill =
    'inline-flex items-center gap-1.5 rounded-full border border-default px-2.5 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const iconBtn =
    'grid h-7 w-7 place-items-center rounded-lg text-muted transition hover:bg-surface-inset ' +
    'hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const roundBtn =
    'grid h-8 w-8 shrink-0 place-items-center rounded-full border border-default text-muted transition ' +
    'hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const seg =
    'rounded-lg px-3 py-1.5 text-sm transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const segState = (active: boolean): string =>
    active ? 'bg-accent text-accent-fg' : 'text-muted hover:bg-surface-inset hover:text-fg';
  const search =
    'min-w-0 rounded-full bg-surface-inset py-1.5 text-sm text-fg outline-none transition-all duration-200 ' +
    'placeholder:text-faint focus-visible:ring-2 focus-visible:ring-focus';
</script>

<svelte:window onkeydown={onKeydown} onpointerdown={onPointerDown} />

<section class="min-h-full px-6 pb-8 pt-3">
  <div class="mb-5 flex items-center gap-3">
    <h1 class="text-lg font-semibold tracking-tight">{$t('sidebar.dashboard')}</h1>
    <div class="ml-auto flex items-center gap-2">
      <!-- Full sync from the configured API servers; hidden until one exists. -->
      {#if $apiServers.length > 0}
        <div class="relative">
          <button
            type="button"
            class={roundBtn}
            disabled={sync.kind === 'syncing'}
            title={$t('dashboard.sync')}
            aria-label={$t('dashboard.sync')}
            onclick={() => void runSync()}
          >
            <span class="inline-flex {sync.kind === 'syncing' ? 'animate-spin' : ''}">
              <Icon name="sync" size={15} />
            </span>
          </button>
          {#if sync.kind === 'done' || sync.kind === 'error'}
            <div
              class="absolute right-0 top-10 z-20 w-64 rounded-2xl border border-default bg-surface-raised p-3 text-xs shadow-soft"
              role="status"
            >
              {#if sync.kind === 'done'}
                <p class="text-fg">
                  {$t('apiSync.done.summary', {
                    hostsAdded: sync.summary.hostsAdded,
                    hostsUpdated: sync.summary.hostsUpdated,
                    snippetsAdded: sync.summary.snippetsAdded,
                    snippetsUpdated: sync.summary.snippetsUpdated
                  })}
                  {#if (sync.summary.dbsAdded ?? 0) + (sync.summary.dbsUpdated ?? 0) > 0}
                    {' · '}{$t('apiSync.done.dbs', {
                      added: sync.summary.dbsAdded ?? 0,
                      updated: sync.summary.dbsUpdated ?? 0
                    })}
                  {/if}
                  {#if (sync.summary.scriptsAdded ?? 0) +
                      (sync.summary.scriptsUpdated ?? 0) +
                      (sync.summary.scriptsRemoved ?? 0) >
                    0}
                    {' · '}{$t('apiSync.done.scripts', {
                      added: sync.summary.scriptsAdded ?? 0,
                      updated: sync.summary.scriptsUpdated ?? 0
                    })}
                    {#if (sync.summary.scriptsRemoved ?? 0) > 0}
                      {' · '}{$t('apiSync.done.scriptsRemoved', {
                        count: sync.summary.scriptsRemoved ?? 0
                      })}
                    {/if}
                  {/if}
                </p>
                {#if sync.failures}
                  <p class="mt-1 text-status-crit">
                    {$t('apiSync.done.failed', { list: sync.failures.join('; ') })}
                  </p>
                {/if}
              {:else}
                <p class="text-status-crit">{sync.message}</p>
              {/if}
            </div>
          {/if}
        </div>
      {/if}
      <!-- Host search: a round toggle that slides a live filter field out to its left. -->
      <div class="flex items-center">
        <input
          bind:this={searchInput}
          bind:value={query}
          type="text"
          placeholder={$t('dashboard.searchHosts')}
          aria-label={$t('dashboard.searchHosts')}
          disabled={!searchOpen}
          class="{search} {searchOpen
            ? 'mr-2 w-52 px-3 opacity-100'
            : 'pointer-events-none w-0 px-0 opacity-0'}"
          onkeydown={(e) => {
            if (e.key === 'Escape') toggleSearch();
          }}
        />
        <button
          type="button"
          class={roundBtn}
          title={searchOpen ? $t('dashboard.closeSearch') : $t('dashboard.searchHosts')}
          aria-label={searchOpen ? $t('dashboard.closeSearch') : $t('dashboard.searchHosts')}
          aria-expanded={searchOpen}
          onclick={toggleSearch}
        >
          <Icon name={searchOpen ? 'close' : 'search'} size={15} />
        </button>
      </div>
      <div class="relative">
        <button
          bind:this={viewButton}
          type="button"
          class="{roundBtn} relative"
          title={$t('dashboard.viewOptions')}
          aria-label={$t('dashboard.viewOptions')}
          aria-haspopup="dialog"
          aria-expanded={viewOpen}
          onclick={() => (viewOpen ? closeView(true) : openView())}
        >
          <Icon name="layers" size={15} />
          {#if viewChanged}
            <span class="absolute right-0 top-0 h-2 w-2 rounded-full bg-accent ring-2 ring-bg"></span>
          {/if}
        </button>
        {#if viewOpen}
          <div
            bind:this={viewPanel}
            role="dialog"
            aria-label={$t('dashboard.viewOptions')}
            tabindex="-1"
            class="absolute right-0 top-10 z-20 w-72 space-y-4 rounded-2xl border border-default bg-surface-raised p-4 shadow-soft"
            onfocusout={(e) => {
              const next = e.relatedTarget as Node | null;
              if (next && !viewPanel?.contains(next) && next !== viewButton) closeView(false);
            }}
          >
            <div class="flex items-center justify-between gap-4">
              <div class="min-w-0">
                <p class="text-sm">{$t('dashboard.groupByTag')}</p>
                <p class="text-xs text-muted">{$t('dashboard.groupByTag.hint')}</p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={$dashboardView.groupByTag}
                aria-label={$t('dashboard.groupByTag')}
                title={$t('dashboard.groupByTagHotkey')}
                onclick={() => dashboardView.toggleGroupByTag()}
                class="relative h-6 w-11 shrink-0 rounded-full transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {$dashboardView.groupByTag
                  ? 'bg-accent'
                  : 'bg-surface-inset'}"
              >
                <span
                  class="absolute top-0.5 h-5 w-5 rounded-full bg-surface shadow-soft transition-[left] {$dashboardView.groupByTag
                    ? 'left-[1.375rem]'
                    : 'left-0.5'}"
                ></span>
              </button>
            </div>
            <div class="border-t border-default pt-4">
              <p id="dashboard-sort-label" class="mb-2 text-sm">{$t('dashboard.sort')}</p>
              <div
                role="radiogroup"
                aria-labelledby="dashboard-sort-label"
                tabindex="-1"
                class="flex gap-1 rounded-xl bg-surface-inset p-1"
                onkeydown={onSortKey}
              >
                {#each SORTS as option (option.id)}
                  {@const on = $dashboardView.sort === option.id}
                  <button
                    type="button"
                    role="radio"
                    aria-checked={on}
                    tabindex={on ? 0 : -1}
                    class="{seg} flex-1 {segState(on)}"
                    onclick={() => dashboardView.setSort(option.id)}
                  >
                    {option.label}
                  </button>
                {/each}
              </div>
              <p class="mt-2 text-xs text-muted">{$t('dashboard.sort.hint')}</p>
            </div>
          </div>
        {/if}
      </div>
      <!-- Force an immediate metric refresh of every host, like the TUI's `r` (also the
           `r` hotkey). Spins while in flight for feedback. -->
      <button
        type="button"
        class="{roundBtn} disabled:opacity-60"
        title={$t('dashboard.refreshMetrics')}
        aria-label={$t('dashboard.refreshMetricsAria')}
        disabled={refreshing}
        onclick={() => refresh()}
      >
        <span class="inline-flex {refreshing ? 'animate-spin' : ''}">
          <Icon name="refresh" size={15} />
        </span>
      </button>
      <button type="button" class={pill} onclick={() => (dialog = { kind: 'add' })}>
        <Icon name="plus" size={13} />
        {$t('dashboard.addHost')}
      </button>
      <button type="button" class={pill} onclick={() => (dialog = { kind: 'add-db' })}>
        <Icon name="database" size={13} />
        {$t('dashboard.addDb')}
      </button>
    </div>
  </div>

  <!-- One tab per configured API server (plus All and Local), so an estate from
       several servers is managed server by server. Search and grouping apply
       inside the tab. -->
  {#if $apiServers.length > 0}
    <div
      class="mb-4 flex flex-wrap items-center gap-1 rounded-xl bg-surface-inset p-1"
      role="tablist"
      aria-label={$t('tabs.servers')}
    >
      <button
        type="button"
        class="{seg} {segState(activeTab === '')}"
        role="tab"
        aria-selected={activeTab === ''}
        onclick={() => serverTabs.set('dashboard', '')}
      >
        {$t('tabs.all')}
      </button>
      <button
        type="button"
        class="{seg} {segState(activeTab === LOCAL_TAB)}"
        role="tab"
        aria-selected={activeTab === LOCAL_TAB}
        onclick={() => serverTabs.set('dashboard', LOCAL_TAB)}
      >
        {$t('tabs.local')}
      </button>
      {#each $apiServers as server (server.id)}
        <button
          type="button"
          class="{seg} {segState(activeTab === server.id)}"
          role="tab"
          aria-selected={activeTab === server.id}
          title={server.url}
          onclick={() => serverTabs.set('dashboard', server.id)}
        >
          {server.name}
        </button>
      {/each}
    </div>
  {/if}

  {#if $serverCards.length === 0 && dbShown.length === 0}
    <div class="flex flex-col items-center justify-center gap-2 py-20 text-center">
      <p class="font-medium">{$t('dashboard.empty.title')}</p>
      <p class="text-sm text-muted">{$t('dashboard.empty.hint')}</p>
      <div class="mt-2 flex gap-2">
        <button type="button" class={pill} onclick={() => (dialog = { kind: 'add' })}>
          <Icon name="plus" size={13} />
          {$t('dashboard.addHost')}
        </button>
        <button type="button" class={pill} onclick={() => (dialog = { kind: 'add-db' })}>
          <Icon name="database" size={13} />
          {$t('dashboard.addDb')}
        </button>
      </div>
    </div>
  {:else if visibleCards.length === 0 && dbShown.length === 0}
    <div class="flex flex-col items-center justify-center gap-2 py-20 text-center">
      <p class="text-sm text-muted">{$t('dashboard.noMatch', { query })}</p>
    </div>
  {:else if $dashboardView.groupByTag}
    <div class="flex flex-col gap-6">
      {#each groups as group, g (group.tag ?? '')}
        {@const key = group.tag ?? ''}
        {@const open = searching || !$dashboardView.collapsed.includes(key)}
        <section aria-label={$t('dashboard.sectionAria', { tag: group.tag ?? $t('dashboard.untagged') })}>
          <h2 class="mb-3">
            <button
              type="button"
              class="flex w-full items-center gap-2 rounded-lg text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              aria-expanded={open}
              aria-controls="dashboard-section-{g}"
              disabled={searching}
              onclick={() => dashboardView.toggleCollapsed(key)}
            >
              <span class="inline-flex text-faint transition-transform {open ? '' : '-rotate-90'}">
                <Icon name="chevron" size={14} />
              </span>
              <span class="truncate text-sm font-semibold {group.tag === null ? 'italic text-muted' : ''}">
                {group.tag ?? $t('dashboard.untagged')}
              </span>
              <span class="text-xs tabular-nums text-faint">{group.cards.length}</span>
              <span class="flex-1 border-t border-default"></span>
            </button>
          </h2>
          <div
            id="dashboard-section-{g}"
            data-cards
            class="{open ? 'grid' : 'hidden'} gap-4 [grid-template-columns:repeat(auto-fill,minmax(19rem,1fr))]"
          >
            {#each group.cards as card, i (card.host)}
              {@render serverCard(card, group.cards, i, key)}
            {/each}
          </div>
        </section>
      {/each}
    </div>
  {:else}
    <div data-cards class="grid gap-4 [grid-template-columns:repeat(auto-fill,minmax(19rem,1fr))]">
      {#each visibleCards as card, i (card.host)}
        {@render serverCard(card, visibleCards, i, null)}
      {/each}
    </div>
  {/if}

  <!-- Database connections: the dashboard's second card kind. A db card is
       deliberately thinner than a host card — no metrics to show, the point is
       identify + open. The whole surface opens a SQL session; edit/delete ride
       the same connection editor the SQL screen uses. Db cards scope by the
       active tab the way host cards do (`dbShown`): a server tab shows the
       connections it imported, Local the hand-added ones. Under group-by-tag
       (`dbGroups`) a connection sits in its first tag's section — the same `g`
       toggle that groups host cards. -->
  {#if dbShown.length > 0}
    {#if dbGroups}
      {#each dbGroups as group (group.tag ?? '')}
        <section class="mt-6" aria-label={$t('dashboard.dbSectionAria', { tag: group.tag ?? $t('dashboard.untagged') })}>
          <h2 class="mb-3 flex items-center gap-2">
            <Icon name="database" size={14} />
            <span class="text-sm font-semibold {group.tag === null ? 'italic text-muted' : ''}">
              {group.tag ?? $t('dashboard.untagged')}
            </span>
            <span class="text-xs tabular-nums text-faint">{group.connections.length}</span>
            <span class="flex-1 border-t border-default"></span>
          </h2>
          <div class="grid gap-4 [grid-template-columns:repeat(auto-fill,minmax(19rem,1fr))]">
            {#each group.connections as connection (connection.id)}
              {@render dbCard(connection)}
            {/each}
          </div>
        </section>
      {/each}
    {:else}
      <section class="mt-6" aria-label={$t('dashboard.dbSection')}>
        <h2 class="mb-3 flex items-center gap-2">
          <Icon name="database" size={14} />
          <span class="text-sm font-semibold">{$t('dashboard.dbSection')}</span>
          <span class="text-xs tabular-nums text-faint">{dbShown.length}</span>
          <span class="flex-1 border-t border-default"></span>
        </h2>
        <div class="grid gap-4 [grid-template-columns:repeat(auto-fill,minmax(19rem,1fr))]">
          {#each dbShown as connection (connection.id)}
            {@render dbCard(connection)}
          {/each}
        </div>
      </section>
    {/if}
  {/if}

  <p id="dashboard-reorder-help" class="sr-only">
    {$t('dashboard.reorderHelp')}
  </p>
  <p class="sr-only" aria-live="polite">{announcement}</p>
  {#if marker}
    <div
      class="pointer-events-none fixed z-30 rounded-full bg-accent"
      style:left="{marker.left}px"
      style:top="{marker.top}px"
      style:width="{marker.width}px"
      style:height="{marker.height}px"
    ></div>
  {/if}
</section>

<!-- `run` is the card's section (or the whole grid), which a reorder stays within. -->
{#snippet serverCard(card: ServerCard, run: ServerCard[], i: number, grid: string | null)}
  {@const lift = lifted && lifted.grid === grid && lifted.index === i ? lifted : null}
  <div
    data-card
    class="group/card relative {lift ? 'z-20 opacity-90' : ''}"
    style:transform={lift ? `translate(${lift.dx}px, ${lift.dy}px)` : undefined}
  >
    <Surface class="flex h-full flex-col gap-4 p-5 {lift ? 'shadow-soft' : ''}">
      <!-- Identity, then the actions on their own row so the name and address
           stay readable at any card width (a full row instead of sharing it). -->
      <div class="flex flex-col gap-3">
        <div class="flex min-w-0 items-start gap-2.5">
          <span class="mt-1 shrink-0">
            <StatusDot status={card.overall} size={9} label={$t('dashboard.statusAria', { name: card.host.name })} />
          </span>
          <div class="min-w-0">
            <div class="flex min-w-0 items-center gap-2">
              <span class="truncate font-medium" title={card.host.name}>{card.host.name}</span>
              {#if card.host.source === 'sshConfig'}
                <span
                  class="shrink-0 rounded-full border border-default px-1.5 py-0.5 text-[10px] text-faint"
                  title={$t('dashboard.sshConfigBadge')}
                >
                  ssh config
                </span>
              {/if}
              <!-- Auth-state reflection (tech-gui.md §4.2): a shield once password login
                   is off; "Password on" when Next-TD set up the key but the server still
                   takes passwords (offers the re-run); else a plain key badge. -->
              {#if card.host.passwordAuthDisabled === true}
                <span
                  class="inline-flex shrink-0 items-center rounded-full border border-default p-1 text-faint"
                  role="img"
                  title={$t('dashboard.keyOnly')}
                  aria-label={$t('dashboard.keyOnly')}
                >
                  <Icon name="shield" size={10} />
                </span>
              {:else if card.host.passwordAuthDisabled === false}
                <button
                  type="button"
                  class="inline-flex shrink-0 items-center gap-1 rounded-full border border-status-warn px-1.5 py-0.5 text-[10px] text-status-warn hover:bg-surface-inset"
                  title={$t('dashboard.passwordOnTitle')}
                  onclick={() => (dialog = { kind: 'keySetup', host: card.host, rerun: true })}
                >
                  {$t('dashboard.passwordOn')}
                </button>
              {:else if card.host.hasKey}
                <span
                  class="inline-flex shrink-0 items-center gap-1 rounded-full border border-default px-1.5 py-0.5 text-[10px] text-faint"
                  title={$t('dashboard.keyConfigured')}
                >
                  <Icon name="key" size={10} />
                  {$t('dashboard.keyBadge')}
                </span>
              {/if}
            </div>
            <div class="truncate font-mono text-xs text-faint">
              {card.host.user}@{displayHostname(card.host.hostname, $streamerMode)}:{card.host
                .port}
            </div>
          </div>
          <!-- Full host details (terminal strip opens the same panel). -->
          <button
            type="button"
            class="{iconBtn} -mr-1 -mt-1 ml-auto shrink-0 focus-visible:opacity-100"
            title={$t('dashboard.details', { name: card.host.name })}
            aria-label={$t('dashboard.details', { name: card.host.name })}
            onclick={() => (detailsHost = card.host)}
          >
            <Icon name="info" size={13} />
          </button>
          <button
            type="button"
            data-grip
            class="{iconBtn} -mr-2 -mt-1 shrink-0 touch-none focus-visible:opacity-100 group-hover/card:opacity-100 {lift
              ? 'cursor-grabbing opacity-100'
              : 'cursor-grab opacity-0'}"
            title={$t('dashboard.dragToReorder')}
            aria-label={$t('dashboard.moveHost', { name: card.host.name })}
            aria-describedby="dashboard-reorder-help"
            onpointerdown={(e) => gripDown(e, run, i, grid)}
            onpointermove={gripMove}
            onpointerup={gripUp}
            onpointercancel={endDrag}
            onlostpointercapture={endDrag}
            onkeydown={(e) => gripKey(e, run, i)}
          >
            <Icon name="grip" size={14} />
          </button>
        </div>
        <div class="flex flex-wrap items-center gap-1.5">
          {#each QUICK_ACTIONS as action (action.id)}
            <button
              type="button"
              class={pill}
              title={$t('dashboard.action.title', {
                action: $t(action.id === 'sh' ? 'dashboard.action.sh' : 'dashboard.action.files'),
                host: card.host.name
              })}
              onclick={() => spawnSession(action.kind, card.host.name)}
            >
              <Icon name={action.kind} size={13} />
              {$t(action.id === 'sh' ? 'dashboard.action.sh' : 'dashboard.action.files')}
            </button>
          {/each}
          <!-- Editing an import adopts it into hosts.toml (§4.2); ~/.ssh/config is
               never written, so the action is offered whatever the source. Delete
               stays manual-only: there is nothing of an import to remove here. -->
          <button
            type="button"
            class={iconBtn}
            title={$t('dashboard.editHost', { name: card.host.name })}
            aria-label={$t('dashboard.editHost', { name: card.host.name })}
            onclick={() => (dialog = { kind: 'edit', host: card.host })}
          >
            <Icon name="edit" size={14} />
          </button>
          {#if card.host.source === 'manual'}
            <button
              type="button"
              class={iconBtn}
              title={$t('dashboard.deleteHost', { name: card.host.name })}
              aria-label={$t('dashboard.deleteHost', { name: card.host.name })}
              onclick={() => (dialog = { kind: 'delete', host: card.host })}
            >
              <Icon name="trash" size={14} />
            </button>
          {/if}
        </div>
      </div>

      <!-- Reachability, live metrics, or an offline state -->
      {#if card.reachability}
        <div
          class="rounded-lg bg-surface-inset px-3 py-3 text-center text-xs"
          style="color: {statusToken(card.overall)};"
        >
          {$t(REACHABILITY_LABELS[card.reachability])}{card.host.monitorPort
            ? $t('dashboard.reach.port', { port: card.host.monitorPort })
            : ''}
        </div>
      {:else if card.offline}
        <div class="rounded-lg bg-surface-inset px-3 py-3 text-center text-xs text-faint">
          {$t('dashboard.offline')}
        </div>
      {:else}
        <div class="space-y-2">
          {#each card.metricRows as row (row.label)}
            <MetricBar label={$t(METRIC_LABELS[row.label])} percent={row.percent} status={row.status} />
          {/each}
        </div>

        {#if card.uptime || card.osInfo}
          <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted">
            {#if card.uptime}<span>{$t('dashboard.up', { uptime: card.uptime })}</span>{/if}
            {#if card.loadAvg}<span class="tabular-nums">{$t('dashboard.load', { load: card.loadAvg.trim().split(/\s+/)[0] ?? '' })}</span>{/if}
            {#if (card.uptime || card.loadAvg) && card.osInfo}<span class="text-faint">·</span>{/if}
            {#if card.osInfo}<span class="min-w-0 truncate">{card.osInfo}</span>{/if}
          </div>
        {/if}

        {#if card.topProcesses.length}
          <ul class="space-y-1">
            {#each card.topProcesses as proc, p (p)}
              <li class="flex items-center justify-between gap-3 text-xs">
                <span class="min-w-0 truncate font-mono text-muted">{proc.name}</span>
                <span class="shrink-0 tabular-nums text-faint">{Math.round(proc.cpuPercent)}%</span>
              </li>
            {/each}
          </ul>
        {/if}
      {/if}

      <!-- Why it is down. It can name hosts and addresses, so streamer mode keeps it off screen.
           Selectable: a refused host key comes with a command to copy. -->
      {#if card.failure}
        <p class="select-text break-words text-xs text-status-crit">
          {$streamerMode ? $t('dashboard.streamerHidden') : card.failure}
        </p>
      {/if}

      <!-- Detected services -->
      {#if card.detectedServices.length}
        <div class="flex flex-wrap gap-1.5">
          {#each card.detectedServices as service (service.kind)}
            <Chip>
              {service.detail
                ? `${service.name} · ${$t(service.detail.key, service.detail.params)}`
                : service.name}
            </Chip>
          {/each}
        </div>
      {:else if card.servicesError}
        <div class="text-xs text-faint">{$t('dashboard.servicesUnavailable')}</div>
      {/if}

      <!-- Port forwarding: one tunnel per host carries every forward. -->
      {#if card.tunnel}
        {@const tunnel = card.tunnel}
        <div class="space-y-2 border-t border-default pt-3">
          <div class="flex items-center gap-2">
            <span class="text-faint"><Icon name="tunnel" size={13} /></span>
            <StatusDot
              status={tunnel.dot}
              size={7}
              label={$t('dashboard.tunnel.aria', {
                name: card.host.name,
                state: $t(TUNNEL_LABELS[tunnel.label])
              })}
            />
            <span class="text-xs text-muted">{$t(TUNNEL_LABELS[tunnel.label])}</span>
            {#if tunnel.autostart}
              <span
                class="shrink-0 rounded-full border border-default px-1.5 py-0.5 text-[10px] text-faint"
                title={$t('dashboard.tunnel.autoTitle')}
              >
                auto
              </span>
            {/if}
            <button
              type="button"
              class="{pill} ml-auto"
              title={$t(tunnel.running ? 'dashboard.tunnel.stopTitle' : 'dashboard.tunnel.startTitle', {
                host: card.host.name
              })}
              aria-label={$t(tunnel.running ? 'dashboard.tunnel.stopTitle' : 'dashboard.tunnel.startTitle', {
                host: card.host.name
              })}
              onclick={() => toggleTunnel(card.host.name, tunnel.running)}
            >
              <Icon name={tunnel.running ? 'close' : 'play'} size={12} />
              {$t(tunnel.running ? 'dashboard.tunnel.stop' : 'dashboard.tunnel.start')}
            </button>
          </div>
          <ul class="space-y-1">
            {#each tunnel.forwards as forward, f (f)}
              <li class="flex min-w-0 items-center gap-1.5 font-mono text-xs text-muted">
                <span class="truncate">{forwardListen(forward, $streamerMode)}</span>
                <span class="shrink-0 text-faint">→</span>
                <span class="truncate">{forwardTarget(forward, $streamerMode)}</span>
              </li>
            {/each}
          </ul>
          <!-- The reason names hosts and addresses, so streamer mode keeps it off screen. -->
          {#if tunnel.message}
            <p class="break-words text-xs {tunnel.running ? 'text-faint' : 'text-status-crit'}">
              {$streamerMode ? $t('dashboard.streamerHidden') : tunnel.message}
            </p>
          {/if}
        </div>
      {/if}
    </Surface>
  </div>
{/snippet}

<!-- The db card: identity + open, edit/delete — the same body whichever
     section renders it (flat, or its tag's under group-by-tag). -->
{#snippet dbCard(connection: SqlConnectionDto)}
  <Surface class="flex flex-col gap-3 p-4">
    <button
      type="button"
      class="flex min-w-0 items-start gap-2.5 rounded-lg text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('dashboard.dbCard.open', { name: connection.name })}
      onclick={() => spawnSession('sql', connection.name)}
    >
      <span class="mt-0.5 shrink-0 text-muted">
        <Icon name="database" size={18} />
      </span>
      <span class="min-w-0 flex-1">
        <span class="block truncate font-medium">{connection.name}</span>
        <span class="block truncate font-mono text-xs text-muted">
          {connection.username}@{displayHostname(connection.host, $streamerMode)}:{connection.port}
        </span>
      </span>
      <Chip>{connection.kind === 'mySql' ? $t('sql.kindMySql') : $t('sql.kindPostgres')}</Chip>
    </button>
    {#if connection.defaultDb}
      <p class="truncate font-mono text-xs text-faint" title={connection.defaultDb}>
        {connection.defaultDb}
      </p>
    {/if}
    <div class="flex items-center gap-1.5">
      <button type="button" class={pill} onclick={() => spawnSession('sql', connection.name)}>
        <Icon name="play" size={13} />
        {$t('dashboard.dbCard.open', { name: connection.name })}
      </button>
      <span class="flex-1"></span>
      <button
        type="button"
        class={iconBtn}
        title={$t('sql.editConnection')}
        onclick={() => (dialog = { kind: 'edit-db', connection })}
      >
        <Icon name="edit" size={14} />
      </button>
      <button
        type="button"
        class={iconBtn}
        title={$t('sql.deleteConnection')}
        onclick={() => (dialog = { kind: 'delete-db', connection })}
      >
        <Icon name="trash" size={14} />
      </button>
    </div>
  </Surface>
{/snippet}

{#if dialog?.kind === 'add'}
  <HostEditor mode="add" initial={emptyForm()} onSubmit={submit} onCancel={() => (dialog = null)} />
{:else if dialog?.kind === 'edit'}
  {@const host = dialog.host}
  <HostEditor
    mode="edit"
    initial={formFromHost(host)}
    previousName={host.name}
    imported={host.source === 'sshConfig'}
    onSubmit={submit}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'keySetup'}
  {@const host = dialog.host}
  <KeySetupConfirm
    {host}
    rerun={dialog.rerun}
    onConfirm={() => confirmKeySetup(host)}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'delete'}
  {@const host = dialog.host}
  <Modal label={$t('dashboard.deleteTitle')} onClose={() => (dialog = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('dashboard.deleteTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('dashboard.deleteConfirm.pre', { name: host.name })}
        <span class="font-mono">hosts.toml</span>{$t('dashboard.deleteConfirm.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (dialog = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => confirmDelete(host.name)}>{$t('common.delete')}</Button>
      </div>
    </div>
  </Modal>
{:else if dialog?.kind === 'add-db' || dialog?.kind === 'edit-db'}
  {@const connection = dialog.kind === 'edit-db' ? dialog.connection : null}
  <SqlConnectionModal
    {connection}
    onSubmit={submitDb}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'delete-db'}
  {@const connection = dialog.connection}
  <Modal label={$t('sql.deleteConfirmTitle')} onClose={() => (dialog = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sql.deleteConfirmTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('sql.deleteConfirmBody', { name: connection.name })}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (dialog = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => void confirmDeleteDb()}>{$t('common.delete')}</Button>
      </div>
    </div>
  </Modal>
{/if}

{#if detailsHost}
  <HostDetailsModal host={detailsHost} hostName={detailsHost.name} onClose={() => (detailsHost = null)} />
{/if}
