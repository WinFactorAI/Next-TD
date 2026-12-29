import { describe, expect, it } from 'vitest';
import { isNumericColumn, nextSortDir, sortResultRows } from './sqlResultGrid';

describe('isNumericColumn', () => {
  it('all-numeric columns count (int, float, negative)', () => {
    expect(isNumericColumn(['1', '2.5', '-3', null])).toBe(true);
  });

  it('one text value makes the column text; blanks and NULLs are not evidence', () => {
    expect(isNumericColumn(['1', '2', 'abc'])).toBe(false);
    expect(isNumericColumn(['1', '2', ''])).toBe(true);
    expect(isNumericColumn([null, null])).toBe(false);
  });
});

describe('nextSortDir', () => {
  it('cycles unset → asc → desc → unset', () => {
    expect(nextSortDir(null)).toBe('asc');
    expect(nextSortDir('asc')).toBe('desc');
    expect(nextSortDir('desc')).toBeNull();
  });
});

describe('sortResultRows', () => {
  const rows = [
    ['3', 'banana'],
    ['1', 'apple'],
    ['10', null],
    ['2', 'cherry']
  ];

  it('numeric columns sort by value, not text (10 after 9)', () => {
    const sorted = sortResultRows(rows, 0, 'asc');
    expect(sorted.map((r) => r[0])).toEqual(['1', '2', '3', '10']);
  });

  it('descending reverses values but NULLs still sink', () => {
    const sorted = sortResultRows(rows, 0, 'desc');
    expect(sorted.map((r) => r[0])).toEqual(['10', '3', '2', '1']);
  });

  it('NULLs sink to the bottom in both directions', () => {
    expect(sortResultRows(rows, 1, 'asc').at(-1)).toEqual(['10', null]);
    expect(sortResultRows(rows, 1, 'desc').at(-1)).toEqual(['10', null]);
  });

  it('blank cells sink like NULLs and do not break numeric ordering', () => {
    const blanks = [
      ['10', ''],
      ['9', '2'],
      ['', '1']
    ];
    // Column 0: blanks sink, numbers order numerically.
    expect(sortResultRows(blanks, 0, 'asc').map((r) => r[0])).toEqual(['9', '10', '']);
    expect(sortResultRows(blanks, 0, 'desc').map((r) => r[0])).toEqual(['10', '9', '']);
  });

  it('text columns compare naturally (file2 before file10)', () => {
    const text = [['file10'], ['file2'], ['File1']];
    expect(sortResultRows(text, 0, 'asc').map((r) => r[0])).toEqual(['File1', 'file2', 'file10']);
  });

  it('returns a new array, the source order is untouched', () => {
    sortResultRows(rows, 0, 'desc');
    expect(rows[0][0]).toBe('3');
  });
});
