import { expect, test, type Page } from '@playwright/test';

// Host-to-host relay (the core's SftpCommand::Relay): marked remote entries of
// one host's tab are sent into a browsed directory on another host, streaming
// through the app. e2e runs against the static SPA with Tauri absent, so the
// stub owns an in-memory filesystem per host (a session's host is remembered at
// `sftp_open`), `sftp_relay` records where each copy would go and holds at a
// progress tick until `__completeTransfer()` — the same determinism as
// sftp.spec.ts, plus a second host to send to.
const HOSTS = [
  { name: 'web-1', hostname: 'web-1.example.com', user: 'deploy', port: 22, tags: ['prod'], source: 'manual', hasKey: true, localForwards: [], tunnelAutostart: false, forwardAgent: false },
  { name: 'db-1', hostname: 'db-1.example.com', user: 'root', port: 22, tags: [], source: 'manual', hasKey: false, localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

async function boot(page: Page, { clash = false } = {}): Promise<void> {
  await page.addInitScript(
    ({ hosts, clash }) => {
      let cbid = 0;
      const win = window as unknown as Record<string, unknown>;
      const listeners: Record<string, number[]> = {};
      let nextSession = 0;
      let nextTransfer = 0;
      const completions: Array<{ sessionId: number; tid: number; finish: () => void }> = [];
      const waiting: Array<{ sessionId: number; list: () => void }> = [];
      function busy(sessionId: number): boolean {
        return completions.some((c) => c.sessionId === sessionId);
      }
      function release(sessionId: number): void {
        if (busy(sessionId)) return;
        for (const w of waiting.filter((w) => w.sessionId === sessionId)) {
          waiting.splice(waiting.indexOf(w), 1);
          w.list();
        }
      }

      type Entry = { name: string; path: string; size: number; isDir: boolean };
      const JUNE_2024 = 1718452800;
      const home = '/home/user';
      const local: Record<string, Entry[]> = { [home]: [] };
      // Each host its own files, keyed by the session's host.
      const fsByHost: Record<string, Record<string, Entry[]>> = {
        'web-1': {
          '/': [
            { name: 'config.yml', path: '/config.yml', size: 64, isDir: false, modified: JUNE_2024 },
            { name: 'var', path: '/var', size: 0, isDir: true }
          ],
          '/var': [{ name: 'ok.log', path: '/var/ok.log', size: 8, isDir: false }]
        },
        'db-1': {
          '/': clash
            ? [
                { name: 'backup', path: '/backup', size: 0, isDir: true },
                { name: 'config.yml', path: '/config.yml', size: 32, isDir: false }
              ]
            : [{ name: 'backup', path: '/backup', size: 0, isDir: true }]
        }
      };
      const sessionHost: Record<number, string> = {};
      function fsOf(sessionId: number): Record<string, Entry[]> {
        return fsByHost[sessionHost[sessionId] ?? 'web-1'];
      }
      // The dialog's first listing of a destination is '.', which the core
      // resolves as the home directory — here, the root.
      function listingOf(fs: Record<string, Entry[]>, path: string): Entry[] {
        return fs[path] ?? (path === '.' ? fs['/'] : []) ?? [];
      }

      function parentOf(p: string): string {
        const i = p.lastIndexOf('/');
        return i <= 0 ? '/' : p.slice(0, i);
      }
      function baseName(p: string): string {
        return p.slice(p.lastIndexOf('/') + 1);
      }
      function withParent(path: string, entries: Entry[]): Entry[] {
        if (path === '/') return entries;
        return [{ name: '..', path: parentOf(path), size: 0, isDir: true }, ...entries];
      }
      function addFile(fs: Record<string, Entry[]>, dir: string, name: string): void {
        const key = dir === '.' ? '/' : dir;
        const list = (fs[key] ||= []);
        if (!list.some((e) => e.name === name)) {
          list.push({ name, path: key === '/' ? `/${name}` : `${key}/${name}`, size: 8, isDir: false });
        }
      }

      function fireEvent(event: string, payload: unknown): void {
        for (const id of listeners[event] ?? []) {
          const cb = win[`__cb${id}`] as ((e: unknown) => void) | undefined;
          cb?.({ event, id, payload });
        }
      }

      (win as { __fireEvent?: unknown }).__fireEvent = (event: string, payload: unknown) =>
        fireEvent(event, payload);
      (win as { __completeTransfer?: () => void }).__completeTransfer = () => {
        const c = completions.shift();
        c?.finish();
        if (c) release(c.sessionId);
      };
      function tick(done: number, total: number): void {
        const c = completions[0];
        if (!c) return;
        fireEvent('transfer-progress', { sessionId: c.sessionId, transferId: c.tid, done, total });
      }

      // Where each relay would copy, and which sessions were closed, for the test
      // to read back.
      const relays: Array<{ sessionId: number; remote: string; dstHost: string; dstDir: string }> = [];
      const closes: number[] = [];
      (win as { __relays?: typeof relays }).__relays = relays;
      (win as { __closes?: number[] }).__closes = closes;

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: 'main' },
          currentWebview: { label: 'main', windowLabel: 'main' }
        },
        invoke: (cmd: string, args: Record<string, unknown>) => {
          if (cmd.startsWith('plugin:path')) return Promise.resolve(home);
          switch (cmd) {
            case 'list_hosts':
              return Promise.resolve(hosts);
            case 'reload_hosts':
              return Promise.resolve(null);
            case 'list_local_roots':
              return Promise.resolve(['/']);
            case 'list_local_dir':
              return Promise.resolve(withParent(args.path as string, local[args.path as string] ?? []));
            case 'sftp_open': {
              const sid = ++nextSession;
              sessionHost[sid] = args.hostName as string;
              setTimeout(() => fireEvent('sftp-connected', { sessionId: sid, hostName: args.hostName }), 0);
              return Promise.resolve(sid);
            }
            case 'sftp_list': {
              const { sessionId, path } = args as { sessionId: number; path: string };
              const list = () =>
                setTimeout(
                  () =>
                    fireEvent('sftp-dir-listed', {
                      sessionId,
                      path,
                      entries: withParent(path, listingOf(fsOf(sessionId), path))
                    }),
                  0
                );
              if (busy(sessionId)) waiting.push({ sessionId, list });
              else list();
              return Promise.resolve(null);
            }
            case 'sftp_relay': {
              // Stamped with the SOURCE session: the tab's own strip carries it.
              const { sessionId, remote, dstHostName, dstDir } = args as {
                sessionId: number;
                remote: string;
                dstHostName: string;
                dstDir: string;
              };
              relays.push({ sessionId, remote, dstHost: dstHostName, dstDir });
              const tid = ++nextTransfer;
              setTimeout(() => tick(4, 8), 0);
              completions.push({
                sessionId,
                tid,
                finish: () => {
                  addFile(fsByHost[dstHostName] ?? {}, dstDir, baseName(remote));
                  fireEvent('sftp-op-done', { sessionId, ok: true });
                }
              });
              return Promise.resolve(null);
            }
            case 'sftp_cancel': {
              const { sessionId } = args as { sessionId: number };
              const i = completions.findIndex((c) => c.sessionId === sessionId);
              if (i >= 0) {
                completions.splice(i, 1);
                setTimeout(() => {
                  fireEvent('sftp-op-done', { sessionId, ok: false, error: 'Transfer cancelled' });
                  release(sessionId);
                }, 0);
              }
              return Promise.resolve(null);
            }
            case 'sftp_close':
              closes.push((args as { sessionId: number }).sessionId);
              return Promise.resolve(null);
            case 'plugin:window|scale_factor':
              return Promise.resolve(1);
            case 'plugin:event|listen': {
              const { event, handler } = args as { event: string; handler: number };
              (listeners[event] ||= []).push(handler);
              return Promise.resolve(cbid++);
            }
            default:
              return Promise.resolve(null);
          }
        },
        transformCallback: (cb: unknown) => {
          const id = ++cbid;
          win[`__cb${id}`] = cb;
          return id;
        },
        unregisterCallback: (id: number) => {
          delete win[`__cb${id}`];
        }
      };
    },
    { hosts: HOSTS, clash }
  );

  await page.goto('/');
  await expect(page.getByText('2 hosts')).toBeVisible();
}

