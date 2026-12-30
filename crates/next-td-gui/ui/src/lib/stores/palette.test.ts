import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';
import type { ConnectionStatusDto, HostDto } from '$lib/bindings';
import type { Session } from './sessions';
import { palette, paletteItems, paletteSignature, nextIndex, hostStatusDot } from './palette';

function host(name: string, extra: Partial<HostDto> = {}): HostDto {
  return {
    name,
    hostname: `${name}.example.com`,
    user: 'deploy',
    port: 22,
    tags: [],
    source: 'manual',
    hasKey: false,
    monitoring: 'ssh',
    localForwards: [],
    tunnelAutostart: false,
    forwardAgent: false,
    ...extra
  };
}

function session(id: number, hostName: string, kind: Session['kind'] = 'terminal'): Session {
  return { id, kind, hostName, status: 'connecting' };
}

describe('paletteItems — filter & sections', () => {
  const hosts = [host('web-1', { tags: ['prod'] }), host('db-1', { user: 'root' }), host('web-2')];
  const sessions = [session(1, 'web-1', 'terminal'), session(2, 'db-1', 'sftp')];

  it('navigator lists sessions first, then hosts, then commands', () => {
    const items = paletteItems('navigate', hosts, sessions, '');
    expect(items.map((i) => i.kind)).toEqual(['session', 'session', 'host', 'host', 'host', 'command']);
  });

  it('matches the streamer command by its label, in the navigator only', () => {
    const toggle = { kind: 'command', id: 'toggle-streamer', label: 'palette.toggleStreamer' };
    expect(paletteItems('navigate', hosts, sessions, 'streamer')).toEqual([toggle]);
    expect(paletteItems('navigate', hosts, sessions, 'toggle mode')).toEqual([toggle]);
    expect(paletteItems('navigate', hosts, sessions, 'web')).not.toContainEqual(toggle);
    expect(paletteItems('pickHost', hosts, sessions, 'streamer')).toEqual([]);
  });

  it('picker lists only hosts', () => {
    const items = paletteItems('pickHost', hosts, sessions, '');
    expect(items.every((i) => i.kind === 'host')).toBe(true);
    expect(items).toHaveLength(3);
  });

  it('filters hosts by name, hostname, user and tags', () => {
    expect(paletteItems('pickHost', hosts, [], 'web').map((i) => i.kind === 'host' && i.host.name))
      .toEqual(['web-1', 'web-2']);
    expect(paletteItems('pickHost', hosts, [], 'root')).toHaveLength(1); // db-1 by user
    expect(paletteItems('pickHost', hosts, [], 'prod')).toHaveLength(1); // web-1 by tag
    expect(paletteItems('pickHost', hosts, [], 'example.com')).toHaveLength(3); // hostname
  });

  it('requires every whitespace-separated token to match (AND)', () => {
    expect(paletteItems('pickHost', hosts, [], 'web prod').map((i) => i.kind === 'host' && i.host.name))
      .toEqual(['web-1']);
    expect(paletteItems('pickHost', hosts, [], 'web root')).toHaveLength(0);
  });

  it('filters sessions by host name and kind in the navigator', () => {
    expect(paletteItems('navigate', [], sessions, 'sftp').map((i) => i.kind === 'session' && i.session.id))
      .toEqual([2]);
    expect(paletteItems('navigate', [], sessions, 'web')).toHaveLength(1);
  });

  it('an empty query keeps everything', () => {
    expect(paletteItems('navigate', hosts, sessions, '   ')).toHaveLength(6);
  });

  it('lists a shared host name once, as its first host, whatever the query', () => {
    const twins = [host('web-1'), host('web-1', { hostname: 'twin.example.com' })];
    expect(paletteItems('pickHost', twins, [], '')).toEqual([{ kind: 'host', host: twins[0] }]);
    expect(paletteItems('navigate', twins, [], 'twin')).toHaveLength(0);
  });
});

describe('paletteSignature — stable across volatile updates', () => {
  it('is identical when only a session status changes (no spurious highlight reset)', () => {
    const connecting = paletteItems('navigate', [host('web-1')], [session(1, 'web-1')], '');
    const connected = paletteItems(
      'navigate',
      [host('web-1')],
      [{ ...session(1, 'web-1'), status: 'connected' }],
      ''
    );
    expect(paletteSignature(connecting)).toBe(paletteSignature(connected));
  });

  it('changes when a row is added, removed, or reordered', () => {
    const base = paletteItems('navigate', [host('web-1'), host('web-2')], [], '');
    expect(paletteSignature(base)).not.toBe(
      paletteSignature(paletteItems('navigate', [host('web-1')], [], ''))
    );
    expect(paletteSignature(base)).not.toBe(
      paletteSignature(paletteItems('navigate', [host('web-2'), host('web-1')], [], ''))
    );
  });

  it('changes when a session row appears', () => {
    const withoutSession = paletteItems('navigate', [host('web-1')], [], '');
    const withSession = paletteItems('navigate', [host('web-1')], [session(1, 'web-1')], '');
    expect(paletteSignature(withoutSession)).not.toBe(paletteSignature(withSession));
  });

  it('changes when the query drops the command row', () => {
    const all = paletteItems('navigate', [host('web-1')], [], '');
    const hostOnly = paletteItems('navigate', [host('web-1')], [], 'web');
    expect(paletteSignature(all)).toBe(`h:web-1\u0000c:toggle-streamer`);
    expect(paletteSignature(hostOnly)).toBe('h:web-1');
  });
});

