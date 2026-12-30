<script lang="ts">
  // Minimal settings (tech-gui.md §4.3): the light/dark theme mirrored from the sidebar
  // (§5.1), the metric auto-refresh interval and the tray (tauri-plugin-store UI prefs),
  // and the update preferences (`check_on_startup`) + a manual update check. Update prefs
  // persist to the shared config via `save_update_config`; the rest are frontend prefs.
  import { onMount, tick } from 'svelte';
  import type { UpdateConfigDto } from '$lib/bindings';
  import { Surface, Icon, Button } from '$lib/theme';
  import Modal from '$lib/components/Modal.svelte';
  import { theme } from '$lib/stores/theme';
  import { locale } from '$lib/stores/locale';
  import { t, translate, type MessageKey } from '$lib/i18n';
  import Select from '$lib/components/Select.svelte';
  import { streamerMode } from '$lib/stores/streamer';
  import { refreshInterval, REFRESH_OPTIONS } from '$lib/stores/settings';
  import { traySupport, trayBehavior } from '$lib/stores/tray';
  import { confirmQuit } from '$lib/stores/quit';
  import { isMac } from '$lib/platform';
  import { offerUpdate } from '$lib/stores/update';
  import { lastError } from '$lib/stores/notifications';
  import { autostart, hydrateAutostart, toggleAutostart } from '$lib/stores/autostart';
  import { checkUpdate, loadUpdateConfig, saveUpdateConfig, testApiServer } from '$lib/ipc/commands';
  import { installedVersion } from '$lib/ipc/appInfo';
  import { apiServers, type ApiServerEntry, type ApiServerKind } from '$lib/stores/apiServers';
  import {
    terminalPrefs,
    FONT_PRESETS,
    FONT_SIZES,
    SCHEME_IDS,
    type TerminalScheme
  } from '$lib/stores/terminalPrefs';
  import {
    sqlEditorPrefs,
    SQL_EDITOR_SCHEMES,
    type SqlEditorScheme
  } from '$lib/stores/sqlEditorPrefs';
  import { sessionRestore } from '$lib/stores/sessionRestore';
  import ApiImportDialog from '$lib/components/ApiImportDialog.svelte';

  // --- API servers (asset/command import sources) ---------------------------------------
  // One add/edit form at a time; per-row token test state; the import dialog for
  // one server at a time.
  type ServerDialog = { kind: 'add' } | { kind: 'edit'; server: ApiServerEntry };
  let serverDialog = $state<ServerDialog | null>(null);
  let importServer = $state<ApiServerEntry | null>(null);

  // --- API-server row reorder ---------------------------------------------------------
  // The grip initiates a pointer-captured drag; the pointer's row becomes the
  // drop target (drawn as an accent line above it), and the pointer-up commits
  // one `apiServers.move`. The order is the dashboard's and snippets' server
  // tab order. Clicks never reorder — only the grip can start one.
  let drag = $state<{ id: string; fromIndex: number; toIndex: number } | null>(null);
  let serverListEl = $state<HTMLDivElement>();
  // Screen-reader notice of where a move landed (drag or keyboard).
  let announcement = $state('');

  const serverRows = (): HTMLElement[] =>
    serverListEl ? [...serverListEl.querySelectorAll<HTMLElement>('[data-server-row]')] : [];

  function startRowDrag(e: PointerEvent, id: string, index: number): void {
    if (e.button !== 0 || !serverListEl) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    drag = { id, fromIndex: index, toIndex: index };
    const rowAt = (y: number): number => {
      const rows = serverRows();
      return rows.findIndex((row) => {
        const r = row.getBoundingClientRect();
        return y >= r.top && y <= r.bottom;
      });
    };
    const move = (ev: PointerEvent) => {
      const target = rowAt(ev.clientY);
      if (drag && target !== -1 && target !== drag.toIndex) {
        drag = { ...drag, toIndex: target };
      }
    };
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      if (drag && drag.toIndex !== drag.fromIndex) {
        apiServers.move(drag.id, drag.toIndex);
        announce(drag.id, drag.toIndex);
      }
      drag = null;
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  // Keyboard reorder on the grip (ArrowUp/Down, Home/End); focus follows the
  // row to its new place. The keys map to the target index directly.
  async function gripKey(e: KeyboardEvent, id: string, index: number): Promise<void> {
    const last = $apiServers.length - 1;
    const keys: Record<string, number> = {
      ArrowUp: index - 1,
      ArrowDown: index + 1,
      Home: 0,
      End: last
    };
    const to = keys[e.key];
    if (to === undefined || drag) return;
    e.preventDefault();
    if (to < 0 || to > last || to === index) return;
    apiServers.move(id, to);
    announce(id, to);
    await tick();
    serverListEl?.querySelectorAll<HTMLElement>('[data-server-grip]')[to]?.focus();
  }

  function announce(id: string, toIndex: number): void {
    const server = $apiServers.find((s) => s.id === id);
    if (!server) return;
    announcement = translate('settings.apiServers.movedTo', {
      name: server.name,
      position: toIndex + 1,
      total: $apiServers.length
    });
  }
  // The SQL editor's scheme trio reuses the terminal's label wording.
  const SQL_EDITOR_SCHEME_LABELS: Record<SqlEditorScheme, MessageKey> = {
    follow: 'terminal.scheme.follow',
    dark: 'terminal.scheme.dark',
    light: 'terminal.scheme.light'
  };

  // Typed key map: template-literal keys lose the MessageKey typing.
  const GLOBAL_SCHEME_LABELS: Record<TerminalScheme, MessageKey> = {
    follow: 'terminal.scheme.follow',
    dark: 'terminal.scheme.dark',
    light: 'terminal.scheme.light',
    'solarized-dark': 'terminal.scheme.solarizedDark',
    'solarized-light': 'terminal.scheme.solarizedLight',
    'gruvbox-dark': 'terminal.scheme.gruvboxDark',
    dracula: 'terminal.scheme.dracula',
    nord: 'terminal.scheme.nord',
    'tokyo-night': 'terminal.scheme.tokyoNight'
  };

  type TestState =
    | { kind: 'idle' }
    | { kind: 'testing' }
    | { kind: 'ok'; who: string }
    | { kind: 'failed'; message: string };
  let tests = $state<Record<string, TestState>>({});

  async function test(id: string): Promise<void> {
    const server = $apiServers.find((s) => s.id === id);
    if (!server) return;
    tests = { ...tests, [id]: { kind: 'testing' } };
    try {
      const ping = await testApiServer(server.url, server.token);
      const who = [ping.nickname, ping.username].filter(Boolean).join(' · ');
      tests = { ...tests, [id]: { kind: 'ok', who: who || '✓' } };
    } catch (e) {
      tests = { ...tests, [id]: { kind: 'failed', message: message(e) } };
    }
  }

  const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));
  const formatInterval = (secs: number): string => (secs < 60 ? `${secs}s` : `${secs / 60}m`);

  let updateConfig = $state<UpdateConfigDto | null>(null);
  let version = $state<string | null>(null);
  type CheckState =
    | { kind: 'idle' }
    | { kind: 'checking' }
    | { kind: 'upToDate' }
    | { kind: 'available'; version: string }
    | { kind: 'error'; message: string };
  let check = $state<CheckState>({ kind: 'idle' });

  onMount(async () => {
    void hydrateAutostart();
    // Not awaited, so the update prefs never wait on it; a failed read leaves the row out.
    installedVersion().then((v) => (version = v), () => {});
    try {
      updateConfig = await loadUpdateConfig();
    } catch (e) {
      lastError.set(message(e));
    }
  });

  // Persist immediately; revert the optimistic flip if the write fails. Read-modify-write
  // fresh rather than from the mount-time cache: the update banner may have written a
  // `skipVersion` out-of-band, and `save_update_config` replaces the whole [update]
  // section — writing a stale copy would clobber that skip.
  async function toggleCheckOnStartup(): Promise<void> {
    if (!updateConfig) return;
    const previous = updateConfig;
    const desired = !previous.checkOnStartup;
    updateConfig = { ...previous, checkOnStartup: desired };
    try {
      const current = await loadUpdateConfig();
      const next = { ...current, checkOnStartup: desired };
      await saveUpdateConfig(next);
      updateConfig = next;
    } catch (e) {
      updateConfig = previous;
      lastError.set(message(e));
    }
  }

  async function checkNow(): Promise<void> {
    check = { kind: 'checking' };
    try {
      const info = await checkUpdate();
      if (info) {
        offerUpdate(info); // raise the banner too
        check = { kind: 'available', version: info.version };
      } else {
        check = { kind: 'upToDate' };
      }
    } catch (e) {
      check = { kind: 'error', message: message(e) };
    }
  }

  const seg =
    'rounded-lg px-3 py-1.5 text-sm transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const segState = (active: boolean): string =>
    active ? 'bg-accent text-accent-fg' : 'text-muted hover:bg-surface-inset hover:text-fg';
  // Small action pills, shared by the API-server rows.
  const pill =
    'inline-flex items-center gap-1.5 rounded-full border border-default px-2.5 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus disabled:opacity-50';
  const smallBtn =
    'inline-flex items-center gap-1 rounded-full border border-default px-2 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-50 disabled:hover:bg-transparent disabled:hover:text-muted disabled:hover:border-default';
  const field =
    'w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none ' +
    'focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint';

  // The add/edit form fields, seeded per open.
  let formName = $state('');
  let formUrl = $state('');
  let formToken = $state('');
  let formSecret = $state('');
  let formUser = $state('');
  let formKind = $state<ApiServerKind>('ssh');
  let formError = $state<string | null>(null);

  $effect(() => {
    const dialog = serverDialog;
    formError = null;
    if (dialog?.kind === 'edit') {
      formName = dialog.server.name;
      formUrl = dialog.server.url;
      formToken = dialog.server.token;
      formSecret = dialog.server.secretKey;
      formUser = dialog.server.defaultUser;
      formKind = dialog.server.kind;
    } else {
      formName = '';
      formUrl = '';
      formToken = '';
      formSecret = '';
      formUser = '';
      formKind = 'ssh';
    }
  });

  function saveServer(): void {
    const name = formName.trim();
    const url = formUrl.trim().replace(/\/+$/, '');
    const token = formToken.trim();
    if (!name || !url || !token) {
      formError = translate('settings.apiServers.formRequired');
      return;
    }
    if (!/^https?:\/\//.test(url)) {
      formError = translate('settings.apiServers.formUrl');
      return;
    }
    const entry = { name, url, token, defaultUser: formUser.trim(), secretKey: formSecret.trim(), kind: formKind };
    if (serverDialog?.kind === 'edit') apiServers.update(serverDialog.server.id, entry);
    else apiServers.add(entry);
    serverDialog = null;
  }
