// Log-line highlighting for the file viewer: a pure regex tokenizer over one
// line, shared by the windowed (large-file) renderer and unit-tested without a
// DOM. The kinds map onto the app's status-token vocabulary — colour carries
// meaning (the level), everything else stays monochrome.

export type LogTokenKind =
  | 'time'
  | 'level-debug'
  | 'level-info'
  | 'level-warn'
  | 'level-crit'
  | 'tag'
  | 'plain';

export interface LogToken {
  text: string;
  kind: LogTokenKind;
}

// A leading timestamp: `[2026-12-28 08:16:00]`, ISO 8601 (with T), or the
// syslog shape `Dec 28 08:16:00`.
const TIME_PREFIX =
  /^(?:\[\d{4}-\d{2}-\d{2}[T ][\d:.]{5,12}Z?\]\s+|\d{4}-\d{2}-\d{2}[T ][\d:.]{5,12}Z?\s+|[A-Z][a-z]{2}\s+\d{1,2}\s\d{2}:\d{2}:\d{2}\s+)/;

// A level word in any of its usual dresses: bare `ERROR`, bracketed `[warn]`,
// trailed `error:`, or `level=info` — first one on the line wins.
const LEVELS: Array<[RegExp, LogTokenKind]> = [
  [/\b(?:FATAL|CRITICAL|EMERG(?:ENCY)?|PANIC)\b|\blevel=fatal\b/i, 'level-crit'],
  [/\bERROR\b|\bERR\b|\berror\b|\berr\b|\blevel=error\b/, 'level-crit'],
  [/\bWARN(?:ING)?\b|\bwarn\b|\blevel=warn(?:ing)?\b/i, 'level-warn'],
  [/\bINFO\b|\bNOTICE\b|\binfo\b|\bnotice\b|\blevel=info\b/i, 'level-info'],
  [/\bDEBUG\b|\bTRACE\b|\bdebug\b|\btrace\b|\blevel=(?:debug|trace)\b/i, 'level-debug'],
];

/** Split one log line into coloured tokens: timestamp, the level word, one
 *  bracketed tag, and the plain remainder. */
export function highlightLogLine(line: string): LogToken[] {
  const tokens: LogToken[] = [];
  let rest = line;

  const time = rest.match(TIME_PREFIX);
  if (time) {
    tokens.push({ text: time[0], kind: 'time' });
    rest = rest.slice(time[0].length);
  }

  for (const [re, kind] of LEVELS) {
    const hit = rest.match(re);
    if (hit && hit.index !== undefined) {
      if (hit.index > 0) tokens.push({ text: rest.slice(0, hit.index), kind: 'plain' });
      tokens.push({ text: hit[0], kind });
      rest = rest.slice(hit.index + hit[0].length);
      break;
    }
  }

  // One bracketed tag reads as structure (`[pid]`, `[worker-3]`), not content.
  const tag = rest.match(/\[[^\]\n]*\]/);
  if (tag && tag.index !== undefined) {
    if (tag.index > 0) tokens.push({ text: rest.slice(0, tag.index), kind: 'plain' });
    tokens.push({ text: tag[0], kind: 'tag' });
    rest = rest.slice(tag.index + tag[0].length);
  }

  if (rest) tokens.push({ text: rest, kind: 'plain' });
  return tokens;
}

/** The utility class each kind renders with in the windowed viewer — tokens
 *  only, per the brand's monochrome-plus-status rule. */
export function logTokenClass(kind: LogTokenKind): string {
  switch (kind) {
    case 'time':
    case 'tag':
      return 'text-faint';
    case 'level-debug':
      return 'text-faint';
    case 'level-info':
      return 'text-muted';
    case 'level-warn':
      return 'text-status-warn';
    case 'level-crit':
      return 'text-status-crit';
    default:
      return 'text-fg';
  }
}

/** Whether a file name reads as a log — those open at the tail. */
export function looksLikeLog(name: string): boolean {
  return (
    /\.(?:log|out)(?:\.\d+|\.gz|\.old|-\d{8})?$/i.test(name) ||
    /(?:^|[-_.])(?:log|syslog)$/i.test(name)
  );
}
