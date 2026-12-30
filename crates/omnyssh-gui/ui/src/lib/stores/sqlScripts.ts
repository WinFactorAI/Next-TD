import { writable } from 'svelte/store';
import type { SqlScriptDto } from '$lib/bindings';

// Saved SQL scripts, mirroring `sqlscripts.toml` — the query window's library,
// the db-server twin of the snippets store. Commands synced from a database-kind
// API server (next-dbm) land here: their content is SQL for the query draft,
// never shell for the SSH snippet runner. Refreshed from `sql_list_scripts`
// after every mutation (and after imports/syncs) so the store never drifts
// from the on-disk source of truth.
export const sqlScripts = writable<SqlScriptDto[]>([]);

/** Load the library into the store; call sites are the app boot, the import
 *  dialog and the dashboard sync, all of which want the fresh list. */
export async function refreshSqlScripts(): Promise<void> {
  const { sqlListScripts } = await import('$lib/ipc/commands');
  sqlScripts.set(await sqlListScripts());
}