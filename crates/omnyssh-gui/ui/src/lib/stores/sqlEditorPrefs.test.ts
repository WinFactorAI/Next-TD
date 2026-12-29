import { describe, expect, it } from 'vitest';
import { parseSqlEditorPrefs, sqlEditorFontCss } from './sqlEditorPrefs';

describe('parseSqlEditorPrefs', () => {
  it('accepts a well-formed record', () => {
    expect(
      parseSqlEditorPrefs({ fontFamily: 'Menlo', fontSize: 15, colorScheme: 'dark' })
    ).toEqual({ fontFamily: 'Menlo', fontSize: 15, colorScheme: 'dark' });
  });

  it('clamps the size into the shared band and rounds fractions', () => {
    expect(parseSqlEditorPrefs({ fontSize: 99 }).fontSize).toBe(24);
    expect(parseSqlEditorPrefs({ fontSize: 1 }).fontSize).toBe(8);
    expect(parseSqlEditorPrefs({ fontSize: 13.6 }).fontSize).toBe(14);
  });

  it('drops unknown schemes and non-string fonts to defaults', () => {
    const prefs = parseSqlEditorPrefs({ fontFamily: 7, colorScheme: 'solarized-dark' });
    expect(prefs.fontFamily).toBe('');
    expect(prefs.colorScheme).toBe('follow');
  });

  it('non-objects fall through to defaults', () => {
    expect(parseSqlEditorPrefs(null)).toEqual({
      fontFamily: '',
      fontSize: 13,
      colorScheme: 'follow'
    });
    expect(parseSqlEditorPrefs('nope')).toEqual({
      fontFamily: '',
      fontSize: 13,
      colorScheme: 'follow'
    });
  });
});

describe('sqlEditorFontCss', () => {
  it("resolves a preset to its CSS stack ('SF Mono' gets quoted)", () => {
    expect(sqlEditorFontCss({ fontFamily: 'SF Mono', fontSize: 13, colorScheme: 'follow' })).toBe(
      '"SF Mono"'
    );
    expect(sqlEditorFontCss({ fontFamily: 'Menlo', fontSize: 13, colorScheme: 'follow' })).toBe(
      'Menlo'
    );
  });

  it("the system default ('') maps to undefined — the theme's own stack", () => {
    expect(sqlEditorFontCss({ fontFamily: '', fontSize: 13, colorScheme: 'follow' })).toBeUndefined();
  });
});
