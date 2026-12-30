// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// The canonical layer needs a fake Tauri store: Vitest has no runtime. A fresh
// module per test isolates the store singleton's `interacted`.
const backend = { get: vi.fn(), set: vi.fn(), save: vi.fn() };
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn(async () => backend) }));

async function freshLocale() {
  vi.resetModules();
  return (await import('./locale')).locale;
}

describe('locale canonical persistence', () => {
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.lang = 'en';
    backend.get.mockReset();
    backend.set.mockReset().mockResolvedValue(undefined);
    backend.save.mockReset().mockResolvedValue(undefined);
  });

  // Never leave a Chinese locale (or its mirror) behind for other suites.
  afterEach(() => {
    localStorage.clear();
  });

  it('writes the canonical store on a user flip', async () => {
    const locale = await freshLocale();
    locale.set('zh-CN');
    await vi.waitFor(() => {
      expect(backend.set).toHaveBeenCalledWith('locale', 'zh-CN');
      expect(backend.save).toHaveBeenCalled();
    });
  });

  it('reflects the locale on the document root language', async () => {
    const locale = await freshLocale();
    locale.set('zh-CN');
    expect(document.documentElement.lang).toBe('zh-CN');
    expect(localStorage.getItem('next-td-locale')).toBe('zh-CN');
  });

  it('seeds from the localStorage mirror without the canonical store', async () => {
    localStorage.setItem('next-td-locale', 'zh-CN');
    const locale = await freshLocale();
    let seen: string | undefined;
    locale.subscribe((v) => (seen = v))();
    expect(seen).toBe('zh-CN');
  });

  it('hydrate applies the stored value and refreshes the mirror', async () => {
    backend.get.mockResolvedValue('zh-CN');
    const locale = await freshLocale();
    await locale.hydrate();
    expect(document.documentElement.lang).toBe('zh-CN');
    // Mirror must be rewritten or the next boot script repaints the stale locale.
    expect(localStorage.getItem('next-td-locale')).toBe('zh-CN');
  });

  it('hydrate does not clobber a fresh user toggle', async () => {
    backend.get.mockResolvedValue('en'); // stale persisted value
    const locale = await freshLocale();
    locale.set('zh-CN'); // user acts before the async hydrate resolves
    await locale.hydrate();
    expect(document.documentElement.lang).toBe('zh-CN');
  });
});
