import { writable } from 'svelte/store';

// Which API-server tab each screen is on (dashboard, snippets): '' is "All",
// 'local' the things no API server imported, anything else an ApiServerEntry
// id. Persisted like the dashboard view prefs: canonical via
// tauri-plugin-store, mirrored to localStorage for first paint and a plain
// browser (Playwright, vite preview).
const LOCAL_KEY = 'next-td-server-tabs';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'serverTabs';

/** The sentinel for "not imported from any configured server". */
export const LOCAL_TAB = 'local';

export type ServerTabScreen = 'dashboard' | 'snippets';

interface ServerTabs {
  dashboard: string;
  snippets: string;
}

/** Coerce an untrusted persisted value per field; unknown ids are fine — the
 *  screens fall back to "All" when the tab bar holds no such tab. */
function parseTabs(raw: unknown): ServerTabs {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  return {
    dashboard: typeof v.dashboard === 'string' ? v.dashboard : '',
    snippets: typeof v.snippets === 'string' ? v.snippets : ''
  };
}

function mirroredTabs(): ServerTabs {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return parseTabs(raw ? JSON.parse(raw) : null);
  } catch {
    return parseTabs(null); // localStorage unavailable or corrupt: defaults.
  }
}

function mirrorLocal(tabs: ServerTabs): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(tabs));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(tabs: ServerTabs): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, tabs);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createServerTabs() {
  const initial = mirroredTabs();
  const { subscribe, set: setStore } = writable<ServerTabs>(initial);
  let current = initial;
  let interacted = false;

  // `user` marks a deliberate change: it writes the canonical store and blocks
  // a late hydrate from reverting it.
  function apply(tabs: ServerTabs, user: boolean): void {
    current = tabs;
    setStore(tabs);
    mirrorLocal(tabs);
    if (user) {
      interacted = true;
      void persistStore(tabs);
    }
  }

  return {
    subscribe,
    /** Switch one screen onto a tab ('' = All). */
    set: (screen: ServerTabScreen, tab: string) => apply({ ...current, [screen]: tab }, true),
    /** Reconcile with the canonical tauri-plugin-store value (called from the
     *  layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(parseTabs(saved), false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const serverTabs = createServerTabs();
