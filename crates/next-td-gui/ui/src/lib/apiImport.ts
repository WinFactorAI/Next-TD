// Pure import-list logic for the API-server import dialog. No Svelte, no IPC:
// every function here is unit-testable, the dialog only renders what they
// derive. Asset → host mapping follows the agreed chain: the asset's own
// username field first, then the server's default user, else blank ("fill it
// in after import" — the host editor's `user` default is `root` on save).

import type {
  ApiAssetDto,
  ApiCommandDto,
  HostInputDto,
  SnippetDto,
  SqlConnectionInputDto,
  SqlKindDto,
  SqlScriptDto
} from '$lib/bindings';

/** Whether an asset can become an SSH host here. Only ssh is importable. */
export function isSshAsset(asset: ApiAssetDto): boolean {
  const protocol = (asset.protocol ?? 'ssh').trim().toLowerCase();
  return protocol === 'ssh' || protocol === '';
}

/** The SQL dialect a database-protocol asset speaks, when it speaks one we
 *  support: such assets import as saved SQL connections attributed to their
 *  server, the ssh assets' twin cargo. Everything else stays unimportable. */
export function dbKindFromProtocol(protocol: string | null | undefined): SqlKindDto | null {
  const value = (protocol ?? '').trim().toLowerCase();
  if (value === 'mysql' || value === 'mariadb') return 'mySql';
  if (value === 'postgres' || value === 'postgresql' || value === 'pg') return 'postgres';
  return null;
}

/** The name an imported host gets: the asset name, else the remark, else the
 *  address. Trimmed; an unusable asset never reaches here. */
export function hostDisplayName(asset: ApiAssetDto): string {
  return (asset.name ?? '').trim() || (asset.remark ?? '').trim() || asset.hostname.trim();
}

/** The login user an imported host gets: asset field → server default → ''. */
export function resolveUser(asset: ApiAssetDto, defaultUser: string): string {
  const own = (asset.username ?? '').trim();
  if (own) return own;
  return defaultUser.trim();
}

/** One row of the dialog, after local-state resolution. */
export interface AssetRow {
  key: string;
  asset: ApiAssetDto;
  displayName: string;
  user: string;
  /** Can import as something — an SSH host or a SQL connection. */
  importable: boolean;
  /** The SQL dialect for database-protocol assets; `null` for ssh rows (which
   *  become hosts) and for protocols we cannot import at all. */
  dbKind: SqlKindDto | null;
  /** The name the host will be saved under (deduped among picked new items). */
  hostName: string;
  /** `new` locally unknown, `exists` a local host already owns the name. */
  state: 'new' | 'exists';
}

/** One command row of the dialog. */
export interface CommandRow {
  key: string;
  command: ApiCommandDto;
  state: 'new' | 'exists';
}

/** Build the asset rows: display names, the username chain, importability, and
 *  the local new/exists state. An `exists` row keeps its exact name — picking
 *  it means "update in place" (the backend upsert preserves secrets/metadata).
 *  Name dedup among *new* rows appends `#2`, `#3`… so a batch import never
 *  silently overwrites a local host or a sibling from the same batch. DB rows
 *  resolve their new/exists state against saved SQL connections (a host and a
 *  connection may share a name — different namespaces, different stores). */
export function buildAssetRows(
  assets: ApiAssetDto[],
  existingHostNames: ReadonlySet<string>,
  defaultUser: string,
  existingConnectionNames?: ReadonlySet<string>
): AssetRow[] {
  const connections = existingConnectionNames ?? new Set<string>();
  const used = new Set(existingHostNames);
  const rows: AssetRow[] = [];
  for (const asset of assets) {
    const displayName = hostDisplayName(asset);
    const dbKind = isSshAsset(asset) ? null : dbKindFromProtocol(asset.protocol);
    const importable = dbKind !== null || isSshAsset(asset);
    const exists = dbKind ? connections.has(displayName) : existingHostNames.has(displayName);
    // Unimportable rows keep their raw display name (they cannot be picked, so
    // the dedup pass below never reaches them).
    let hostName = displayName;
    if (importable && !exists) {
      if (used.has(hostName)) {
        const base = hostName;
        for (let n = 2; ; n++) {
          hostName = `${base} #${n}`;
          if (!used.has(hostName)) break;
        }
      }
      used.add(hostName);
    }
    rows.push({
      key: `${displayName}\u0000${asset.hostname}\u0000${asset.port ?? ''}`,
      asset,
      displayName,
      user: resolveUser(asset, defaultUser),
      importable,
      dbKind,
      hostName,
      state: exists ? 'exists' : 'new'
    });
  }
  return rows;
}

