<script lang="ts">
  // The right-click menu itself (stores/contextMenu.ts). One instance lives in
  // AppShell, like the command palette. Keyboard-first like the palette: arrows
  // move, Enter runs, Escape closes — and any click outside, scroll or window
  // blur closes it too. Brandbook: flat surface, hairline border, soft shadow,
  // semantic tokens only, colour reserved for state (a disabled row dims).
  import { tick } from 'svelte';
  import { contextMenu } from '$lib/stores/contextMenu';

  let menuEl = $state<HTMLDivElement>();
  let selected = $state(-1);

  // Indexes of rows arrow-nav can land on (enabled items only).
  const enabled = $derived(
    ($contextMenu?.items ?? []).reduce<number[]>((acc, item, i) => {
      if (item.kind === 'item' && !item.disabled) acc.push(i);
      return acc;
    }, [])
  );

  // Position once the size is known, flipping to keep the menu on screen. The
  // menu opens below-right of the pointer, like the native one; the keyboard
  // reset rides the same pass so nothing lingers selected from a prior open.
  $effect(() => {
    const menu = $contextMenu;
    selected = -1;
    if (!menu) return;
    void tick().then(() => {
      const el = menuEl;
      if (!el) return;
      const { offsetWidth: w, offsetHeight: h } = el;
      const x = Math.max(8, Math.min(menu.x, window.innerWidth - w - 8));
      const below = menu.y + h + 12 <= window.innerHeight;
      const y = below ? menu.y + 6 : Math.max(8, menu.y - h - 6);
      el.style.left = `${x}px`;
      el.style.top = `${y}px`;
      el.focus();
    });
  });

  // Focus goes back to whatever held it (a terminal, most often).
  let opener: HTMLElement | null = null;
  $effect.pre(() => {
    if ($contextMenu) {
      opener = document.activeElement as HTMLElement | null;
    } else if (opener instanceof HTMLElement && opener.isConnected) {
      opener.focus();
      opener = null;
    }
  });

  function close(): void {
    contextMenu.close();
  }

  function run(index: number): void {
    const item = $contextMenu?.items[index];
    if (!item || item.kind !== 'item' || item.disabled) return;
    close();
    item.run();
  }

  function onKeydown(e: KeyboardEvent): void {
    if (!$contextMenu || enabled.length === 0) {
      if (e.key === 'Escape') close();
      return;
    }
    const at = enabled.indexOf(selected);
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        selected = enabled[(at + 1 + enabled.length) % enabled.length];
        break;
      case 'ArrowUp':
        e.preventDefault();
        selected = enabled[(at - 1 + enabled.length) % enabled.length];
        break;
      case 'Enter':
        e.preventDefault();
        if (selected >= 0) run(selected);
        break;
      case 'Escape':
        e.preventDefault();
        close();
        break;
      case 'Tab':
        e.preventDefault();
        break;
    }
  }
</script>

<svelte:window
  onkeydown={onKeydown}
  onpointerdown={(e) => {
    if ($contextMenu && !menuEl?.contains(e.target as Node)) close();
  }}
  onwheel={() => close()}
  onblur={() => close()}
  onresize={() => close()}
/>

{#if $contextMenu}
  <!-- pointer-events-auto on the menu only: the page beneath stays live for the
       outside-click check without a full-screen curtain. -->
  <div
    bind:this={menuEl}
    role="menu"
    tabindex="-1"
    class="fixed z-[60] min-w-40 pointer-events-auto rounded-xl border border-default
      bg-surface-raised p-1 shadow-soft outline-none"
    style="left: -9999px; top: -9999px;"
    oncontextmenu={(e) => e.preventDefault()}
  >
    {#each $contextMenu.items as item, i (i)}
      {#if item.kind === 'separator'}
        <div class="my-1 border-t border-default"></div>
      {:else}
        <button
          type="button"
          role="menuitem"
          aria-disabled={item.disabled}
          class="flex w-full items-center rounded-lg px-3 py-1.5 text-left text-sm transition
            {item.disabled
              ? 'cursor-default text-faint'
              : 'text-fg hover:bg-accent hover:text-accent-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus'}
            {selected === i && !item.disabled ? 'bg-accent text-accent-fg' : ''}"
          onclick={() => run(i)}
          onpointerenter={() => (selected = i)}
        >
          {item.label}
        </button>
      {/if}
    {/each}
  </div>
{/if}
