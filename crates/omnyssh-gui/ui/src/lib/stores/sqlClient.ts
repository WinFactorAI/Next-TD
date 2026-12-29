import { writable } from 'svelte/store';
import type { SqlConnectionDto, SqlColumnDto, SqlTableDto } from '$lib/bindings';

// The SQL feature's shared state and pure transitions. The screens drive the
// IPC wrappers; these pieces stay store-level so they unit-test without
// Tauri. Since the SQL client became session tabs (one window per saved
// connection), everything per-connection — the handle, databases, tree
// caches, results, the draft — lives as local state inside SqlSessionView;
// what remains here is the one list every surface reads (the dashboard, the
// palette's db picker, the session views) plus the pure helpers they share.

/** Saved SQL connections from `dbconns.toml`; loaded by +page on startup and
 *  refreshed after every dashboard add/edit/delete. Passwords never cross. */
export const sqlConnections = writable<SqlConnectionDto[]>([]);

/** The cache key of one table's columns. A NUL separator cannot occur in an
 *  identifier on either server, unlike any printable character. */
export function tableKey(db: string, table: string): string {
  return `${db}\u0000${table}`;
}

// --- Result tabs -----------------------------------------------------------------

/** One executed statement's outcome, one tab in the results pane. `status` is
 *  `'error'` when the statement itself failed — the tab then shows the message
 *  in place of a grid. */
export interface SqlStatementResult {
  id: number;
  sql: string;
  status: 'ok' | 'error';
  columns: string[];
  rows: (string | null)[][];
  rowsAffected: number | null;
  durationMs: number;
  truncated: boolean;
  error: string;
}

// Result ids come from one module-level counter: unique across every SQL tab
// in this run, never reused (a closed tab's id stays dead, like session ids).
let nextResultId = 1;

export function allocateResultId(): number {
  return nextResultId++;
}

/** Reset the id source between tests. */
export function resetResultIds(): void {
  nextResultId = 1;
}

/** Append one finished statement's tab and make it the active one. */
export function pushResult(
  list: SqlStatementResult[],
  result: SqlStatementResult
): SqlStatementResult[] {
  return [...list, result];
}

/** Drop one result tab; returns the list plus the id the active tab should
 *  fall back to when the closed one was active (the next tab, else the last). */
export function closeResult(
  list: SqlStatementResult[],
  id: number
): { list: SqlStatementResult[]; fallbackActive: number | null } {
  const idx = list.findIndex((r) => r.id === id);
  const next = list.filter((r) => r.id !== id);
  const fallback =
    idx === -1 ? null : next[Math.min(idx, next.length - 1)]?.id ?? null;
  return { list: next, fallbackActive: fallback };
}
