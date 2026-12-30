import { writable } from 'svelte/store';

// The SQL client's execution history: the most recent statements, newest
// first, click-to-refill in the editor. The monitorWidth persistence shape —
// localStorage mirrors instantly, the plugin-store file is canonical across
// machines, `hydrate()` reconciles once Tauri is reachable.

const LOCAL_KEY = 'next-td-sql-history';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'sqlHistory';

/** How many entries survive. Enough to find "that query from earlier", small
 *  enough that the settings file and the dropdown stay light. */
export const SQL_HISTORY_MAX = 50;

export interface SqlHistoryEntry {
  sql: string;
  /** Epoch milliseconds — the list view shows a relative time. */
  at: number;
}

/** Any stored shape into a valid history: only well-formed entries count,
 *  anything else (older settings, hand-edited files) falls back to empty. */
export function parseHistory(value: unknown): SqlHistoryEntry[] {
  if (!Array.isArray(value)) return [];
  const entries = value.filter(
    (e): e is SqlHistoryEntry =>
      typeof e === 'object' &&
      e !== null &&
      typeof (e as SqlHistoryEntry).sql === 'string' &&
      typeof (e as SqlHistoryEntry).at === 'number'
  );
  return entries.slice(0, SQL_HISTORY_MAX);
}

/** Record one executed statement: an exact re-run moves it to the top instead
 *  of duplicating (the list stays a history, not a log); the cap drops the
 *  oldest past the limit. */
export function recordHistory(
  list: SqlHistoryEntry[],
  sql: string,
  at: number
): SqlHistoryEntry[] {
  const deduped = list.filter((e) => e.sql !== sql);
  return [{ sql, at }, ...deduped].slice(0, SQL_HISTORY_MAX);
}

function mirrored(): SqlHistoryEntry[] {
  try {
    return parseHistory(JSON.parse(localStorage.getItem(LOCAL_KEY) ?? 'null'));
  } catch {
    return []; // localStorage unavailable (hardened webview).
  }
}

function mirrorLocal(list: SqlHistoryEntry[]): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(list));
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

async function persistStore(list: SqlHistoryEntry[]): Promise<void> {
  try {
    // The narrow shape these calls need; the plugin's own types arrive with
    // the same dynamic import.
    const store = (await storeOnce()) as {
      set(k: string, v: SqlHistoryEntry[]): Promise<void>;
      save(): Promise<void>;
    };
    await store.set(STORE_KEY, list);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createSqlHistory() {
  const { subscribe, set } = writable<SqlHistoryEntry[]>(mirrored());
  let interacted = false;

  return {
    subscribe,
    /** Record one executed statement (called once per run, with the whole
     *  edited input — what you would want back in the editor). */
    record: (sql: string): void => {
      if (!sql.trim()) return;
      interacted = true;
      const next = recordHistory(mirrored(), sql.trim(), Date.now());
      set(next);
      mirrorLocal(next);
      void persistStore(next);
    },
    /** Empty the history, everywhere it is stored. */
    clear: (): void => {
      interacted = true;
      set([]);
      mirrorLocal([]);
      void persistStore([]);
    },
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const store = (await storeOnce()) as { get(k: string): Promise<unknown> };
        const saved = await store.get(STORE_KEY);
        if (!interacted && saved !== undefined) {
          set(parseHistory(saved));
        }
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const sqlHistory = createSqlHistory();
