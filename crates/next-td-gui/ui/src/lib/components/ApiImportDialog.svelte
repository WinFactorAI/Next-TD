<script lang="ts">
  // The import dialog for one API server (Settings → API servers → Import).
  // Opens fetching assets + commands in parallel, shows a pick list with
  // new/exists state per row (existing items start unchecked — picking one
  // means "update in place", which the backend preserves secrets for), then
  // writes the selection through `import_api_data`. Pure derivation lives in
  // `apiImport.ts`; this component only renders and dispatches.
  import Modal from '$lib/components/Modal.svelte';
  import { Button, Icon, StatusDot } from '$lib/theme';
  import { t } from '$lib/i18n';
  import { hosts } from '$lib/stores/hosts';
  import { snippets } from '$lib/stores/snippets';
  import { sqlConnections } from '$lib/stores/sqlClient';
  import { refreshSqlScripts } from '$lib/stores/sqlScripts';
  import { lastError } from '$lib/stores/notifications';
  import { fetchApiAssets, fetchApiCommands, importApiData, reloadHosts, listSnippets, saveSyncedKey, sqlListConnections, sqlListScripts } from '$lib/ipc/commands';
  import {
    assetToHostInput,
    assetToSqlConnection,
    materializeKeys,
    buildAssetRows,
    buildCommandRows,
    commandToSnippet,
    commandToSqlScript,
    filterRows,
    type AssetRow,
    type CommandRow
  } from '$lib/apiImport';
  import type { ImportSummaryDto } from '$lib/bindings';
  import type { ApiServerEntry } from '$lib/stores/apiServers';

  let { server, onClose }: { server: ApiServerEntry; onClose: () => void } = $props();

  type Load =
    | { kind: 'loading' }
    | { kind: 'error'; message: string }
    | { kind: 'ready' }
    | { kind: 'done'; summary: ImportSummaryDto };
  let load = $state<Load>({ kind: 'loading' });

  let assetRows = $state<AssetRow[]>([]);
  let commandRows = $state<CommandRow[]>([]);
  let pickedAssets = $state<Set<string>>(new Set());
  let pickedCommands = $state<Set<string>>(new Set());
  let query = $state('');
  let importing = $state(false);
  // Shown inside the dialog: the status-bar toast sits under the modal scrim,
  // so a backend failure here would otherwise read as "the button did nothing".
  let importError = $state<string | null>(null);

  // Load once on open. Existing items default to unpicked: overwriting a local
  // host, snippet or script is the explicit opt-in, not the bulk default.
  void (async () => {
    try {
      // Local snippets are read fresh: unlike hosts (booted via `hosts-loaded`),
      // the store stays empty until the Snippets screen is visited, which would
      // misflag every local command as new and pick it for import. A db-kind
      // server's commands import as SQL scripts, so their exists state resolves
      // against that same server's script library — the import upserts by
      // (name, origin), so another origin's same-named script is a different
      // row, not an overwrite of this one — same reason, fresh read.
      const [assets, commands, localNames] = await Promise.all([
        fetchApiAssets(server.url, server.token, server.secretKey),
        fetchApiCommands(server.url, server.token),
        server.kind === 'db'
          ? sqlListScripts()
              .then((scripts) =>
                scripts.filter((s) => s.origin === server.id).map((s) => s.name)
              )
              .catch(() => $snippets.map((s) => s.name))
          : listSnippets().then((snippets) => snippets.map((s) => s.name)).catch(() => $snippets.map((s) => s.name))
      ]);
      assetRows = buildAssetRows(
        assets.items,
        new Set($hosts.map((h) => h.name)),
        server.defaultUser,
        // DB rows resolve their new/exists state against saved connections —
        // the store is loaded app-wide, no extra fetch needed.
        new Set($sqlConnections.map((c) => c.name))
      );
      commandRows = buildCommandRows(
        commands.items,
        new Set(localNames)
      );
      pickedAssets = new Set(assetRows.filter((r) => r.importable && r.state === 'new').map((r) => r.key));
      pickedCommands = new Set(commandRows.filter((r) => r.state === 'new').map((r) => r.key));
      load = { kind: 'ready' };
    } catch (e) {
      load = { kind: 'error', message: e instanceof Error ? e.message : String(e) };
    }
  })();

  const shown = $derived(filterRows(assetRows, commandRows, query));
  // Everything the server returned is listed — non-SSH assets stay visible,
  // grayed and tagged, so "what the token can see" and "what's here" match.
  // Only importable rows take part in picking.
  const shownAssets = $derived(shown.assets);
  const shownCommands = $derived(shown.commands);
  const pickableAssets = $derived(shownAssets.filter((r) => r.importable));
  const pickedCount = $derived(pickedAssets.size + pickedCommands.size);
  const allShownPicked = $derived(
    pickableAssets.length + shownCommands.length > 0 &&
      pickableAssets.every((r) => pickedAssets.has(r.key)) &&
      shownCommands.every((r) => pickedCommands.has(r.key))
  );

  function toggleAsset(row: AssetRow): void {
    const next = new Set(pickedAssets);
    if (next.has(row.key)) next.delete(row.key);
    else next.add(row.key);
    pickedAssets = next;
  }

  function toggleCommand(row: CommandRow): void {
    const next = new Set(pickedCommands);
    if (next.has(row.key)) next.delete(row.key);
    else next.add(row.key);
    pickedCommands = next;
  }

  function toggleAllShown(): void {
    const assets = new Set(pickedAssets);
    const commands = new Set(pickedCommands);
    if (allShownPicked) {
      for (const r of pickableAssets) assets.delete(r.key);
      for (const r of shownCommands) commands.delete(r.key);
    } else {
      for (const r of pickableAssets) assets.add(r.key);
      for (const r of shownCommands) commands.add(r.key);
    }
    pickedAssets = assets;
    pickedCommands = commands;
  }

  async function run(): Promise<void> {
    if (pickedCount === 0 || importing) return;
    importing = true;
    importError = null;
    try {
      // Carried keys land on disk first: a key that fails to land fails the
      // import, instead of producing a host that cannot log in. Ssh rows
      // become hosts, database-protocol rows become saved SQL connections
      // attributed to this server.
      const picked = assetRows.filter((r) => pickedAssets.has(r.key));
      const keyPaths = await materializeKeys(picked, saveSyncedKey);
      const hostInputs = picked
        .filter((r) => !r.dbKind)
        .map((r) => assetToHostInput(r, server.id, keyPaths));
      const dbInputs = picked.filter((r) => r.dbKind).map((r) => assetToSqlConnection(r, server.id));
      // A db-kind server's commands are SQL for the query window — they ride
      // the script cargo, and the SSH snippet cargo stays empty for it. An
      // ssh-kind server keeps the snippet cargo (shell for the snippet runner).
      const pickedCommandRows = commandRows.filter((r) => pickedCommands.has(r.key));
      const snippetInputs = server.kind === 'db'
        ? []
        : pickedCommandRows.map((r) => commandToSnippet(r, server.id));
      const scriptInputs = server.kind === 'db'
        ? pickedCommandRows.map((r) => commandToSqlScript(r, server.id))
        : [];
      const summary = await importApiData(hostInputs, snippetInputs, dbInputs, scriptInputs);
      // Hosts arrive via the `hosts-loaded` event of reload_hosts; snippets,
      // connections and scripts refresh from their own list commands — the same
      // paths every mutation uses.
      await reloadHosts().catch(() => {});
      await listSnippets().then(snippets.set).catch(() => {});
      await sqlListConnections().then(sqlConnections.set).catch(() => {});
      await refreshSqlScripts().catch(() => {});
      load = { kind: 'done', summary };
    } catch (e) {
      importError = e instanceof Error ? e.message : String(e);
      lastError.set(importError);
      importing = false;
    }
  }

  // Row base + state pair, kept separate so the picked class composes cleanly.
  const rowClass = (picked: boolean): string =>
    'flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left text-sm transition ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    (picked ? 'bg-accent text-accent-fg' : 'text-muted hover:bg-surface-inset hover:text-fg');
