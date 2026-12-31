// Pure helpers of the file compare (the SFTP toolbar's compare button → the
// target dialog → the side-by-side viewer): endpoint descriptors, per-block
// decisions, and the aligned-rows + windowing math the viewer renders by.
// Components stay thin; this is what the tests drive.

import type { DiffBlockDto, DiffEndpointDto, DiffTextDto } from '$lib/bindings';

// ---------------------------------------------------------------------------
// Endpoints — where one side of a compare lives
// ---------------------------------------------------------------------------

/** Where one side of a compare lives, as the target picker states it. */
export type DiffPlace = 'local' | 'thisHost' | 'otherHost';

/** One side of a compare, as the dialogs hold it: the picker's choice, the
 *  session an `otherHost` side opened (`thisHost` uses the tab's own
 *  `sessionId`, local has none), and the path. */
export interface DiffEndpoint {
  place: DiffPlace;
  /** `null` when the side is local. */
  sessionId: number | null;
  /** `otherHost`'s host name, for the viewer's header. */
  hostName?: string;
  path: string;
}

/** The backend endpoint a side resolves to. */
export function endpointDto(side: DiffEndpoint): DiffEndpointDto {
  if (side.place === 'local') return { kind: 'local', path: side.path };
  return { kind: 'remote', sessionId: side.sessionId ?? 0, path: side.path };
}

// ---------------------------------------------------------------------------
// Decisions — per block: keep, splice left lines over right (toRight), or
// the reverse (toLeft)
// ---------------------------------------------------------------------------

/** One block's decision, mirroring the core's `BlockDecision`: keep it as
 *  the diff shows it, or apply it toward one side. */
export type BlockDecision = 'keep' | 'toRight' | 'toLeft';

/** Fresh decisions: every block kept, nothing applied either way. */
export function freshDecisions(blocks: number): BlockDecision[] {
  return new Array(blocks).fill('keep');
}

/** Cycle one block's decision: keep → toRight → toLeft → keep. */
export function cycleDecision(decisions: BlockDecision[], block: number): BlockDecision[] {
  return decisions.map((d, i) => {
    if (i !== block) return d;
    return d === 'keep' ? 'toRight' : d === 'toRight' ? 'toLeft' : 'keep';
  });
}

/** Every block set to `decision` — `toRight` for apply-all, `keep` for reset. */
export function allDecisions(blocks: number, decision: BlockDecision): BlockDecision[] {
  return new Array(blocks).fill(decision);
}

/** How many blocks are applied (toward either side). */
export function appliedCount(decisions: BlockDecision[]): number {
  return decisions.filter((d) => d !== 'keep').length;
}

/** How many blocks are applied to the right (the right side gets a write). */
export function appliedRight(decisions: BlockDecision[]): number {
  return decisions.filter((d) => d === 'toRight').length;
}

/** How many blocks are applied to the left (the left side gets a write). */
export function appliedLeft(decisions: BlockDecision[]): number {
  return decisions.filter((d) => d === 'toLeft').length;
}

// ---------------------------------------------------------------------------
// Aligned rows — the two-column row model, mirroring the core's `aligned_rows`
// ---------------------------------------------------------------------------

/** One visual row of the side-by-side view: the pair of lines shown across
 *  from each other — both sides', or one side's when a block runs longer
 *  there — and the block a changed row belongs to. The line indexes point
 *  into the line arrays (`null` on the side with no line here); `block`
 *  indexes the blocks array (`null` for an equal row). */
export interface AlignedRow {
  left: number | null;
  right: number | null;
  block: number | null;
}

/** The rows of a text compare: equal lines paired line for line, a block
 *  pairing its lines up to the shorter side and showing the rest one-sided,
 *  and the equal tail pairing both files' last lines. Same walk as the core's
 *  `aligned_rows`, so the TUI's view agrees row for row. */
export function alignedRows(diff: DiffTextDto): AlignedRow[] {
  const rows: AlignedRow[] = [];
  let left = 0;
  let right = 0;
  for (const [index, block] of diff.blocks.entries()) {
    // The equal run before this block pairs both sides line for line.
    while (left < block.left.start && right < block.right.start) {
      rows.push({ left, right, block: null });
      left += 1;
      right += 1;
    }
    // The block itself: the paired head, then whichever side runs longer.
    const paired = Math.min(block.left.len, block.right.len);
    for (let i = 0; i < paired; i += 1) {
      rows.push({ left, right, block: index });
      left += 1;
      right += 1;
    }
    for (let i = 0; i < block.left.len - paired; i += 1) {
      rows.push({ left, right: null, block: index });
      left += 1;
    }
    for (let i = 0; i < block.right.len - paired; i += 1) {
      rows.push({ left: null, right, block: index });
      right += 1;
    }
  }
  // The equal tail: whatever both sides still hold pairs to the end.
  while (left < diff.leftLines.length && right < diff.rightLines.length) {
    rows.push({ left, right, block: null });
    left += 1;
    right += 1;
  }
  return rows;
}

// ---------------------------------------------------------------------------
// Render items — the flat list the viewer window-renders
// ---------------------------------------------------------------------------

/** One item the viewer's virtualized list renders: a block's header strip
 *  (its number and its apply toggle), or one aligned row. Headers and rows
 *  share a fixed height, so one windowing math covers both. */
export type DiffRenderItem =
  | { kind: 'header'; block: number }
  | { kind: 'row'; row: AlignedRow };

/** The items of a text compare: each block's header before its first row,
 *  the rows in file order around them. */
export function renderItems(diff: DiffTextDto): DiffRenderItem[] {
  const items: DiffRenderItem[] = [];
  const headed = new Set<number>();
  for (const row of alignedRows(diff)) {
    if (row.block != null && !headed.has(row.block)) {
      headed.add(row.block);
      items.push({ kind: 'header', block: row.block });
    }
    items.push({ kind: 'row', row });
  }
  return items;
}

/** Which rows of the item list to render: the window `[start, start + count)`
 *  of a fixed-height list, given how far it is scrolled and how much of it
 *  fits, with `overscan` items either way to cover scroll racing ahead of
 *  the render. */
export function windowFor(
  scrollTop: number,
  rowHeight: number,
  viewport: number,
  total: number,
  overscan = 10
): { start: number; count: number } {
  const start = Math.max(0, Math.floor(scrollTop / rowHeight) - overscan);
  const visible = Math.ceil(viewport / rowHeight);
  return { start, count: Math.max(0, Math.min(total - start, visible + 2 * overscan)) };
}

// ---------------------------------------------------------------------------
// Line display
// ---------------------------------------------------------------------------

/** A diff line's display text: its content without the trailing newline
 *  (the line ending survives in the data so a write-back reproduces the
 *  bytes it was shown — only the display sheds it). */
export function lineText(line: string): string {
  return line.replace(/\r?\n$/, '');
}