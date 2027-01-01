import { describe, expect, it } from 'vitest';
import type { ApiAssetDto, ApiCommandDto } from '$lib/bindings';
import {
  assetToHostInput,
  assetToSqlConnection,
  buildAssetRows,
  buildCommandRows,
  buildSyncDbInputs,
  buildSyncInputs,
  commandToSnippet,
  commandToSqlScript,
  dbKindFromProtocol,
  filterRows,
  hostDisplayName,
  isSshAsset,
  materializeKeys,
  resolveUser,
  syncSnippets,
  syncSqlScripts
} from './apiImport';

const asset = (partial: Partial<ApiAssetDto>): ApiAssetDto => ({
  hostname: '10.0.0.5',
  tags: [],
  ...partial
});

const command = (name: string, content: string): ApiCommandDto => ({ name, content });

describe('asset mapping', () => {
  it('only ssh (and unspecified) protocols are importable', () => {
    expect(isSshAsset(asset({ protocol: 'ssh' }))).toBe(true);
    expect(isSshAsset(asset({}))).toBe(true);
    expect(isSshAsset(asset({ protocol: 'SSH' }))).toBe(true);
    expect(isSshAsset(asset({ protocol: 'rdp' }))).toBe(false);
    expect(isSshAsset(asset({ protocol: 'vnc' }))).toBe(false);
  });

  it('database protocols map to a SQL dialect, everything else to none', () => {
    expect(dbKindFromProtocol('mysql')).toBe('mySql');
    expect(dbKindFromProtocol(' MariaDB ')).toBe('mySql');
    expect(dbKindFromProtocol('PostgreSQL')).toBe('postgres');
    expect(dbKindFromProtocol('pg')).toBe('postgres');
    expect(dbKindFromProtocol('ssh')).toBeNull();
    expect(dbKindFromProtocol('vnc')).toBeNull();
    expect(dbKindFromProtocol(null)).toBeNull();
    expect(dbKindFromProtocol(undefined)).toBeNull();
  });

  it('db rows import as connections and resolve exists against saved connections', () => {
    const rows = buildAssetRows(
      [asset({ name: 'prod', protocol: 'mysql' }), asset({ name: 'newpg', protocol: 'postgres' })],
      new Set(['unrelated-host']),
      'root',
      new Set(['prod'])
    );
    expect(rows[0]).toMatchObject({ importable: true, dbKind: 'mySql', state: 'exists', hostName: 'prod' });
    expect(rows[1]).toMatchObject({ importable: true, dbKind: 'postgres', state: 'new' });
    // A vnc row stays unimportable and carries no dialect.
    const [vnc] = buildAssetRows([asset({ name: 'screen', protocol: 'vnc' })], new Set(), '');
    expect(vnc).toMatchObject({ importable: false, dbKind: null });
  });

  it('the connection payload maps the asset and attributes its server', () => {
    const [row] = buildAssetRows(
      [asset({ name: 'prod', protocol: 'postgres', port: 6543, username: 'app', password: ' pw ' })],
      new Set(),
      'root'
    );
    expect(assetToSqlConnection(row, 'srv1')).toEqual({
      id: null,
      name: 'prod',
      kind: 'postgres',
      host: '10.0.0.5',
      port: 6543,
      username: 'app',
      password: 'pw',
      defaultDb: undefined,
      apiServer: 'srv1',
      tags: []
    });
    // The asset's tags ride along — they drive the db-card grouping.
    const [tagged] = buildAssetRows([asset({ name: 'db', protocol: 'mysql', tags: ['prod', 'web'] })], new Set(), '');
    expect(assetToSqlConnection(tagged).tags).toEqual(['prod', 'web']);
    // Port falls back to the dialect default when the asset carries none.
    const [my] = buildAssetRows([asset({ name: 'm', protocol: 'mysql' })], new Set(), '');
    expect(assetToSqlConnection(my).port).toBe(3306);
    const [pg] = buildAssetRows([asset({ name: 'p', protocol: 'postgres' })], new Set(), '');
    expect(assetToSqlConnection(pg).port).toBe(5432);
  });

  it('the one-click sync turns db assets into by-name upserts only', () => {
    const inputs = buildSyncDbInputs(
      [asset({ name: 'prod', protocol: 'mysql' }), asset({ name: 'web', protocol: 'ssh' }), asset({ name: 'v', protocol: 'vnc' })],
      new Set(['prod']),
      'root',
      'srv1'
    );
    expect(inputs).toHaveLength(1);
    expect(inputs[0]).toMatchObject({ name: 'prod', kind: 'mySql', apiServer: 'srv1' });
  });

  it('key materialization never touches db rows', async () => {
    const rows = buildAssetRows(
      [
        asset({ name: 'web', protocol: 'ssh', privateKey: '-----BEGIN x' }),
        asset({ name: 'prod', protocol: 'mysql', privateKey: '-----BEGIN x' })
      ],
      new Set(),
      ''
    );
    const wrote: string[] = [];
    const paths = await materializeKeys(rows, async (name) => {
      wrote.push(name);
      return `/keys/${name}`;
    });
    expect(wrote).toEqual(['web']);
    expect(paths.size).toBe(1);
  });

  it('display name falls back name → remark → address', () => {
    expect(hostDisplayName(asset({ name: 'web' }))).toBe('web');
    expect(hostDisplayName(asset({ remark: 'primary db' }))).toBe('primary db');
    expect(hostDisplayName(asset({}))).toBe('10.0.0.5');
  });

  it('username chain: asset field → server default → blank', () => {
    expect(resolveUser(asset({ username: 'deploy' }), 'root')).toBe('deploy');
    expect(resolveUser(asset({ username: '  ' }), 'root')).toBe('root');
    expect(resolveUser(asset({}), '  ')).toBe('');
  });

  it('rows resolve local state and dedup picked new names', () => {
    const rows = buildAssetRows(
      [asset({ name: 'web' }), asset({ name: 'web' }), asset({ name: 'db' })],
      new Set(['db']),
      'root'
    );
    expect(rows[0]).toMatchObject({ hostName: 'web', state: 'new' });
    // A same-batch sibling gets a deduped name, not an overwrite.
    expect(rows[1]).toMatchObject({ hostName: 'web #2', state: 'new' });
    // A local host already owns the name: picking means update-in-place, so the
    // row keeps the exact name (no #2 shadow copy next to the real host).
    expect(rows[2]).toMatchObject({ hostName: 'db', state: 'exists' });
  });

  it('the host payload carries address, resolved user, tags and remark as notes', () => {
    const [row] = buildAssetRows(
      [asset({ name: 'web', port: 2222, username: 'ops', tags: ['prod', 'web'], remark: 'primary' })],
      new Set(),
      'root'
    );
    const input = assetToHostInput(row);
    expect(input).toMatchObject({
      name: 'web',
      hostname: '10.0.0.5',
      user: 'ops',
      port: 2222,
      tags: ['prod', 'web'],
      notes: 'primary',
      monitoring: 'ssh'
    });
    expect(input.password).toBeUndefined();
    expect(input.localForwards).toEqual([]);
  });

  it('credentials the server hands out ride the payload, blank reads as none', () => {
    const [row] = buildAssetRows(
      [asset({ name: 'web', password: 's3cret', privateKey: '-----BEGIN OPENSSH PRIVATE KEY-----\nx' })], // hygiene-guard: test fixture
      new Set(),
      'root'
    );
    const withKeys = assetToHostInput(row, 'srv', new Map([['web', '/home/me/.ssh/next-td-sync-web.key']]));
    expect(withKeys.password).toBe('s3cret');
    expect(withKeys.identityFile).toBe('/home/me/.ssh/next-td-sync-web.key');
    // No keyPaths (or a credentials-less asset): both stay undefined, so the
    // backend's upsert preserves whatever the local host already has.
    const bare = assetToHostInput(row);
    expect(bare.identityFile).toBeUndefined();
    const [blank] = buildAssetRows([asset({ name: 'db', password: '   ' })], new Set(), 'root');
    expect(assetToHostInput(blank).password).toBeUndefined();
  });
});

