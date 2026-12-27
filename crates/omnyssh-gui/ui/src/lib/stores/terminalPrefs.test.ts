// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

// Same persistence shape as the dashboard view prefs (./dashboardView.test.ts):
// a fake Tauri store and a fresh module per test to reset the singleton.
const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

const LOCAL_KEY = 'omnyssh-terminal-prefs';

async function fresh() {
  vi.resetModules();
  return import('./terminalPrefs');
}

const DEFAULTS = { fontFamily: '', fontSize: 13, colorScheme: 'follow' };

describe('terminal prefs', () => {
  beforeEach(() => {
    localStorage.clear();
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  it('starts with the system font, size 13, following the app theme', async () => {
    const { terminalPrefs } = await fresh();
    expect(get(terminalPrefs)).toEqual(DEFAULTS);
  });

  it('setters change fields and mirror to localStorage', async () => {
    const { terminalPrefs } = await fresh();
    terminalPrefs.setFontFamily('JetBrains Mono');
    terminalPrefs.setFontSize(16);
    terminalPrefs.setColorScheme('dark');

    expect(get(terminalPrefs)).toEqual({
      fontFamily: 'JetBrains Mono',
      fontSize: 16,
      colorScheme: 'dark'
    });
    expect(JSON.parse(localStorage.getItem(LOCAL_KEY) ?? '{}')).toEqual(get(terminalPrefs));

    const reloaded = await fresh();
    expect(get(reloaded.terminalPrefs)).toEqual(get(terminalPrefs));
  });

  it('a user change writes the canonical tauri-plugin-store', async () => {
    const { terminalPrefs } = await fresh();
    terminalPrefs.setFontSize(16);
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('terminalPrefs', { ...DEFAULTS, fontSize: 16 });
      expect(backend.save).toHaveBeenCalled();
    });
  });

  it('font size stays inside the clamp whatever comes in', async () => {
    localStorage.setItem(
      LOCAL_KEY,
      JSON.stringify({ fontFamily: 'Menlo', fontSize: 400, colorScheme: 'light' })
    );
    const { terminalPrefs } = await fresh();
    expect(get(terminalPrefs)).toEqual({ fontFamily: 'Menlo', fontSize: 24, colorScheme: 'light' });
  });

  it('unknown values fall back per field', async () => {
    localStorage.setItem(LOCAL_KEY, JSON.stringify({ fontFamily: 7, fontSize: 'x', colorScheme: 'solarized' }));
    const { terminalPrefs } = await fresh();
    expect(get(terminalPrefs)).toEqual(DEFAULTS);
  });

  it('hydrate applies the canonical value only before any interaction', async () => {
    backend.get.mockResolvedValue({ fontFamily: 'Hack', fontSize: 14, colorScheme: 'dark' });
    const { terminalPrefs } = await fresh();
    await terminalPrefs.hydrate();
    expect(get(terminalPrefs)).toEqual({ fontFamily: 'Hack', fontSize: 14, colorScheme: 'dark' });

    // A user change after hydrate is never reverted by a later one.
    terminalPrefs.setFontSize(18);
    backend.get.mockResolvedValue({ fontFamily: 'Hack', fontSize: 14, colorScheme: 'dark' });
    await terminalPrefs.hydrate();
    expect(get(terminalPrefs).fontSize).toBe(18);
  });

  it('xtermFontFamily puts the chosen face first, system stack then nerd tail last', async () => {
    const { xtermFontFamily, terminalPrefs, SYSTEM_MONO, NERD_TAIL } = await fresh();
    expect(xtermFontFamily(get(terminalPrefs))).toBe(`${SYSTEM_MONO}, ${NERD_TAIL}`);
    terminalPrefs.setFontFamily('Fira Code');
    const stack = xtermFontFamily(get(terminalPrefs));
    expect(stack.startsWith('"Fira Code",')).toBe(true);
    expect(stack.endsWith(NERD_TAIL)).toBe(true);
  });
});

describe('per-terminal overrides', () => {
  it('resolvePrefs falls through per field and ignores an empty override', async () => {
    const { resolvePrefs } = await fresh();
    const global = { fontFamily: 'Menlo', fontSize: 14, colorScheme: 'follow' as const };
    expect(resolvePrefs(global)).toEqual(global);
    expect(resolvePrefs(global, {})).toEqual(global);
    expect(resolvePrefs(global, { fontSize: 18 })).toEqual({ ...global, fontSize: 18 });
    expect(resolvePrefs(global, { colorScheme: 'dracula' })).toEqual({ ...global, colorScheme: 'dracula' });
  });

  it('unknown persisted schemes still fall back to follow', async () => {
    localStorage.setItem(LOCAL_KEY, JSON.stringify({ colorScheme: 'solarized' }));
    const { terminalPrefs } = await fresh();
    expect(get(terminalPrefs).colorScheme).toBe('follow');
  });
});
