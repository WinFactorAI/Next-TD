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

const ENABLED_LOCAL = 'omnyssh-session-restore';
const SNAPSHOT_LOCAL = 'omnyssh-open-sessions';
const STORE_FILE = 'settings.json';
const ENABLED_KEY = 'sessionRestore';
const SNAPSHOT_KEY = 'openSessions';

/** One remembered tab: the kind and the name it was spawned with. */
export interface OpenSessionRecord {
  kind: SessionKind;
  hostName: string;
}

/** The persisted snapshot: the tab list in order (duplicates kept — two
 *  terminals on one host are two tabs) plus which one was active. */
export interface SessionSnapshot {
  records: OpenSessionRecord[];
  activeIndex: number;
}

const KINDS: readonly SessionKind[] = ['terminal', 'sftp', 'sql'];

/** Any stored shape into a valid snapshot; junk falls back to empty. */
export function parseSnapshot(raw: unknown): SessionSnapshot {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const records = Array.isArray(v.records)
    ? v.records.filter(
        (r): r is OpenSessionRecord =>
          typeof r === 'object' &&
          r !== null &&
          KINDS.includes((r as OpenSessionRecord).kind) &&
          typeof (r as OpenSessionRecord).hostName === 'string' &&
          (r as OpenSessionRecord).hostName !== ''
      )
    : [];
  const activeIndex =
    typeof v.activeIndex === 'number' && Number.isInteger(v.activeIndex)
      ? Math.min(Math.max(0, v.activeIndex), Math.max(0, records.length - 1))
      : Math.max(0, records.length - 1);
  return { records, activeIndex };
}

/** The pure half of the snapshot: what to remember for a session list. */
export function snapshotOf(list: Session[], activeId: number | null): SessionSnapshot {
  const records = list.map((s) => ({ kind: s.kind, hostName: s.hostName }));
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

  function apply(on: boolean, user: boolean): void {
    enabled = on;
    set(on);
    if (user) {
      interacted = true;
      mirrorLocal(ENABLED_LOCAL, on ? 'on' : 'off');
      void persistStore(ENABLED_KEY, on);
    }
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
     *  user choice — it writes back exactly what it read. */
    restore(): void {
      if (!enabled) return;
      const snapshot = mirroredSnapshot();
      if (snapshot.records.length === 0) return;
      let activeId = -1;
      let lastId = -1;
      snapshot.records.forEach((record, index) => {
        const spawned = spawnSession(record.kind, record.hostName);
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
        if (!enabled) return;
        const snapshot = snapshotOf(list, activeSessionId());
        mirrorLocal(SNAPSHOT_LOCAL, JSON.stringify(snapshot));
        void persistStore(SNAPSHOT_KEY, snapshot);
      });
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
