import { get, writable } from 'svelte/store';

// The docked remote-file panel's shape and visibility (tech-gui.md §4.2's
// "UI prefs use tauri-plugin-store directly"): which side it hugs — left of
// the terminals or under them — and how wide/tall, both remembered across
// restarts like the monitor dock's pin. `size` updates during a drag stay in
// memory; `commitSize` is the drag's pointer-up, persisting once instead of
// per pixel.
export type FilePanelDock = 'left' | 'bottom';

export interface FilePanelPrefs {
  open: boolean;
  dock: FilePanelDock;
  /** Pixels: the column's width (left) or the row's height (bottom). */
  size: number;
}

const LOCAL_KEY = 'omnyssh-file-panel';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'filePanel';

export const LEFT_MIN = 220;
export const LEFT_MAX = 720;
export const BOTTOM_MIN = 160;
export const BOTTOM_MAX = 720;

const DEFAULT: FilePanelPrefs = { open: false, dock: 'left', size: 300 };

/** Clamp a drag's pixel size into the dock's sane band. */
export function clampSize(size: number, dock: FilePanelDock): number {
  const band = dock === 'left' ? [LEFT_MIN, LEFT_MAX] : [BOTTOM_MIN, BOTTOM_MAX];
  return Math.min(band[1], Math.max(band[0], Math.round(size)));
}

/** Coerce any stored shape into a sane prefs object; unknown fields drop. */
export function parsePrefs(value: unknown): FilePanelPrefs {
  if (typeof value !== 'object' || value === null) return { ...DEFAULT };
  const raw = value as Record<string, unknown>;
  const dock: FilePanelDock = raw.dock === 'bottom' ? 'bottom' : 'left';
  const size =
    typeof raw.size === 'number' && Number.isFinite(raw.size)
      ? clampSize(raw.size, dock)
      : DEFAULT.size;
  return { open: raw.open === true, dock, size };
}

function mirrored(): FilePanelPrefs {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return raw == null ? { ...DEFAULT } : parsePrefs(JSON.parse(raw));
  } catch {
    return { ...DEFAULT };
  }
}

function mirrorLocal(prefs: FilePanelPrefs): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(prefs));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(prefs: FilePanelPrefs): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, prefs);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createFilePanel() {
  const { subscribe, set } = writable<FilePanelPrefs>(mirrored());
  let current = mirrored();
  let interacted = false;

  function apply(prefs: FilePanelPrefs, user: boolean): void {
    current = prefs;
    set(prefs);
    if (user) {
      interacted = true;
      mirrorLocal(prefs);
      void persistStore(prefs);
    }
  }

  return {
    subscribe,
    /** Show or hide the panel (the terminal strip's file button toggles). */
    toggle: (): void => apply({ ...current, open: !current.open }, true),
    close: (): void => apply({ ...current, open: false }, true),
    /** Move the panel to the other side; the size carries over clamped to the
     *  new dock's band. */
    setDock: (dock: FilePanelDock): void =>
      apply({ ...current, dock, size: clampSize(current.size, dock) }, true),
    /** A drag's live size: store and memory only — no disk writes per pixel. */
    setSize: (size: number): void => {
      current = { ...current, size: clampSize(size, current.dock) };
      set(current);
    },
    /** The drag's pointer-up: one write of the size the drag settled on. */
    commitSize: (): void => apply(current, true),
    /** Step the size from the keyboard (the separator is focusable). */
    nudge: (delta: number): void => {
      apply({ ...current, size: clampSize(current.size + delta, current.dock) }, true);
    },
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) {
          const prefs = parsePrefs(saved);
          current = prefs;
          set(prefs);
        }
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const filePanel = createFilePanel();
