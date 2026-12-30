// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

// Same persistence shape as the terminal prefs (./terminalPrefs.test.ts): a
// fake Tauri store and a fresh module per test to reset the singleton.
const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

const LOCAL_KEY = 'next-td-terminal-overrides';

async function fresh() {
  vi.resetModules();
  return import('./terminalOverrides');
}

describe('terminal overrides (per host, persisted)', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('sets, merges and clears per-host fields, mirroring as it goes', async () => {
    const { terminalOverrides, terminalTune } = await fresh();
    terminalTune.set('web-1', { fontSize: 16 });
    terminalTune.set('web-1', { colorScheme: 'nord' });
    expect(get(terminalOverrides)['web-1']).toEqual({ fontSize: 16, colorScheme: 'nord' });

    // A different host never touches it.
    terminalTune.set('db-1', { fontFamily: 'Hack' });
    expect(get(terminalOverrides)['db-1']).toEqual({ fontFamily: 'Hack' });
    expect(get(terminalOverrides)['web-1']).toEqual({ fontSize: 16, colorScheme: 'nord' });

    // undefined clears just that field; an emptied host drops out entirely.
    terminalTune.set('web-1', { fontSize: undefined });
    expect(get(terminalOverrides)['web-1']).toEqual({ colorScheme: 'nord' });
    terminalTune.clear('web-1');
    expect('web-1' in get(terminalOverrides)).toBe(false);

    expect(JSON.parse(localStorage.getItem(LOCAL_KEY) ?? '{}')).toEqual({
      'db-1': { fontFamily: 'Hack' }
    });
  });

  it('writes the canonical tauri-plugin-store on a user change', async () => {
    const { terminalTune } = await fresh();
    terminalTune.set('web-1', { fontSize: 18 });
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('terminalOverrides', { 'web-1': { fontSize: 18 } });
      expect(backend.save).toHaveBeenCalled();
    });
  });

  it('a fresh load initialises from the mirror and survives it', async () => {
    const { terminalTune } = await fresh();
    terminalTune.set('web-1', { colorScheme: 'dracula', fontSize: 14 });
    const { terminalOverrides: reloaded } = await fresh();
    expect(get(reloaded)['web-1']).toEqual({ colorScheme: 'dracula', fontSize: 14 });
  });

  it('hydrate applies the canonical value only before any interaction', async () => {
    backend.get.mockResolvedValue({ 'db-1': { fontSize: 11 } });
    const { terminalOverrides, terminalTune } = await fresh();
    await terminalOverrides.hydrate();
    expect(get(terminalOverrides)['db-1']).toEqual({ fontSize: 11 });

    terminalTune.set('db-1', { fontSize: 20 });
    backend.get.mockResolvedValue({ 'db-1': { fontSize: 11 } });
    await terminalOverrides.hydrate();
    expect(get(terminalOverrides)['db-1']).toEqual({ fontSize: 20 });
  });

  it('untrusted values fall back per field and empty hosts drop out', async () => {
    localStorage.setItem(
      LOCAL_KEY,
      JSON.stringify({
        'web-1': { fontSize: 999, colorScheme: 'solarized', fontFamily: 7 },
        'db-1': { colorScheme: 'follow' }
      })
    );
    const { terminalOverrides } = await fresh();
    expect(get(terminalOverrides)).toEqual({ 'web-1': { fontSize: 24 } });
  });
});