</script>

<Modal label={$t('apiSync.aria')} onClose={onClose}>
  <header class="border-b border-default px-5 py-3.5">
    <h2 class="truncate text-sm font-semibold">{$t('apiSync.title', { server: server.name })}</h2>
    <p class="mt-0.5 truncate font-mono text-xs text-faint">{server.url}</p>
  </header>

  {#if load.kind === 'loading'}
    <div class="px-5 py-10 text-center text-sm text-muted">{$t('apiSync.loading')}</div>
  {:else if load.kind === 'error'}
    <div class="space-y-3 px-5 py-6 text-center">
      <p class="text-sm text-status-crit">{load.message}</p>
      <div class="flex justify-center gap-2">
        <Button variant="ghost" onclick={onClose}>{$t('common.close')}</Button>
      </div>
    </div>
  {:else if load.kind === 'done'}
    <!-- Kept open until dismissed so the summary can be read at leisure. -->
    <div class="space-y-3 px-5 py-6 text-center">
      <p class="text-sm font-medium">{$t('apiSync.done.title')}</p>
      <p class="text-sm text-muted">
        {$t('apiSync.done.summary', {
          hostsAdded: load.summary.hostsAdded,
          hostsUpdated: load.summary.hostsUpdated,
          snippetsAdded: load.summary.snippetsAdded,
          snippetsUpdated: load.summary.snippetsUpdated
        })}
        {#if (load.summary.dbsAdded ?? 0) + (load.summary.dbsUpdated ?? 0) > 0}
          {' · '}{$t('apiSync.done.dbs', {
            added: load.summary.dbsAdded ?? 0,
            updated: load.summary.dbsUpdated ?? 0
          })}
        {/if}
        {#if (load.summary.scriptsAdded ?? 0) + (load.summary.scriptsUpdated ?? 0) > 0}
          {' · '}{$t('apiSync.done.scripts', {
            added: load.summary.scriptsAdded ?? 0,
            updated: load.summary.scriptsUpdated ?? 0
          })}
        {/if}
      </p>
      <div class="flex justify-center pt-1">
        <Button variant="primary" onclick={onClose}>{$t('common.close')}</Button>
      </div>
    </div>
  {:else}
    <div class="flex min-h-0 flex-col">
      <div class="border-b border-default px-5 py-3">
        <input
          bind:value={query}
          type="text"
          class="w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none
            placeholder:text-faint focus-visible:ring-2 focus-visible:ring-focus"
          placeholder={$t('apiSync.search')}
          aria-label={$t('apiSync.search')}
        />
      </div>

      <div class="min-h-0 flex-1 space-y-4 overflow-y-auto px-3 py-3">
        {#if shownAssets.length === 0 && shownCommands.length === 0}
          <p class="px-3 py-6 text-center text-sm text-muted">{$t('apiSync.empty')}</p>
        {:else}
          {#if shownAssets.length}
            <section class="space-y-1">
              <h3 class="px-3 pb-1 text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
                {$t('apiSync.assets')} ({shownAssets.length})
              </h3>
              {#each shownAssets as row (row.key)}
                <button type="button" role="checkbox" aria-checked={row.importable && pickedAssets.has(row.key)}
                  disabled={!row.importable}
                  class={row.importable
                    ? rowClass(pickedAssets.has(row.key))
                    : rowClass(false) + ' cursor-not-allowed opacity-50 disabled:hover:bg-transparent'}
                  onclick={() => toggleAsset(row)}>
                  <span class="grid h-4 w-4 shrink-0 place-items-center rounded border border-current">
                    {#if row.importable && pickedAssets.has(row.key)}<Icon name="check" size={11} />{/if}
                  </span>
                  <StatusDot status={row.asset.online === true ? 'ok' : row.asset.online === false ? 'off' : 'unknown'} />
                  <span class="min-w-0 flex-1">
                    <span class="block truncate font-medium">
                      {row.displayName}
                      {#if row.state === 'exists'}<span class="ml-1.5 text-[10px] font-normal text-status-warn">{$t('apiSync.exists')}</span>{/if}
                    </span>
                    <span class="block truncate font-mono text-xs opacity-80">
                      {row.user ? `${row.user}@` : ''}{row.asset.hostname}{row.asset.port ? `:${row.asset.port}` : ''}
                    </span>
                  </span>
                  {#if !row.importable}
                    <span class="shrink-0 text-[10px] uppercase tracking-wide text-faint">{$t('apiSync.sshOnly')}</span>
                  {:else if row.dbKind}
                    <!-- A database-protocol asset imports as a SQL connection. -->
                    <span class="inline-flex shrink-0 items-center gap-1 text-[10px] uppercase tracking-wide text-faint">
                      <Icon name="database" size={11} />
                      {row.dbKind === 'mySql' ? $t('sql.kindMySql') : $t('sql.kindPostgres')}
                    </span>
                  {:else if !row.user}
                    <span class="shrink-0 text-[10px] opacity-70">{$t('apiSync.userLater')}</span>
                  {/if}
                </button>
              {/each}
            </section>
          {/if}
          {#if shownCommands.length}
            <section class="space-y-1">
              <h3 class="px-3 pb-1 text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
                {$t('apiSync.commands')} ({shownCommands.length})
                {#if server.kind === 'db'}
                  <!-- A db-kind server's commands import as SQL scripts for the
                       query window, not SSH snippets. -->
                  <span class="ml-1 normal-case tracking-normal">→ {$t('apiSync.asSqlScripts')}</span>
                {/if}
              </h3>
              {#each shownCommands as row (row.key)}
                <button type="button" role="checkbox" aria-checked={pickedCommands.has(row.key)}
                  class={rowClass(pickedCommands.has(row.key))}
                  onclick={() => toggleCommand(row)}>
                  <span class="grid h-4 w-4 shrink-0 place-items-center rounded border border-current">
                    {#if pickedCommands.has(row.key)}<Icon name="check" size={11} />{/if}
                  </span>
                  <span class="min-w-0 flex-1">
                    <span class="block truncate font-medium">
                      {row.command.name}
                      {#if row.state === 'exists'}<span class="ml-1.5 text-[10px] font-normal text-status-warn">{$t('apiSync.exists')}</span>{/if}
                    </span>
                    <span class="block truncate font-mono text-xs opacity-80">{row.command.content}</span>
                  </span>
                </button>
              {/each}
            </section>
          {/if}
        {/if}
      </div>

      <footer class="flex items-center gap-3 border-t border-default px-5 py-3">
        <button type="button" class="text-xs text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus rounded" onclick={toggleAllShown}>
          {allShownPicked ? $t('apiSync.clearAll') : $t('apiSync.selectAll')}
        </button>
        {#if importError}
          <span class="min-w-0 flex-1 truncate text-xs text-status-crit" title={importError}>{importError}</span>
        {:else}
          <span class="flex-1 text-xs text-faint"></span>
        {/if}
        <Button variant="primary" disabled={pickedCount === 0 || importing} onclick={() => void run()}>
          {$t('apiSync.import', { count: pickedCount })}
        </Button>
      </footer>
    </div>
  {/if}
</Modal>
