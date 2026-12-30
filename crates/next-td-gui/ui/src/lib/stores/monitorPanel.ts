import { get, writable } from 'svelte/store';

// Whether the server-monitor dock stays pinned to the right of a live session
// (FinalShell-style). Persisted like the sidebar collapse (./ui.ts): canonical
// tauri-plugin-store value + localStorage mirror; on by default — the dock is
// the point of the monitor, hiding it is the opt-out.
const LOCAL_KEY = 'omnyssh-monitor-panel';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'monitorPanel';

function mirrored(): boolean {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return raw == null ? true : raw === 'true';
  } catch {
    return true; // localStorage unavailable (hardened webview): default on.
  }
}

function mirrorLocal(on: boolean): void {
  try {
    localStorage.setItem(LOCAL_KEY, String(on));
  } catch {
    // localStorage unavailable: the store copy is canonical.
  }
}

async function persistStore(on: boolean): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, on);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createMonitorPanel() {
  const { subscribe, set } = writable<boolean>(mirrored());
  let interacted = false;

  function apply(on: boolean, user: boolean): void {
    set(on);
    mirrorLocal(on);
    if (user) {
      interacted = true;
      void persistStore(on);
    }
  }

  return {
    subscribe,
    toggle: () => apply(!get(monitorPanel), true),
    set: (on: boolean) => apply(on, true),
    /** Reconcile with the canonical tauri-plugin-store value (called from the layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && typeof saved === 'boolean') apply(saved, false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const monitorPanel = createMonitorPanel();
