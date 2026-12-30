// Statement splitting for the SQL client's editor: one `sqlExecute` call per
// statement, so each gets its own result tab and history entry. Pure and
// synchronous — a small state machine that walks the text and only cuts on
// semicolons it can see in code, not inside strings, comments, or (for
// PostgreSQL) dollar-quoted bodies. Known v1 limit: routine bodies with an
// explicit BEGIN…END block keep their inner semicolons and are split — write
// those as one statement without inner `;`, or run them from a driver console.

import type { SqlKindDto } from '$lib/bindings';

/**
 * Splits `input` into executable statements. Whitespace/comment-only pieces
 * are dropped, and each returned statement is trimmed but otherwise verbatim
 * (comments inside it stay, so what ran is what you see).
 */
export function splitSqlStatements(input: string, kind: SqlKindDto): string[] {
  const statements: string[] = [];
  let current = '';
  let hasContent = false;

  let i = 0;
  while (i < input.length) {
    const ch = input[i];
    const next = i + 1 < input.length ? input[i + 1] : '';

    // Comments ride along inside the statement (verbatim for the history and
    // result tabs) but never count as content — a comment-only piece is dropped.
    if (ch === '-' && next === '-') {
      const end = skipLine(input, i);
      current += input.slice(i, end);
      i = end;
      continue;
    }
    if (kind === 'mySql' && ch === '#') {
      // `#` is MySQL-only — in PostgreSQL it is an operator, and treating it
      // as a comment would eat live code.
      const end = skipLine(input, i);
      current += input.slice(i, end);
      i = end;
      continue;
    }
    if (ch === '/' && next === '*') {
      const end = skipBlockComment(input, i);
      current += input.slice(i, end);
      i = end;
      continue;
    }

    // Dollar-quoted bodies (PostgreSQL): `$tag$…$tag$` swallows everything,
    // quotes and semicolons included. MySQL has no twin, so it is skipped there.
    if (kind === 'postgres' && ch === '$') {
      const end = dollarQuoteEnd(input, i);
      if (end !== null) {
        current += input.slice(i, end);
        hasContent = true;
        i = end;
        continue;
      }
    }

    if (ch === "'" || ch === '"' || ch === '`') {
      const end = quotedEnd(input, i, kind);
      current += input.slice(i, end);
      hasContent = true;
      i = end;
      continue;
    }

    if (ch === ';') {
      if (hasContent) statements.push(current.trim());
      current = '';
      hasContent = false;
      i++;
      continue;
    }

    if (!/\s/.test(ch)) hasContent = true;
    current += ch;
    i++;
  }

  if (hasContent) statements.push(current.trim());
  return statements;
}

/** Index just past the newline that ends the line comment at `start`. */
function skipLine(input: string, start: number): number {
  let i = start;
  while (i < input.length && input[i] !== '\n') i++;
  return i < input.length ? i + 1 : i;
}

/** Index just past the star-slash that closes the block comment at `start`.
 *  An unterminated comment swallows the rest — the server will say so soon enough. */
function skipBlockComment(input: string, start: number): number {
  let i = start + 2;
  while (i < input.length && !(input[i] === '*' && input[i + 1] === '/')) i++;
  return Math.min(i + 2, input.length);
}

/** Index just past the closing quote of the literal starting at `start`.
 *  Doubled quotes (`''`) are a literal quote in both dialects; a backslash
 *  also escapes the next character, but only for MySQL — PostgreSQL's standard
 *  strings leave it literal, and honouring it there would miss real cut points. */
function quotedEnd(input: string, start: number, kind: SqlKindDto): number {
  const quote = input[start];
  const backslashEscapes = kind === 'mySql';
  let i = start + 1;
  while (i < input.length) {
    const ch = input[i];
    if (backslashEscapes && ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === quote) {
      if (input[i + 1] === quote) {
        i += 2;
        continue;
      }
      return i + 1;
    }
    i++;
  }
  return i;
}

/** Index just past the matching `$tag$` that closes the dollar quote opening
 *  at `start`, or `null` when the `$` here does not open one (a positional
 *  parameter like `$1`, or a bare identifier). */
function dollarQuoteEnd(input: string, start: number): number | null {
  const match = /^\$[A-Za-z_0-9]*\$/.exec(input.slice(start));
  if (!match) return null;
  const tag = match[0];
  const close = input.indexOf(tag, start + tag.length);
  return close === -1 ? input.length : close + tag.length;
}