</script>

<section class="mx-auto min-h-full max-w-2xl p-6">
  <h1 class="mb-5 text-lg font-semibold tracking-tight">{$t('settings.title')}</h1>

  <div class="space-y-4">
    <!-- Appearance -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.appearance')}</h2>
      <div class="flex items-center justify-between gap-4">
        <div>
          <p class="text-sm">{$t('settings.appearance.language')}</p>
          <p class="text-xs text-muted">{$t('settings.appearance.language.hint')}</p>
        </div>
        <!-- Options stay in their own script whatever the current language is,
             so a user can always find their way back. -->
        <div class="flex gap-1 rounded-xl bg-surface-inset p-1">
          <button
            type="button"
            class="{seg} {segState($locale === 'en')}"
            aria-pressed={$locale === 'en'}
            onclick={() => locale.set('en')}
          >
            English
          </button>
          <button
            type="button"
            class="{seg} {segState($locale === 'zh-CN')}"
            aria-pressed={$locale === 'zh-CN'}
            onclick={() => locale.set('zh-CN')}
          >
            中文
          </button>
        </div>
      </div>
      <div class="mt-4 flex items-center justify-between gap-4 border-t border-default pt-4">
        <div>
          <p class="text-sm">{$t('settings.appearance.theme')}</p>
          <p class="text-xs text-muted">{$t('settings.appearance.theme.hint')}</p>
        </div>
        <div class="flex gap-1 rounded-xl bg-surface-inset p-1">
          <button
            type="button"
            class="{seg} {segState($theme === 'light')}"
            aria-pressed={$theme === 'light'}
            onclick={() => theme.set('light')}
          >
            <span class="flex items-center gap-1.5"><Icon name="sun" size={14} /> {$t('settings.appearance.theme.light')}</span>
          </button>
          <button
            type="button"
            class="{seg} {segState($theme === 'dark')}"
            aria-pressed={$theme === 'dark'}
            onclick={() => theme.set('dark')}
          >
            <span class="flex items-center gap-1.5"><Icon name="moon" size={14} /> {$t('settings.appearance.theme.dark')}</span>
          </button>
        </div>
      </div>
    </Surface>

    <!-- Privacy -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.privacy')}</h2>
      <div class="flex items-center justify-between gap-4">
        <div class="min-w-0">
          <p class="text-sm">{$t('settings.privacy.streamer')}</p>
          <p class="text-xs text-muted">
            {$t('settings.privacy.streamer.hint')}
          </p>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={$streamerMode}
          aria-label={$t('settings.privacy.streamer')}
          onclick={() => streamerMode.toggle()}
          class="relative h-6 w-11 shrink-0 rounded-full transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {$streamerMode
            ? 'bg-accent'
            : 'bg-surface-inset'}"
        >
          <span
            class="absolute top-0.5 h-5 w-5 rounded-full bg-surface shadow-soft transition-[left] {$streamerMode
              ? 'left-[1.375rem]'
              : 'left-0.5'}"
          ></span>
        </button>
      </div>
    </Surface>

    <!-- Dashboard -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.dashboard')}</h2>
      <div class="flex items-center justify-between gap-4">
        <div>
          <p class="text-sm">{$t('settings.dashboard.refresh')}</p>
          <p class="text-xs text-muted">{$t('settings.dashboard.refresh.hint')}</p>
        </div>
        <div class="flex flex-wrap justify-end gap-1 rounded-xl bg-surface-inset p-1">
          {#each REFRESH_OPTIONS as secs (secs)}
            <button
              type="button"
              class="{seg} tabular-nums {segState($refreshInterval === secs)}"
              aria-pressed={$refreshInterval === secs}
              onclick={() => refreshInterval.set(secs)}
            >
              {formatInterval(secs)}
            </button>
          {/each}
        </div>
      </div>
    </Surface>

    <!-- Terminal: font, size and colors, applied live to every open terminal. -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.terminal')}</h2>
      <div class="space-y-4">
        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.terminal.font')}</p>
          <div class="flex min-w-0 items-center gap-3">
            <span
              class="hidden truncate text-xs text-faint sm:block"
              style="font-family: {$terminalPrefs.fontFamily || FONT_PRESETS[0].css}"
            >Aa 常用 0O1l</span>
            <Select
              class="max-w-[11rem] rounded-lg bg-surface-inset px-2.5 py-1.5 text-sm text-fg outline-none
                focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('settings.terminal.font')}
              value={$terminalPrefs.fontFamily}
              onchange={(e) => terminalPrefs.setFontFamily(e.currentTarget.value)}
            >
              {#each FONT_PRESETS as preset (preset.value)}
                <option value={preset.value}>
                  {preset.value === '' ? $t('settings.terminal.fontSystem') : preset.value}
                </option>
              {/each}
            </Select>
          </div>
        </div>

        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.terminal.fontSize')}</p>
          <div class="flex flex-wrap justify-end gap-1 rounded-xl bg-surface-inset p-1">
            {#each FONT_SIZES as size (size)}
              <button
                type="button"
                class="{seg} tabular-nums {segState($terminalPrefs.fontSize === size)}"
                aria-pressed={$terminalPrefs.fontSize === size}
                onclick={() => terminalPrefs.setFontSize(size)}
              >
                {size}
              </button>
            {/each}
          </div>
        </div>

        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.terminal.colorScheme')}</p>
          <Select
            class="max-w-[11rem] rounded-lg bg-surface-inset px-2.5 py-1.5 text-sm text-fg outline-none
              focus-visible:ring-2 focus-visible:ring-focus"
            aria-label={$t('settings.terminal.colorScheme')}
            value={$terminalPrefs.colorScheme}
            onchange={(e) => terminalPrefs.setColorScheme(e.currentTarget.value as TerminalScheme)}
          >
            {#each SCHEME_IDS as id (id)}
              <option value={id}>{$t(GLOBAL_SCHEME_LABELS[id])}</option>
            {/each}
          </Select>
        </div>

        <p class="text-xs text-muted">{$t('settings.terminal.hint')}</p>
      </div>
    </Surface>

    <!-- SQL editor: font, size and contrast, applied live to the query editor. -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.sqlEditor')}</h2>
      <div class="space-y-4">
        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.sqlEditor.font')}</p>
          <div class="flex min-w-0 items-center gap-3">
            <span
              class="hidden truncate text-xs text-faint sm:block"
              style="font-family: {$sqlEditorPrefs.fontFamily || FONT_PRESETS[0].css}"
            >Aa 常用 0O1l</span>
            <Select
              class="max-w-[11rem] rounded-lg bg-surface-inset px-2.5 py-1.5 text-sm text-fg outline-none
                focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('settings.sqlEditor.font')}
              value={$sqlEditorPrefs.fontFamily}
              onchange={(e) => sqlEditorPrefs.setFontFamily(e.currentTarget.value)}
            >
              {#each FONT_PRESETS as preset (preset.value)}
                <option value={preset.value}>
                  {preset.value === '' ? $t('settings.terminal.fontSystem') : preset.value}
                </option>
              {/each}
            </Select>
          </div>
        </div>

        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.sqlEditor.fontSize')}</p>
          <div class="flex flex-wrap justify-end gap-1 rounded-xl bg-surface-inset p-1">
            {#each FONT_SIZES as size (size)}
              <button
                type="button"
                class="{seg} tabular-nums {segState($sqlEditorPrefs.fontSize === size)}"
                aria-pressed={$sqlEditorPrefs.fontSize === size}
                onclick={() => sqlEditorPrefs.setFontSize(size)}
              >
                {size}
              </button>
            {/each}
          </div>
        </div>

        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.sqlEditor.colorScheme')}</p>
          <Select
            class="max-w-[11rem] rounded-lg bg-surface-inset px-2.5 py-1.5 text-sm text-fg outline-none
              focus-visible:ring-2 focus-visible:ring-focus"
            aria-label={$t('settings.sqlEditor.colorScheme')}
            value={$sqlEditorPrefs.colorScheme}
            onchange={(e) => sqlEditorPrefs.setColorScheme(e.currentTarget.value as SqlEditorScheme)}
          >
            {#each SQL_EDITOR_SCHEMES as id (id)}
              <option value={id}>{$t(SQL_EDITOR_SCHEME_LABELS[id])}</option>
            {/each}
          </Select>
        </div>

        <p class="text-xs text-muted">{$t('settings.sqlEditor.hint')}</p>
      </div>
    </Surface>

    <!-- API servers: asset/command import sources. Each row can test its token
         and open the import dialog; nothing is pulled until the user asks. The
         rows reorder by grip, and the order is the dashboard's and snippets'
         server tab order. -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.apiServers')}</h2>
      <div bind:this={serverListEl} class="space-y-3">
        {#if $apiServers.length === 0}
          <p class="text-xs text-muted">{$t('settings.apiServers.empty')}</p>
        {:else}
          {#each $apiServers as server, index (server.id)}
            <div
              class="relative rounded-xl border border-default p-3 {drag?.id === server.id ? 'opacity-40' : ''}"
              data-server-row
            >
              {#if drag && drag.toIndex === index && drag.fromIndex !== index}
                <span class="absolute -top-0.5 left-1 right-1 z-10 h-0.5 rounded bg-accent"></span>
              {/if}
              <div class="flex min-w-0 items-center gap-2">
                <button
                  type="button"
                  data-server-grip
                  class="shrink-0 cursor-grab touch-none rounded-full p-1 text-faint opacity-40 transition
                    hover:bg-surface-inset hover:text-fg hover:opacity-100
                    focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus
                    active:cursor-grabbing"
                  title={$t('settings.apiServers.reorderAria', { name: server.name })}
                  aria-label={$t('settings.apiServers.reorderAria', { name: server.name })}
                  onpointerdown={(e) => startRowDrag(e, server.id, index)}
                  onkeydown={(e) => void gripKey(e, server.id, index)}
                >
                  <Icon name="grip" size={13} />
                </button>
                <div class="min-w-0 flex-1">
                  <p class="truncate text-sm">{server.name}</p>
                  <p class="truncate font-mono text-xs text-faint">{server.url}</p>
                </div>
                <button
                  type="button"
                  class={smallBtn}
                  disabled={tests[server.id]?.kind === 'testing'}
                  onclick={() => void test(server.id)}
                >
                  <Icon name="refresh" size={12} />
                  {$t('settings.apiServers.test')}
                </button>
                <button type="button" class={smallBtn} onclick={() => (importServer = server)}>
                  <Icon name="download" size={12} />
                  {$t('settings.apiServers.import')}
                </button>
                <button
                  type="button"
                  class={smallBtn}
                  title={$t('settings.apiServers.editAria', { name: server.name })}
                  aria-label={$t('settings.apiServers.editAria', { name: server.name })}
                  onclick={() => (serverDialog = { kind: 'edit', server })}
                >
                  <Icon name="edit" size={12} />
                </button>
                <button
                  type="button"
                  class={smallBtn}
                  title={$t('settings.apiServers.deleteAria', { name: server.name })}
                  aria-label={$t('settings.apiServers.deleteAria', { name: server.name })}
                  onclick={() => {
                    if (importServer?.id === server.id) importServer = null;
                    apiServers.remove(server.id);
                  }}
                >
                  <Icon name="trash" size={12} />
                </button>
              </div>
              {#if tests[server.id] && tests[server.id].kind !== 'idle'}
                {@const state = tests[server.id]}
                <p class="mt-2 text-xs {state.kind === 'failed' ? 'text-status-crit' : 'text-muted'}">
                  {#if state.kind === 'testing'}{$t('settings.apiServers.testing')}
                  {:else if state.kind === 'ok'}{$t('settings.apiServers.ok', { who: state.who })}
                  {:else if state.kind === 'failed'}{state.message}{/if}
                </p>
              {/if}
            </div>
          {/each}
        {/if}
        <button type="button" class={pill} onclick={() => (serverDialog = { kind: 'add' })}>
          <Icon name="plus" size={13} />
          {$t('settings.apiServers.add')}
        </button>
      </div>
    </Surface>

    <!-- Window: the tray keeps sessions and tunnels up with no window on screen. macOS
         has no minimize event to act on, and keeps minimized windows in the Dock. -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.window')}</h2>
      <div class="space-y-4">
        {@render traySwitch(
          $t('settings.window.autostart'),
          $t('settings.window.autostart.hint'),
          $autostart,
          true,
          () =>
            void toggleAutostart((reason) =>
              lastError.set(translate('settings.window.autostart.refused', { reason }))
            )
        )}
        {@render traySwitch(
          $t('settings.window.sessionRestore'),
          $t('settings.window.sessionRestore.hint'),
          $sessionRestore,
          true,
          () => sessionRestore.set(!$sessionRestore)
        )}
        {#if !isMac}
          {@render traySwitch(
            $t('settings.window.minimizeToTray'),
            $traySupport.available && !$traySupport.minimize
              ? $t('settings.window.minimizeToTray.wayland')
              : $t('settings.window.minimizeToTray.hint'),
            $trayBehavior.minimizeToTray && $traySupport.minimize,
            $traySupport.minimize,
            () => trayBehavior.update({ minimizeToTray: !$trayBehavior.minimizeToTray })
          )}
        {/if}
        {@render traySwitch(
          isMac ? $t('settings.window.closeToMenuBar') : $t('settings.window.closeToTray'),
          $t('settings.window.closeToTray.hint'),
          $trayBehavior.closeToTray && $traySupport.available,
          $traySupport.available,
          () => trayBehavior.update({ closeToTray: !$trayBehavior.closeToTray })
        )}
        {#if !$traySupport.available}
          <p class="text-xs text-status-warn">
            {$t('settings.window.noTray')}
          </p>
        {:else if $trayBehavior.minimizeToTray || $trayBehavior.closeToTray}
          <!-- Some desktops keep tray icons out of sight (GNOME without the AppIndicator
               extension, an overflow menu); a second launch always finds the window. -->
          <p class="text-xs text-muted">
            {$t('settings.window.trayHidden')}
          </p>
        {/if}
        {@render traySwitch(
          $t('settings.window.confirmQuit'),
          $t('settings.window.confirmQuit.hint'),
          $confirmQuit,
          true,
          () => confirmQuit.toggle()
        )}
      </div>
    </Surface>

    <!-- Updates -->
    <Surface class="p-5">
      <h2 class="mb-3 text-sm font-semibold">{$t('settings.updates')}</h2>
      <div class="space-y-4">
        <div class="flex items-center justify-between gap-4">
          <div>
            <p class="text-sm">{$t('settings.updates.checkOnStartup')}</p>
            <p class="text-xs text-muted">{$t('settings.updates.checkOnStartup.hint')}</p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={updateConfig?.checkOnStartup ?? false}
            aria-label={$t('settings.updates.checkOnStartup')}
            disabled={!updateConfig}
            onclick={toggleCheckOnStartup}
            class="relative h-6 w-11 shrink-0 rounded-full transition disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {updateConfig?.checkOnStartup
              ? 'bg-accent'
              : 'bg-surface-inset'}"
          >
            <span
              class="absolute top-0.5 h-5 w-5 rounded-full bg-surface shadow-soft transition-[left] {updateConfig?.checkOnStartup
                ? 'left-[1.375rem]'
                : 'left-0.5'}"
            ></span>
          </button>
        </div>

        <div class="flex items-center justify-between gap-4 border-t border-default pt-4">
          <div class="min-w-0">
            <p class="text-sm">{$t('settings.updates.manual')}</p>
            <p class="text-xs text-muted">
              {#if check.kind === 'checking'}{$t('settings.updates.manual.checking')}
              {:else if check.kind === 'upToDate'}{$t('settings.updates.manual.upToDate')}
              {:else if check.kind === 'available'}{$t('settings.updates.manual.available', { version: check.version })}
              {:else if check.kind === 'error'}{check.message}
              {:else}{$t('settings.updates.manual.idle')}
              {/if}
            </p>
          </div>
          <button
            type="button"
            class="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-strong px-4 py-1.5 text-sm text-fg transition hover:bg-accent hover:text-accent-fg disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
            disabled={check.kind === 'checking'}
            onclick={checkNow}
          >
            <Icon name="refresh" size={14} />
            {$t('settings.updates.checkNow')}
          </button>
        </div>
      </div>
    </Surface>

    <!-- About: selectable, so the version can be pasted into a bug report -->
    {#if version}
      <Surface class="p-5">
        <h2 class="mb-3 text-sm font-semibold">{$t('settings.about')}</h2>
        <div class="flex items-center justify-between gap-4">
          <p class="text-sm">{$t('settings.about.version')}</p>
          <p class="select-text text-sm tabular-nums text-muted">{version}</p>
        </div>
      </Surface>
    {/if}
  </div>

  <!-- Where a server-row move landed (drag or keyboard), for screen readers. -->
  <p class="sr-only" aria-live="polite">{announcement}</p>
</section>

{#if serverDialog}
  <Modal
    label={serverDialog.kind === 'add' ? $t('settings.apiServers.addTitle') : $t('settings.apiServers.editTitle')}
    onClose={() => (serverDialog = null)}
  >
    <form
      class="flex min-h-0 flex-col"
      onsubmit={(e) => {
        e.preventDefault();
        saveServer();
      }}
    >
      <header class="border-b border-default px-5 py-3.5">
        <h2 class="text-sm font-semibold">
          {serverDialog.kind === 'add' ? $t('settings.apiServers.addTitle') : $t('settings.apiServers.editTitle')}
        </h2>
      </header>
      <div class="space-y-3.5 px-5 py-4">
        <label class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.name')}</span>
          <input bind:value={formName} class={field} placeholder="ops-bastion" />
        </label>
        <!-- What the server serves — routes its synced commands: SSH shell for
             the snippet runner, or SQL for the query window's script library. -->
        <div class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.kind')}</span>
          <div class="flex gap-1 rounded-xl bg-surface-inset p-1">
            <button
              type="button"
              class="{seg} {segState(formKind === 'ssh')}"
              aria-pressed={formKind === 'ssh'}
              onclick={() => (formKind = 'ssh')}
            >
              {$t('settings.apiServers.kind.ssh')}
            </button>
            <button
              type="button"
              class="{seg} {segState(formKind === 'db')}"
              aria-pressed={formKind === 'db'}
              onclick={() => (formKind = 'db')}
            >
              {$t('settings.apiServers.kind.db')}
            </button>
          </div>
          <span class="block text-faint">{$t('settings.apiServers.kind.hint')}</span>
        </div>
        <label class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.url')}</span>
          <input bind:value={formUrl} class="{field} font-mono" placeholder="http://localhost:8088" />
        </label>
        <label class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.token')}</span>
          <input bind:value={formToken} type="password" class="{field} font-mono" placeholder="ntpat_…" autocomplete="off" />
        </label>
        <label class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.secretKey')}</span>
          <input bind:value={formSecret} type="password" class="{field} font-mono" autocomplete="off" />
          <span class="block text-faint">{$t('settings.apiServers.secretKey.hint')}</span>
        </label>
        <label class="block space-y-1 text-xs font-medium text-muted">
          <span>{$t('settings.apiServers.defaultUser')}</span>
          <input bind:value={formUser} class={field} placeholder="root" />
          <span class="block text-faint">{$t('settings.apiServers.defaultUser.hint')}</span>
        </label>
        {#if formError}
          <p class="text-xs text-status-crit">{formError}</p>
        {/if}
      </div>
      <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
        <Button variant="ghost" type="button" onclick={() => (serverDialog = null)}>
          {$t('common.cancel')}
        </Button>
        <Button variant="primary" type="submit">
          {serverDialog.kind === 'add' ? $t('settings.apiServers.add') : $t('common.save')}
        </Button>
      </footer>
    </form>
  </Modal>
{/if}

{#if importServer}
  <ApiImportDialog server={importServer} onClose={() => (importServer = null)} />
{/if}

{#snippet traySwitch(
  label: string,
  hint: string,
  on: boolean,
  enabled: boolean,
  toggle: () => void
)}
  <div class="flex items-center justify-between gap-4">
    <div class="min-w-0">
      <p class="text-sm">{label}</p>
      <p class="text-xs text-muted">{hint}</p>
    </div>
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      disabled={!enabled}
      onclick={toggle}
      class="relative h-6 w-11 shrink-0 rounded-full transition disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {on
        ? 'bg-accent'
        : 'bg-surface-inset'}"
    >
      <span
        class="absolute top-0.5 h-5 w-5 rounded-full bg-surface shadow-soft transition-[left] {on
          ? 'left-[1.375rem]'
          : 'left-0.5'}"
      ></span>
    </button>
  </div>
{/snippet}
