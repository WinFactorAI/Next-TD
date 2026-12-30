import { writable } from 'svelte/store';
import type { Status } from '$lib/theme';
import { translate } from '$lib/i18n';

// The open terminal/SFTP/SQL tabs (tech-gui.md §2, §3.5). Spawners append a row here;
// Stage 3 makes the sessions real (live PTY / SFTP / SQL connection). Ids come from one
// monotonic space so a closed tab's id is never reused and the kinds never collide in
// the frontend.
export type SessionKind = 'terminal' | 'sftp' | 'sql';
// 'closed': the remote side ended a terminal that showed output; its tab stays readable.
export type SessionStatus = 'connecting' | 'connected' | 'failed' | 'closed' | 'unknown';

/** Session state on the shared server-state palette — one source for every session dot
 *  (sidebar row + command palette) so the two never drift. */
export const sessionStatusDot: Record<SessionStatus, Status> = {
  connecting: 'unknown',
  connected: 'ok',
  failed: 'crit',
  closed: 'off',
  unknown: 'unknown'
};

export interface Session {
  id: number;
  kind: SessionKind;
  hostName: string;
  status: SessionStatus;
  /** The backend public session id, set once `terminal_open` resolves (tech-gui.md
   *  §3.4). Undefined while connecting; the id crossing IPC is always this public id. */
  termId?: number;
}

/** The visible session label: just the host name. The type (terminal/SFTP) is already
 *  carried by the row's type icon, so the text stays compact and readable at any width. */
export function sessionLabel(s: Session): string {
  return s.hostName;
}

/** The accessible/tooltip label: host + type, so hover and screen readers still convey
 *  the connection type the icon shows visually. */
export function sessionTitle(s: Session): string {
  const key =
    s.kind === 'terminal' ? 'session.kindTerminal' : s.kind === 'sql' ? 'session.kindSql' : 'session.kindSftp';
  return translate(key, { host: s.hostName });
}

function createSessions() {
  const { subscribe, update } = writable<Session[]>([]);
  let nextId = 1;
  return {
    subscribe,
    spawn(kind: SessionKind, hostName: string): Session {
      const session: Session = { id: nextId++, kind, hostName, status: 'connecting' };
      update((list) => [...list, session]);
      return session;
    },
    /** Record the backend public id once `terminal_open` resolves (tech-gui.md §3.4). */
    setTermId(id: number, termId: number): void {
      update((list) => list.map((s) => (s.id === id ? { ...s, termId } : s)));
    },
    /** Update a session's connection state (drives its status dot). */
    setStatus(id: number, status: SessionStatus): void {
      update((list) => list.map((s) => (s.id === id ? { ...s, status } : s)));
    },
    /** Move one session's row to `toIndex` (the sidebar's drag reorder). The
     *  index is clamped into range; a no-op move returns the same list. */
    move(id: number, toIndex: number): void {
      update((list) => {
        const from = list.findIndex((s) => s.id === id);
        if (from === -1) return list;
        const target = Math.max(0, Math.min(list.length - 1, toIndex));
        if (from === target) return list;
        const next = [...list];
        const [row] = next.splice(from, 1);
        next.splice(target, 0, row);
        return next;
      });
    },
    close(id: number): void {
      update((list) => list.filter((s) => s.id !== id));
    }
  };
}

export const sessions = createSessions();
