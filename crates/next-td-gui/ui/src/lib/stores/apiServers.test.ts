// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

// The canonical layer needs a fake Tauri store: Vitest has no runtime. A fresh
// module per test isolates the store singleton's `interacted`.
const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

async function fresh() {
  vi.resetModules();
  return (await import('./apiServers')).apiServers;
}

describe('apiServers store', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('adds an entry: store, mirror, and canonical write', async () => {
    const servers = await fresh();
    const id = servers.add({ name: 'Ops', url: 'http://localhost:8088', token: 'ntpat_x', defaultUser: 'deploy', secretKey: '', kind: 'db' });
    expect(id).toBeTruthy();
    expect(get(servers)).toHaveLength(1);
    expect(get(servers)[0].name).toBe('Ops');
    // The kind routes synced commands (db → SQL scripts); it must ride along.
    expect(get(servers)[0].kind).toBe('db');
    expect(localStorage.getItem('next-td-api-servers')).toContain('ntpat_x');
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('apiServers', get(servers));
      expect(backend.save).toHaveBeenCalled();
    });
  });

  it('updates one entry by id, leaving others untouched', async () => {
    const servers = await fresh();
    const a = servers.add({ name: 'A', url: 'http://a', token: 't1', defaultUser: '', secretKey: '', kind: 'ssh' });
    servers.add({ name: 'B', url: 'http://b', token: 't2', defaultUser: '', secretKey: '', kind: 'ssh' });
    servers.update(a, { name: 'A2', url: 'http://a2', token: 't1b', defaultUser: 'root', secretKey: '', kind: 'db' });
    const list = get(servers);
    expect(list.map((s) => s.name)).toEqual(['A2', 'B']);
    expect(list[0].id).toBe(a);
    expect(list[0].token).toBe('t1b');
    expect(list[0].kind).toBe('db');
  });

  it('removes one entry by id', async () => {
    const servers = await fresh();
    const a = servers.add({ name: 'A', url: 'http://a', token: 't1', defaultUser: '', secretKey: '', kind: 'ssh' });
    servers.add({ name: 'B', url: 'http://b', token: 't2', defaultUser: '', secretKey: '', kind: 'ssh' });
    servers.remove(a);
    expect(get(servers).map((s) => s.name)).toEqual(['B']);
  });

  it('moves one entry to a new index and persists the order', async () => {
    const servers = await fresh();
    const a = servers.add({ name: 'A', url: 'http://a', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' });
    const b = servers.add({ name: 'B', url: 'http://b', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' });
    servers.add({ name: 'C', url: 'http://c', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' });

    servers.move(a, 2);
    expect(get(servers).map((s) => s.name)).toEqual(['B', 'C', 'A']);
    expect(get(servers)[2].id).toBe(a);
    expect(JSON.parse(localStorage.getItem('next-td-api-servers')!)?.map((s: { name: string }) => s.name)).toEqual(['B', 'C', 'A']);
    await vi.waitFor(() => expect(backend.save).toHaveBeenCalled());

    // Out-of-range clamps; unknown ids and no-op moves keep the list.
    servers.move(a, -5);
    expect(get(servers).map((s) => s.name)).toEqual(['A', 'B', 'C']);
    servers.move('nope', 1);
    expect(get(servers).map((s) => s.name)).toEqual(['A', 'B', 'C']);
    servers.move(b, 99);
    expect(get(servers).map((s) => s.name)).toEqual(['A', 'C', 'B']);
    expect(get(servers)[2].id).toBe(b);
  });

  it('seeds from the localStorage mirror', async () => {
    localStorage.setItem(
      'next-td-api-servers',
      JSON.stringify([{ id: 'x', name: 'Seed', url: 'http://s', token: 't', defaultUser: 'ops' }])
    );
    const servers = await fresh();
    expect(get(servers)).toHaveLength(1);
    expect(get(servers)[0].defaultUser).toBe('ops');
  });

  it('hydrate applies the stored value; a fresh edit is not clobbered', async () => {
    backend.get.mockResolvedValue([{ id: 'y', name: 'Canonical', url: 'http://c', token: 't', defaultUser: '' }]);
    const servers = await fresh();
    await servers.hydrate();
    expect(get(servers)[0].name).toBe('Canonical');

    backend.get.mockResolvedValue([{ id: 'z', name: 'Stale', url: 'http://o', token: 't', defaultUser: '' }]);
    servers.add({ name: 'Fresh', url: 'http://f', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' });
    await servers.hydrate();
    expect(get(servers).some((s) => s.name === 'Stale')).toBe(false);
  });

  it('readEntries drops malformed rows instead of failing the list', async () => {
    const { readEntries } = await import('./apiServers');
    expect(
      readEntries([
        { id: 1, name: 'no' },
        { id: 'a', name: 'ok', url: 'http://a', token: 't' },
        // A pre-kind entry defaults to 'ssh', so existing next-terminal
        // setups keep their snippet routing; an explicit kind survives.
        { id: 'legacy', name: 'pre-kind', url: 'http://l', token: 't' },
        { id: 'db1', name: 'next-dbm', url: 'http://d', token: 't', kind: 'db' },
        { id: 'bad-kind', name: 'weird', url: 'http://w', token: 't', kind: 'ftp' },
        'garbage',
        null
      ])
    ).toEqual([
      { id: 'a', name: 'ok', url: 'http://a', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' },
      { id: 'legacy', name: 'pre-kind', url: 'http://l', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' },
      { id: 'db1', name: 'next-dbm', url: 'http://d', token: 't', defaultUser: '', secretKey: '', kind: 'db' },
      { id: 'bad-kind', name: 'weird', url: 'http://w', token: 't', defaultUser: '', secretKey: '', kind: 'ssh' }
    ]);
  });
});
