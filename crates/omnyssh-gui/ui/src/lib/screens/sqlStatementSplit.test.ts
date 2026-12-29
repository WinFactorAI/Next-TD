import { describe, expect, it } from 'vitest';
import { splitSqlStatements } from './sqlStatementSplit';

describe('splitSqlStatements', () => {
  it('splits on semicolons and drops empty pieces', () => {
    expect(splitSqlStatements('SELECT 1;;  ; SELECT 2', 'mySql')).toEqual(['SELECT 1', 'SELECT 2']);
  });

  it('keeps a trailing statement without a semicolon', () => {
    expect(splitSqlStatements('SELECT 1; SELECT 2', 'postgres')).toEqual(['SELECT 1', 'SELECT 2']);
  });

  it('comment-only pieces are dropped, not executed', () => {
    expect(splitSqlStatements('-- just a note\n; /* block */ ;', 'mySql')).toEqual([]);
  });

  it('semicolons inside single-quoted strings do not cut', () => {
    expect(splitSqlStatements("SELECT 'a;b' AS x; SELECT 2", 'mySql')).toEqual([
      "SELECT 'a;b' AS x",
      'SELECT 2'
    ]);
  });

  it('doubled quotes stay inside the string (both dialects)', () => {
    expect(splitSqlStatements("SELECT 'it''s;fine'; SELECT 2", 'postgres')).toEqual([
      "SELECT 'it''s;fine'",
      'SELECT 2'
    ]);
  });

  it('backslash escapes a quote for MySQL only', () => {
    // MySQL: \' is a literal quote, so the string runs past the first ;
    expect(splitSqlStatements("SELECT 'a\\';b'; SELECT 2", 'mySql')).toEqual([
      "SELECT 'a\\';b'",
      'SELECT 2'
    ]);
    // PostgreSQL: \ is literal, the string ends at the second ' — the ; cuts.
    expect(splitSqlStatements("SELECT 'a\\'; SELECT 2", 'postgres')).toEqual([
      "SELECT 'a\\'",
      'SELECT 2'
    ]);
  });

  it('double-quoted and backtick-quoted identifiers hold semicolons', () => {
    expect(splitSqlStatements('SELECT "a;b"; SELECT `c;d`', 'mySql')).toEqual([
      'SELECT "a;b"',
      'SELECT `c;d`'
    ]);
  });

  it('line comments hide semicolons', () => {
    expect(splitSqlStatements('SELECT 1 -- ; not a cut\n; SELECT 2', 'postgres')).toEqual([
      'SELECT 1 -- ; not a cut',
      'SELECT 2'
    ]);
  });

  it('# comments are MySQL-only', () => {
    expect(splitSqlStatements('SELECT 1 # hide ; here\n', 'mySql')).toEqual(['SELECT 1 # hide ; here']);
    // For PostgreSQL the # is live code and the ; still cuts.
    expect(splitSqlStatements('SELECT a#b; SELECT 2', 'postgres')).toEqual(['SELECT a#b', 'SELECT 2']);
  });

  it('block comments can straddle a semicolon', () => {
    expect(splitSqlStatements('SELECT /* ; */ 1; SELECT 2', 'postgres')).toEqual([
      'SELECT /* ; */ 1',
      'SELECT 2'
    ]);
  });

  it('dollar-quoted bodies swallow everything (PostgreSQL)', () => {
    const fn = 'CREATE FUNCTION f() RETURNS void AS $$ BEGIN\n  PERFORM 1; -- ;\nEND $$ LANGUAGE plpgsql';
    expect(splitSqlStatements(`${fn}; SELECT 2`, 'postgres')).toEqual([fn, 'SELECT 2']);
  });

  it('a bare $ or positional parameter is not a dollar quote', () => {
    expect(splitSqlStatements('SELECT $1; SELECT $tag', 'postgres')).toEqual([
      'SELECT $1',
      'SELECT $tag'
    ]);
  });

  it('statements keep their inner comments verbatim', () => {
    expect(splitSqlStatements('SELECT 1 /* keep */ -- me\n;', 'mySql')).toEqual([
      'SELECT 1 /* keep */ -- me'
    ]);
  });
});
