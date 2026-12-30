import { get, writable } from 'svelte/store';
import type { Session, SessionKind } from './sessions';
import { sessions } from './sessions';
import { activeEntity } from './activeEntity';
import { spawnSession } from './navigation';

// Remember which session tabs were open at quit, and reopen them on the next
// launch — the terminal-tab continuity users expect from a desktop client.
// The snapshot writes on every change (so even a crash keeps it), mirrors to
// localStorage for the first paint, and lands in the shared settings file as
// the canonical copy — the same persistence shape every pref uses. The toggle
// lives in Settings; when it is off nothing is written and nothing reopens.

const ENABLED_LOCAL = 'next-td-session-restore';
const SNAPSHOT_LOCAL = 'next-td-open-sessions';
const STORE_FILE = 'settings.json';
const ENABLED_KEY = 'sessionRestore';
const SNAPSHOT_KEY = 'openSessions';

/** One query tab of a SQL session: just the editor draft. Results are
 *  deliberately not kept — they only mean something after a rerun. */
export interface QueryTabRecord {
  draft: string;
}

/** One remembered tab: the kind and the name it was spawned with. SQL tabs
 *  additionally carry their query tabs (DBeaver model: one connection, many
 *  queries), so a reopened SQL session reopens with the queries it had. */
export interface OpenSessionRecord {
  kind: SessionKind;
  hostName: string;
  queries?: QueryTabRecord[];
  /** Index into `queries` — which query tab was active. */
  activeQuery?: number;
}

/** A live SQL session's query-tab state, as the view reports it: the drafts
 *  in strip order plus which tab was active. */
export interface SessionQueries {
  drafts: string[];
  activeIndex: number;
}

/** The persisted snapshot: the tab list in order (duplicates kept — two
 *  terminals on one host are two tabs) plus which one was active. */
export interface SessionSnapshot {
  records: OpenSessionRecord[];
  activeIndex: number;
}

const KINDS: readonly SessionKind[] = ['terminal', 'sftp', 'sql'];

/** Stored query tabs into valid ones; junk entries drop out individually. */
function parseQueries(raw: unknown): QueryTabRecord[] {
  return Array.isArray(raw)
    ? raw.filter(
        (q): q is QueryTabRecord =>
          typeof q === 'object' && q !== null && typeof (q as QueryTabRecord).draft === 'string'
      )
    : [];
}

/** Any stored shape into a valid snapshot; junk falls back to empty. */
export function parseSnapshot(raw: unknown): SessionSnapshot {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const base = Array.isArray(v.records)
    ? v.records.filter(
        (r): r is OpenSessionRecord =>
          typeof r === 'object' &&
          r !== null &&
          KINDS.includes((r as OpenSessionRecord).kind) &&
          typeof (r as OpenSessionRecord).hostName === 'string' &&
          (r as OpenSessionRecord).hostName !== ''
      )
    : [];
  const records = base.map((r) => {
    const rec = r as unknown as Record<string, unknown>;
    const queries = parseQueries(rec.queries);
    if (queries.length === 0) return { kind: r.kind, hostName: r.hostName };
    const activeQuery =
      typeof rec.activeQuery === 'number' && Number.isInteger(rec.activeQuery)
        ? Math.min(Math.max(0, rec.activeQuery), queries.length - 1)
        : queries.length - 1;
    return { kind: r.kind, hostName: r.hostName, queries, activeQuery };
  });
  const activeIndex =
    typeof v.activeIndex === 'number' && Number.isInteger(v.activeIndex)
      ? Math.min(Math.max(0, v.activeIndex), Math.max(0, records.length - 1))
      : Math.max(0, records.length - 1);
  return { records, activeIndex };
}

/** The pure half of the snapshot: what to remember for a session list. */
export function snapshotOf(
  list: Session[],
  activeId: number | null,
  queries?: ReadonlyMap<number, SessionQueries>
): SessionSnapshot {
  const records = list.map((s) => {
    const base: OpenSessionRecord = { kind: s.kind, hostName: s.hostName };
    const q = queries?.get(s.id);
    // A lone empty draft is a fresh window's blank slate — recording it would
    // only bloat the snapshot; restore opens that state by default anyway.
    const meaningful = !!q && (q.drafts.length > 1 || q.drafts.some((d) => d !== ''));
    if (s.kind === 'sql' && q && meaningful) {
      return {
        ...base,
        queries: q.drafts.map((draft) => ({ draft })),
        activeQuery: Math.min(Math.max(0, q.activeIndex), q.drafts.length - 1)
      };
    }
    return base;
  });
  const activeIndex = activeId === null ? records.length - 1 : Math.max(0, list.findIndex((s) => s.id === activeId));
  return { records, activeIndex };
}

function mirroredEnabled(): boolean {
  try {
    return localStorage.getItem(ENABLED_LOCAL) !== 'off';
  } catch {
    return true;
  }
}

function mirroredSnapshot(): SessionSnapshot {
  try {
    return parseSnapshot(JSON.parse(localStorage.getItem(SNAPSHOT_LOCAL) ?? 'null'));
  } catch {
    return parseSnapshot(null);
  }
}

