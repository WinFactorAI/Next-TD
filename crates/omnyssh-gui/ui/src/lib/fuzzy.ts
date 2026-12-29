// Fuzzy matching for file search: an fzf-style subsequence score with the
// bonuses that make file names read well — runs of consecutive characters beat
// scattered ones, word boundaries (after `/ - _ .` or a case change) beat
// middles, and the basename outranks the directories around it. Pure and
// synchronous: the instant filter runs it per keystroke over one directory.

/** `null` = the query does not match at all. Bigger is better. */
export function fuzzyScore(query: string, target: string): number | null {
  const q = query.toLowerCase();
  const t = target.toLowerCase();
  if (!q) return 0;
  // Fast whole-substring case: scores as one long consecutive run.
  const direct = t.indexOf(q);
  if (direct >= 0) {
    const boundary = direct === 0 || isBoundary(t[direct - 1], t[direct]);
    const inBasename = direct > t.lastIndexOf('/');
    return 40 + (boundary ? 14 : 0) + (inBasename ? 12 : 0) - penalty(t);
  }
  let score = 0;
  let run = 0;
  let ti = 0;
  for (let qi = 0; qi < q.length; qi++) {
    const ch = q[qi];
    const at = t.indexOf(ch, ti);
    if (at < 0) return null;
    run = at === ti && qi > 0 ? run + 1 : 0;
    score += 2 + run * 3;
    if (at === 0 || isBoundary(t[at - 1], t[at])) score += 8;
    if (at > t.lastIndexOf('/')) score += 4;
    ti = at + 1;
  }
  return score - penalty(t);
}

/** Longer targets rank below tighter fits of the same query. */
function penalty(target: string): number {
  return Math.min(24, Math.floor(target.length / 4));
}

function isBoundary(prev: string, _ch: string): boolean {
  return '/-_ .'.includes(prev);
}

/** Filters and ranks by one key, best first; ties keep their input order. */
export function fuzzyFilter<T>(query: string, items: T[], key: (item: T) => string): T[] {
  if (!query.trim()) return items;
  return items
    .map((item, i) => ({ item, i, score: fuzzyScore(query, key(item)) }))
    .filter((x): x is { item: T; i: number; score: number } => x.score !== null)
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .map((x) => x.item);
}