describe('nextIndex — wrapping selection', () => {
  it('moves forward and wraps past the end', () => {
    expect(nextIndex(0, 1, 3)).toBe(1);
    expect(nextIndex(2, 1, 3)).toBe(0);
  });

  it('moves back and wraps past the start', () => {
    expect(nextIndex(0, -1, 3)).toBe(2);
    expect(nextIndex(1, -1, 3)).toBe(0);
  });

  it('stays at 0 for an empty list', () => {
    expect(nextIndex(0, 1, 0)).toBe(0);
    expect(nextIndex(0, -1, 0)).toBe(0);
  });
});

describe('hostStatusDot — connection state → dot', () => {
  const dot = (status: ConnectionStatusDto | undefined) => hostStatusDot(status);
  it('connected is ok, failed is offline, everything else neutral', () => {
    expect(dot({ kind: 'connected' })).toBe('ok');
    expect(dot({ kind: 'failed', message: 'x' })).toBe('off');
    expect(dot({ kind: 'connecting' })).toBe('unknown');
    expect(dot({ kind: 'unknown' })).toBe('unknown');
    expect(dot(undefined)).toBe('unknown');
  });
});

describe('palette store — modes & picker resolution', () => {
  beforeEach(() => palette.close());

  it('open() shows the navigator', () => {
    palette.open();
    expect(get(palette)).toEqual({ open: true, mode: 'navigate' });
  });

  it('pickHost() resolves with the chosen host and closes', async () => {
    const pending = palette.pickHost();
    expect(get(palette)).toEqual({ open: true, mode: 'pickHost' });
    const chosen = host('web-1');
    palette.choose(chosen);
    await expect(pending).resolves.toEqual(chosen);
    expect(get(palette)).toEqual({ open: false, mode: 'navigate' });
  });

  it('closing a pending picker resolves null', async () => {
    const pending = palette.pickHost();
    palette.close();
    await expect(pending).resolves.toBeNull();
  });

  it('opening the navigator cancels a pending picker (resolves null)', async () => {
    const pending = palette.pickHost();
    palette.open();
    await expect(pending).resolves.toBeNull();
    expect(get(palette)).toEqual({ open: true, mode: 'navigate' });
  });

  // The db picker is the SQL spawner's twin of pickHost: choose resolves the
  // connection, close/open settle null so no caller hangs.
  it('pickDbConnection() resolves with the chosen connection and closes', async () => {
    const pending = palette.pickDbConnection();
    expect(get(palette)).toEqual({ open: true, mode: 'pickDb' });
    const chosen = {
      id: 1,
      name: 'local',
      kind: 'mySql' as const,
      host: '127.0.0.1',
      port: 3306,
      username: 'root',
      defaultDb: null,
      tags: []
    };
    palette.chooseDb(chosen);
    await expect(pending).resolves.toEqual(chosen);
    expect(get(palette)).toEqual({ open: false, mode: 'navigate' });
  });

  it('closing a pending db picker resolves null', async () => {
    const pending = palette.pickDbConnection();
    palette.close();
    await expect(pending).resolves.toBeNull();
  });

  it('the db picker lists only connections, filtered by the query', () => {
    const connections = [
      { id: 1, name: 'local mysql', kind: 'mySql' as const, host: '127.0.0.1', port: 3306, username: 'root', defaultDb: null, tags: [] },
      { id: 2, name: 'prod pg', kind: 'postgres' as const, host: 'db.example.com', port: 5432, username: 'app', defaultDb: 'app', tags: ['prod'] }
    ];
    const items = paletteItems('pickDb', [], [], '', connections);
    expect(items).toHaveLength(2);
    expect(items[0]).toMatchObject({ kind: 'connection' });
    const filtered = paletteItems('pickDb', [], [], 'prod pg', connections);
    expect(filtered).toHaveLength(1);
    expect(filtered[0]).toMatchObject({ kind: 'connection', connection: { id: 2 } });
  });
});
