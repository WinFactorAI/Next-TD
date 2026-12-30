import { describe, expect, it } from 'vitest';
import { clampSize, parsePrefs, LEFT_MIN, LEFT_MAX, BOTTOM_MIN, BOTTOM_MAX } from './filePanel';

describe('clampSize', () => {
  it('keeps in-band sizes, rounded', () => {
    expect(clampSize(320, 'left')).toBe(320);
    expect(clampSize(300.6, 'bottom')).toBe(301);
  });

  it('clamps each dock to its own band', () => {
    expect(clampSize(0, 'left')).toBe(LEFT_MIN);
    expect(clampSize(99999, 'left')).toBe(LEFT_MAX);
    expect(clampSize(0, 'bottom')).toBe(BOTTOM_MIN);
    expect(clampSize(99999, 'bottom')).toBe(BOTTOM_MAX);
  });
});

describe('parsePrefs', () => {
  it('keeps a well-formed value', () => {
    expect(parsePrefs({ open: true, dock: 'bottom', size: 400 })).toEqual({
      open: true,
      dock: 'bottom',
      size: 400
    });
  });

  it('defaults unknown docks to left and clamps junk sizes', () => {
    expect(parsePrefs({ open: true, dock: 'middle', size: 5000 })).toEqual({
      open: true,
      dock: 'left',
      size: LEFT_MAX
    });
    expect(parsePrefs({ open: 1, dock: 'bottom', size: 'tall' })).toEqual({
      open: false,
      dock: 'bottom',
      size: 300
    });
  });

  it('drops junk input without throwing', () => {
    expect(parsePrefs(null)).toEqual({ open: false, dock: 'left', size: 300 });
    expect(parsePrefs('panel')).toEqual({ open: false, dock: 'left', size: 300 });
  });
});
