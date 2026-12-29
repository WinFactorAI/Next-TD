// Sorting for the SQL results grid: click a column header to cycle
// none → ascending → descending → none. Pure functions, so the rules
// unit-test without a table: numeric-looking columns compare as numbers
// (so 10 sorts after 9, not after 1), everything else compares as text with
// natural number awareness, and SQL NULLs always sink to the bottom
// whichever way the column points — the convention every query tool uses.

export type SortDir = 'asc' | 'desc';

/** A whole column must parse as numbers for numeric ordering; one stray
 *  value (an id with a suffix) makes it text — partial numeric compare would
 *  reorder silently and confuse more than it helps. Blanks and NULLs are
 *  ignored here: they always sink to the bottom instead of comparing. */
export function isNumericColumn(cells: (string | null)[]): boolean {
  const values = cells.filter((c): c is string => c !== null && c.trim() !== '');
  return values.length > 0 && values.every((c) => Number.isFinite(Number(c)));
}

/** The header click cycle: unset → asc → desc → unset. */
export function nextSortDir(current: SortDir | null): SortDir | null {
  if (current === null) return 'asc';
  if (current === 'asc') return 'desc';
  return null;
}

/** NULL and blank cells sink to the bottom; the rest compare by the column's kind. */
function isEmptyCell(c: string | null): boolean {
  return c === null || c.trim() === '';
}

function compareCells(a: string | null, b: string | null, numeric: boolean): number {
  // Inlined (not isEmptyCell) so TypeScript narrows the nulls away itself.
  const aEmpty = a === null || a.trim() === '';
  const bEmpty = b === null || b.trim() === '';
  if (aEmpty && bEmpty) return 0;
  if (aEmpty) return 1;
  if (bEmpty) return -1;
  if (numeric) return Number(a) - Number(b);
  return a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' });
}

/** Returns a new sorted array — the result tab's rows are never reordered
 *  in place, so the unsorted view stays one click away (the cycle's `null`). */
export function sortResultRows(
  rows: (string | null)[][],
  column: number,
  dir: SortDir
): (string | null)[][] {
  const numeric = isNumericColumn(rows.map((row) => row[column] ?? null));
  const factor = dir === 'asc' ? 1 : -1;
  return [...rows].sort((x, y) => {
    const a = x[column] ?? null;
    const b = y[column] ?? null;
    // Empty placement ignores the direction (always bottom); only real value
    // comparisons flip when the header cycles to descending.
    if (isEmptyCell(a) || isEmptyCell(b)) return compareCells(a, b, numeric);
    return compareCells(a, b, numeric) * factor;
  });
}