/** Build the command rows with the same new/exists resolution. Commands keep
 *  their exact name (a picked existing one updates in place, by design). */
export function buildCommandRows(
  commands: ApiCommandDto[],
  existingSnippetNames: ReadonlySet<string>
): CommandRow[] {
  return commands.map((command, i) => ({
    key: `${command.name}\u0000${i}`,
    command,
    state: existingSnippetNames.has(command.name) ? 'exists' : 'new'
  }));
}

/** The host payload a picked asset row imports as, attributed to the API
 *  server entry `apiServer` when given — the dashboard's per-server tabs key
 *  on it. `keyPaths` carries the local paths a carried private key was
 *  materialized to (see {@link materializeKeys}); without it a blank
 *  `identityFile` preserves whatever the local host already has. */
export function assetToHostInput(row: AssetRow, apiServer?: string, keyPaths?: Map<string, string>): HostInputDto {
  return {
    name: row.hostName,
    hostname: row.asset.hostname.trim(),
    user: row.user,
    port: row.asset.port ?? 22,
    identityFile: keyPaths?.get(row.hostName),
    password: row.asset.password?.trim() || undefined,
    // `?.` — a backend DTO once omitted empty tags from the wire format; the
    // run must never die on a missing optional-ish array again.
    tags: row.asset.tags?.slice() ?? [],
    notes: row.asset.remark ?? undefined,
    apiServer,
    monitoring: 'ssh',
    monitorPort: undefined,
    localForwards: [],
    tunnelAutostart: false,
    forwardAgent: false
  };
}

/** The SQL connection payload a picked db-protocol row imports as, attributed
 *  to the API server entry `apiServer` — the dashboard's per-server tabs key
 *  on it. A blank password keeps the stored secret on a re-import; the port
 *  falls back to the dialect's default when the asset carries none. */
export function assetToSqlConnection(row: AssetRow, apiServer?: string): SqlConnectionInputDto {
  const kind = row.dbKind ?? 'mySql';
  return {
    id: null,
    name: row.hostName,
    kind,
    host: row.asset.hostname.trim(),
    port: row.asset.port ?? (kind === 'postgres' ? 5432 : 3306),
    username: row.user,
    password: row.asset.password?.trim() || undefined,
    defaultDb: undefined,
    apiServer,
    // Same defensive `?.` as the host payload: the run must never die on a
    // missing array, and the asset's tags drive the db-card grouping.
    tags: row.asset.tags?.slice() ?? []
  };
}

/** The snippet payload a picked command row imports as: global scope, no
 *  params (the remote format has none), `origin` attributes it to its API
 *  server for the snippets screen's per-server tabs. */
export function commandToSnippet(row: CommandRow, apiServer?: string): SnippetDto {
  return {
    name: row.command.name,
    command: row.command.content,
    scope: 'global',
    host: undefined,
    tags: undefined,
    params: undefined,
    origin: apiServer
  };
}

/** The SQL script payload a picked db-server command row imports as,
 *  attributed to its API server entry `apiServer`. The db-server twin of
 *  {@link commandToSnippet}: the content lands in `sqlscripts.toml` for the
 *  query window's Scripts dropdown — never in the SSH snippet runner's file,
 *  because a database server's commands are SQL, not shell. */
export function commandToSqlScript(row: CommandRow, apiServer?: string): SqlScriptDto {
  return {
    name: row.command.name,
    content: row.command.content,
    origin: apiServer
  };
}

