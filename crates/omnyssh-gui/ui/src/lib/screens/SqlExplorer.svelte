<script lang="ts">
  // The SQL screen's left rail, next-dbm's TableTreePanel in miniature: saved
  // connections on top, the live connection's lazy metadata tree below
  // (database → tables/views → columns), each level fetched once and cached in
  // the store. Clicking a connection connects it (one live connection at a
  // time); the tree is browse-only — the toolbar's database select does `USE`.
  import { Button, Icon } from '$lib/theme';
  import { t } from '$lib/i18n';
  import type { SqlConnectionDto } from '$lib/bindings';
  import {
    sqlConnections,
    sqlColumnsByTable,
    sqlDatabases,
    sqlLive,
    sqlTablesByDb,
    tableKey
  } from '$lib/stores/sqlClient';
  import { sqlListColumns, sqlListTables } from '$lib/ipc/commands';

  let {
    onAdd,
    onEdit,
    onDelete,
    onConnect
  }: {
    onAdd: () => void;
    onEdit: (connection: SqlConnectionDto) => void;
    onDelete: (connection: SqlConnectionDto) => void;
    onConnect: (id: number) => void;
  } = $props();

  // Which tree nodes are open lives here (ephemeral UI); fetched data is cached
  // in the store, so re-opening is instant and survives remounts.
  let openDbs = $state<string[]>([]);
  let openTables = $state<string[]>([]);
  let filter = $state('');
  let loadingDb = $state<string | null>(null);
  let loadingTable = $state<string | null>(null);

  const expanded = (db: string) => openDbs.includes(db);
  const tableExpanded = (db: string, table: string) => openTables.includes(`${db}\u0000${table}`);

  async function toggleDb(db: string): Promise<void> {
    if (expanded(db)) {
      openDbs = openDbs.filter((d) => d !== db);
      return;
    }
    openDbs = [...openDbs, db];
    // Lazy: first expand fetches; later ones read the store cache.
    if (!getTables(db)) {
      loadingDb = db;
      try {
        const tables = await sqlListTables($sqlLive!.handle, db);
        sqlTablesByDb.update((cache) => ({ ...cache, [db]: tables }));
      } catch {
        openDbs = openDbs.filter((d) => d !== db);
      } finally {
        loadingDb = null;
      }
    }
  }

  async function toggleTable(db: string, table: string): Promise<void> {
    const key = `${db}\u0000${table}`;
    if (tableExpanded(db, table)) {
      openTables = openTables.filter((k) => k !== key);
      return;
    }
    openTables = [...openTables, key];
    if (!getColumns(db, table)) {
      loadingTable = key;
      try {
        const columns = await sqlListColumns($sqlLive!.handle, db, table);
        sqlColumnsByTable.update((cache) => ({ ...cache, [tableKey(db, table)]: columns }));
      } catch {
        openTables = openTables.filter((k) => k !== key);
      } finally {
        loadingTable = null;
      }
    }
  }

  function getTables(db: string) {
    return $sqlTablesByDb[db] ?? null;
  }
  function getColumns(db: string, table: string) {
    return $sqlColumnsByTable[tableKey(db, table)] ?? null;
  }

  // The filter applies across both tree levels: a fragment matching a table
  // keeps its database visible even when the fragment misses the name above it.
  const needle = $derived(filter.trim().toLowerCase());
  const shownDbs = $derived(
    !needle
      ? $sqlDatabases
      : $sqlDatabases.filter(
          (db) =>
            db.toLowerCase().includes(needle) ||
            (getTables(db) ?? []).some((t) => t.name.toLowerCase().includes(needle))
        )
  );
  function shownTables(db: string) {
    const tables = getTables(db) ?? [];
    if (!needle || db.toLowerCase().includes(needle)) return tables;
    return tables.filter((t) => t.name.toLowerCase().includes(needle));
  }

  const rowHover = 'group flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm';
</script>

