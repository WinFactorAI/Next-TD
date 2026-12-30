import { writable } from 'svelte/store';

// The file viewer's preferences (tech-gui.md §4.2's "UI prefs use
// tauri-plugin-store directly"). A localStorage mirror keeps the first paint
// right off Tauri; `wrap` soft-wraps long log/config lines in the editor.
const LOCAL_KEY = 'omnyssh-viewer-prefs';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'viewerPrefs';

export interface ViewerPrefs {
  wrap: boolean;
}

const DEFAULT: ViewerPrefs = { wrap: false };

/** Coerce any stored shape into a sane prefs object; unknown fields drop. */
export function parsePrefs(value: unknown): ViewerPrefs {
  if (typeof value !== 'object' || value === null) return { ...DEFAULT };
  const raw = value as Record<string, unknown>;
  return { wrap: raw.wrap === true };
}

function mirrored(): ViewerPrefs {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return raw == null ? { ...DEFAULT } : parsePrefs(JSON.parse(raw));
  } catch {
    return { ...DEFAULT };
  }
}

function mirrorLocal(prefs: ViewerPrefs): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(prefs));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(prefs: ViewerPrefs): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, prefs);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createViewerPrefs() {
  const initial = mirrored();
  const { subscribe, set: setStore } = writable<ViewerPrefs>(initial);
  let current = initial;
  let interacted = false;

  function apply(prefs: ViewerPrefs, user: boolean): void {
    current = prefs;
    setStore(prefs);
    mirrorLocal(prefs);
    if (user) {
      interacted = true;
      void persistStore(prefs);
    }
  }

  return {
    subscribe,
    /** Toggle the soft-wrap preference. */
    toggleWrap: (): void => apply({ ...current, wrap: !current.wrap }, true),
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(parsePrefs(saved), false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const viewerPrefs = createViewerPrefs();
