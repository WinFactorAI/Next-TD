// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

const invoke = vi.fn();
vi.mock('$lib/ipc/commands', () => ({
  autostartIsEnabled: () => invoke('is'),
  autostartEnable: () => invoke('enable'),
  autostartDisable: () => invoke('disable')
}));

async function fresh() {
  vi.resetModules();
  const mod = await import('./autostart');
  return mod;
}

describe('autostart switch', () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it('seeds from the OS, not a remembered copy', async () => {
    invoke.mockImplementation((cmd: string) =>
      Promise.resolve(cmd === 'is' ? true : undefined)
    );
    const { autostart, hydrateAutostart } = await fresh();
    expect(get(autostart)).toBe(false);
    await hydrateAutostart();
    expect(get(autostart)).toBe(true);
    // Hydrating twice never re-reads: the OS answer cannot race a flip.
    invoke.mockClear();
    await hydrateAutostart();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('a flip is optimistic and reverts with the reason on refusal', async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === 'is') return Promise.resolve(false);
      if (cmd === 'enable') return Promise.reject(new Error('not allowed'));
      return Promise.resolve(undefined);
    });
    const { autostart, hydrateAutostart, toggleAutostart } = await fresh();
    await hydrateAutostart();
    const reasons: string[] = [];
    // Optimistic while the OS works…
    const flip = toggleAutostart((r) => reasons.push(r));
    expect(get(autostart)).toBe(true);
    await flip;
    expect(get(autostart)).toBe(false); // reverts
    expect(reasons).toEqual(['not allowed']);
  });

  it('the OS verdict after a successful flip wins', async () => {
    let enabled = false;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === 'is') return Promise.resolve(enabled);
      if (cmd === 'enable') {
        enabled = true;
        return Promise.resolve(undefined);
      }
      return Promise.resolve(undefined);
    });
    const { autostart, hydrateAutostart, toggleAutostart } = await fresh();
    await hydrateAutostart();
    await toggleAutostart(() => {});
    expect(get(autostart)).toBe(true);
  });
});
