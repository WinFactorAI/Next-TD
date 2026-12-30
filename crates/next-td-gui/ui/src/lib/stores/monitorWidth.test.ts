// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

import { clampWidth, parseWidth, MONITOR_MIN, MONITOR_MAX } from './monitorWidth';

const LOCAL_KEY = 'omnyssh-monitor-width';

async function fresh() {
  vi.resetModules();
  return (await import('./monitorWidth')).monitorWidth;
}

describe('clampWidth', () => {
  it('rounds into the band', () => {
    expect(clampWidth(320)).toBe(320);
    expect(clampWidth(320.6)).toBe(321);
    expect(clampWidth(0)).toBe(MONITOR_MIN);
    expect(clampWidth(99999)).toBe(MONITOR_MAX);
  });
});

describe('parseWidth', () => {
  it('takes numbers and numeric strings, defaults the rest', () => {
    expect(parseWidth(300)).toBe(300);
    expect(parseWidth('312')).toBe(312);
    expect(parseWidth('garbage')).toBe(288);
    expect(parseWidth(null)).toBe(288);
    // Out-of-band stored values come back inside it.
    expect(parseWidth(9999)).toBe(MONITOR_MAX);
  });
});

describe('monitor width store', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('defaults to the dock the app shipped with', async () => {
    const width = await fresh();
    expect(get(width)).toBe(288);
  });

  it('a drag updates live without writing, the pointer-up persists once', async () => {
    const width = await fresh();
    width.setSize(420.4);
    expect(get(width)).toBe(420);
    width.setSize(9);
    expect(get(width)).toBe(MONITOR_MIN); // a drag clamps
    expect(backend.set).not.toHaveBeenCalled();
    expect(localStorage.getItem(LOCAL_KEY)).toBeNull();

    width.commitSize();
    expect(localStorage.getItem(LOCAL_KEY)).toBe(String(MONITOR_MIN));
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('monitorWidth', MONITOR_MIN);
      expect(backend.save).toHaveBeenCalledTimes(1);
    });
  });

  it('the keyboard nudge persists each step, clamped', async () => {
    const width = await fresh();
    width.nudge(-1000);
    expect(get(width)).toBe(MONITOR_MIN);
    width.nudge(48);
    expect(get(width)).toBe(MONITOR_MIN + 48);
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('monitorWidth', MONITOR_MIN + 48);
    });
  });

  it('hydrates the canonical value only before an interaction', async () => {
    backend.get.mockResolvedValue(500);
    const width = await fresh();
    await width.hydrate();
    expect(get(width)).toBe(500);

    width.setSize(320);
    width.commitSize();
    backend.get.mockResolvedValue(500);
    await width.hydrate();
    expect(get(width)).toBe(320); // a settled interaction wins over a late canonical read
  });

  it('reads the localStorage mirror on first paint', async () => {
    localStorage.setItem(LOCAL_KEY, '352');
    const width = await fresh();
    expect(get(width)).toBe(352);
  });
});