function mirrorLocal(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // localStorage unavailable: nothing to mirror into.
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

async function persistStore(key: string, value: unknown): Promise<void> {
  try {
    const store = (await storeOnce()) as {
      set(k: string, v: unknown): Promise<void>;
      save(): Promise<void>;
    };
    await store.set(key, value);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createSessionRestore() {
  const { subscribe, set } = writable<boolean>(mirroredEnabled());
  // The enabled flag as a plain closure variable: methods read this, never
  // `this`, so the store survives being destructured at a call site.
  let enabled = mirroredEnabled();
  let interacted = false;
  let capturing = false;

  // Live query-tab state per SQL session id. Restore re-keys a record's tabs
  // to the fresh id as it spawns; the view consumes them with takeQueries and
  // keeps this map current through noteQueries until it closes.
  const sessionQueries = new Map<number, SessionQueries>();

  function apply(on: boolean, user: boolean): void {
    enabled = on;
    set(on);
    if (user) {
      interacted = true;
      mirrorLocal(ENABLED_LOCAL, on ? 'on' : 'off');
      void persistStore(ENABLED_KEY, on);
    }
  }

  /** One snapshot rewrite from the current live state — the single write path
   *  shared by the sessions subscription and the query-tab notes. */
  function writeSnapshot(): void {
    if (!enabled) return;
    const snapshot = snapshotOf(get(sessions), activeSessionId(), sessionQueries);
    mirrorLocal(SNAPSHOT_LOCAL, JSON.stringify(snapshot));
    void persistStore(SNAPSHOT_KEY, snapshot);
  }

  return {
    subscribe,
    set: (on: boolean) => apply(on, true),
    /** Reconcile with the canonical tauri-plugin-store value once Tauri is reachable. */
    async hydrate(): Promise<void> {
      try {
        const store = (await storeOnce()) as { get(k: string): Promise<unknown> };
        const saved = await store.get(ENABLED_KEY);
        if (!interacted && typeof saved === 'boolean') apply(saved, false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    },
    /** One-shot: reopen the remembered tabs (fresh ids, connecting state) and
     *  re-activate the one that was active. Called from the layout's onMount,
     *  before `startCapture` so the reopen itself is not mistaken for a fresh
     *  user choice — it writes back exactly what it read. A SQL record's
     *  query tabs follow it into the fresh session — spawn mints new ids, so
     *  the remembered tabs are re-keyed here for the view to pick up. */
    restore(): void {
      if (!enabled) return;
      const snapshot = mirroredSnapshot();
      if (snapshot.records.length === 0) return;
      let activeId = -1;
      let lastId = -1;
      snapshot.records.forEach((record, index) => {
        const spawned = spawnSession(record.kind, record.hostName);
        if (record.queries && record.queries.length > 0) {
          sessionQueries.set(spawned.id, {
            drafts: record.queries.map((q) => q.draft),
            activeIndex: record.activeQuery ?? record.queries.length - 1
          });
        }
        lastId = spawned.id;
        if (index === snapshot.activeIndex) activeId = spawned.id;
      });
      activeEntity.activateSession(activeId !== -1 ? activeId : lastId);
    },
    /** Begin persisting the open-tab list. Every spawn/close/reorder/switch
     *  rewrites the snapshot, so even a crash loses at most the last action. */
    startCapture(): void {
      if (capturing) return;
      capturing = true;
      let initialized = false;
      sessions.subscribe((list) => {
        // The store fires once on subscribe — that initial burst only seeds
        // (possibly empty) state, and an empty seed must not erase a snapshot
        // the restore just consumed before its tabs spawn. Writes begin once
        // the list is past the seed: either non-empty, or after a real change
        // (the seed of an already-empty list is fine to write as empty).
        if (!initialized) {
          initialized = list.length > 0;
          if (list.length === 0) return;
        }
        writeSnapshot();
      });
    },
    /** Record (or, on null, forget) one SQL session's query tabs; the snapshot
     *  rewrite follows immediately, so a crash loses at most the last edit.
     *  Callers may burst (one note per keystroke) — they debounce themselves. */
    noteQueries(id: number, tabs: SessionQueries | null): void {
      if (tabs) sessionQueries.set(id, tabs);
      else sessionQueries.delete(id);
      if (capturing) writeSnapshot();
    },
    /** Consume the remembered query tabs for a session — one-shot, so closing
     *  and reopening the same connection starts clean unless the snapshot
     *  remembers the new tabs again. */
    takeQueries(id: number): SessionQueries | null {
      const tabs = sessionQueries.get(id) ?? null;
      sessionQueries.delete(id);
      return tabs;
    }
  };
}

/** The active session's id from the active-entity store, null when a selector
 *  owns the content. */
function activeSessionId(): number | null {
  const entity = get(activeEntity);
  return entity.kind === 'session' ? entity.id : null;
}

export const sessionRestore = createSessionRestore();
