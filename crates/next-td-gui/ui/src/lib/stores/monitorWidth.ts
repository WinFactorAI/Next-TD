import { get, writable } from 'svelte/store';

// The server-monitor dock's width — the drag handle on its inner (left) edge
// resizes it, remembered across restarts like the dock's pin (./monitorPanel).
// A drag's live updates stay in memory; `commitSize` is the pointer-up, one
// write instead of per pixel.
const LOCAL_KEY = 'omnyssh-monitor-width';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'monitorWidth';

/** Pixels. The old fixed dock was w-72 (288); the band keeps the charts
 *  readable without swallowing the terminal. */
export const MONITOR_MIN = 240;
export const MONITOR_MAX = 560;
const DEFAULT = 288;

/** Clamp a drag's pixel width into the sane band. */
export function clampWidth(px: number): number {
  return Math.min(MONITOR_MAX, Math.max(MONITOR_MIN, Math.round(px)));
}

/** Any stored shape into a width: numbers and numeric strings count, the rest
 *  falls back to the default (older settings never held this key). */
export function parseWidth(value: unknown): number {
  const n = typeof value === 'number' ? value : typeof value === 'string' ? Number(value) : NaN;
  return Number.isFinite(n) ? clampWidth(n) : DEFAULT;
}

function mirrored(): number {
  try {
    return parseWidth(localStorage.getItem(LOCAL_KEY));
  } catch {
    return DEFAULT; // localStorage unavailable (hardened webview).
  }
}

function mirrorLocal(px: number): void {
  try {
    localStorage.setItem(LOCAL_KEY, String(px));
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
    await store.set(STORE_KEY, px);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createMonitorWidth() {
  const { subscribe, set } = writable<number>(mirrored());
  let current = mirrored();
  let interacted = false;

  function apply(px: number, user: boolean): void {
    current = clampWidth(px);
    set(current);
    if (user) {
      interacted = true;
      mirrorLocal(current);
      void persistStore(current);
    }
  }

  return {
    subscribe,
    /** A drag's live width: store and memory only — no disk writes per pixel. */
    setSize: (px: number): void => {
      current = clampWidth(px);
      set(current);
    },
    /** The drag's pointer-up: one write of the width the drag settled on. */
    commitSize: (): void => apply(current, true),
    /** Step the width from the keyboard (the separator is focusable). */
    nudge: (delta: number): void => apply(current + delta, true),
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const store = (await storeOnce()) as { get(k: string): Promise<unknown> };
        const saved = await store.get(STORE_KEY);
        if (!interacted && saved !== undefined) {
          current = parseWidth(saved);
          set(current);
        }
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const monitorWidth = createMonitorWidth();
