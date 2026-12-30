// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

// Same persistence shape as the dashboard view prefs (./dashboardView.test.ts):
// a fake Tauri store and a fresh module per test to reset the singleton.
const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

const LOCAL_KEY = 'next-td-server-tabs';

async function fresh() {
  vi.resetModules();
  return (await import('./serverTabs')).serverTabs;
}

describe('server tab prefs', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('starts both screens on All', async () => {
    const tabs = await fresh();
    expect(get(tabs)).toEqual({ dashboard: '', snippets: '' });
  });

  it('switches one screen without touching the other, mirroring as it goes', async () => {
    const tabs = await fresh();
    tabs.set('dashboard', 'srv-a');
    tabs.set('snippets', 'local');
    expect(get(tabs)).toEqual({ dashboard: 'srv-a', snippets: 'local' });
    expect(JSON.parse(localStorage.getItem(LOCAL_KEY) ?? '{}')).toEqual({
      dashboard: 'srv-a',
      snippets: 'local'
    });
  });

  it('writes the canonical tauri-plugin-store on a user switch', async () => {
    const tabs = await fresh();
    tabs.set('snippets', 'srv-b');
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('serverTabs', { dashboard: '', snippets: 'srv-b' });
      expect(backend.save).toHaveBeenCalled();
    });
  });

  it('hydrate applies the canonical value only before any interaction', async () => {
    backend.get.mockResolvedValue({ dashboard: 'srv-a', snippets: '' });
    const tabs = await fresh();
    await tabs.hydrate();
    expect(get(tabs).dashboard).toBe('srv-a');

    tabs.set('dashboard', '');
    backend.get.mockResolvedValue({ dashboard: 'srv-a', snippets: '' });
    await tabs.hydrate();
    expect(get(tabs).dashboard).toBe('');
  });

  it('untrusted values fall back per screen', async () => {
    localStorage.setItem(LOCAL_KEY, JSON.stringify({ dashboard: 7, snippets: 'srv-a' }));
    const tabs = await fresh();
    expect(get(tabs)).toEqual({ dashboard: '', snippets: 'srv-a' });
  });
});