test('marked entries send to another host, into a browsed directory', async ({ page }) => {
  await boot(page);
  await page.getByTitle('files on web-1').click();
  const remotePane = page.getByRole('region', { name: 'web-1' });
  await expect(remotePane.getByText('config.yml')).toBeVisible();

  await remotePane.getByRole('checkbox', { name: 'Mark config.yml' }).click();
  await remotePane.getByRole('checkbox', { name: 'Mark var' }).click();
  await page.getByRole('button', { name: 'Send to host…', exact: true }).click();

  // The dialog names the source and the count, then browses the destination
  // host's directories over its own hidden session.
  const dialog = page.getByRole('dialog', { name: 'Send to another host' });
  await expect(dialog).toContainText('2 item(s)');
  await expect(dialog).toContainText('web-1');
  await dialog.getByLabel('Destination host').selectOption('db-1');
  await expect(dialog.getByRole('button', { name: 'backup', exact: true })).toBeVisible();
  await expect(dialog).toContainText('.');

  await dialog.getByRole('button', { name: 'Send', exact: true }).click();
  // The tab's own strip carries the relay, item by item.
  await expect(page.getByLabel('transfer progress')).toContainText('config.yml');
  await page.evaluate(() => (window as unknown as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByLabel('transfer progress')).toContainText('var');
  await page.evaluate(() => (window as unknown as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByRole('status').getByText('Sent 2 item(s)')).toBeVisible();

  // Both went to db-1's browsed directory (the home '.', as listed).
  const sent = await page.evaluate(
    () => (window as unknown as { __relays: Array<{ sessionId: number; remote: string; dstHost: string; dstDir: string }> }).__relays
  );
  expect(sent).toEqual([
    { sessionId: 1, remote: '/config.yml', dstHost: 'db-1', dstDir: '.' },
    { sessionId: 1, remote: '/var', dstHost: 'db-1', dstDir: '.' }
  ]);

  // Closing the dialog ends only the browse connection.
  await dialog.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Send to another host' })).toHaveCount(0);
  const closed = await page.evaluate(() => (window as unknown as { __closes: number[] }).__closes);
  expect(closed).toEqual([2]);
});

test('a name the destination already holds asks before replacing', async ({ page }) => {
  await boot(page, { clash: true });
  await page.getByTitle('files on web-1').click();
  const remotePane = page.getByRole('region', { name: 'web-1' });
  await expect(remotePane.getByText('config.yml')).toBeVisible();

  await remotePane.getByRole('checkbox', { name: 'Mark config.yml' }).click();
  await page.getByRole('button', { name: 'Send to host…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Send to another host' });
  await dialog.getByLabel('Destination host').selectOption('db-1');
  await expect(dialog.getByRole('button', { name: 'backup', exact: true })).toBeVisible();

  await dialog.getByRole('button', { name: 'Send', exact: true }).click();
  // db-1's browsed directory already holds a config.yml.
  const replace = page.getByRole('dialog', { name: 'Replace existing items' });
  await expect(replace).toContainText('1 item(s) already exist in');
  await replace.getByRole('button', { name: 'Replace', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('config.yml');
  await page.evaluate(() => (window as unknown as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByRole('status').getByText('Sent 1 item(s)')).toBeVisible();
});

test('cancel stops the relay and the result says so', async ({ page }) => {
  await boot(page);
  await page.getByTitle('files on web-1').click();
  const remotePane = page.getByRole('region', { name: 'web-1' });
  await expect(remotePane.getByText('config.yml')).toBeVisible();

  await remotePane.getByRole('checkbox', { name: 'Mark config.yml' }).click();
  await page.getByRole('button', { name: 'Send to host…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Send to another host' });
  await dialog.getByLabel('Destination host').selectOption('db-1');
  await dialog.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('config.yml');

  // The dialog carries its own cancel while it runs (the tab's strip would say
  // the same once the dialog is out of the way).
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(page.getByRole('status').getByText('Sent 0 item(s) · cancelled')).toBeVisible();
});
