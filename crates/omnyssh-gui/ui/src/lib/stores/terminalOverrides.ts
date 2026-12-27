import { get, writable } from 'svelte/store';

// Per-host terminal appearance overrides (the tune popover on a tab's info
// strip): each host remembers its own font, size and color scheme on top of
// the global Settings → Terminal prefs — across restarts, like every other
// pref. Keyed by host name (the stable identity of a terminal tab), persisted
// canonically via tauri-plugin-store with a localStorage mirror.
import {
  SCHEME_IDS,
  MIN_FONT_SIZE,
  MAX_FONT_SIZE,
  type TerminalOverride
} from './terminalPrefs';

const LOCAL_KEY = 'omnyssh-terminal-overrides';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'terminalOverrides';

/** Coerce one untrusted override per field; empty fields drop out. */
function parseOverride(raw: unknown): TerminalOverride {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const override: TerminalOverride = {};
  if (typeof v.fontFamily === 'string') override.fontFamily = v.fontFamily;
  if (typeof v.fontSize === 'number') {
    override.fontSize = Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, Math.round(v.fontSize)));
  }
  if (typeof v.colorScheme === 'string' && v.colorScheme !== 'follow' && SCHEME_IDS.includes(v.colorScheme as never)) {
    override.colorScheme = v.colorScheme as TerminalOverride['colorScheme'];
  }
  return override;
}

/** Coerce the whole persisted record, dropping hosts whose override is empty. */
function parseRecord(raw: unknown): Record<string, TerminalOverride> {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const record: Record<string, TerminalOverride> = {};
  for (const [host, value] of Object.entries(v)) {
    const override = parseOverride(value);
    if (Object.keys(override).length) record[host] = override;
  }
  return record;
}

function mirroredRecord(): Record<string, TerminalOverride> {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return parseRecord(raw ? JSON.parse(raw) : null);
  } catch {
    return {}; // localStorage unavailable or corrupt: defaults.
  }
}

function mirrorLocal(record: Record<string, TerminalOverride>): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(record));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(record: Record<string, TerminalOverride>): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, record);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createTerminalOverrides() {
  const { subscribe, set } = writable<Record<string, TerminalOverride>>(mirroredRecord());
  let interacted = false;

  // `user` marks a deliberate change: it writes the canonical store and
  // blocks a late hydrate from reverting it.
  function apply(record: Record<string, TerminalOverride>, user: boolean): void {
    set(record);
    mirrorLocal(record);
    if (user) {
      interacted = true;
      void persistStore(record);
    }
  }

  function update(hostName: string, change: (o: TerminalOverride) => TerminalOverride): void {
    const record = { ...get(terminalOverrides) };
    const merged = change(record[hostName] ?? {});
    // An all-empty override is no override: drop the host entirely.
    if (Object.keys(merged).length) record[hostName] = merged;
    else delete record[hostName];
    apply(record, true);
  }

  return {
    subscribe,
    /** Set or change one field for one host; `undefined` clears that field. */
    set: (hostName: string, change: Partial<TerminalOverride>): void =>
      update(hostName, (o) => {
        const merged = { ...o, ...change };
        for (const key of Object.keys(change) as (keyof TerminalOverride)[]) {
          if (change[key] === undefined) delete merged[key];
        }
        return merged;
      }),
    /** Back to the global prefs for this host. */
    clear: (hostName: string): void => {
      const record = { ...get(terminalOverrides) };
      if (!(hostName in record)) return;
      delete record[hostName];
      apply(record, true);
    },
    /** Reconcile with the canonical tauri-plugin-store value (called from the layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(parseRecord(saved), false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const terminalOverrides = createTerminalOverrides();
export const terminalTune = terminalOverrides;