/** One-click full-sync payloads (dashboard sync button): every SSH asset
 *  becomes an upsert — existing names update in place (the dialog's opt-in
 *  default is deliberately skipped here), new ones keep the `#2` batch dedup.
 *  A blank resolved user is "unknown", not "none": it falls back to the user
 *  the local host already has, so a sync never regresses a working login.
 *  Db-protocol rows stay out entirely - they ride buildSyncDbInputs
 *  instead, never a host card. */
export function buildSyncInputs(
  assets: ApiAssetDto[],
  existingUsers: ReadonlyMap<string, string>,
  defaultUser: string,
  apiServer?: string,
  keyPaths?: Map<string, string>
): HostInputDto[] {
  const rows = buildAssetRows(assets, new Set(existingUsers.keys()), defaultUser);
  return rows
    .filter((r) => r.importable && !r.dbKind)
    .map((r) => {
      const user = r.user || existingUsers.get(r.hostName) || '';
      return assetToHostInput(user === r.user ? r : { ...r, user }, apiServer, keyPaths);
    });
}

/** Lands every carried private key on disk, keyed by the import's host name:
 *  a key that fails to land fails the import, instead of silently producing a
 *  host that cannot log in. Credentials-less rows cost nothing; db rows carry
 *  no key material (an SSH key means nothing to a database).
 */
export async function materializeKeys(
  rows: AssetRow[],
  write: (hostName: string, pem: string) => Promise<string>
): Promise<Map<string, string>> {
  const paths = new Map<string, string>();
  for (const row of rows) {
    if (!row.importable || row.dbKind) continue;
    const pem = row.asset.privateKey?.trim();
    if (!pem) continue;
    paths.set(row.hostName, await write(row.hostName, pem));
  }
  return paths;
}

/** The db counterpart of {@link buildSyncInputs}: every database-protocol
 *  asset becomes a by-name upsert — existing connections update in place, new
 *  ones keep the `#2` batch dedup. */
export function buildSyncDbInputs(
  assets: ApiAssetDto[],
  existingConnectionNames: ReadonlySet<string>,
  defaultUser: string,
  apiServer?: string
): SqlConnectionInputDto[] {
  const rows = buildAssetRows(assets, new Set<string>(), defaultUser, existingConnectionNames);
  return rows.filter((r) => r.dbKind).map((r) => assetToSqlConnection(r, apiServer));
}

/** The all-commands counterpart of {@link buildSyncInputs}: every command
 *  upserts by name. */
export function syncSnippets(commands: ApiCommandDto[], apiServer?: string): SnippetDto[] {
  return commands.map((command, i) =>
    commandToSnippet({ key: `${command.name}\u0000${i}`, command, state: 'new' }, apiServer)
  );
}

/** The db-server counterpart of {@link syncSnippets}: every command upserts
 *  into `sqlscripts.toml` by name — the sync's script cargo for database-kind
 *  servers, which the snippet cargo stays empty for. */
export function syncSqlScripts(commands: ApiCommandDto[], apiServer?: string): SqlScriptDto[] {
  return commands.map((command, i) =>
    commandToSqlScript({ key: `${command.name}\u0000${i}`, command, state: 'new' }, apiServer)
  );
}

/** Case-insensitive substring filter for the dialog's search box, matching the
 *  host search's spirit: name, address, user and tags on the asset side. */
export function filterRows(
  assets: AssetRow[],
  commands: CommandRow[],
  query: string
): { assets: AssetRow[]; commands: CommandRow[] } {
  const q = query.trim().toLowerCase();
  if (!q) return { assets, commands };
  const hit = (...fields: Array<string | undefined>): boolean =>
    fields.some((f) => f != null && f.toLowerCase().includes(q));
  return {
    assets: assets.filter((r) => hit(r.displayName, r.asset.hostname, r.user, ...(r.asset.tags ?? []))),
    commands: commands.filter((r) => hit(r.command.name, r.command.content))
  };
}
