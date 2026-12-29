import { describe, expect, it } from 'vitest';
import { parseHistory, recordHistory, SQL_HISTORY_MAX } from './sqlHistory';

describe('parseHistory', () => {
  it('accepts a well-formed list and caps it', () => {
    const full = Array.from({ length: SQL_HISTORY_MAX + 10 }, (_, i) => ({
      sql: `SELECT ${i}`,
      at: 1000 + i
    }));
    expect(parseHistory(full)).toHaveLength(SQL_HISTORY_MAX);
  });

  it('drops malformed entries and non-list shapes', () => {
    expect(parseHistory(null)).toEqual([]);
    expect(parseHistory('nope')).toEqual([]);
    expect(parseHistory([{ sql: 'SELECT 1', at: 1 }, { sql: 2, at: 2 }, null])).toEqual([
      { sql: 'SELECT 1', at: 1 }
    ]);
  });
});

describe('recordHistory', () => {
  it('puts the newest entry first', () => {
    const list = recordHistory([], 'SELECT 1', 10);
    const next = recordHistory(list, 'SELECT 2', 20);
    expect(next).toEqual([
      { sql: 'SELECT 2', at: 20 },
      { sql: 'SELECT 1', at: 10 }
    ]);
  });

  it('an exact re-run moves the statement up instead of duplicating it', () => {
    let list = recordHistory([], 'SELECT 1', 10);
    list = recordHistory(list, 'SELECT 2', 20);
    list = recordHistory(list, 'SELECT 1', 30);
    expect(list).toEqual([
      { sql: 'SELECT 1', at: 30 },
      { sql: 'SELECT 2', at: 20 }
    ]);
  });

  it('drops the oldest past the cap', () => {
    let list: ReturnType<typeof recordHistory> = [];
    for (let i = 0; i < SQL_HISTORY_MAX + 5; i++) {
      list = recordHistory(list, `SELECT ${i}`, i);
    }
    expect(list).toHaveLength(SQL_HISTORY_MAX);
    expect(list[0]).toEqual({ sql: `SELECT ${SQL_HISTORY_MAX + 4}`, at: SQL_HISTORY_MAX + 4 });
    expect(list.some((e) => e.sql === 'SELECT 0')).toBe(false);
  });
});
