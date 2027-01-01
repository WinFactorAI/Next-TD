import { describe, expect, it } from 'vitest';
import type { SnippetDto, SqlScriptDto } from '$lib/bindings';
import {
  declaredParams,
  emptyForm,
  filterSnippets,
  filterSqlScripts,
  filterByOrigin,
  formFromSnippet,
  formToSnippet,
  type SnippetFormFields
} from './snippetForm';
import { LOCAL_TAB } from '$lib/stores/serverTabs';

function fields(partial: Partial<SnippetFormFields>): SnippetFormFields {
  return { ...emptyForm(), ...partial };
}

function snippet(partial: Partial<SnippetDto>): SnippetDto {
  return { name: 'n', command: 'ls', scope: 'global', ...partial };
}

function script(partial: Partial<SqlScriptDto>): SqlScriptDto {
  return { name: 's', content: 'SELECT 1', ...partial };
}

describe('formToSnippet — mirrors the TUI to_snippet', () => {
  it('rejects an empty name', () => {
    const r = formToSnippet(fields({ name: '  ', command: 'ls' }));
    expect(r).toEqual({ ok: false, error: { key: 'snippetForm.nameEmpty' } });
  });

  it('rejects an empty command', () => {
    const r = formToSnippet(fields({ name: 'n', command: '   ' }));
    expect(r).toEqual({ ok: false, error: { key: 'snippetForm.commandEmpty' } });
  });

  it('requires a host when scope is host', () => {
    const r = formToSnippet(fields({ name: 'n', command: 'ls', scope: 'host', host: '' }));
    expect(r).toEqual({ ok: false, error: { key: 'snippetForm.hostRequired' } });
  });

  it('keeps a host provided under global scope (matches the TUI)', () => {
    const r = formToSnippet(fields({ name: 'n', command: 'ls', scope: 'global', host: 'web' }));
    expect(r.ok && r.snippet.host).toBe('web');
  });

  it('trims and splits tags and params, dropping blanks', () => {
    const r = formToSnippet(fields({ name: 'n', command: 'ls', tags: 'a, b ,,', params: 'p1, p2' }));
    expect(r.ok && r.snippet.tags).toEqual(['a', 'b']);
    expect(r.ok && r.snippet.params).toEqual(['p1', 'p2']);
  });

  it('drops empty tags/params to undefined so the wire form stays sparse', () => {
    const r = formToSnippet(fields({ name: 'n', command: 'ls', tags: ' , ', params: '' }));
    expect(r.ok && r.snippet.tags).toBeUndefined();
    expect(r.ok && r.snippet.params).toBeUndefined();
  });

  it('trims the name and command', () => {
    const r = formToSnippet(fields({ name: '  deploy ', command: '  ls -la  ' }));
    expect(r.ok && r.snippet.name).toBe('deploy');
    expect(r.ok && r.snippet.command).toBe('ls -la');
  });
});

describe('formFromSnippet round-trips through formToSnippet', () => {
  it('reconstructs the same snippet from its form fields', () => {
    const original = snippet({
      name: 'restart',
      command: 'systemctl restart {{svc}}',
      scope: 'host',
      host: 'web-1',
      tags: ['ops', 'deploy'],
      params: ['svc']
    });
    const r = formToSnippet(formFromSnippet(original));
    expect(r).toEqual({ ok: true, snippet: original });
  });
});

describe('declaredParams', () => {
  it('returns the declared params or an empty list', () => {
    expect(declaredParams(snippet({ params: ['a', 'b'] }))).toEqual(['a', 'b']);
    expect(declaredParams(snippet({ params: undefined }))).toEqual([]);
  });
});

