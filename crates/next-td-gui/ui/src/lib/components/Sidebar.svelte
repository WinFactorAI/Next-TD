<script lang="ts">
  // Left region (tech-gui.md §2): header (logo + collapse), the four entry points
  // (two selectors that hold a highlight, two spawners that open sessions), the
  // sessions list, and the footer (palette + theme toggle, §5.1). The active
  // highlight is the brand's accent inversion, so exactly one filled row — a
  // selector or a session — is visible at any moment (the §2 invariant, made legible).
  import Logo from './Logo.svelte';
  import ThemeToggle from './ThemeToggle.svelte';
  import { Button, Icon, StatusDot, type IconName } from '$lib/theme';
  import { activeEntity } from '$lib/stores/activeEntity';
  import {
    sessions,
    sessionLabel,
    sessionTitle,
    sessionStatusDot,
    type SessionKind
  } from '$lib/stores/sessions';
  import { sidebarCollapsed } from '$lib/stores/ui';
  import { spawnSession, requestCloseSession } from '$lib/stores/navigation';
  import { palette } from '$lib/stores/palette';
  import { support } from '$lib/stores/support';
  import { t } from '$lib/i18n';

  // Action-first spawn (tech-gui.md §2): a spawner opens its picker, then creates a
  // session of its kind for the choice. A dismissed picker spawns nothing. SQL picks
  // a saved database connection; the others pick a host.
  async function pickAndSpawn(kind: SessionKind): Promise<void> {
    if (kind === 'sql') {
      const connection = await palette.pickDbConnection();
      if (connection) spawnSession('sql', connection.name);
      return;
    }
    const host = await palette.pickHost();
    if (host) spawnSession(kind, host.name);
  }

  type Selector = { kind: 'dashboard' | 'snippets'; label: string; icon: IconName };
  type Spawner = { kind: SessionKind; label: string; icon: IconName };

  // The session rows key their type icon off the kind; SQL's glyph is `database`.
  const kindIcon = (kind: SessionKind): IconName => (kind === 'sql' ? 'database' : kind);

  // --- Session-row drag reorder -----------------------------------------------------
  // The grip initiates a pointer-captured drag; the pointer's row becomes the
  // drop target (drawn as an accent line above it), and the pointer-up commits
  // one `sessions.move`. Clicks never reorder — only the grip can start one.
  let drag = $state<{ id: number; fromIndex: number; toIndex: number } | null>(null);
  let sessionListEl = $state<HTMLUListElement>();

  function startRowDrag(e: PointerEvent, id: number, index: number): void {
    if (e.button !== 0 || !sessionListEl) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    drag = { id, fromIndex: index, toIndex: index };
    const rowAt = (y: number): number => {
      const list = sessionListEl;
      if (!list) return -1;
      const rows = [...list.querySelectorAll('li')];
      return rows.findIndex((li) => {
        const r = li.getBoundingClientRect();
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
      if (drag && drag.toIndex !== drag.fromIndex) sessions.move(drag.id, drag.toIndex);
      drag = null;
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  // Derived, so the labels re-resolve the moment the locale flips.
  const selectors: Selector[] = $derived([
    { kind: 'dashboard', label: $t('sidebar.dashboard'), icon: 'dashboard' },
    { kind: 'snippets', label: $t('sidebar.snippets'), icon: 'snippets' }
  ]);
  const spawners: Spawner[] = $derived([
    { kind: 'sftp', label: $t('sidebar.sftp'), icon: 'sftp' },
    { kind: 'terminal', label: $t('sidebar.terminal'), icon: 'terminal' },
    { kind: 'sql', label: $t('sidebar.sql'), icon: 'database' }
  ]);

  const rowBase = 'flex w-full items-center gap-3 rounded-lg px-3 py-2 text-sm transition';
  // The ring belongs on the focusable element, so it is applied to buttons only —
  // never the session-row wrapper div, where :focus-visible can never match.
  const focusRing = 'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const rowState = (active: boolean): string =>
    active ? 'bg-accent text-accent-fg' : 'text-muted hover:bg-surface-inset hover:text-fg';
</script>

<aside
  class="col-start-1 row-start-1 flex h-full flex-col overflow-hidden border-r border-default bg-surface pt-[var(--titlebar-h)]"
>
  <header
    class="flex items-center gap-2.5 px-3 py-4 {$sidebarCollapsed ? 'justify-center' : ''}"
  >
    {#if !$sidebarCollapsed}
      <Logo size={22} />
      <span class="flex-1 truncate text-sm font-bold tracking-wide">Next-TD</span>
    {/if}
    <Button
      variant="icon"
      title={$sidebarCollapsed ? $t('sidebar.expand') : $t('sidebar.collapse')}
      onclick={() => sidebarCollapsed.toggle()}
    >
      <Icon name={$sidebarCollapsed ? 'expand' : 'collapse'} />
    </Button>
  </header>

  <!-- Entry points stay pinned; only the sessions list scrolls (tech-gui.md §2). -->
  <nav class="flex min-h-0 flex-1 flex-col px-2 py-2">
    <ul class="shrink-0 space-y-1">
      {#each selectors as sel (sel.kind)}
        <li>
          <button
            type="button"
            class="{rowBase} {focusRing} {rowState($activeEntity.kind === sel.kind)} {$sidebarCollapsed
              ? 'justify-center'
              : ''}"
            title={sel.label}
            aria-current={$activeEntity.kind === sel.kind ? 'page' : undefined}
            onclick={() => {
              if (sel.kind === 'dashboard') activeEntity.selectDashboard();
              else activeEntity.selectSnippets();
            }}
          >
            <Icon name={sel.icon} />
            {#if !$sidebarCollapsed}<span class="truncate">{sel.label}</span>{/if}
          </button>
        </li>
      {/each}
      {#each spawners as sp (sp.kind)}
        <li>
          <button
            type="button"
            class="{rowBase} {focusRing} {rowState(false)} {$sidebarCollapsed ? 'justify-center' : ''}"
            title={sp.label}
            onclick={() => pickAndSpawn(sp.kind)}
          >
            <Icon name={sp.icon} />
            {#if !$sidebarCollapsed}<span class="truncate">{sp.label}</span>{/if}
          </button>
        </li>
      {/each}
    </ul>

    {#if $sessions.length > 0}
      <ul bind:this={sessionListEl} class="mt-2 min-h-0 flex-1 space-y-1 overflow-y-auto border-t border-default pt-2">
        {#each $sessions as s, index (s.id)}
          {@const active = $activeEntity.kind === 'session' && $activeEntity.id === s.id}
          <!-- The accent line marks the drop target; the dragged row fades. -->
          <li class="relative {drag?.id === s.id ? 'opacity-40' : ''}">
            {#if drag && drag.toIndex === index && drag.fromIndex !== index}
              <span class="absolute -top-0.5 left-1 right-1 z-10 h-0.5 rounded bg-accent"></span>
            {/if}
            <div
              class="group relative {rowBase} {rowState(active)} {$sidebarCollapsed
                ? 'justify-center'
                : 'pr-1'}"
            >
              <button
                type="button"
                class="flex min-w-0 items-center gap-2.5 rounded text-left {focusRing} {$sidebarCollapsed
                  ? ''
                  : 'flex-1'}"
                title={sessionTitle(s)}
                aria-label={sessionTitle(s)}
                aria-current={active ? 'true' : undefined}
                onclick={() => activeEntity.activateSession(s.id)}
              >
                {#if $sidebarCollapsed}
                  <span class="relative inline-flex shrink-0">
                    <Icon name={kindIcon(s.kind)} />
                    <span class="absolute -right-1 -top-1">
                      <StatusDot status={sessionStatusDot[s.status]} size={7} />
                    </span>
                  </span>
                {:else}
                  <StatusDot status={sessionStatusDot[s.status]} />
                  <Icon name={kindIcon(s.kind)} size={16} />
                  <span class="min-w-0 flex-1 truncate">{sessionLabel(s)}</span>
                {/if}
              </button>
              {#if !$sidebarCollapsed}
                <button
                  type="button"
                  class="shrink-0 cursor-grab touch-none rounded p-0.5 opacity-0 transition group-hover:opacity-50
                    hover:opacity-100 active:cursor-grabbing {focusRing}"
                  title={$t('sidebar.reorderSession', { label: sessionLabel(s) })}
                  aria-label={$t('sidebar.reorderSession', { label: sessionLabel(s) })}
                  onpointerdown={(e) => startRowDrag(e, s.id, index)}
                >
                  <Icon name="grip" size={13} />
                </button>
                <button
                  type="button"
                  class="shrink-0 rounded p-1 opacity-60 transition hover:opacity-100 {focusRing}"
                  title={$t('sidebar.closeSession', { label: sessionLabel(s) })}
                  aria-label={$t('sidebar.closeSession', { label: sessionLabel(s) })}
                  onclick={() => requestCloseSession(s)}
                >
                  <Icon name="close" size={14} />
                </button>
              {:else}
                <!-- Collapsed rows have no room beside the icon, so the close
                     surfaces on hover (and for keyboards, on focus) at the
                     rail's edge — otherwise a collapsed sidebar could never
                     close a session. -->
                <button
                  type="button"
                  class="absolute right-0.5 top-1/2 -translate-y-1/2 rounded p-0.5 opacity-0 transition
                    group-hover:opacity-100 focus-visible:opacity-100 {focusRing}
                    {active ? 'text-accent-fg' : 'text-muted hover:text-fg'}"
                  title={$t('sidebar.closeSession', { label: sessionLabel(s) })}
                  aria-label={$t('sidebar.closeSession', { label: sessionLabel(s) })}
                  onclick={() => requestCloseSession(s)}
                >
                  <Icon name="close" size={12} />
                </button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </nav>

  <footer
    class="border-t border-default px-2 py-3 {$sidebarCollapsed
      ? 'flex flex-col items-center gap-1'
      : 'flex items-center gap-1'}"
  >
    <Button variant="icon" title={$t('sidebar.commandPalette')} onclick={() => palette.open()}>
      <Icon name="command" />
    </Button>
    <ThemeToggle />
    <!-- Support/about overlay: free + open-source note and the two ways to help.
         Opens a modal, not a screen, so it holds no highlight and never becomes the
         active entity (§2). Sits left of the gear, icon-only so it survives collapse. -->
    <Button variant="icon" title={$t('sidebar.support')} onclick={() => support.open()}>
      <Icon name="telegram" />
    </Button>
    <!-- Settings is a selector-like screen; the gear holds the active highlight like
         Dashboard/Snippets do, and stays icon-only so it survives collapse (§5.1). -->
    <button
      type="button"
      class="grid h-9 w-9 place-items-center rounded-full transition {focusRing} {$activeEntity.kind ===
      'settings'
        ? 'bg-accent text-accent-fg'
        : 'text-muted hover:bg-surface-inset hover:text-fg'}"
      title={$t('sidebar.settings')}
      aria-label={$t('sidebar.settings')}
      aria-current={$activeEntity.kind === 'settings' ? 'page' : undefined}
      onclick={() => activeEntity.selectSettings()}
    >
      <Icon name="settings" />
    </button>
  </footer>
</aside>
