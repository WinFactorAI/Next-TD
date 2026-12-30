<script lang="ts">
  // The SQL session's left rail, next-dbm's TableTreePanel in miniature: the
  // live connection's lazy metadata tree (database → tables/views → columns),
  // each level fetched once and cached by the owning session view. The tree is
  // browse-only; the toolbar's database select does `USE` — but clicking a
  // database row selects it too, the gesture a user expects from a tree.
  import { Icon } from '$lib/theme';
  import { t } from '$lib/i18n';
  import type { SqlColumnDto, SqlTableDto } from '$lib/bindings';
  import { tableKey } from '$lib/stores/sqlClient';

  let {
    connected,
    databases,
    selectedDatabase,
    tablesByDb,
    columnsByTable,
    loadingDb,
    loadingTable,
    onToggleDb,
    onToggleTable,
    onSelectDb
  }: {
    connected: boolean;
    databases: string[];
    selectedDatabase: string | null;
    tablesByDb: Record<string, SqlTableDto[]>;
    columnsByTable: Record<string, SqlColumnDto[]>;
    /** The tree's in-flight node, if any ('db' name or table key). */
    loadingDb: string | null;
    loadingTable: string | null;
    onToggleDb: (db: string) => void;
    onToggleTable: (db: string, table: string) => void;
    onSelectDb: (db: string) => void;
  } = $props();

  // Which tree nodes are open lives here (ephemeral UI); fetched data is cached
  // in the session view, so re-opening is instant and survives remounts.
  let openDbs = $state<string[]>([]);
  let openTables = $state<string[]>([]);
  let filter = $state('');

  const expanded = (db: string) => openDbs.includes(db);
  const tableExpanded = (db: string, table: string) => openTables.includes(`${db}\u0000${table}`);

  function toggleDb(db: string): void {
    onToggleDb(db);
    // Select-on-expand: opening a database also makes it the session's default,
    // the way double-clicking a folder in a file pane navigates into it.
    if (!expanded(db)) onSelectDb(db);
    openDbs = expanded(db) ? openDbs.filter((d) => d !== db) : [...openDbs, db];
  }

  function toggleTable(db: string, table: string): void {
    const key = `${db}\u0000${table}`;
    openTables = tableExpanded(db, table)
      ? openTables.filter((k) => k !== key)
      : [...openTables, key];
    onToggleTable(db, table);
  }

  function getTables(db: string) {
    return tablesByDb[db] ?? null;
  }
  function getColumns(db: string, table: string) {
    return columnsByTable[tableKey(db, table)] ?? null;
  }

  // The filter applies across both tree levels: a fragment matching a table
  // keeps its database visible even when the fragment misses the name above it.
  const needle = $derived(filter.trim().toLowerCase());
  const shownDbs = $derived(
    !needle
      ? databases
      : databases.filter(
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
  <div class="flex min-h-0 flex-1 flex-col p-2">
    {#if connected}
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
              class="{rowHover} {selectedDatabase === db
                ? 'bg-accent text-accent-fg'
                : 'text-fg hover:bg-surface-inset'} focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              onclick={() => toggleDb(db)}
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
                        onclick={() => toggleTable(db, table.name)}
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
      <p class="px-2 py-1.5 text-xs text-faint">{$t('sql.loading')}</p>
    {/if}
  </div>
</div>
