import { writable } from 'svelte/store';

// The app's own right-click menu (§2 overlay family, like the command palette).
// The native webview context menu cannot be localized — its items come from the
// app bundle's one and only localization — so the frontend suppresses it
// app-wide and opens this instead wherever a menu is meaningful. Labels arrive
// already localized; the store stays pure so it is unit-testable.

/** What one row of the menu shows. `separator` draws a hairline, not a row. */
export type ContextMenuItem =
  | { kind: 'item'; label: string; run: () => void; disabled?: boolean }
  | { kind: 'separator' };

export interface ContextMenuState {
  /** Viewport coordinates the menu opens at; the component flips to stay on screen. */
  x: number;
  y: number;
  items: ContextMenuItem[];
}

function createContextMenu() {
  const { subscribe, set } = writable<ContextMenuState | null>(null);

  return {
    subscribe,
    /** Open at the pointer, replacing any menu already open. */
    open(x: number, y: number, items: ContextMenuItem[]): void {
      set({ x, y, items });
    },
    close(): void {
      set(null);
    }
  };
}

export const contextMenu = createContextMenu();
