<script lang="ts">
  // The SQL screen's bottom pane: one tab per executed statement (next-dbm's
  // multi-result model), a sticky-header grid for result sets, the affected
  // count for commands, and the statement + error for failures. Colour stays
  // reserved for state: an error tab's accent is the only chromatic element.
  import { Icon, statusToken } from '$lib/theme';
  import { t } from '$lib/i18n';
  import {
    closeResult as closeResultPure,
    sqlActiveResult,
    sqlResults,
    type SqlStatementResult
  } from '$lib/stores/sqlClient';

  const tabs = $derived($sqlResults);
  const active = $derived(tabs.find((r) => r.id === $sqlActiveResult) ?? null);

  function activate(id: number): void {
    sqlActiveResult.set(id);
  }

  function close(id: number): void {
    const { list, fallbackActive } = closeResultPure($sqlResults, id);
    sqlResults.set(list);
    if ($sqlActiveResult === id || !list.some((r) => r.id === $sqlActiveResult)) {
      sqlActiveResult.set(fallbackActive);
    }
  }

  // Plural pick per the i18n module's plain-sibling convention.
  const rowsLabel = (n: number): string => $t(n === 1 ? 'sql.rows_one' : 'sql.rows_other', { count: n });
  const affectedLabel = (n: number): string =>
    $t(n === 1 ? 'sql.rowsAffected_one' : 'sql.rowsAffected_other', { count: n });

  /** Cell text capped hard: a 1 MB BLOB must not enter the DOM verbatim. */
  const MAX_CELL = 256;
  function cellText(value: string | null): string {
    if (value === null) return 'NULL';
    return value.length > MAX_CELL ? `${value.slice(0, MAX_CELL)}…` : value;
  }
</script>

<div class="flex h-full min-h-0 flex-col border-t border-default bg-surface">
  {#if tabs.length === 0}
    <p class="flex flex-1 items-center justify-center text-sm text-faint">{$t('sql.empty')}</p>
  {:else}
    <!-- Tab strip: title + one close per tab, the active one raised. -->
    <div class="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-default px-2 py-1.5">
      {#each tabs as tab, i (tab.id)}
        <button
          type="button"
          class="group flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-xs transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {tab.id ===
          $sqlActiveResult
            ? 'bg-surface-inset text-fg'
            : 'text-muted hover:bg-surface-inset hover:text-fg'}"
          onclick={() => activate(tab.id)}
        >
          {#if tab.status === 'error'}
            <span class="h-1.5 w-1.5 rounded-full" style="background: {statusToken('crit')}"></span>
          {/if}
          <span class="max-w-40 truncate">{$t('sql.resultTab', { n: i + 1 })}</span>
          <span
            class="rounded p-0.5 text-faint opacity-0 transition hover:text-fg group-hover:opacity-100 focus-visible:opacity-100"
            role="button"
            tabindex="-1"
            aria-label="close"
            onclick={(e) => {
              e.stopPropagation();
              close(tab.id);
            }}
            onkeydown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.stopPropagation();
                close(tab.id);
              }
            }}
          >
            <Icon name="close" size={11} />
          </span>
        </button>
      {/each}
    </div>

    {@const tab = active}
    {#if tab}
      {#if tab.status === 'error'}
        <div class="flex min-h-0 flex-1 flex-col gap-2 overflow-auto p-4">
          <pre class="whitespace-pre-wrap break-all font-mono text-xs text-muted">{tab.sql}</pre>
          <p class="font-mono text-sm" style="color: {statusToken('crit')}" role="alert">{tab.error}</p>
        </div>
      {:else if tab.columns.length > 0}
        <div class="min-h-0 flex-1 overflow-auto">
          <table class="w-full border-collapse text-left font-mono text-xs">
            <thead class="sticky top-0 z-10 bg-surface-inset">
              <tr>
                <th class="border-b border-default px-2 py-1.5 text-right font-medium text-faint">#</th>
                {#each tab.columns as col, i (i)}
                  <th class="border-b border-default px-2 py-1.5 font-semibold text-fg" title={col}>
                    {col}
                  </th>
                {/each}
              </tr>
            </thead>
            <tbody>
              {#each tab.rows as row, r (r)}
                <tr class="hover:bg-surface-inset">
                  <td class="border-b border-default px-2 py-1 text-right text-faint">{r + 1}</td>
                  {#each row as cell, c (c)}
                    <td
                      class="max-w-96 truncate border-b border-default px-2 py-1 whitespace-nowrap {cell ===
                      null
                        ? 'text-faint italic'
                        : 'text-fg'}"
                      title={cellText(cell)}
                    >
                      {cellText(cell)}
                    </td>
                  {/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="flex flex-1 items-center justify-center text-sm text-muted">✓</p>
      {/if}

      <!-- Status strip: what ran, what it did, how long. -->
      <div class="flex shrink-0 items-center gap-3 border-t border-default px-3 py-1.5 text-xs text-faint">
        {#if tab.columns.length > 0}
          <span>{rowsLabel(tab.rows.length)}</span>
        {:else if tab.rowsAffected !== null && tab.status === 'ok'}
          <span>{affectedLabel(tab.rowsAffected)}</span>
        {/if}
        <span>{$t('sql.duration', { n: tab.durationMs })}</span>
        {#if tab.truncated}
          <span style="color: {statusToken('warn')}">
            {$t('sql.rowsTruncated', { count: tab.rows.length })}
          </span>
        {/if}
      </div>
    {/if}
  {/if}
</div>