describe('filterSnippets — mirrors the TUI filter_snippets', () => {
  const list: SnippetDto[] = [
    snippet({ name: 'deploy', command: 'git pull', tags: ['ops'] }),
    snippet({ name: 'backup', command: 'pg_dump db', tags: ['db'] }),
    snippet({ name: 'restart', command: 'systemctl restart nginx' })
  ];

  it('returns everything for an empty query, order preserved', () => {
    expect(filterSnippets(list, '').map((s) => s.name)).toEqual(['deploy', 'backup', 'restart']);
  });

  it('matches on name', () => {
    expect(filterSnippets(list, 'depl').map((s) => s.name)).toEqual(['deploy']);
  });

  it('matches on command', () => {
    expect(filterSnippets(list, 'systemctl').map((s) => s.name)).toEqual(['restart']);
  });

  it('matches on a tag', () => {
    expect(filterSnippets(list, 'db').map((s) => s.name)).toEqual(['backup']);
  });

  it('is case-insensitive', () => {
    expect(filterSnippets(list, 'DEPLOY').map((s) => s.name)).toEqual(['deploy']);
  });

  it('returns nothing when there is no match', () => {
    expect(filterSnippets(list, 'zzz')).toEqual([]);
  });
});

describe('filterByOrigin — one API-server tab per screen', () => {
  const list: SnippetDto[] = [
    snippet({ name: 'deploy-a', origin: 'srv-a' }),
    snippet({ name: 'deploy-b', origin: 'srv-b' }),
    snippet({ name: 'handmade' }),
    // Imported from a server since deleted from the settings.
    snippet({ name: 'orphan', origin: 'srv-gone' })
  ];
  const ids = ['srv-a', 'srv-b'];
  const names = (tab: string) => filterByOrigin(list, tab, ids).map((s) => s.name);

  it('keeps everything on the All tab', () => {
    expect(filterByOrigin(list, '', ids)).toHaveLength(4);
  });

  it('keeps one server\'s imports on its tab', () => {
    expect(names('srv-a')).toEqual(['deploy-a']);
    expect(names('srv-b')).toEqual(['deploy-b']);
  });

  it('Local holds the not-imported and a deleted server\'s imports', () => {
    expect(names(LOCAL_TAB)).toEqual(['handmade', 'orphan']);
  });
});

describe('filterSqlScripts — the SQL-script twin of filterSnippets', () => {
  const list: SqlScriptDto[] = [
    script({ name: 'purge-logs', content: 'PURGE BINARY LOGS' }),
    script({ name: 'count', content: 'select count(*) from orders', origin: 'srv-a' }),
    script({ name: 'ddl', content: 'create table abc', origin: 'srv-b' })
  ];

  it('returns everything for an empty query, order preserved', () => {
    expect(filterSqlScripts(list, '').map((s) => s.name)).toEqual(['purge-logs', 'count', 'ddl']);
  });

  it('matches on name', () => {
    expect(filterSqlScripts(list, 'purge').map((s) => s.name)).toEqual(['purge-logs']);
  });

  it('matches on content', () => {
    expect(filterSqlScripts(list, 'orders').map((s) => s.name)).toEqual(['count']);
  });

  it('is case-insensitive', () => {
    expect(filterSqlScripts(list, 'CREATE').map((s) => s.name)).toEqual(['ddl']);
  });

  it('returns nothing when there is no match', () => {
    expect(filterSqlScripts(list, 'zzz')).toEqual([]);
  });
});

describe('filterByOrigin — SQL scripts ride the same tabs', () => {
  const list: SqlScriptDto[] = [
    script({ name: 'purge-logs', origin: 'srv-a' }),
    script({ name: 'ddl', origin: 'srv-b' }),
    // Synced from a server since deleted from the settings.
    script({ name: 'orphan', origin: 'srv-gone' })
  ];
  const ids = ['srv-a', 'srv-b'];
  const names = (tab: string) => filterByOrigin(list, tab, ids).map((s) => s.name);

  it('keeps everything on the All tab', () => {
    expect(filterByOrigin(list, '', ids)).toHaveLength(3);
  });

  it('keeps one db server\'s scripts on its tab', () => {
    expect(names('srv-a')).toEqual(['purge-logs']);
    expect(names('srv-b')).toEqual(['ddl']);
  });

  it('Local holds a deleted server\'s scripts', () => {
    expect(names(LOCAL_TAB)).toEqual(['orphan']);
  });
});