describe('materializeKeys', () => {
  const rows = buildAssetRows(
    [
      asset({ name: 'web', privateKey: '-----BEGIN OPENSSH PRIVATE KEY-----\nweb' }), // hygiene-guard: test fixture
      asset({ name: 'db' }),
      asset({ name: 'vnc', protocol: 'vnc', privateKey: '-----BEGIN x' })
    ],
    new Set(),
    'root'
  );

  it('writes a key file per carried key, keyed by the import host name', async () => {
    const wrote: Array<[string, string]> = [];
    const paths = await materializeKeys(rows, async (hostName, pem) => {
      wrote.push([hostName, pem]);
      return `/k/${hostName}.key`;
    });
    expect(wrote).toEqual([['web', '-----BEGIN OPENSSH PRIVATE KEY-----\nweb']]); // hygiene-guard: test fixture
    expect(paths.get('web')).toBe('/k/web.key');
    expect(paths.size).toBe(1);
  });

  it('a refused write rejects, so the import stops instead of landing keyless', async () => {
    await expect(
      materializeKeys(rows, async () => {
        throw new Error('not PEM private key text');
      })
    ).rejects.toThrow('not PEM private key text');
  });
});

describe('command mapping', () => {
  it('rows resolve new/exists by snippet name', () => {
    const rows = buildCommandRows([command('df', 'df -h'), command('dup', 'x')], new Set(['dup']));
    expect(rows[0].state).toBe('new');
    expect(rows[1].state).toBe('exists');
  });

  it('the snippet payload is global-scope with the content verbatim', () => {
    const [row] = buildCommandRows([command('磁盘', 'df -h')], new Set());
    expect(commandToSnippet(row)).toEqual({
      name: '磁盘',
      command: 'df -h',
      scope: 'global',
      host: undefined,
      tags: undefined,
      params: undefined
    });
  });

  it('the db-server payload is a script with the SQL verbatim, attributed to its server', () => {
    const [row] = buildCommandRows([command('清理订单表', 'TRUNCATE TABLE orders;')], new Set());
    expect(commandToSqlScript(row, 'srv1')).toEqual({
      name: '清理订单表',
      content: 'TRUNCATE TABLE orders;',
      origin: 'srv1'
    });
  });
});

