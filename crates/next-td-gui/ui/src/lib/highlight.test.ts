import { describe, expect, it } from 'vitest';
import { highlightLogLine, logTokenClass, looksLikeLog } from './highlight';

// The tokenizer is pure string surgery — these cases pin the shapes real logs
// take (the app's own formats plus the classics an SSH box serves up).

describe('highlightLogLine', () => {
  it('splits a bracketed-timestamp line into time, tag, and plain', () => {
    const tokens = highlightLogLine('[2026-12-28 08:16:00] [worker-3] job finished');
    expect(tokens.map((t) => t.kind)).toEqual(['time', 'tag', 'plain']);
    expect(tokens[0].text).toBe('[2026-12-28 08:16:00] ');
    expect(tokens[1].text).toBe('[worker-3]');
    expect(tokens[2].text).toBe(' job finished');
  });

  it('recognises ISO 8601 and syslog timestamps', () => {
    const iso = highlightLogLine('2026-12-28T08:16:00Z starting up');
    expect(iso[0].kind).toBe('time');
    expect(iso[0].text).toBe('2026-12-28T08:16:00Z ');
    const syslog = highlightLogLine('Dec 28 08:16:00 web-1 sshd[1234]: Accepted key');
    expect(syslog[0].kind).toBe('time');
    expect(syslog[0].text).toBe('Dec 28 08:16:00 ');
  });

  it('colour-carries the level, first one on the line winning', () => {
    const err = highlightLogLine('2026-12-28 08:16:00 ERROR could not reach db');
    expect(err.find((t) => t.kind === 'level-crit')?.text).toBe('ERROR');
    // A warn word in the message must not outrank the earlier ERROR.
    const mixed = highlightLogLine('ERROR failed after WARNING appeared');
    expect(mixed.find((t) => t.kind === 'level-crit')?.text).toBe('ERROR');
    expect(mixed.some((t) => t.kind === 'level-warn')).toBe(false);
  });

  it('takes the level in its usual dresses', () => {
    for (const [line, kind] of [
      ['[err] nope', 'level-crit'],
      ['level=error nope', 'level-crit'],
      ['WARN: disk at 91%', 'level-warn'],
      ['level=warning disk', 'level-warn'],
      ['INFO accepted', 'level-info'],
      ['level=debug trace follows', 'level-debug'],
      ['TRACE packet dump', 'level-debug']
    ] as const) {
      expect(highlightLogLine(line).some((t) => t.kind === kind), line).toBe(true);
    }
  });

  it('keeps plain text plain and reassembles to the input', () => {
    const line = 'just some ordinary output, no structure at all';
    const tokens = highlightLogLine(line);
    expect(tokens.every((t) => t.kind === 'plain')).toBe(true);
    expect(tokens.map((t) => t.text).join('')).toBe(line);
  });

  it('always reassembles to the input, whatever it found', () => {
    for (const line of [
      '[2026-12-28 08:16:00] [a] [b] ERROR FATAL level=warn',
      'Dec  1 00:00:00 host CRITICAL: x=y [pid 9]',
      ''
    ]) {
      expect(highlightLogLine(line).map((t) => t.text).join('')).toBe(line);
    }
  });
});

describe('logTokenClass', () => {
  it('maps levels to status colours and the rest to quiet greys', () => {
    expect(logTokenClass('level-crit')).toBe('text-status-crit');
    expect(logTokenClass('level-warn')).toBe('text-status-warn');
    expect(logTokenClass('level-info')).toBe('text-muted');
    expect(logTokenClass('level-debug')).toBe('text-faint');
    expect(logTokenClass('time')).toBe('text-faint');
    expect(logTokenClass('tag')).toBe('text-faint');
    expect(logTokenClass('plain')).toBe('text-fg');
  });
});

describe('looksLikeLog', () => {
  it('accepts the usual log file names, rotated or compressed', () => {
    for (const name of [
      'app.log',
      'APP.LOG',
      'syslog',
      'auth.log.2',
      'app.log.gz',
      'app.log.old',
      'app.log-20261228',
      'server.out',
      'messages-log'
    ]) {
      expect(looksLikeLog(name), name).toBe(true);
    }
  });

  it('rejects ordinary files even with loggy fragments', () => {
    for (const name of ['notes.txt', 'logic.rs', 'catalog.json', 'myblog.md', 'data.out.csv']) {
      expect(looksLikeLog(name), name).toBe(false);
    }
  });
});
