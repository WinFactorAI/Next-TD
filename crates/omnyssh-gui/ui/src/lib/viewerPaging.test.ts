import { describe, expect, it } from 'vitest';
import { PAGE, EDIT_LIMIT, pageStart, tailStart } from './viewerPaging';

// The paging math decides where a windowed file opens and how it steps; these
// pin the boundaries the viewer's nav buttons rely on.

describe('pageStart', () => {
  it('floors to page boundaries', () => {
    expect(pageStart(0)).toBe(0);
    expect(pageStart(1)).toBe(0);
    expect(pageStart(PAGE)).toBe(PAGE);
    expect(pageStart(PAGE + 1)).toBe(PAGE);
    expect(pageStart(3 * PAGE + PAGE - 1)).toBe(3 * PAGE);
  });
});

describe('tailStart', () => {
  it('is 0 for empty, small, and exactly-one-page files', () => {
    expect(tailStart(0)).toBe(0);
    expect(tailStart(1)).toBe(0);
    expect(tailStart(PAGE)).toBe(0);
  });

  it('lands on the last full page boundary past one page', () => {
    expect(tailStart(PAGE + 1)).toBe(PAGE);
    expect(tailStart(2 * PAGE)).toBe(PAGE);
    expect(tailStart(2 * PAGE + 1)).toBe(2 * PAGE);
    // A multi-gigabyte log: the last 256 KiB page, not the whole file.
    expect(tailStart(6 * 1024 * 1024 * 1024)).toBe(6 * 1024 * 1024 * 1024 - PAGE);
  });

  it('stays under the edit limit so the two modes never meet', () => {
    expect(tailStart(EDIT_LIMIT)).toBe(EDIT_LIMIT - PAGE);
    expect(tailStart(EDIT_LIMIT + 1)).toBe(EDIT_LIMIT);
  });
});
