// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

const LOCAL_KEY = 'next-td-monitor-panel';

async function fresh() {
  vi.resetModules();
  return (await import('./monitorPanel')).monitorPanel;
}

describe('monitor panel pref', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('defaults to pinned on', async () => {
    const panel = await fresh();
    expect(get(panel)).toBe(true);
  });

  it('toggles, mirrors and persists', async () => {
    const panel = await fresh();
    panel.toggle();
    expect(get(panel)).toBe(false);
    expect(localStorage.getItem(LOCAL_KEY)).toBe('false');
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('monitorPanel', false);
      expect(backend.save).toHaveBeenCalled();
    });
    panel.set(true);
    expect(get(panel)).toBe(true);
  });

  it('hydrates the canonical value only before an interaction', async () => {
    backend.get.mockResolvedValue(false);
    const panel = await fresh();
    await panel.hydrate();
    expect(get(panel)).toBe(false);
    panel.toggle();
    backend.get.mockResolvedValue(false);
    await panel.hydrate();
    expect(get(panel)).toBe(true);
  });
});
