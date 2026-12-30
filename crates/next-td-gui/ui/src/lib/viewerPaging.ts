// Paging math for the file viewer, pure so it is unit-testable. Pages are
// PAGE-byte windows on page boundaries; the edit limit is the whole-file size
// above which the viewer goes read-only and windowed (an edited file is written
// back whole, so a giant one must never enter the editor).

/** One viewer page: a single SFTP read bounded well under the wire limit. */
export const PAGE = 256 * 1024;

/** The largest file offered for editing; larger ones open windowed, read-only. */
export const EDIT_LIMIT = 5 * 1024 * 1024;

/** The offset of the page holding byte `offset`. */
export function pageStart(offset: number): number {
  return Math.floor(offset / PAGE) * PAGE;
}

/** The offset of the file's last page: where a log opens (the tail), 0 when
 *  empty or of unknown size. */
export function tailStart(size: number): number {
  return size > PAGE ? pageStart(size - 1) : 0;
}
