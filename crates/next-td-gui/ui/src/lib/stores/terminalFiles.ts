import { get as getStore, writable } from 'svelte/store';
import { sftpOpen, sftpList, sftpClose } from '$lib/ipc/commands';
import { sftp } from './sftp';
import { lastError } from './notifications';

// Each terminal tab's hidden SFTP session (the one uploads/downloads ride),
// keyed by the tab's public session id. It used to live in TerminalView's own
// state, but the docked file panel — and any future in-page consumer — needs
// to reach the active tab's session from outside the component, so the
// registry moved here. Opening stays lazy: nothing connects until a transfer
// or the panel asks, so an untouched terminal tab still costs no second
// connection.
export interface TerminalFilesDeps {
  open: (hostName: string) => Promise<number>;
  list: (sessionId: number, path: string) => Promise<void>;
  close: (sessionId: number) => Promise<void>;
}

function errMsg(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function createTerminalFiles(deps: TerminalFilesDeps) {
  const store = writable(new Map<number, number>());
  const { subscribe, update } = store;
  // One open attempt per tab at a time; a failed attempt clears (in ensure's
  // finally) so a later ask can retry — the failure may heal.
  const opening = new Map<number, Promise<number | undefined>>();
  // Tabs destroyed while their open was still in flight: the late id must be
  // closed, not registered.
  const dropped = new Set<number>();

  return {
    subscribe,
    /** The tab's hidden SFTP session id, if it has one yet. */
    get(tabId: number): number | undefined {
      return getStore(store).get(tabId);
    },
    /** Open the tab's hidden SFTP session if it lacks one, and list `.` (the
     *  listing proves the connection and seeds the browse pane). Memoized per
     *  tab — concurrent askers share one promise; resolves undefined (with the
     *  error surfaced) when the open fails. Not an `async` method on purpose,
     *  so the memo hands back the same promise object it stores. */
    ensure(tabId: number, hostName: string): Promise<number | undefined> {
      const current = getStore(store).get(tabId);
      if (current != null) return Promise.resolve(current);
      const inFlight = opening.get(tabId);
      if (inFlight) return inFlight;
      const attempt = (async () => {
        try {
          const id = await deps.open(hostName);
          // The tab went away while connecting: close instead of leaking.
          if (dropped.has(tabId)) {
            dropped.delete(tabId);
            void deps.close(id).catch(() => {});
            return undefined;
          }
          update((m) => new Map(m).set(tabId, id));
          sftp.open(id, hostName);
          sftp.beginLoading(id, 'remote');
          void deps.list(id, '.').catch(() => {});
          return id;
        } catch (err) {
          // A failed open may heal (the host edited, a network back): let a
          // later ask try again rather than caching the failure forever.
          lastError.set(errMsg(err));
          return undefined;
        } finally {
          opening.delete(tabId);
        }
      })();
      opening.set(tabId, attempt);
      return attempt;
    },
    /** Forget the tab's session, returning its backend id for the caller to
     *  close (the terminal tab owns its lifetime). A tab whose open is still
     *  in flight is marked so the late id is closed when it lands. */
    unregister(tabId: number): number | undefined {
      opening.delete(tabId);
      const id = getStore(store).get(tabId);
      if (id != null) {
        update((m) => {
          const next = new Map(m);
          next.delete(tabId);
          return next;
        });
      } else {
        dropped.add(tabId);
      }
      return id;
    }
  };
}

export const terminalFiles = createTerminalFiles({
  open: sftpOpen,
  list: sftpList,
  close: sftpClose
});
