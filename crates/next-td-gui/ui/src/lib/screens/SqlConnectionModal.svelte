<script lang="ts">
  // The SQL connection editor (add or edit), built to the SnippetEditor's
  // dialog anatomy: header, scrollable padded body, footer — so it reads as
  // the same window language as every other dialog in the app. "Test"
  // connects with the form's own values and reports the server version. The
  // password field starts blank on an edit — blank means "keep the stored one"
  // (sql.passwordKeep), so a round-trip through the form never erases it.
  import Modal from '$lib/components/Modal.svelte';
  import Select from '$lib/components/Select.svelte';
  import { Button, Icon } from '$lib/theme';
  import { sqlTestConnection } from '$lib/ipc/commands';
  import { t } from '$lib/i18n';
  import type { SqlConnectionDto, SqlConnectionInputDto, SqlKindDto } from '$lib/bindings';

  let {
    connection,
    onSubmit,
    onCancel
  }: {
    /** The saved connection being edited, or null for a new one. */
    connection: SqlConnectionDto | null;
    onSubmit: (input: SqlConnectionInputDto) => Promise<void>;
    onCancel: () => void;
  } = $props();

  const defaults = () => ({
    name: '',
    kind: 'mySql' as SqlKindDto,
    host: '',
    port: 3306,
    username: 'root',
    defaultDb: '',
    // Comma-separated like the host editor's tags field (`hostForm`'s twin).
    tags: ''
  });

  // Seeded once from `connection`; the modal is remounted per open (the dialog
  // state in SqlClient changes), so the prop never changes under a live instance.
  // svelte-ignore state_referenced_locally
  let form = $state(
    connection
      ? {
          name: connection.name,
          kind: connection.kind,
          host: connection.host,
          port: connection.port,
          username: connection.username,
          defaultDb: connection.defaultDb ?? '',
          tags: connection.tags.join(', ')
        }
      : defaults()
  );
  let password = $state('');
  let error = $state('');
  let busy = $state(false);
  let testing = $state(false);
  let testResult = $state('');

  function input(): SqlConnectionInputDto {
    return {
      id: connection?.id ?? null,
      name: form.name,
      kind: form.kind,
      host: form.host,
      port: form.port,
      username: form.username,
      password: password || null,
      defaultDb: form.defaultDb.trim() || null,
      tags: form.tags
        .split(',')
        .map((t) => t.trim())
        .filter(Boolean)
    };
  }

  async function test(): Promise<void> {
    testing = true;
    testResult = '';
    error = '';
    try {
      const version = await sqlTestConnection(input());
      testResult = $t('sql.testOk', { version });
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      testing = false;
    }
  }

  async function submit(): Promise<void> {
    busy = true;
    error = '';
    try {
      await onSubmit(input());
    } catch (e) {
      // Keeps the form open with what went wrong — the SnippetEditor contract.
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  // Port defaults follow the type so a switch is one less thing to fix by hand.
  function onKindChange(kind: SqlKindDto): void {
    form.kind = kind;
    form.port = kind === 'mySql' ? 3306 : 5432;
    if (kind === 'postgres' && form.username === 'root') form.username = 'postgres';
  }

  // The SnippetEditor's field language: inset fill, no border, ring on focus.
  const field =
    'w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none ' +
    'focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint';
  const label = 'block space-y-1 text-xs font-medium text-muted';
</script>

<Modal
  label={connection ? $t('sql.editConnection') : $t('sql.newConnection')}
  onClose={onCancel}
>
  <form
    class="flex min-h-0 flex-col"
    onsubmit={(e) => {
      e.preventDefault();
      if (!busy) void submit();
    }}
  >
    <header class="border-b border-default px-5 py-3.5">
      <h2 class="text-sm font-semibold">
        {connection ? $t('sql.editConnection') : $t('sql.newConnection')}
      </h2>
    </header>

    <div class="min-h-0 flex-1 space-y-3.5 overflow-y-auto px-5 py-4">
      <label class={label}>
        <span>{$t('common.name')}</span>
        <input bind:value={form.name} class={field} placeholder="local mysql" />
      </label>

      <div class="grid grid-cols-2 gap-3">
        <div class="space-y-1">
          <label class={label}>
            <span>{$t('sql.kind')}</span>
            <Select bind:value={form.kind} class={field} onchange={(e) => onKindChange(e.currentTarget.value as SqlKindDto)}>
              <option value="mySql">{$t('sql.kindMySql')}</option>
              <option value="postgres">{$t('sql.kindPostgres')}</option>
            </Select>
          </label>
        </div>
        <div class="space-y-1">
          <label class={label}>
            <span>{$t('sql.defaultDb')}</span>
            <input bind:value={form.defaultDb} class={field} placeholder="optional" />
          </label>
          <p class="text-[11px] text-faint">{$t('sql.defaultDb.hint')}</p>
        </div>
      </div>

      <div class="grid grid-cols-[1fr_7rem] gap-3">
        <label class={label}>
          <span>{$t('sql.host')}</span>
          <input bind:value={form.host} class={field} placeholder="127.0.0.1" />
        </label>
        <label class={label}>
          <span>{$t('sql.port')}</span>
          <input type="number" bind:value={form.port} class={field} min="1" max="65535" />
        </label>
      </div>

      <div class="grid grid-cols-2 gap-3">
        <label class={label}>
          <span>{$t('sql.username')}</span>
          <input bind:value={form.username} class={field} placeholder="root" />
        </label>
        <label class={label}>
          <span>{$t('sql.password')}</span>
          <input
            type="password"
            bind:value={password}
            class={field}
            placeholder={connection ? $t('sql.passwordKeep') : ''}
            autocomplete="new-password"
          />
        </label>
      </div>

      <div class="space-y-1">
        <label class={label}>
          <span>{$t('common.tags')}</span>
          <input bind:value={form.tags} class={field} placeholder="ops, deploy" />
        </label>
        <p class="text-[11px] text-faint">{$t('sql.tagsHint')}</p>
      </div>

      {#if testResult}
        <p class="flex items-center gap-2 text-xs text-status-ok">
          <Icon name="check" size={14} />{testResult}
        </p>
      {/if}
      {#if error}
        <p class="break-all text-xs text-status-crit" role="alert">{error}</p>
      {/if}
    </div>

    <footer class="flex items-center gap-2 border-t border-default px-5 py-3">
      <Button variant="ghost" disabled={testing || busy} onclick={() => void test()}>
        <Icon name="sync" size={14} />
        {testing ? $t('sql.testing') : $t('sql.test')}
      </Button>
      <div class="ml-auto flex justify-end gap-2">
        <Button variant="ghost" disabled={busy} onclick={onCancel}>{$t('common.cancel')}</Button>
        <Button variant="primary" type="submit" disabled={busy || testing}>
          {$t('common.save')}
        </Button>
      </div>
    </footer>
  </form>
</Modal>
