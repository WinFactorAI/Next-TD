import { describe, expect, it } from 'vitest';
import { parsePrefs } from './viewerPrefs';

// The store half is the settings.ts pattern already covered there; the pure
// coercion is this module's own logic.

describe('parsePrefs', () => {
  it('keeps a well-formed value and defaults wrap off', () => {
    expect(parsePrefs({ wrap: true })).toEqual({ wrap: true });
    expect(parsePrefs({ wrap: false })).toEqual({ wrap: false });
    expect(parsePrefs({})).toEqual({ wrap: false });
  });

  it('drops unknown fields and junk input without throwing', () => {
    expect(parsePrefs({ wrap: true, zoom: 9 })).toEqual({ wrap: true });
    expect(parsePrefs({ wrap: 'yes' })).toEqual({ wrap: false });
    expect(parsePrefs(null)).toEqual({ wrap: false });
    expect(parsePrefs('wrapped')).toEqual({ wrap: false });
    expect(parsePrefs(3)).toEqual({ wrap: false });
  });
});
