import { beforeEach, describe, expect, it } from 'vitest';
import {
  allocateResultId,
  cacheColumns,
  cacheTables,
  closeResult,
  pushResult,
  resetResultIds,
  tableKey
} from './sqlClient';

function result(id: number, sql: string, status: 'ok' | 'error' = 'ok') {
  return {
    id,
    sql,
    status,
    columns: status === 'ok' ? ['id'] : [],
    rows: status === 'ok' ? [['1']] : [],
    rowsAffected: null,
    durationMs: 3,
    truncated: false,
    error: status === 'error' ? 'boom' : ''
  };
}

describe('metadata tree caches', () => {
  it('tables cache inserts by database name', () => {
    const cache = cacheTables({}, 'shop', [{ name: 'users', isView: false }]);
    expect(cache['shop']).toEqual([{ name: 'users', isView: false }]);
  });

  it('columns cache keys cannot collide across databases', () => {
    // Same table name under two databases: distinct keys, no overwrite.
    const cache = cacheColumns(cacheColumns({}, 'a', 'users', []), 'b', 'users', [
      { name: 'id', dataType: 'int', nullable: false, key: null }
    ]);
    expect(cache[tableKey('a', 'users')]).toEqual([]);
    expect(cache[tableKey('b', 'users')]).toHaveLength(1);
  });
});

describe('result tabs', () => {
  beforeEach(resetResultIds);

  it('ids are unique and never reused', () => {
    const a = allocateResultId();
    const b = allocateResultId();
    expect(a).not.toBe(b);
  });

  it('push appends without touching the rest', () => {
    const list = pushResult([result(1, 'SELECT 1')], result(2, 'SELECT 2'));
    expect(list.map((r) => r.id)).toEqual([1, 2]);
  });

  it('closing the active tab falls forward to the neighbour', () => {
    const list = [result(1, 'a'), result(2, 'b'), result(3, 'c')];
    expect(closeResult(list, 2)).toEqual({ list: [list[0], list[2]], fallbackActive: 3 });
    // Closing the last tab falls back to the new last.
    expect(closeResult(list, 3).fallbackActive).toBe(2);
    // Closing the only tab leaves nothing to activate.
    expect(closeResult([list[0]], 1)).toEqual({ list: [], fallbackActive: null });
  });

  it('closing an unknown id changes nothing', () => {
    const list = [result(1, 'a')];
    expect(closeResult(list, 99)).toEqual({ list, fallbackActive: null });
  });
});
