import { describe, expect, it } from 'vitest';
import { parseSnapshot, snapshotOf, type SessionQueries, type SessionSnapshot } from './sessionRestore';
import type { Session } from './sessions';

function session(id: number, kind: Session['kind'], hostName: string): Session {
  return { id, kind, hostName, status: 'connecting' };
}

describe('snapshotOf', () => {
  it('records kind + name in order, duplicates kept', () => {
    const list = [
      session(1, 'terminal', 'web-1'),
      session(2, 'sql', 'local mysql'),
      session(3, 'terminal', 'web-1')
    ];
    expect(snapshotOf(list, null)).toEqual({
      records: [
        { kind: 'terminal', hostName: 'web-1' },
        { kind: 'sql', hostName: 'local mysql' },
        { kind: 'terminal', hostName: 'web-1' }
      ],
      // No active session: the last tab is the sensible one to reopen onto.
      activeIndex: 2
    });
  });

  it('tracks which tab was active', () => {
    const list = [session(1, 'terminal', 'a'), session(2, 'sftp', 'b')];
    expect(snapshotOf(list, 2).activeIndex).toBe(1);
    expect(snapshotOf(list, 1).activeIndex).toBe(0);
  });

  it('records a sql session query tabs in strip order with the active one', () => {
    const list = [session(1, 'sql', 'local mysql')];
    const queries = new Map<number, SessionQueries>([
      [1, { drafts: ['select 1', 'select 2', ''], activeIndex: 1 }]
    ]);
    expect(snapshotOf(list, 1, queries).records[0]).toEqual({
      kind: 'sql',
      hostName: 'local mysql',
      queries: [{ draft: 'select 1' }, { draft: 'select 2' }, { draft: '' }],
      activeQuery: 1
    });
  });

  it('skips a lone empty draft — that is the fresh-window default anyway', () => {
    const list = [session(1, 'sql', 'db')];
    const queries = new Map<number, SessionQueries>([[1, { drafts: [''], activeIndex: 0 }]]);
    expect(snapshotOf(list, 1, queries).records[0]).toEqual({ kind: 'sql', hostName: 'db' });
  });

  it('never attaches query data to non-sql sessions', () => {
    const list = [session(1, 'terminal', 'web-1')];
    const queries = new Map<number, SessionQueries>([[1, { drafts: ['select 1'], activeIndex: 0 }]]);
    expect(snapshotOf(list, 1, queries).records[0]).toEqual({ kind: 'terminal', hostName: 'web-1' });
  });
});

describe('parseSnapshot', () => {
  it('accepts a well-formed snapshot', () => {
    const snapshot: SessionSnapshot = {
      records: [{ kind: 'sql', hostName: 'local' }],
      activeIndex: 0
    };
    expect(parseSnapshot(snapshot)).toEqual(snapshot);
  });

  it('drops malformed records and clamps the active index', () => {
    const parsed = parseSnapshot({
      records: [
        { kind: 'terminal', hostName: 'web-1' },
        { kind: 'nope', hostName: 'x' },
        { kind: 'sftp' },
        null
      ],
      activeIndex: 99
    });
    expect(parsed.records).toEqual([{ kind: 'terminal', hostName: 'web-1' }]);
    expect(parsed.activeIndex).toBe(0);
  });

  it('round-trips query tabs and clamps the active query index', () => {
    const parsed = parseSnapshot({
      records: [{ kind: 'sql', hostName: 'db', queries: [{ draft: 'select 1' }, { draft: '' }], activeQuery: 9 }]
    });
    expect(parsed.records[0]).toEqual({
      kind: 'sql',
      hostName: 'db',
      queries: [{ draft: 'select 1' }, { draft: '' }],
      activeQuery: 1
    });
  });

  it('drops junk query entries individually and forgets an emptied list', () => {
    const parsed = parseSnapshot({
      records: [
        { kind: 'sql', hostName: 'a', queries: ['x', { draft: 1 }, null, { draft: 'ok' }] },
        { kind: 'sql', hostName: 'b', queries: [{ nope: true }] }
      ]
    });
    expect(parsed.records[0]).toEqual({
      kind: 'sql',
      hostName: 'a',
      queries: [{ draft: 'ok' }],
      activeQuery: 0
    });
    expect(parsed.records[1]).toEqual({ kind: 'sql', hostName: 'b' });
  });

  it('junk falls back to an empty snapshot', () => {
    expect(parseSnapshot(null)).toEqual({ records: [], activeIndex: 0 });
    expect(parseSnapshot('nope').records).toEqual([]);
    // An empty list's activeIndex lands on max(0, -1) = 0 — harmless, restore
    // no-ops on an empty records list anyway.
  });
});
