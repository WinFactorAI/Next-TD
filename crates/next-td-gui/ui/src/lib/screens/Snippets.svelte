<script lang="ts">
  // Snippets selector screen (tech-gui.md §2, 2.2): list + search saved snippets,
  // add/edit/delete (round-tripping through `snippets.toml`), and run them on one or
  // more hosts with per-host results. CRUD orchestration refreshes the store from
  // disk after every mutation so it never drifts. Colour is reserved for state.
  // Synced SQL scripts (a db server's commands, `sqlscripts.toml`) list beside the
  // snippets under the same tabs: same server, same search box.
  import { onMount } from 'svelte';
  import { get } from 'svelte/store';
  import type { SnippetDto, SqlScriptDto } from '$lib/bindings';
  import { Surface, Chip, Icon, Button } from '$lib/theme';
  import {
    listSnippets,
    saveSnippet,
    deleteSnippet,
    executeSnippet,
    sqlDeleteScript
  } from '$lib/ipc/commands';
  import { snippets, beginRun, failPendingRun } from '$lib/stores/snippets';
  import { sqlScripts, refreshSqlScripts } from '$lib/stores/sqlScripts';
  import { apiServers } from '$lib/stores/apiServers';
  import { serverTabs, LOCAL_TAB } from '$lib/stores/serverTabs';
  import { lastError } from '$lib/stores/notifications';
  import {
    filterSnippets,
    filterSqlScripts,
    filterByOrigin,
    emptyForm,
    formFromSnippet
  } from './snippetForm';
  import SnippetEditor from './SnippetEditor.svelte';
  import SnippetRunner from './SnippetRunner.svelte';
  import SnippetResults from './SnippetResults.svelte';
  import Modal from '$lib/components/Modal.svelte';
  import { t, translate } from '$lib/i18n';

  type Dialog =
    | { kind: 'add' }
    | { kind: 'edit'; snippet: SnippetDto }
    | { kind: 'run'; snippet: SnippetDto }
    | { kind: 'delete'; snippet: SnippetDto }
    | { kind: 'delete-script'; script: SqlScriptDto };

  let query = $state('');
  let dialog = $state<Dialog | null>(null);
  // One tab per configured API server (plus All and Local), mirroring the
  // dashboard; search applies inside the tab.
  const serverIds = $derived($apiServers.map((s) => s.id));
  const activeTab = $derived(
    $serverTabs.snippets === '' ||
      $serverTabs.snippets === LOCAL_TAB ||
      serverIds.includes($serverTabs.snippets)
      ? $serverTabs.snippets
      : ''
  );
  const filtered = $derived(
    filterSnippets(filterByOrigin($snippets, activeTab, serverIds), query)
  );
  // The db-server twin of `filtered`: that tab's SQL scripts ride the same
  // origin filter and the same search box.
  const scriptRows = $derived(
    filterSqlScripts(filterByOrigin($sqlScripts, activeTab, serverIds), query)
  );

  const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

  async function refresh(): Promise<void> {
    try {
      snippets.set(await listSnippets());
    } catch (e) {
      lastError.set(message(e));
    }
    // Scripts fail on their own: one store's load error must not cost the
    // other its list.
    try {
      await refreshSqlScripts();
    } catch (e) {
      lastError.set(message(e));
    }
  }

  onMount(refresh);

  // Persist add/edit, then re-read from disk. Throws propagate to the editor so a
  // failed save surfaces inline and keeps the form open.
  async function submit(snippet: SnippetDto, previousName: string | undefined): Promise<void> {
    // `name` is the snippet's key on disk (§4.2). Refuse to clobber a *different*
    // snippet that already owns this name; an in-place edit (name unchanged) is fine.
    if (get(snippets).some((s) => s.name === snippet.name && s.name !== previousName)) {
      throw new Error(translate('snippets.duplicate', { name: snippet.name }));
    }
    // Save the new entry before dropping the old name on a rename: a mid-way failure
    // then leaves a recoverable duplicate, never a lost snippet.
    await saveSnippet(snippet);
    if (previousName && previousName !== snippet.name) await deleteSnippet(previousName);
    snippets.set(await listSnippets());
    dialog = null;
  }

  async function confirmDelete(name: string): Promise<void> {
    try {
      await deleteSnippet(name);
      snippets.set(await listSnippets());
    } catch (e) {
      lastError.set(message(e));
    }
    dialog = null;
  }

  async function confirmDeleteScript(name: string): Promise<void> {
    try {
      await sqlDeleteScript(name);
      await refreshSqlScripts();
    } catch (e) {
      lastError.set(message(e));
    }
    dialog = null;
  }

  // The copy button's success flash — the same affordance level as SqlResults'
  // cell copy: report for a beat, and a failure surfaces through the status
  // toast instead of dying silently.
  let copiedScript = $state<string | null>(null);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;

  function copyScript(script: SqlScriptDto): void {
    navigator.clipboard
      .writeText(script.content)
      .then(() => {
        copiedScript = script.name;
        if (copiedTimer !== undefined) clearTimeout(copiedTimer);
        copiedTimer = setTimeout(() => (copiedScript = null), 1200);
      })
      .catch((err) =>
        lastError.set(
          translate('sql.copyFailed', {
            reason: err instanceof Error ? err.message : String(err)
          })
        )
      );
  }

  async function execute(
    snippet: SnippetDto,
    hostNames: string[],
    params: Record<string, string>
  ): Promise<void> {
    dialog = null;
    beginRun(snippet.name, hostNames);
    try {
      await executeSnippet(snippet.name, hostNames, params);
    } catch (e) {
      // The command itself failed (snippet gone, no resolvable hosts): no per-host
      // results will arrive, so fail the still-pending entries rather than leave the
      // panel stuck on "Running…".
      const msg = message(e);
      lastError.set(msg);
      failPendingRun(msg);
    }
  }

  const search =
    'w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none ' +
    'focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint';
  const pill =
    'inline-flex items-center gap-1.5 rounded-full border border-default px-2.5 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  // The server tab bar's segments — the same recipe Settings and the dashboard use.
  const seg =
    'rounded-lg px-3 py-1.5 text-sm transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const segState = (active: boolean): string =>
    active ? 'bg-accent text-accent-fg' : 'text-muted hover:bg-surface hover:text-fg';
  const iconBtn =
    'grid h-8 w-8 place-items-center rounded-lg text-muted transition hover:bg-surface-inset ' +
    'hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
