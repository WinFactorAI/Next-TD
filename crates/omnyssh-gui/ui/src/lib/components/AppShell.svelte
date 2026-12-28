<script lang="ts">
  // The three fixed regions (tech-gui.md §2): sidebar (left), content (one thing),
  // status bar (full-width bottom). Content is passed in; the chrome is fixed. The
  // sidebar column width follows the collapse store; collapse is manual only — the
  // header button or ⌘B/Ctrl+B, never navigation.
  import type { Snippet } from 'svelte';
  import Sidebar from './Sidebar.svelte';
  import StatusBar from './StatusBar.svelte';
  import CommandPalette from './CommandPalette.svelte';
  import ContextMenu from './ContextMenu.svelte';
  import SupportModal from './SupportModal.svelte';
  import KeySetupProgress from '$lib/screens/KeySetupProgress.svelte';
  import PassphrasePrompt from '$lib/screens/PassphrasePrompt.svelte';
  import PasswordPrompt from '$lib/screens/PasswordPrompt.svelte';
  import UpdateBanner from './UpdateBanner.svelte';
  import { support } from '$lib/stores/support';
  import { get } from 'svelte/store';
  import { sidebarCollapsed, isCollapseChord, isCloseTabChord, isStreamerChord } from '$lib/stores/ui';
  import { activeEntity } from '$lib/stores/activeEntity';
  import { palette } from '$lib/stores/palette';
  import { dialogs } from '$lib/stores/dialogs';
  import { requestCloseSession } from '$lib/stores/navigation';
  import { sessions } from '$lib/stores/sessions';
  import { isMac } from '$lib/platform';
  import { streamerMode } from '$lib/stores/streamer';
  import { contextMenu } from '$lib/stores/contextMenu';
  import { copySelectionItem, editableMenuItems, isEditableField } from '$lib/contextMenuItems';

  let { children }: { children: Snippet } = $props();

  function onKeydown(e: KeyboardEvent): void {
    if (isCollapseChord(e)) {
      e.preventDefault();
      sidebarCollapsed.toggle();
    } else if (isMac && isCloseTabChord(e)) {
      // As the tab's own close button; never the window, which has ⌘⇧W.
      e.preventDefault();
      // The palette is not a dialog, but it covers the session all the same.
      if (get(palette).open) return;
      const active = get(activeEntity);
      // A dialog already up (the close confirm itself) takes the chord.
      if (get(dialogs).length === 0 && active.kind === 'session') {
        const session = get(sessions).find((s) => s.id === active.id);
        if (session) requestCloseSession(session);
      }
    } else if (isStreamerChord(e)) {
      e.preventDefault();
      streamerMode.toggle();
    }
  }

  // The native webview context menu cannot be localized (its items follow the
  // app bundle's single localization), so it is suppressed app-wide and the
  // app's own menu opens wherever one is meaningful: editable fields, a page
  // selection, and — handled in TerminalView, which stops propagation — the
  // terminal. Everywhere else there is nothing to offer but noise (Reload, Look
  // Up, Inspect…), which a native app would not show either.
  function onContextMenu(e: MouseEvent): void {
    const target = e.target as Element | null;
    if (!target) return;
    const field = target.closest('input, textarea');
    if (field instanceof Element && isEditableField(field) && !field.disabled) {
      e.preventDefault();
      contextMenu.open(e.clientX, e.clientY, editableMenuItems(field));
      return;
    }
    const selection = window.getSelection()?.toString() ?? '';
    if (selection) {
      e.preventDefault();
      contextMenu.open(e.clientX, e.clientY, copySelectionItem(selection));
      return;
    }
    e.preventDefault();
  }
</script>

<svelte:window onkeydown={onKeydown} oncontextmenu={onContextMenu} />

<div
  class="relative grid h-screen grid-rows-[1fr_auto] overflow-hidden bg-bg text-fg transition-[grid-template-columns] duration-200 ease-out {$sidebarCollapsed
    ? 'grid-cols-[var(--rail-w)_1fr]'
    : 'grid-cols-[15rem_1fr]'}"
>
  <!-- Draggable strip under the macOS overlay traffic lights; zero-height elsewhere
       (--titlebar-h, app.css). Sits below the z-40/z-50 overlays so they stay usable. -->
  <div data-tauri-drag-region class="absolute inset-x-0 top-0 z-20 h-[var(--titlebar-h)]"></div>
  <Sidebar />
  <main class="col-start-2 row-start-1 min-h-0 overflow-hidden">
    {@render children()}
  </main>
  <StatusBar />
  <CommandPalette />
  <ContextMenu />
  {#if $support}
    <SupportModal />
  {/if}
  <KeySetupProgress />
  <PassphrasePrompt />
  <PasswordPrompt />
  <UpdateBanner />
</div>
