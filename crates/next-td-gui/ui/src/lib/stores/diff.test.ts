// The file-compare store's pure helpers: decisions, aligned rows, the
// windowed render items, and line display. Mirrors the core's own tests so
// the row the GUI renders is the row the core computed.

import { describe, expect, it } from 'vitest';
import type { DiffTextDto } from '$lib/bindings';
import {
  allDecisions,
  alignedRows,
  appliedCount,
  endpointDto,
  freshDecisions,
  lineText,
  renderItems,
  toggleDecision,
  windowFor
} from './diff';

const span = (start: number, len: number) => ({ start, len });
const block = (l: [number, number], r: [number, number]) => ({
  left: span(l[0], l[1]),
  right: span(r[0], r[1])
});

function diffOf(left: string[], right: string[], blocks: Array<[[number, number], [number, number]]>): DiffTextDto {
  return {
    leftLines: left,
    rightLines: right,
    blocks: blocks.map(([l, r]) => block(l, r))
  };
}

describe('endpointDto', () => {
  it('maps a local side to its path', () => {
    expect(endpointDto({ place: 'local', sessionId: null, path: '/etc/app.conf' })).toEqual({
      kind: 'local',
      path: '/etc/app.conf'
    });
  });

  it('maps any remote side to its session and path', () => {
    expect(endpointDto({ place: 'thisHost', sessionId: 7, path: '/etc/app.conf' })).toEqual({
      kind: 'remote',
      sessionId: 7,
      path: '/etc/app.conf'
    });
  });
});

describe('decisions', () => {
  it('starts with every block kept', () => {
    expect(freshDecisions(3)).toEqual([false, false, false]);
  });

  it('toggles one block, leaving the rest', () => {
    expect(toggleDecision([false, false], 1)).toEqual([false, true]);
    expect(toggleDecision([true, false], 1)).toEqual([true, true]);
  });

  it('applies or keeps all at once, and counts what is applied', () => {
    expect(allDecisions(2, true)).toEqual([true, true]);
    expect(appliedCount([true, false, true])).toBe(2);
    expect(appliedCount(freshDecisions(2))).toBe(0);
  });
});

describe('alignedRows', () => {
  it('pairs equal lines and shows a block one-sided where it runs longer', () => {
    // left [1, 2], right [1, X, Y]: equal `1`, then block 0 pairs 2/X and
    // shows the right's extra Y alone.
    const rows = alignedRows(diffOf(['1\n', '2\n'], ['1\n', 'X\n', 'Y\n'], [[[1, 1], [1, 2]]]));
    expect(rows).toEqual([
      { left: 0, right: 0, block: null },
      { left: 1, right: 1, block: 0 },
      { left: null, right: 2, block: 0 }
    ]);
  });

  it('pairs the equal tail after the last block', () => {
    const rows = alignedRows(diffOf(['a\n', 'b\n'], ['X\n', 'b\n'], [[[0, 1], [0, 1]]]));
    expect(rows).toEqual([
      { left: 0, right: 0, block: 0 },
      { left: 1, right: 1, block: null }
    ]);
  });

  it('renders blocks with no rows as nothing but a header in renderItems', () => {
    // A pure-deletion block (left-only) still has its rows; the header sits
    // before the first of them.
    const items = renderItems(diffOf(['a\n', 'gone\n', 'c\n'], ['a\n', 'c\n'], [[[1, 1], [1, 0]]]));
    expect(items).toEqual([
      { kind: 'row', row: { left: 0, right: 0, block: null } },
      { kind: 'header', block: 0 },
      { kind: 'row', row: { left: 1, right: null, block: 0 } },
      { kind: 'row', row: { left: 2, right: 1, block: null } }
    ]);
  });
});

describe('windowFor', () => {
  it('returns the rows around the scroll position, clamped to the list', () => {
    // 24px rows, 480px viewport = 20 visible; 10 overscan each way.
    expect(windowFor(0, 24, 480, 1000)).toEqual({ start: 0, count: 40 });
    expect(windowFor(24 * 100, 24, 480, 1000)).toEqual({ start: 90, count: 40 });
  });

  it('does not run past a short list', () => {
    expect(windowFor(0, 24, 480, 5)).toEqual({ start: 0, count: 5 });
    // Scrolled clear past the end: nothing left to render.
    expect(windowFor(24 * 50, 24, 480, 5)).toEqual({ start: 40, count: 0 });
  });
});

describe('lineText', () => {
  it('sheds one line ending — CRLF included — and nothing else', () => {
    expect(lineText('server.port=8080\r\n')).toBe('server.port=8080');
    expect(lineText('log.level=info\n')).toBe('log.level=info');
    expect(lineText('no newline at all')).toBe('no newline at all');
    expect(lineText('')).toBe('');
  });
});