import { writable } from 'svelte/store';
import type { SqlConnectionDto, SqlColumnDto, SqlKindDto, SqlTableDto } from '$lib/bindings';

// The SQL client screen's shared state (the Snippets-screen pattern: screens
// drive the IPC wrappers, stores hold the state and the pure transitions, so
// the transitions unit-test without Tauri). One live connection at a time —
// the simple client's model; its handle ids every query and tree fetch.

/** The connection the screen is currently working against, once connected. */
export interface SqlLive {
  handle: number;
  connectionId: number;
  name: string;
  kind: SqlKindDto;
  version: string;
}

export const sqlConnections = writable<SqlConnectionDto[]>([]);
export const sqlLive = writable<SqlLive | null>(null);
export const sqlDatabases = writable<string[]>([]);
export const sqlSelectedDatabase = writable<string | null>(null);
/** True while statements are running — drives the Execute button's spinner
 *  and blocks a second overlapping run on the same handle. */
export const sqlExecuting = writable(false);
/** The editor's draft, store-level so it survives switching away from the
 *  screen (the overlay unmounts; the terminal-tab persistence trick does not
 *  apply to a selector screen). */
export const sqlDraft = writable('');

// --- Metadata tree caches ----------------------------------------------------
// The tree's open/closed state lives in the component (ephemeral UI); these
// caches hold what was fetched so re-expanding a node is instant.

export const sqlTablesByDb = writable<Record<string, SqlTableDto[]>>({});
export const sqlColumnsByTable = writable<Record<string, SqlColumnDto[]>>({});

/** The cache key of one table's columns. A NUL separator cannot occur in an
 *  identifier on either server, unlike any printable character. */
export function tableKey(db: string, table: string): string {
  return `${db}\u0000${table}`;
}

/** Pure insert into a tables cache (a fresh expand). */
export function cacheTables(
  cache: Record<string, SqlTableDto[]>,
  db: string,
  tables: SqlTableDto[]
): Record<string, SqlTableDto[]> {
  return { ...cache, [db]: tables };
}

/** Pure insert into a columns cache. */
export function cacheColumns(
  cache: Record<string, SqlColumnDto[]>,
  db: string,
  table: string,
  columns: SqlColumnDto[]
): Record<string, SqlColumnDto[]> {
  return { ...cache, [tableKey(db, table)]: columns };
}

// --- Result tabs ---------------------------------------------------------------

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

export const sqlResults = writable<SqlStatementResult[]>([]);
export const sqlActiveResult = writable<number | null>(null);

// Result ids come from one module-level counter: unique within the screen's
// life, never reused (a closed tab's id stays dead, like session ids).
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

/** A fresh run replaces the previous run's tabs — the pane shows one run at a
 *  time, and history is the record of what ran before. */
export function clearResults(): void {
  sqlResults.set([]);
  sqlActiveResult.set(null);
}

/** Disconnect resets everything the handle anchored: tree caches, databases,
 *  and results all belong to that connection. */
export function resetSession(): void {
  sqlLive.set(null);
  sqlDatabases.set([]);
  sqlSelectedDatabase.set(null);
  sqlTablesByDb.set({});
  sqlColumnsByTable.set({});
  sqlExecuting.set(false);
}