<div class="flex h-full min-h-0 flex-col border-r border-default bg-surface">
  <!-- Connections -->
  <div class="shrink-0 border-b border-default p-2">
    <div class="mb-1 flex items-center justify-between px-1">
      <span class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
        {$t('sql.connections')}
      </span>
      <Button variant="icon" title={$t('sql.newConnection')} onclick={onAdd}>
        <Icon name="plus" size={16} />
      </Button>
    </div>
    {#if $sqlConnections.length === 0}
      <p class="px-2 py-1.5 text-xs text-faint">{$t('sql.notConnected')}</p>
    {/if}
    <ul class="max-h-40 space-y-0.5 overflow-y-auto">
      {#each $sqlConnections as c (c.id)}
        {@const active = $sqlLive?.connectionId === c.id}
        <li>
          <div class="{rowHover} {active ? 'bg-accent text-accent-fg' : 'text-fg hover:bg-surface-inset'}">
            <button
              type="button"
              class="flex min-w-0 flex-1 items-center gap-2 rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              title={active ? $t('sql.connectedAs', { name: c.name, version: $sqlLive!.version }) : c.name}
              onclick={() => !active && onConnect(c.id)}
            >
              <Icon name="database" size={15} />
              <span class="truncate">{c.name}</span>
              <span class="text-[10px] uppercase opacity-70">
                {c.kind === 'mySql' ? $t('sql.kindMySql') : $t('sql.kindPostgres')}
              </span>
            </button>
            {#if !active}
              <span class="hidden shrink-0 items-center group-hover:flex">
                <button
                  type="button"
                  class="rounded p-1 text-muted hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  title={$t('sql.editConnection')}
                  onclick={() => onEdit(c)}
                >
                  <Icon name="edit" size={13} />
                </button>
                <button
                  type="button"
                  class="rounded p-1 text-muted hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  title={$t('sql.deleteConnection')}
                  onclick={() => onDelete(c)}
                >
                  <Icon name="trash" size={13} />
                </button>
              </span>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  </div>

  <!-- Metadata tree -->
  <div class="flex min-h-0 flex-1 flex-col p-2">
    {#if $sqlLive}
      <div class="relative mb-2">
        <input
          class="w-full rounded-lg border border-default bg-surface-inset py-1.5 pl-7 pr-2 text-xs text-fg focus:outline-none focus:ring-2 focus:ring-focus"
          placeholder={$t('sql.filterTree')}
          bind:value={filter}
        />
        <span class="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-faint">
          <Icon name="search" size={13} />
        </span>
      </div>
      <ul class="min-h-0 flex-1 space-y-0.5 overflow-y-auto text-sm">
        {#each shownDbs as db (db)}
          <li>
            <button
              type="button"
              class="{rowHover} text-fg hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              onclick={() => void toggleDb(db)}
            >
              <span class="shrink-0 transition-transform {expanded(db) ? '' : '-rotate-90'}">
                <Icon name="chevron" size={13} />
              </span>
              <Icon name="folder" size={14} />
              <span class="truncate">{db}</span>
            </button>
            {#if expanded(db)}
              <ul class="ml-4 space-y-0.5 border-l border-default pl-1">
                {#if loadingDb === db}
                  <li class="px-2 py-1 text-xs text-faint">{$t('sql.loading')}</li>
                {:else}
                  {#each shownTables(db) as table (table.name)}
                    <li>
                      <button
                        type="button"
                        class="{rowHover} text-muted hover:bg-surface-inset hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                        onclick={() => void toggleTable(db, table.name)}
                      >
                        <span
                          class="shrink-0 transition-transform {tableExpanded(db, table.name) ? '' : '-rotate-90'}"
                        >
                          <Icon name="chevron" size={12} />
                        </span>
                        <Icon name={table.isView ? 'eye' : 'file'} size={14} />
                        <span class="truncate">{table.name}</span>
                      </button>
                      {#if tableExpanded(db, table.name)}
                        <ul class="ml-6 space-y-0.5 border-l border-default pl-1">
                          {#if loadingTable === `${db}\u0000${table.name}`}
                            <li class="px-2 py-1 text-xs text-faint">{$t('sql.loading')}</li>
                          {:else}
                            {#each getColumns(db, table.name) ?? [] as col (col.name)}
                              <li
                                class="flex items-baseline gap-2 whitespace-nowrap px-2 py-1 text-xs text-muted"
                                title="{col.name} {col.dataType}"
                              >
                                <span class="text-fg">{col.name}</span>
                                <span class="truncate font-mono text-faint">{col.dataType}</span>
                                {#if col.key}
                                  <span class="font-mono text-faint">{col.key}</span>
                                {/if}
                                {#if !col.nullable}
                                  <span class="font-mono text-faint">NOT NULL</span>
                                {/if}
                              </li>
                            {/each}
                          {/if}
                        </ul>
                      {/if}
                    </li>
                  {/each}
                {/if}
              </ul>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="px-2 py-1.5 text-xs text-faint">{$t('sql.notConnected')}</p>
    {/if}
  </div>
</div>
