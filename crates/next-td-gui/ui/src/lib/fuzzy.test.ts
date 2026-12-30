import { describe, expect, it } from 'vitest';
import { fuzzyFilter, fuzzyScore } from './fuzzy';

describe('fuzzyScore', () => {
  it('non-matching sequences are null, not zero', () => {
    expect(fuzzyScore('zqx', 'app.log')).toBeNull();
    expect(fuzzyScore('plog', 'app.log')).not.toBeNull();
  });

  it('a direct substring beats a scattered subsequence', () => {
    const direct = fuzzyScore('app', 'app.log');
    const scattered = fuzzyScore('apl', 'app.log');
    expect(direct!).toBeGreaterThan(scattered!);
  });

  it('boundary and basename matches beat deep middles', () => {
    const start = fuzzyScore('app', 'app.log');
    const middle = fuzzyScore('app', 'trap-apple');
    expect(start!).toBeGreaterThan(middle!);
    const base = fuzzyScore('conf', 'etc/nginx/nginx.conf');
    const dir = fuzzyScore('nginx', 'etc/nginx/nginx.conf');
    expect(base!).toBeGreaterThan(dir!);
  });

  it('matching is case-insensitive; the empty query matches everything at 0', () => {
    expect(fuzzyScore('AL', 'app.log')).not.toBeNull();
    expect(fuzzyScore('', 'anything')).toBe(0);
  });
});

describe('fuzzyFilter', () => {
  const files = ['nginx.conf', 'app.log', 'apache.log', 'src'];

  it('ranks best-first and drops non-matches; blank keeps everything as-is', () => {
    expect(fuzzyFilter('log', files, (f) => f)).toEqual(['app.log', 'apache.log']);
    expect(fuzzyFilter('conf', files, (f) => f)).toEqual(['nginx.conf']);
    expect(fuzzyFilter('   ', files, (f) => f)).toBe(files);
  });

  it('ties keep their input order (stable)', () => {
    const pair = ['b/app.log', 'a/app.log'];
    expect(fuzzyFilter('app', pair, (f) => f)).toEqual(pair);
  });
});
