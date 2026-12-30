import { get, writable } from 'svelte/store';

// Asset-server sources the user configured (Settings → API servers): each holds
// a base URL + personal access token + an import-time default username. A list
// preference persisted like the others (tauri-plugin-store canonical +
// localStorage mirror). The token is stored in the clear — the user-facing
// trade-off documented in the CHANGELOG — and only ever leaves toward the
// backend commands, which pass it to the server verbatim.

/** What the server serves, which routes its synced commands: an SSH bastion's
 *  commands are shell for the snippet runner; a DB manager's (next-dbm) are
 *  SQL for the query window, landing in `sqlscripts.toml` instead. */
export type ApiServerKind = 'ssh' | 'db';

export interface ApiServerEntry {
  /** Stable id, so renaming a server or editing its URL keeps test state keyed. */
  id: string;
  name: string;
  url: string;
  token: string;
  /** Login user applied to imported assets that carry no username of their own. */
  defaultUser: string;
  /** The shared secret the server seals credential fields (`enc1:`) with.
   *  Stored in the clear beside the token — the same documented trade-off —
   *  and never sent in any request or response. */
  secretKey: string;
  /** What the server serves. Missing (pre-kind entries) reads as `'ssh'`, so
   *  an existing next-terminal setup keeps its snippet routing untouched. */
  kind: ApiServerKind;
}

const LOCAL_KEY = 'next-td-api-servers';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'apiServers';

/** Read a stored list leniently: non-objects, unknown shapes and missing
 *  fields drop out; one bad row never takes the list down. */
export function readEntries(value: unknown): ApiServerEntry[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((raw): ApiServerEntry[] => {
    if (typeof raw !== 'object' || raw === null) return [];
    const v = raw as Partial<Record<keyof ApiServerEntry, unknown>>;
    if (typeof v.id !== 'string' || typeof v.name !== 'string') return [];
    if (typeof v.url !== 'string' || typeof v.token !== 'string') return [];
    return [
      {
        id: v.id,
        name: v.name,
        url: v.url,
        token: v.token,
        defaultUser: typeof v.defaultUser === 'string' ? v.defaultUser : '',
        secretKey: typeof v.secretKey === 'string' ? v.secretKey : '',
        kind: v.kind === 'db' ? 'db' : 'ssh'
      }
    ];
  });
}

function mirrored(): ApiServerEntry[] {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return raw == null ? [] : readEntries(JSON.parse(raw));
  } catch {
    return [];
  }
}

function mirrorLocal(entries: ApiServerEntry[]): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(entries));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(entries: ApiServerEntry[]): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, entries);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

/** Fresh ids stay sortable and collision-free without a uuid dependency. */
function newId(): string {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

function createApiServers() {
  const initial = mirrored();
  const { subscribe, set: setStore } = writable<ApiServerEntry[]>(initial);
  let interacted = false;

  function apply(entries: ApiServerEntry[], user: boolean): void {
    setStore(entries);
    mirrorLocal(entries);
    if (user) {
      interacted = true;
      void persistStore(entries);
    }
  }

  return {
    subscribe,
    /** Add a server, returning its id. */
    add(entry: Omit<ApiServerEntry, 'id'>): string {
      const id = newId();
      apply([...get(apiServers), { ...entry, id }], true);
      return id;
    },
    /** Replace one server's fields by id; a missing id is a no-op. */
    update(id: string, change: Omit<ApiServerEntry, 'id'>): void {
      apply(
        get(apiServers).map((s) => (s.id === id ? { ...change, id } : s)),
        true
      );
    },
    /** Drop one server by id. */
    remove(id: string): void {
      apply(
        get(apiServers).filter((s) => s.id !== id),
        true
      );
    },
    /** Move one server to `toIndex` (the settings list's drag reorder). The index
     *  is clamped into range; a no-op move keeps the list, and a missing id is
     *  ignored. The order is the dashboard's and snippets' tab order. */
    move(id: string, toIndex: number): void {
      const list = get(apiServers);
      const from = list.findIndex((s) => s.id === id);
      if (from === -1) return;
      const target = Math.max(0, Math.min(list.length - 1, toIndex));
      if (from === target) return;
      const next = [...list];
      const [row] = next.splice(from, 1);
      next.splice(target, 0, row);
      apply(next, true);
    },
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(readEntries(saved), false);
      } catch {
        // Store unreachable: keep the mirrored list.
      }
    }
  };
}

export const apiServers = createApiServers();