</script>

<section class="flex h-full flex-col px-6 pb-6 pt-3">
  <div class="mb-5 flex items-center gap-3">
    <h1 class="text-lg font-semibold tracking-tight">{$t('sidebar.snippets')}</h1>
    <div class="ml-auto w-full max-w-xs">
      <input
        bind:value={query}
        class={search}
        placeholder={$t('snippets.search')}
        aria-label={$t('snippets.search')}
      />
    </div>
    <button type="button" class={pill} onclick={() => (dialog = { kind: 'add' })}>
      <Icon name="plus" size={13} />
      {$t('snippets.new')}
    </button>
  </div>

  <!-- One tab per configured API server, mirroring the dashboard's. -->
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
        onclick={() => serverTabs.set('snippets', '')}
      >
        {$t('tabs.all')}
      </button>
      <button
        type="button"
        class="{seg} {segState(activeTab === LOCAL_TAB)}"
        role="tab"
        aria-selected={activeTab === LOCAL_TAB}
        onclick={() => serverTabs.set('snippets', LOCAL_TAB)}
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
          onclick={() => serverTabs.set('snippets', server.id)}
        >
          {server.name}
        </button>
      {/each}
    </div>
  {/if}

  {#if filtered.length === 0 && scriptRows.length === 0}
    <div class="flex flex-1 flex-col items-center justify-center gap-2 text-center">
      {#if $snippets.length === 0 && $sqlScripts.length === 0}
        <p class="font-medium">{$t('snippets.empty.title')}</p>
        <p class="text-sm text-muted">{$t('snippets.empty.hint')}</p>
        <button type="button" class="{pill} mt-2" onclick={() => (dialog = { kind: 'add' })}>
          <Icon name="plus" size={13} />
          {$t('snippets.new')}
        </button>
      {:else if query.trim() === '' && serverIds.includes(activeTab)}
        <p class="text-sm text-muted">{$t('snippets.emptyServer.hint')}</p>
      {:else}
        <p class="text-sm text-muted">{$t('snippets.noMatch', { query })}</p>
      {/if}
    </div>
  {:else}
    <!-- Keyed by position: the core never dedups snippet names or tags, so a value
         key could throw each_key_duplicate and blank the whole screen. -->
    <ul class="min-h-0 flex-1 space-y-2 overflow-y-auto">
      {#each filtered as snippet, i (i)}
        <li>
          <Surface class="flex items-center gap-4 p-4">
            <div class="min-w-0 flex-1">
              <div class="flex flex-wrap items-center gap-2">
                <span class="truncate font-medium" title={snippet.name}>{snippet.name}</span>
                <Chip>
                  {snippet.scope === 'host' && snippet.host
                    ? $t('snippets.scopeHost', { host: snippet.host })
                    : $t('snippets.scopeGlobal')}
                </Chip>
                {#each snippet.tags ?? [] as tag, t (t)}
                  <Chip variant="outline">{tag}</Chip>
                {/each}
              </div>
              <div class="mt-1 truncate font-mono text-xs text-muted" title={snippet.command}>
                {snippet.command}
              </div>
            </div>
            <div class="flex shrink-0 items-center gap-1.5">
              <button
                type="button"
                class={pill}
                title={$t('snippets.runAria', { name: snippet.name })}
                aria-label={$t('snippets.runAria', { name: snippet.name })}
                onclick={() => (dialog = { kind: 'run', snippet })}
              >
                <Icon name="play" size={12} />
                {$t('snippets.run')}
              </button>
              <button
                type="button"
                class={iconBtn}
                title={$t('snippets.editAria', { name: snippet.name })}
                aria-label={$t('snippets.editAria', { name: snippet.name })}
                onclick={() => (dialog = { kind: 'edit', snippet })}
              >
                <Icon name="edit" size={15} />
              </button>
              <button
                type="button"
                class={iconBtn}
                title={$t('snippets.deleteAria', { name: snippet.name })}
                aria-label={$t('snippets.deleteAria', { name: snippet.name })}
                onclick={() => (dialog = { kind: 'delete', snippet })}
              >
                <Icon name="trash" size={15} />
              </button>
            </div>
          </Surface>
        </li>
      {/each}
      {#each scriptRows as script, i (`q-${i}`)}
        {@const serverName = $apiServers.find((s) => s.id === script.origin)?.name}
        <li>
          <Surface class="flex items-center gap-4 p-4">
            <div class="min-w-0 flex-1">
              <div class="flex flex-wrap items-center gap-2">
                <span class="truncate font-medium" title={script.name}>{script.name}</span>
                <Chip>{$t('snippets.sqlChip')}</Chip>
                {#if serverName}
                  <!-- The importing server, the same faint attribution the query
                       window's script dropdown shows. -->
                  <span class="text-xs text-faint">{serverName}</span>
                {/if}
              </div>
              <div class="mt-1 truncate font-mono text-xs text-muted" title={script.content}>
                {script.content}
              </div>
            </div>
            <div class="flex shrink-0 items-center gap-1.5">
              <!-- SQL is for the query draft, not the SSH runner: copy is the
                   action, there is no run/edit. -->
              <button
                type="button"
                class={pill}
                title={$t('snippets.copyAria', { name: script.name })}
                aria-label={$t('snippets.copyAria', { name: script.name })}
                onclick={() => copyScript(script)}
              >
                <Icon name={copiedScript === script.name ? 'check' : 'copy'} size={12} />
                {copiedScript === script.name ? $t('snippets.copied') : $t('snippets.copy')}
              </button>
              <button
                type="button"
                class={iconBtn}
                title={$t('snippets.deleteScriptAria', { name: script.name })}
                aria-label={$t('snippets.deleteScriptAria', { name: script.name })}
                onclick={() => (dialog = { kind: 'delete-script', script })}
              >
                <Icon name="trash" size={15} />
              </button>
            </div>
          </Surface>
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#if dialog?.kind === 'add'}
  <SnippetEditor mode="add" initial={emptyForm()} onSubmit={submit} onCancel={() => (dialog = null)} />
{:else if dialog?.kind === 'edit'}
  {@const snippet = dialog.snippet}
  <SnippetEditor
    mode="edit"
    initial={formFromSnippet(snippet)}
    previousName={snippet.name}
    onSubmit={(edited, previousName) =>
      // The form has no origin field: an edit keeps the server the snippet was
      // imported from, so it stays on its tab.
      submit({ ...edited, origin: snippet.origin }, previousName)}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'run'}
  {@const snippet = dialog.snippet}
  <SnippetRunner
    {snippet}
    onExecute={(hostNames, params) => execute(snippet, hostNames, params)}
    onCancel={() => (dialog = null)}
  />
{:else if dialog?.kind === 'delete'}
  {@const snippet = dialog.snippet}
  <Modal label={$t('snippets.deleteTitle')} onClose={() => (dialog = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('snippets.deleteTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('snippets.deleteConfirm.pre', { name: snippet.name })}
        <span class="font-mono">snippets.toml</span>{$t('snippets.deleteConfirm.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (dialog = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => confirmDelete(snippet.name)}>
          {$t('common.delete')}
        </Button>
      </div>
    </div>
  </Modal>
{:else if dialog?.kind === 'delete-script'}
  {@const script = dialog.script}
  <!-- Same sentence as the snippet delete, naming the other file. -->
  <Modal label={$t('snippets.deleteScriptTitle')} onClose={() => (dialog = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('snippets.deleteScriptTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('snippets.deleteConfirm.pre', { name: script.name })}
        <span class="font-mono">sqlscripts.toml</span>{$t('snippets.deleteConfirm.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (dialog = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={() => confirmDeleteScript(script.name)}>
          {$t('common.delete')}
        </Button>
      </div>
    </div>
  </Modal>
{/if}

<SnippetResults />