describe('filterRows', () => {
  const assets = buildAssetRows(
    [asset({ name: 'web-prod', tags: ['prod'] }), asset({ name: 'db', username: 'ops' })],
    new Set(),
    ''
  );
  const commands = buildCommandRows([command('磁盘', 'df -h'), command('uptime', 'uptime')], new Set());

  it('empty query keeps everything', () => {
    expect(filterRows(assets, commands, '  ')).toEqual({ assets, commands });
  });

  it('matches case-insensitively across name, address, user, tags, content', () => {
    const byTag = filterRows(assets, commands, 'PROD');
    expect(byTag.assets).toHaveLength(1);
    expect(byTag.commands).toHaveLength(0);

    const byUser = filterRows(assets, commands, 'ops');
    expect(byUser.assets.map((r) => r.displayName)).toEqual(['db']);

    const byContent = filterRows(assets, commands, 'df');
    expect(byContent.commands.map((r) => r.command.name)).toEqual(['磁盘']);
  });
});

describe('full-sync payloads (dashboard sync button)', () => {
  it('upserts existing names in place and dedups only new ones', () => {
    const inputs = buildSyncInputs(
      [asset({ name: 'web', hostname: '10.0.0.5' })],
      new Map([['web', 'deploy']]),
      ''
    );
    // Matching the local name → update in place, no #2 shadow copy.
    expect(inputs[0]).toMatchObject({ name: 'web', hostname: '10.0.0.5', user: 'deploy' });

    // Two same-name NEW assets: the sibling gets the #2 suffix so neither
    // silently overwrites the other; both land as separate hosts.
    const batch = buildSyncInputs(
      [asset({ name: 'db', hostname: '10.0.0.7' }), asset({ name: 'db', hostname: '10.0.0.8' })],
      new Map(),
      ''
    );
    expect(batch.map((h) => h.name)).toEqual(['db', 'db #2']);
  });

  it('a blank user falls back to the local login user, never regressing it', () => {
    const [input] = buildSyncInputs([asset({ name: 'web', username: null })], new Map([['web', 'deploy']]), '');
    expect(input.user).toBe('deploy');
    // An explicit server default still wins over the local user.
    const [byDefault] = buildSyncInputs([asset({ name: 'web', username: null })], new Map([['web', 'deploy']]), 'root');
    expect(byDefault.user).toBe('root');
  });

  it('non-ssh assets stay out; every command upserts by name', () => {
    const inputs = buildSyncInputs([asset({ name: 'vnc', protocol: 'vnc' })], new Map(), '');
    expect(inputs).toHaveLength(0);
    expect(syncSnippets([command('a', 'ls'), command('b', 'df')])).toMatchObject([
      { name: 'a', command: 'ls', scope: 'global' },
      { name: 'b', command: 'df', scope: 'global' }
    ]);
  });

  it('db-protocol assets stay out of the host sync batch', () => {
    const inputs = buildSyncInputs(
      [asset({ name: 'shop', protocol: 'mysql' }), asset({ name: 'pg', protocol: 'postgres' }), asset({ name: 'web', protocol: 'ssh' })],
      new Map(),
      'root'
    );
    expect(inputs.map((h) => h.name)).toEqual(['web']);
  });

  it('a db server\'s whole command list rides the mirror as attributed scripts', () => {
    // The db-server twin of the snippet sync: SQL text, attributed, nothing
    // global-scope or host-scoped riding along. The dashboard sync hands
    // this whole list to `sql_mirror_scripts` — the library replaces that
    // server's set wholesale, same-named rows included.
    expect(syncSqlScripts([command('查表', 'SELECT 1'), command('清理', 'TRUNCATE t')], 'srv1')).toEqual([
      { name: '查表', content: 'SELECT 1', origin: 'srv1' },
      { name: '清理', content: 'TRUNCATE t', origin: 'srv1' }
    ]);
  });
});
