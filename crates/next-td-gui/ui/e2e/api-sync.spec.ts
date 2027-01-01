import { expect, test, type Page } from '@playwright/test';

// API-server configuration + asset/command import (Settings → API servers).
// e2e runs against the static SPA with Tauri absent, so `__TAURI_INTERNALS__`
// is stubbed per command (§6.4). The stub is stateful: `import_api_data`
// upserts into the in-memory hosts/snippets that `reload_hosts` and
// `list_snippets` read back, so the dialog's post-import refresh is
// observable end-to-end. Unknown commands reject — a silent `null` would be
// double-wrapped into the result envelope and poison a store.
const HOSTS = [
  { name: 'web-1', hostname: 'web-1.example.com', user: 'deploy', port: 22, tags: [], source: 'manual', hasKey: true, localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

const SNIPPETS = [
  { name: 'uptime', command: 'uptime -p', scope: 'global' }
];

const ASSETS = {
  total: 3,
  skipped: 0,
  items: [
    // Same name as the local host → "already local", starts unchecked.
    { name: 'web-1', hostname: 'web-1.example.com', port: 22, username: 'deploy', tags: ['prod'], online: true },
    // New; no username of its own → the server's default user applies. The
    // server hands its credentials out: password + PEM key ride the asset.
    {
      name: 'db-1',
      hostname: '10.0.0.5',
      port: 2222,
      username: null,
      tags: [],
      online: null,
      password: 'db-s3cret',
      privateKey: '-----BEGIN OPENSSH PRIVATE KEY-----\nb2JmdXNjYXRlZA==\n-----END OPENSSH PRIVATE KEY-----' // hygiene-guard: test fixture
    },
    // Non-SSH → not importable, hidden from the pick list.
    { name: 'win-rdp', hostname: '10.0.0.9', port: 3389, username: 'admin', protocol: 'rdp', tags: [], online: null }
  ]
};

const COMMANDS = {
  total: 2,
  skipped: 0,
  items: [
    // Same name as the local snippet → "already local", starts unchecked.
    { name: 'uptime', content: 'uptime -p' },
    { name: 'deploy-app', content: 'systemctl restart app' }
  ]
};

const SERVER = { id: 'srv-1', name: 'ops-bastion', url: 'http://localhost:8088', token: 'ntpat_test', defaultUser: 'root' };
// A second, unreachable server for the multi-server sync tests.
const SERVER2 = { id: 'srv-2', name: 'backup-lab', url: 'http://localhost:9999', token: 'ntpat_dead', defaultUser: '' };

// A db-kind server (next-dbm): its commands are SQL scripts for the query
// window's library, and the dashboard sync mirrors that library whole —
// same-named commands as separate rows, server-side deletions propagated.
const DB_SERVER = { id: 'srv-db', name: 'nd-lab', url: 'http://localhost:8088', token: 'ndpat_test', defaultUser: '', secretKey: '', kind: 'db' };

// The db server's command list: one same-named pair (the cloud seed really
// carries those), so the mirror's no-collapse behavior is observable.
const DB_COMMANDS = {
  total: 4,
  skipped: 0,
  items: [
    { name: '清理mysql日志7天', content: 'PURGE BINARY LOGS BEFORE DATE_SUB(NOW(), INTERVAL 7 DAY);' },
    { name: '查询所有客户信息', content: 'select * from customers;' },
    { name: '查询所有客户信息', content: 'select * from adm.sys_dept;' },
    { name: 'mysql创建表', content: 'create table abc' }
  ]
};

interface Call {
  cmd: string;
  args: Record<string, unknown>;
}

async function boot(
  page: Page,
  opts: {
    seedServer?: boolean;
    pingFails?: boolean;
    importFails?: boolean;
    secondServer?: boolean;
    deadServer?: string;
    dbServer?: boolean;
    commands?: { total: number; skipped: number; items: Array<Record<string, unknown>> };
  } = {}
): Promise<void> {
  await page.addInitScript(
    ({ hosts, snippets, assets, commands, server, server2, pingFails, importFails, secondServer, deadServer, dbServer }) => {
      let cbid = 0;
      const listeners: Record<string, number[]> = {};
      const state = {
        hosts: hosts.map((h: Record<string, unknown>) => ({ ...h })),
        snippets: snippets.map((s: Record<string, unknown>) => ({ ...s })),
        commands: {
          total: commands.total,
          skipped: commands.skipped,
          items: commands.items.map((c: Record<string, unknown>) => ({ ...c }))
        },
        // The mirrored script library (`sqlscripts.toml`'s twin): filled by
        // `sql_mirror_scripts`, read back by `sql_list_scripts`.
        scripts: [] as Array<Record<string, unknown>>
      };
      const win = window as unknown as Record<string, unknown>;
      win.__calls = [] as { cmd: string; args: Record<string, unknown> }[];
      // Lets a test change what the server's command list holds between two
      // syncs (the delete-propagation flow), from outside the stub.
      win.__setCommands = (next: Array<Record<string, unknown>>) => {
        state.commands = { total: next.length, skipped: 0, items: next.map((c) => ({ ...c })) };
      };

      function fire(event: string, payload: unknown): void {
        for (const id of listeners[event] ?? []) {
          const cb = win[`__cb${id}`] as ((e: unknown) => void) | undefined;
          cb?.({ event, id, payload });
        }
      }

      // A pre-configured server rides the localStorage mirror the store reads
      // synchronously; the canonical settings.json load needs plugin-store.
      if (server || dbServer) {
        localStorage.setItem(
          'next-td-api-servers',
          JSON.stringify(dbServer ? [dbServer] : secondServer ? [server2, server] : [server])
        );
      }

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        invoke: (cmd: string, args: Record<string, unknown>) => {
          (win.__calls as { cmd: string; args: Record<string, unknown> }[]).push({ cmd, args });
          switch (cmd) {
            case 'list_hosts':
              return Promise.resolve([...state.hosts]);
            case 'reload_hosts':
              setTimeout(() => fire('hosts-loaded', [...state.hosts]), 0);
              return Promise.resolve(null);
            case 'refresh_metrics':
              return Promise.resolve(null);
            case 'list_snippets':
              return Promise.resolve(state.snippets.map((s: Record<string, unknown>) => ({ ...s })));
            case 'test_api_server':
              if (pingFails) return Promise.reject({ message: '401 unauthorized' });
              return Promise.resolve({ username: 'ops', nickname: 'Ops Bot' });
            case 'fetch_api_assets':
              if (deadServer && args.url === deadServer)
                return Promise.reject({ message: 'connection refused (os error 61)' });
              return Promise.resolve({
                total: assets.total,
                skipped: assets.skipped,
                items: assets.items.map((a: Record<string, unknown>) => ({ ...a }))
              });
            case 'save_synced_key': {
              // The materializer: validate the PEM shape like the core does,
              // and hand back the path the import points identityFile at.
              const pem = (args.pem as string).trim();
              if (!pem.startsWith('-----BEGIN') || !pem.includes('-----END')) {
                return Promise.reject({ message: 'the asset\u2019s privateKey is not PEM private key text' });
              }
              return Promise.resolve(`/home/me/.ssh/next-td-sync-${args.hostName}.key`);
            }
            case 'fetch_api_commands':
              if (deadServer && args.url === deadServer)
                return Promise.reject({ message: 'connection refused (os error 61)' });
              // `state.commands`, not the fixture: a test can rewrite the
              // server's list between two syncs (`__setCommands`).
              return Promise.resolve({
                total: state.commands.total,
                skipped: state.commands.skipped,
                items: state.commands.items.map((c: Record<string, unknown>) => ({ ...c }))
              });
            case 'sql_list_scripts':
              // A fresh copy, as the real command (a freshly collected Vec) does.
              return Promise.resolve([...state.scripts]);
            case 'sql_mirror_scripts': {
              // The mirror: every local entry attributed to `origin` becomes
              // exactly the incoming set — same counting as the Rust side
              // (per incoming row, name-based) so the status line holds.
              const origin = args.origin as string;
              const old = state.scripts.filter(
                (s: Record<string, unknown>) => s.origin === origin
              );
              const oldNames = new Set(old.map((s: Record<string, unknown>) => s.name));
              const incoming = ((args.scripts ?? []) as Array<Record<string, unknown>>).map((s) => ({
                ...s,
                origin
              }));
              const names = new Set(incoming.map((s: Record<string, unknown>) => s.name));
              let added = 0;
              let updated = 0;
              for (const s of incoming) {
                if (oldNames.has(s.name)) updated++;
                else added++;
              }
              const removed = old.filter(
                (s: Record<string, unknown>) => !names.has(s.name)
              ).length;
              state.scripts = [
                ...state.scripts.filter((s: Record<string, unknown>) => s.origin !== origin),
                ...incoming
              ];
              return Promise.resolve({ added, updated, removed });
            }
            case 'sql_list_connections':
              // runSync's post-import refresh walks every connection list.
              return Promise.resolve([]);
            case 'import_api_data': {
              if (importFails) return Promise.reject({ message: 'Failed to parse hosts.toml' });
              // Mirror the real upsert-by-name semantics so added/updated and
              // the post-import refresh both exercise the live paths.
              let hostsAdded = 0;
              let hostsUpdated = 0;
              let snippetsAdded = 0;
              let snippetsUpdated = 0;
              for (const h of args.hosts as { name: string }[]) {
                const i = state.hosts.findIndex((x) => (x as { name: string }).name === h.name);
                if (i >= 0) {
                  hostsUpdated++;
                  state.hosts[i] = { ...state.hosts[i], ...h };
                } else {
                  hostsAdded++;
                  state.hosts.push({ ...h });
                }
              }
              for (const s of args.snippets as { name: string }[]) {
                const i = state.snippets.findIndex((x) => (x as { name: string }).name === s.name);
                if (i >= 0) {
                  snippetsUpdated++;
                  state.snippets[i] = { ...state.snippets[i], ...s };
                } else {
                  snippetsAdded++;
                  state.snippets.push({ ...s });
                }
              }
              return Promise.resolve({ hostsAdded, hostsUpdated, snippetsAdded, snippetsUpdated });
            }
            case 'plugin:event|listen': {
              const { event, handler } = args as { event: string; handler: number };
              (listeners[event] ||= []).push(handler);
              return Promise.resolve(cbid);
            }
            case 'plugin:app|version':
              return Promise.resolve('1.0.0');
            case 'load_update_config':
              return Promise.resolve({ checkOnStartup: true, skipVersion: '' });
            default:
              return Promise.reject({ message: `unmocked command ${cmd}` });
          }
        },
        transformCallback: (cb: unknown) => {
          const id = ++cbid;
          win[`__cb${id}`] = cb;
          return id;
        }
      };
    },
    {
      hosts: HOSTS,
      snippets: SNIPPETS,
      assets: ASSETS,
      commands: opts.commands ?? (opts.dbServer ? DB_COMMANDS : COMMANDS),
      server: opts.seedServer ? SERVER : null,
      server2: SERVER2,
      pingFails: opts.pingFails ?? false,
      importFails: opts.importFails ?? false,
      secondServer: opts.secondServer ?? false,
      deadServer: opts.deadServer ?? null,
      dbServer: opts.dbServer ? DB_SERVER : null
    }
  );
  await page.goto('/');
  await expect(page.getByText('web-1', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Settings' }).click();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
}

const calls = (page: Page, cmd: string): Call[] =>
  page.evaluate(
    ({ cmd }) =>
      ((window as unknown as { __calls: { cmd: string; args: Record<string, unknown> }[] }).__calls ?? [])
        .filter((c) => c.cmd === cmd),
    { cmd }
  );

test('an API server can be added and its token tested', async ({ page }) => {
  await boot(page);
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');
  await expect(section.getByText('None yet.', { exact: false })).toBeVisible();

  // Add: the form validates presence and shape before anything is persisted.
  await section.getByRole('button', { name: 'Add server' }).click();
  const form = page.getByRole('dialog', { name: 'Add API server' });
  await form.getByRole('button', { name: 'Add server' }).click();
  await expect(form.getByText('Name, address and token are all required.')).toBeVisible();

  // Present but malformed address: the URL check fires once the fields are filled.
  await form.getByLabel('Name', { exact: true }).fill('ops-bastion');
  await form.getByLabel('Server address').fill('localhost:8088');
  await form.getByLabel('Access token').fill('ntpat_test');
  await form.getByRole('button', { name: 'Add server' }).click();
  await expect(form.getByText('The address must start with http:// or https://')).toBeVisible();
  await form.getByLabel('Server address').fill('http://localhost:8088');

  await form.getByLabel('Name', { exact: true }).fill('ops-bastion');
  await form.getByLabel('Server address').fill('http://localhost:8088');
  await form.getByLabel('Access token').fill('ntpat_test');
  await form.getByLabel('Default login user').fill('root');
  await form.getByRole('button', { name: 'Add server' }).click();
  await expect(form).toHaveCount(0);

  // The row landed, and the empty state is gone.
  await expect(section.getByText('ops-bastion', { exact: true })).toBeVisible();
  await expect(section.getByText('http://localhost:8088')).toBeVisible();
  await expect(section.getByText('None yet.', { exact: false })).toHaveCount(0);

  // Test: the backend ping is answered with whose token it is.
  await section.getByRole('button', { name: 'Test' }).click();
  await expect(section.getByText('Token valid — Ops Bot · ops')).toBeVisible();
  await expect.poll(() => calls(page, 'test_api_server')).toEqual([
    { cmd: 'test_api_server', args: { url: 'http://localhost:8088', token: 'ntpat_test' } }
  ]);

  // The localStorage mirror holds the configured server (token included, per
  // the documented plaintext trade-off).
  const mirrored = await page.evaluate(() =>
    JSON.parse(localStorage.getItem('next-td-api-servers') ?? '[]')
  );
  expect(mirrored).toEqual([
    {
      id: expect.any(String),
      name: 'ops-bastion',
      url: 'http://localhost:8088',
      token: 'ntpat_test',
      defaultUser: 'root',
      // The encryption key field exists but was left empty (encryption off).
      secretKey: '',
      // The add form offers no kind choice yet: a server saved through it is
      // the default SSH kind.
      kind: 'ssh'
    }
  ]);
});

test('a failing token test surfaces the server rejection inline', async ({ page }) => {
  await boot(page, { seedServer: true, pingFails: true });
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');

  await expect(section.getByText('ops-bastion', { exact: true })).toBeVisible();
  await section.getByRole('button', { name: 'Test' }).click();
  await expect(section.getByText('401 unauthorized')).toBeVisible();
  await expect(section.getByText('Token valid', { exact: false })).toHaveCount(0);
});

test('importing picks new items, marks existing ones, and refreshes the app', async ({ page }) => {
  await boot(page, { seedServer: true });
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');

  await section.getByRole('button', { name: 'Import' }).click();
  const dialog = page.getByRole('dialog', { name: 'Import from API server' });
  await expect(dialog).toBeVisible();

  // The rdp asset stays listed — full inventory — but grayed, tagged and unpickable.
  const rdpRow = dialog.getByRole('checkbox', { name: /win-rdp/ });
  await expect(rdpRow).toBeVisible();
  await expect(rdpRow).toBeDisabled();
  await expect(dialog.getByText('SSH only')).toBeVisible();
  await expect(dialog.getByText('already local')).toHaveCount(2);
  // db-1 carries no username → the server default (root) is previewed.
  await expect(dialog.getByText('root@10.0.0.5:2222')).toBeVisible();
  await expect(dialog.getByText('user later')).toHaveCount(0);

  // New rows start picked (2: db-1 + deploy-app), existing start unpicked.
  await expect(dialog.getByRole('button', { name: 'Import 2 item(s)' })).toBeEnabled();

  // Opt into updating the existing host; the existing snippet stays unpicked.
  await dialog.getByRole('checkbox', { name: /web-1/ }).click();
  await expect(dialog.getByRole('button', { name: 'Import 3 item(s)' })).toBeEnabled();

  await dialog.getByRole('button', { name: 'Import 3 item(s)' }).click();
  await expect(dialog.getByText('Import complete')).toBeVisible();
  await expect(
    dialog.getByText('1 host(s) added, 1 updated · 1 snippet(s) added, 0 updated')
  ).toBeVisible();

  // The exact payload crossed IPC: SSH-only mapping, defaults applied.
  const imports = await calls(page, 'import_api_data');
  expect(imports).toHaveLength(1);
  const payload = imports[0].args as {
    hosts: Array<Record<string, unknown>>;
    snippets: Array<Record<string, unknown>>;
  };
  expect(payload.hosts).toHaveLength(2);
  const db1 = payload.hosts.find((h) => h.name === 'db-1');
  expect(db1).toMatchObject({
    name: 'db-1',
    hostname: '10.0.0.5',
    user: 'root',
    port: 2222,
    monitoring: 'ssh',
    localForwards: [],
    tunnelAutostart: false,
    forwardAgent: false
  });
  expect(payload.hosts.find((h) => h.name === 'web-1')).toMatchObject({ hostname: 'web-1.example.com' });
  expect(payload.snippets).toEqual([
    // Optional fields travel as undefined/null — either maps to None in Rust.
    expect.objectContaining({ name: 'deploy-app', command: 'systemctl restart app', scope: 'global' })
  ]);

  // The refreshed host list reaches the dashboard via the hosts-loaded path.
  await dialog.getByRole('button', { name: 'Close' }).click();
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();
  await expect(page.getByText('db-1', { exact: true })).toBeVisible();
  await expect(page.getByText('2 hosts', { exact: true })).toBeVisible();
});

test('a failed import shows its reason inside the dialog', async ({ page }) => {
  await boot(page, { seedServer: true, importFails: true });
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');

  await section.getByRole('button', { name: 'Import' }).click();
  const dialog = page.getByRole('dialog', { name: 'Import from API server' });

  await dialog.getByRole('button', { name: 'Import 2 item(s)' }).click();
  await expect(dialog.getByText('Failed to parse hosts.toml')).toBeVisible();
  // The list stays usable for a retry, and the button recovers.
  await expect(dialog.getByRole('button', { name: 'Import 2 item(s)' })).toBeEnabled();
  await expect(dialog.getByText('Import complete')).toHaveCount(0);
});

test('the import list filters by the search box and can be cleared wholesale', async ({ page }) => {
  await boot(page, { seedServer: true });
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');

  await section.getByRole('button', { name: 'Import' }).click();
  const dialog = page.getByRole('dialog', { name: 'Import from API server' });
  await expect(dialog.getByRole('checkbox', { name: /db-1/ })).toHaveCount(1);

  const search = dialog.getByRole('textbox');
  await search.fill('zzz');
  await expect(dialog.getByText('Nothing matches.')).toBeVisible();

  await search.fill('10.0.0.5');
  await expect(dialog.getByText('db-1', { exact: true })).toBeVisible();
  await expect(dialog.getByText('web-1', { exact: true })).toHaveCount(0);

  // Clearing the search restores the full list; Select all flips to Clear,
  // which unpicks everything and disables Import.
  await search.fill('');
  await dialog.getByRole('button', { name: 'Select all' }).click();
  await expect(dialog.getByRole('button', { name: 'Import 4 item(s)' })).toBeEnabled();
  await dialog.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Import 0 item(s)' })).toBeDisabled();
});

test('the dashboard sync button upserts everything from the server', async ({ page }) => {
  await boot(page, { seedServer: true });
  // boot() lands on Settings; the sync button lives on the dashboard header.
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();

  await page.getByRole('button', { name: 'Sync from API server' }).click();
  await expect(page.getByRole('status')).toBeVisible();
  await expect(
    page.getByRole('status').getByText('1 host(s) added, 1 updated · 1 snippet(s) added, 1 updated')
  ).toBeVisible();

  // Full-sync semantics: the existing name updates in place (no `#2` shadow
  // copy), the new one is added, defaults applied.
  const imports = await calls(page, 'import_api_data');
  expect(imports).toHaveLength(1);
  const payload = imports[0].args as { hosts: Array<Record<string, unknown>>; snippets: unknown[] };
  expect(payload.hosts.map((h) => h.name).sort()).toEqual(['db-1', 'web-1']);
  expect(payload.hosts.find((h) => h.name === 'web-1')).toMatchObject({
    hostname: 'web-1.example.com',
    user: 'deploy'
  });
  expect(payload.hosts.find((h) => h.name === 'db-1')).toMatchObject({ user: 'root', port: 2222 });
  expect(payload.snippets).toHaveLength(2);

  // The refreshed list reaches the dashboard via the hosts-loaded path.
  await expect(page.getByText('2 hosts', { exact: true })).toBeVisible();
  await expect(page.getByText('db-1', { exact: true })).toBeVisible();
});

test('a failing sync shows its reason at the button', async ({ page }) => {
  await boot(page, { seedServer: true, importFails: true });
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();

  await page.getByRole('button', { name: 'Sync from API server' }).click();
  await expect(page.getByRole('status').getByText('Failed to parse hosts.toml')).toBeVisible();
});

test('one dead server does not stop the sync of the servers after it', async ({ page }) => {
  // Two servers, the first unreachable: its failure must cost one line in the
  // result, and the second server still syncs everything.
  await boot(page, { seedServer: true, secondServer: true, deadServer: SERVER2.url });
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();

  await page.getByRole('button', { name: 'Sync from API server' }).click();
  const status = page.getByRole('status');
  await expect(status).toBeVisible();
  await expect(
    status.getByText('1 host(s) added, 1 updated · 1 snippet(s) added, 1 updated')
  ).toBeVisible();
  await expect(
    status.getByText('Failed: backup-lab: connection refused (os error 61)')
  ).toBeVisible();

  // Only the living server's data was imported.
  const imports = await calls(page, 'import_api_data');
  expect(imports).toHaveLength(1);
  // The refreshed list still lands through the hosts-loaded path.
  await expect(page.getByText('2 hosts', { exact: true })).toBeVisible();
});

test('a db server\'s sync mirrors its whole script library, deletions included', async ({ page }) => {
  await boot(page, { dbServer: true });
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();

  // First sync: every command crosses into the mirror — the same-named
  // pair as two rows, not collapsed the way a name-keyed upsert would.
  await page.getByRole('button', { name: 'Sync from API server' }).click();
  const status = page.getByRole('status');
  await expect(status.getByText('4 SQL script(s) added, 0 updated')).toBeVisible();
  const mirrors = await calls(page, 'sql_mirror_scripts');
  expect(mirrors).toHaveLength(1);
  const mirror = mirrors[0].args as { origin: string; scripts: Array<Record<string, unknown>> };
  expect(mirror.origin).toBe('srv-db');
  expect(mirror.scripts.filter((s) => s.name === '查询所有客户信息')).toHaveLength(2);

  // The mirrored library shows on the snippets screen under the server's tab.
  await page.getByRole('button', { name: 'Snippets', exact: true }).click();
  await page.getByRole('tab', { name: 'nd-lab' }).click();
  await expect(page.getByText('select * from customers;')).toBeVisible();
  await expect(page.getByText('select * from adm.sys_dept;')).toBeVisible();
  await expect(page.getByText('create table abc')).toBeVisible();

  // A server-side delete mirrors away on the next sync: with the pair gone
  // from the server, both rows drop here — counted, not silently.
  await page.evaluate(
    (next) => {
      const win = window as unknown as { __setCommands: (n: Array<Record<string, unknown>>) => void };
      win.__setCommands(next);
    },
    [
      { name: '清理mysql日志7天', content: 'PURGE BINARY LOGS BEFORE DATE_SUB(NOW(), INTERVAL 7 DAY);' },
      { name: 'mysql创建表', content: 'create table abc' }
    ]
  );
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();
  await page.getByRole('button', { name: 'Sync from API server' }).click();
  await expect(status.getByText('0 SQL script(s) added, 2 updated')).toBeVisible();
  await expect(status.getByText('2 removed')).toBeVisible();

  await page.getByRole('button', { name: 'Snippets', exact: true }).click();
  await expect(page.getByText('select * from customers;')).toHaveCount(0);
  await expect(page.getByText('select * from adm.sys_dept;')).toHaveCount(0);
  await expect(page.getByText('create table abc')).toBeVisible();
});

test('no API servers configured, no sync button', async ({ page }) => {
  await boot(page);
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Sync from API server' })).toHaveCount(0);
});

test('credentials the server hands out import with the host', async ({ page }) => {
  await boot(page, { seedServer: true });
  const section = page.getByRole('heading', { name: 'API servers' }).locator('..');

  await section.getByRole('button', { name: 'Import' }).click();
  const dialog = page.getByRole('dialog', { name: 'Import from API server' });
  await expect(dialog).toBeVisible();

  // db-1 is new (starts picked) and carries the server's credentials.
  await dialog.getByRole('button', { name: 'Import 2 item(s)' }).click();
  await expect(dialog.getByText('Import complete')).toBeVisible();

  // The PEM became a local key file first, under the import's host name.
  const keys = await calls(page, 'save_synced_key');
  expect(keys).toHaveLength(1);
  expect(keys[0].args.hostName).toBe('db-1');
  expect((keys[0].args.pem as string).startsWith('-----BEGIN OPENSSH PRIVATE KEY-----')).toBe(true); // hygiene-guard: test fixture

  // The host payload carries the password verbatim and points at that key.
  const imports = await calls(page, 'import_api_data');
  const db1 = (imports[0].args.hosts as Array<Record<string, unknown>>).find((h) => h.name === 'db-1');
  expect(db1).toMatchObject({
    password: 'db-s3cret',
    identityFile: '/home/me/.ssh/next-td-sync-db-1.key'
  });
  // The credentials-less assets stay credential-less (secrets preserved, not wiped).
  const web1 = (imports[0].args.hosts as Array<Record<string, unknown>>).find((h) => h.name === 'web-1');
  expect(web1?.password ?? null).toBeNull();
});
