import { describe, expect, it } from 'vitest';
import {
  clampSize,
  EXPLORER_DEFAULT,
  EXPLORER_MAX,
  EXPLORER_MIN,
  parseSize,
  RESULTS_DEFAULT,
  RESULTS_MAX,
  RESULTS_MIN
} from './sqlLayout';

describe('clampSize', () => {
  it('clamps into the band and rounds to whole pixels', () => {
    expect(clampSize(80, EXPLORER_MIN, EXPLORER_MAX)).toBe(EXPLORER_MIN);
    expect(clampSize(9999, EXPLORER_MIN, EXPLORER_MAX)).toBe(EXPLORER_MAX);
    expect(clampSize(280.6, EXPLORER_MIN, EXPLORER_MAX)).toBe(281);
    expect(clampSize(-5, RESULTS_MIN, RESULTS_MAX)).toBe(RESULTS_MIN);
  });
});

describe('parseSize', () => {
  it('numbers and numeric strings count', () => {
    expect(parseSize(300, EXPLORER_MIN, EXPLORER_MAX, EXPLORER_DEFAULT)).toBe(300);
    expect(parseSize('300', EXPLORER_MIN, EXPLORER_MAX, EXPLORER_DEFAULT)).toBe(300);
  });

  it('everything else falls back to the default (and clamps in-band values)', () => {
    expect(parseSize(null, EXPLORER_MIN, EXPLORER_MAX, EXPLORER_DEFAULT)).toBe(EXPLORER_DEFAULT);
    expect(parseSize('garbage', RESULTS_MIN, RESULTS_MAX, RESULTS_DEFAULT)).toBe(
      RESULTS_DEFAULT
    );
    expect(parseSize(99999, RESULTS_MIN, RESULTS_MAX, RESULTS_DEFAULT)).toBe(RESULTS_MAX);
  });
});
