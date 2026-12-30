import { writable } from 'svelte/store';

// The SQL screen's two draggable splits: the explorer rail's width and the
// results pane's height. Both follow the monitorWidth persistence shape —
// localStorage mirrors instantly (first paint), the plugin-store file is
// canonical across restarts, `hydrate()` reconciles once Tauri is reachable.
// A drag's live updates stay in memory; `commitSize` is the pointer-up, one
// write instead of per pixel.

const STORE_FILE = 'settings.json';

/** Explorer rail bounds in px: wide enough for db.table names, never past the editor. */
export const EXPLORER_MIN = 180;
export const EXPLORER_MAX = 480;
export const EXPLORER_DEFAULT = 280;

/** Results pane bounds in px: one table row is never useful; half the window is plenty. */
export const RESULTS_MIN = 120;
export const RESULTS_MAX = 640;
export const RESULTS_DEFAULT = 288;

/** Clamp a drag's pixel size into `[min, max]`. */
export function clampSize(px: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(px)));
}

/** Any stored shape into a size: numbers and numeric strings count, the rest
 *  falls back to the default (older settings never held these keys). */
export function parseSize(value: unknown, min: number, max: number, fallback: number): number {
  const n = typeof value === 'number' ? value : typeof value === 'string' ? Number(value) : NaN;
  return Number.isFinite(n) ? clampSize(n, min, max) : fallback;
}

function createSizeStore(
  localKey: string,
  storeKey: string,
  min: number,
  max: number,
  fallback: number
) {
  function mirrored(): number {
    try {
      return parseSize(localStorage.getItem(localKey), min, max, fallback);
    } catch {
      return fallback; // localStorage unavailable (hardened webview).
    }
  }

  function mirrorLocal(px: number): void {
    try {
      localStorage.setItem(localKey, String(px));
    } catch {
      // localStorage unavailable: the store copy is canonical.
    }
  }

  // The plugin-store handle, loaded once: a dynamic import per write has no
  // upside, and a second concurrent one can even miss Tauri's internals.
  let storePromise: Promise<unknown> | null = null;
  function storeOnce(): Promise<unknown> {
    storePromise ??= (async () => {
      const { load } = await import('@tauri-apps/plugin-store');
      return load(STORE_FILE);
    })();
    return storePromise;
  }

  async function persistStore(px: number): Promise<void> {
    try {
      // The narrow shape these calls need; the plugin's own types arrive with
      // the same dynamic import.
      const store = (await storeOnce()) as { set(k: string, v: number): Promise<void>; save(): Promise<void> };
      await store.set(storeKey, px);
      await store.save();
    } catch {
      // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
    }
  }

  const { subscribe, set } = writable<number>(mirrored());
  let current = mirrored();
  let interacted = false;

  function apply(px: number, user: boolean): void {
    current = clampSize(px, min, max);
    set(current);
    if (user) {
      interacted = true;
      mirrorLocal(current);
      void persistStore(current);
    }
  }

  return {
    subscribe,
    /** A drag's live size: store and memory only — no disk writes per pixel. */
    setSize: (px: number): void => apply(px, false),
    /** The drag's pointer-up: one write of the size the drag settled on. */
    commitSize: (): void => apply(current, true),
    /** Step the size from the keyboard (the separator is focusable). */
    nudge: (delta: number): void => apply(current + delta, true),
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const store = (await storeOnce()) as { get(k: string): Promise<unknown> };
        const saved = await store.get(storeKey);
        if (!interacted && saved !== undefined) {
          current = parseSize(saved, min, max, fallback);
          set(current);
        }
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const sqlExplorerWidth = createSizeStore(
  'omnyssh-sql-explorer-width',
  'sqlExplorerWidth',
  EXPLORER_MIN,
  EXPLORER_MAX,
  EXPLORER_DEFAULT
);

export const sqlResultsHeight = createSizeStore(
  'omnyssh-sql-results-height',
  'sqlResultsHeight',
  RESULTS_MIN,
  RESULTS_MAX,
  RESULTS_DEFAULT
);
