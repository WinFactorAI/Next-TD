// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';
import { t, translate } from '$lib/i18n';
import { locale } from '$lib/stores/locale';

// A missing translation is a compile error (zh-CN is Record<MessageKey, string>),
// so these tests cover the runtime behaviour: interpolation, plural pick,
// reactive re-resolution, and the snapshot helper.
describe('i18n translator', () => {
  beforeEach(() => {
    localStorage.clear();
    locale.set('en');
  });

  // Other suites assert English labels through the same module singletons;
  // never leave a Chinese locale behind.
  afterEach(() => {
    locale.set('en');
    localStorage.clear();
  });

  it('translates under the current locale', () => {
    expect(translate('common.cancel')).toBe('Cancel');
    locale.set('zh-CN');
    expect(translate('common.cancel')).toBe('取消');
  });

  it('interpolates named params', () => {
    locale.set('en');
    expect(translate('dashboard.movedTo', { name: 'web-1', position: 2, total: 5 })).toBe(
      'web-1 moved to position 2 of 5'
    );
    locale.set('zh-CN');
    expect(translate('dashboard.movedTo', { name: 'web-1', position: 2, total: 5 })).toBe(
      'web-1 已移动到第 2 位（共 5 个）'
    );
  });

  it('leaves an unknown placeholder untouched instead of swallowing it', () => {
    expect(translate('settings.updates.manual.available', { version: '2.0.0' })).toBe(
      'Version 2.0.0 is available.'
    );
    expect(translate('settings.updates.manual.available')).toBe('Version {version} is available.');
  });

  it('re-resolves through the reactive store when the locale flips', () => {
    locale.set('en');
    expect(get(t)('sidebar.settings')).toBe('Settings');
    locale.set('zh-CN');
    expect(get(t)('sidebar.settings')).toBe('设置');
  });

  it('picks plural siblings by count at the call site', () => {
    locale.set('en');
    expect(translate('status.hosts_one', { count: 1 })).toBe('1 host');
    expect(translate('status.hosts_other', { count: 3 })).toBe('3 hosts');
    locale.set('zh-CN');
    expect(translate('status.hosts_other', { count: 3 })).toBe('3 台主机');
  });
});
