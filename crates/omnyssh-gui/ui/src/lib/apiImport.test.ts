import { describe, expect, it } from 'vitest';
import type { ApiAssetDto, ApiCommandDto } from '$lib/bindings';
import {
  assetToHostInput,
  buildAssetRows,
  buildCommandRows,
  buildSyncInputs,
  commandToSnippet,
  filterRows,
  hostDisplayName,
  isSshAsset,
  resolveUser,
  syncSnippets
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
});
