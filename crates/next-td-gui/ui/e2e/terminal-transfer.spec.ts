import { expect, test, type Page } from '@playwright/test';

// File transfers on the terminal tab: the strip's upload/download buttons, the
// right-click entries, and drops from the OS file manager, all over the hidden
// SFTP session. e2e runs against the static SPA with Tauri absent, so the stub
// merges the terminal harness (a channel-aware `terminal_open`, terminal.spec.ts)
// with the transfer harness (an in-memory remote, transfers that hold at a
// progress tick until `__completeTransfer()`, sftp.spec.ts), plus a
// `plugin:dialog|open` picker that reads `__dialogPick`.
const HOSTS = [
  { name: 'web-1', hostname: 'web-1.example.com', user: 'deploy', port: 22, tags: ['prod'], source: 'manual', hasKey: true, monitoring: 'ssh', localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

// What the poller would deliver for the strip's chips.
const METRICS = {
  hostName: 'web-1',
  metrics: {
    cpuPercent: 12.4,
    ramPercent: 34.9,
    diskPercent: 56,
    ageSeconds: 0
  }
};

async function boot(page: Page, opts: { failUploads?: boolean } = {}): Promise<void> {
  await page.addInitScript(
    ({ hosts, failUploads }) => {
      let cbid = 0;
      const win = window as unknown as Record<string, unknown>;
      const listeners: Record<string, number[]> = {};
      const chIndex: Record<number, number> = {};
      const sessionChannel: Record<number, number> = {};
      let nextSession = 0;
      let nextTransfer = 0;
      // Transfers hold until the test fires their op-done, so the progress strip
      // is observable mid-flight (the core is sequential — one at a time).
      const completions: Array<{
        sessionId: number;
        tid: number;
        fail?: boolean;
        finish?: () => void;
      }> = [];

      type Entry = { name: string; path: string; size: number; isDir: boolean };
      // The remote tree the hidden session lists — 'a.txt' in home is for the
      // Replace prompt test, and logs/ has a subfolder for the directory picker.
      const home: Entry[] = [
        { name: 'a.txt', path: './a.txt', size: 8, isDir: false },
        { name: 'logs', path: './logs', size: 0, isDir: true }
      ];
      const logs: Entry[] = [{ name: 'archive', path: './logs/archive', size: 0, isDir: true }];
      // Every listing carries its parent, as the core's remote listings do.
      const parentOf = (p: string): string => p.split('/').slice(0, -1).join('/') || '/';
      // The remote files' contents — what `sftp_read_range` slices and
      // `sftp_write` replaces (the file panel's viewer path).
      const files: Record<string, string> = { './a.txt': 'alpha\nbeta\n' };

      function sendToChannel(chId: number, text: string): void {
        const cb = win[`__cb${chId}`] as ((m: unknown) => void) | undefined;
        const index = chIndex[chId] ?? 0;
        chIndex[chId] = index + 1;
        cb?.({ message: new TextEncoder().encode(text).buffer, index });
      }

      function fireEvent(event: string, payload: unknown): void {
        for (const id of listeners[event] ?? []) {
          const cb = win[`__cb${id}`] as ((e: unknown) => void) | undefined;
          cb?.({ event, id, payload });
        }
      }

      (win as { __fireEvent?: unknown }).__fireEvent = (event: string, payload: unknown) =>
        fireEvent(event, payload);
      (win as { __fireMetrics?: unknown }).__fireMetrics = (payload: unknown) =>
        fireEvent('metrics-updated', payload);
      // The oldest still-pending transfer completes (deterministic progress).
      (win as { __completeTransfer?: () => void }).__completeTransfer = () => {
        const c = completions.shift();
        if (c) {
          c.finish?.();
          fireEvent('sftp-op-done', {
            sessionId: c.sessionId,
            ok: !c.fail,
            ...(c.fail ? { error: 'Permission denied' } : {})
          });
        }
      };
      const uploads: string[] = [];
      const downloads: string[] = [];
      const downloadRemotes: string[] = [];
      const fileWrites: Array<{ path: string; content: string }> = [];
      (win as { __uploads?: string[] }).__uploads = uploads;
      (win as { __downloads?: string[] }).__downloads = downloads;
      (win as { __downloadRemotes?: string[] }).__downloadRemotes = downloadRemotes;
      // Named apart from `__writes` (the terminal keystroke log).
      (win as { __fileWrites?: typeof fileWrites }).__fileWrites = fileWrites;

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        // `getCurrentWebview()` reads these to scope the OS drag-drop listener.
        metadata: {
          currentWindow: { label: 'main' },
          currentWebview: { label: 'main', windowLabel: 'main' }
        },
        invoke: (cmd: string, args: Record<string, unknown>) => {
          if (cmd.startsWith('plugin:path')) return Promise.resolve('/home/user');
          switch (cmd) {
            case 'list_hosts':
              return Promise.resolve(hosts);
            case 'reload_hosts':
              return Promise.resolve(null);
            case 'terminal_open': {
              const chId = (args.onOutput as { id: number }).id;
              const sid = ++nextSession;
              sessionChannel[sid] = chId;
              setTimeout(() => sendToChannel(chId, 'next-td-ready> '), 0);
              return Promise.resolve(sid);
            }
            case 'terminal_write':
              return Promise.resolve(null);
            case 'terminal_resize':
              return Promise.resolve(null);
            case 'terminal_close':
              return Promise.resolve(null);
            case 'sftp_open': {
              const sid = ++nextSession;
              setTimeout(
                () => fireEvent('sftp-connected', { sessionId: sid, hostName: args.hostName }),
                0
              );
              return Promise.resolve(sid);
            }
            case 'sftp_list': {
              const { sessionId, path } = args as { sessionId: number; path: string };
              setTimeout(
                () =>
                  fireEvent('sftp-dir-listed', {
                    sessionId,
                    path,
                    entries: [
                      { name: '..', path: parentOf(path), size: 0, isDir: true },
                      ...(path === '.' ? home : path === './logs' ? logs : [])
                    ]
                  }),
                0
              );
              return Promise.resolve(null);
            }
            case 'sftp_search': {
              // The deep search, shaped like the core's find pipeline.
              const { root, fragment } = args as { root: string; fragment: string };
              const frag = fragment.toLowerCase();
              const hits: Array<{ name: string; path: string; isDir: boolean }> = [];
              const walk = (entries: Entry[]): void => {
                for (const e of entries) {
                  if (e.name !== '..' && e.name.toLowerCase().includes(frag)) {
                    hits.push({ name: e.name, path: e.path, isDir: e.isDir });
                  }
                  if (e.isDir && e.name === 'logs') walk(logs);
                }
              };
              walk(root === '.' || root === './' ? home : root === './logs' ? logs : []);
              return Promise.resolve(hits);
            }
            case 'sftp_upload': {
              const { sessionId, remote } = args as { sessionId: number; remote: string };
              uploads.push(remote);
              const tid = ++nextTransfer;
              setTimeout(() =>
                fireEvent('transfer-progress', {
                  sessionId,
                  transferId: tid,
                  done: 4,
                  total: 8
                })
              , 0);
              completions.push({
                sessionId,
                tid,
                fail: failUploads
              });
              return Promise.resolve(null);
            }
            case 'sftp_download': {
              const { sessionId, local, remote } = args as {
                sessionId: number;
                local: string;
                remote: string;
              };
              downloadRemotes.push(remote);
              downloads.push(local);
              const tid = ++nextTransfer;
              setTimeout(() =>
                fireEvent('transfer-progress', {
                  sessionId,
                  transferId: tid,
                  done: 2,
                  total: 8
                })
              , 0);
              completions.push({ sessionId, tid });
              return Promise.resolve(null);
            }
            case 'sftp_read_range': {
              // One page of a file for the panel's viewer, as the core
              // reports it: the slice, the size, eof, and the NUL tell.
              const { sessionId, path, offset, len } = args as {
                sessionId: number;
                path: string;
                offset: number;
                len: number;
              };
              const text = files[path] ?? '';
              const data = text.slice(offset, offset + len);
              setTimeout(
                () =>
                  fireEvent('file-range', {
                    sessionId,
                    path,
                    offset,
                    size: text.length,
                    eof: offset + data.length >= text.length,
                    binary: data.indexOf('\u0000') >= 0,
                    data
                  }),
                0
              );
              return Promise.resolve(null);
            }
            case 'sftp_write': {
              // The viewer's save: a transfer that lands like any other and
              // replaces the in-memory content.
              const { sessionId, remote: dest, content } = args as {
                sessionId: number;
                remote: string;
                content: string;
              };
              fileWrites.push({ path: dest, content });
              const tid = ++nextTransfer;
              setTimeout(
                () =>
                  fireEvent('transfer-progress', {
                    sessionId,
                    transferId: tid,
                    done: 4,
                    total: content.length
                  }),
                0
              );
              completions.push({
                sessionId,
                tid,
                finish: () => {
                  files[dest] = content;
                }
              });
              return Promise.resolve(null);
            }
            case 'sftp_cancel': {
              // As the core does: the running transfer stops and says so.
              const { sessionId } = args as { sessionId: number };
              const i = completions.findIndex((c) => c.sessionId === sessionId);
              if (i >= 0) {
                completions.splice(i, 1);
                setTimeout(
                  () => fireEvent('sftp-op-done', { sessionId, ok: false, error: 'Transfer cancelled' }),
                  0
                );
              }
              return Promise.resolve(null);
            }
            case 'sftp_close':
              return Promise.resolve(null);
            case 'plugin:dialog|open':
              return Promise.resolve(win.__dialogPick ?? null);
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
    { hosts: HOSTS, failUploads: opts.failUploads ?? false }
  );

  await page.goto('/');
  await expect(page.getByText('1 host')).toBeVisible();
}

/** Open a terminal on web-1 and wait for its prompt. */
async function openTerminal(page: Page): Promise<void> {
  await page.getByTitle('sh on web-1').click();
  await expect(page.getByRole('button', { name: 'web-1 · terminal', exact: true })).toBeVisible();
  await expect(page.locator('.xterm')).toBeVisible();
}

/** Point the picker stub at paths, as a user's choosing in the dialog would. A
 *  file dialog returns an array, a folder dialog the one path. */
async function pickFiles(page: Page, paths: string[]): Promise<void> {
  await page.evaluate((p) => {
    (window as unknown as Record<string, unknown>).__dialogPick = p;
  }, paths);
}

async function pickFolder(page: Page, path: string): Promise<void> {
  await page.evaluate((p) => {
    (window as unknown as Record<string, unknown>).__dialogPick = p;
  }, path);
}

async function uploadsSent(page: Page): Promise<string[]> {
  return page.evaluate(() => (window as unknown as { __uploads: string[] }).__uploads);
}

test('the strip offers files, upload and download, and RAM shows after CPU', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  // The three affordances sit beside the monitor toggle.
  await expect(page.getByRole('button', { name: 'Open the file panel for this host' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Upload files…', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Download…', exact: true })).toBeVisible();

  // The RAM chip follows CPU once the poller speaks.
  await page.evaluate((m) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m), METRICS);
  await expect(page.getByText('RAM 35%')).toBeVisible();
});

test('upload: pick several files, watch the batch run, one at a time', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/notes.txt', '/Users/me/photo.png']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();
  // Both chosen files are listed; the destination starts at the home directory.
  await expect(dialog.getByText('2 chosen')).toBeVisible();
  await expect(dialog.getByText('notes.txt')).toBeVisible();
  await expect(dialog.getByText('photo.png')).toBeVisible();
  await expect(dialog.getByLabel('Remote directory')).toHaveValue('.');

  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  // The first transfer runs with a live progress strip; the second waits.
  await expect(page.getByLabel('transfer progress')).toBeVisible();
  await expect(page.getByLabel('transfer progress')).toContainText('notes.txt');

  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByLabel('transfer progress')).toContainText('photo.png');
  // The running item carries its position in the batch.
  await expect(page.getByLabel('transfer progress')).toContainText('2/2');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  // Both went to the home directory (`.`); the strip leaves once the batch drains,
  // and the result stays behind: two uploads made it.
  await expect(await uploadsSent(page)).toEqual(['./notes.txt', './photo.png']);
  await expect(page.getByLabel('transfer progress')).toHaveCount(0);
  await expect(page.getByRole('status').getByText('Uploaded 2 item(s)')).toBeVisible();
});

test('a failing upload is counted and named in the result', async ({ page }) => {
  await boot(page, { failUploads: true });
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/broken.log']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('broken.log');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());

  const result = page.getByRole('status');
  await expect(result.getByText('Uploaded 0 item(s) · 1 failed')).toBeVisible();
  // The first failed name shows, with every failure's reason on hover.
  await expect(result.getByText('broken.log')).toHaveAttribute(
    'title',
    'broken.log: Permission denied'
  );
});

test('upload: a typed destination directory is honored and remembered', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/app.log']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();
  await dialog.getByLabel('Remote directory').fill('/var/www');
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('app.log');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(await uploadsSent(page)).toEqual(['/var/www/app.log']);

  // The typed directory sticks: the next dialog starts where the last left off.
  await pickFiles(page, ['/Users/me/other.log']);
  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Upload' }).getByLabel('Remote directory')).toHaveValue('/var/www');
});

test('upload: the remote directory can be browsed and picked', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/app.log']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();

  // Browse instead of typing: the picker opens on the home listing (~).
  await dialog.getByRole('button', { name: 'Browse…' }).click();
  const picker = page.getByRole('dialog', { name: 'Choose a remote directory' });
  await expect(picker).toContainText('~');
  await expect(picker.getByRole('button', { name: 'logs', exact: true })).toBeVisible();

  // Enter the subfolder — its listing shows its own subfolder and the way up.
  await picker.getByRole('button', { name: 'logs', exact: true }).click();
  await expect(picker).toContainText('./logs');
  await expect(picker.getByRole('button', { name: 'archive', exact: true })).toBeVisible();
  await expect(picker.getByRole('button', { name: '..', exact: true })).toBeVisible();

  // Choosing fills the destination; the upload lands in the picked directory.
  await picker.getByRole('button', { name: 'Use this directory' }).click();
  await expect(page.getByRole('dialog', { name: 'Upload' })).toHaveCount(1);
  await expect(dialog.getByLabel('Remote directory')).toHaveValue('./logs');
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('app.log');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(await uploadsSent(page)).toEqual(['./logs/app.log']);
});

test('upload: a clash with the home listing asks before replacing', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/a.txt']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();

  // a.txt is already in the home listing (the hidden session listed `.`).
  const replace = page.getByRole('dialog', { name: 'Replace existing items' });
  await expect(replace).toBeVisible();
  await expect(replace).toContainText('1 item(s) already exist in');
  await replace.getByRole('button', { name: 'Replace', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('a.txt');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(await uploadsSent(page)).toEqual(['./a.txt']);
});

test('the right-click menu uploads a folder, pre-picked', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFolder(page, '/Users/me/site');

  await page.locator('.xterm').click({ button: 'right' });
  const menu = page.getByRole('menu');
  await menu.getByRole('menuitem', { name: 'Upload a folder…' }).click();

  // The dialog opens with the folder already chosen from the picker.
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await expect(dialog.getByText('1 chosen')).toBeVisible();
  await expect(dialog.getByText('site')).toBeVisible();
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('site');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(await uploadsSent(page)).toEqual(['./site']);
});

test('download: several remote paths, folders included, into a chosen folder', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFolder(page, '/Users/me/downloads');

  await page.getByRole('button', { name: 'Download…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Download' });
  // The local side starts at the home directory.
  await expect(dialog).toContainText('/home/user');
  await dialog.getByRole('button', { name: 'Choose…' }).click();
  await expect(dialog).toContainText('/Users/me/downloads');
  await dialog.getByLabel('Remote paths, one per line').fill('/srv/app.log\n/srv/site');
  await dialog.getByRole('button', { name: 'Download', exact: true }).click();

  await expect(page.getByLabel('transfer progress')).toContainText('app.log');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByLabel('transfer progress')).toContainText('site');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  const sent = await page.evaluate(() => (window as unknown as { __downloads: string[] }).__downloads);
  await expect(sent).toEqual([
    '/Users/me/downloads/app.log',
    '/Users/me/downloads/site'
  ]);
});

test('download: the remote paths can be browsed and picked', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFolder(page, '/Users/me/downloads');

  await page.getByRole('button', { name: 'Download…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Download' });
  await dialog.getByRole('button', { name: 'Browse…' }).click();
  const picker = page.getByRole('dialog', { name: 'Choose what to download' });
  await expect(picker).toContainText('~');

  // A file is picked straight from its row, showing as a removable chip.
  await picker.getByRole('button', { name: 'a.txt', exact: true }).click();
  await expect(picker.getByText('./a.txt')).toBeVisible();
  await expect(picker.getByRole('button', { name: 'Add 1 item(s)' })).toBeEnabled();

  // A folder is entered, and the directory being viewed joins the picks.
  await picker.getByRole('button', { name: 'logs', exact: true }).click();
  await expect(picker).toContainText('./logs');
  await expect(picker.getByRole('button', { name: 'archive', exact: true })).toBeVisible();
  await picker.getByRole('button', { name: 'Use this directory' }).click();
  await expect(picker.getByRole('button', { name: 'Add 2 item(s)' })).toBeEnabled();

  // Applying fills the list with both paths; the download runs exactly those.
  await picker.getByRole('button', { name: 'Add 2 item(s)' }).click();
  await expect(page.getByRole('dialog', { name: 'Download' })).toHaveCount(1);
  await expect(dialog.getByLabel('Remote paths, one per line')).toHaveValue('./a.txt\n./logs');
  await dialog.getByRole('button', { name: 'Download', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('a.txt');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(page.getByLabel('transfer progress')).toContainText('logs');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  const remotes = await page.evaluate(
    () => (window as unknown as { __downloadRemotes: string[] }).__downloadRemotes
  );
  await expect(remotes).toEqual(['./a.txt', './logs']);
});

test('cancel stops the running transfer and drops the queued ones', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await pickFiles(page, ['/Users/me/one.log', '/Users/me/two.log']);

  await page.getByRole('button', { name: 'Upload files…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Upload' });
  await dialog.getByRole('button', { name: 'Choose files…' }).click();
  await dialog.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByLabel('transfer progress')).toContainText('one.log');

  await page.getByRole('button', { name: 'Cancel transfer' }).click();
  // The running transfer's cancel is news, not a failure; the queued one is gone.
  await expect(page.getByLabel('transfer progress')).toHaveCount(0);
  await expect(await uploadsSent(page)).toEqual(['./one.log']);
  // The result says the batch was cancelled, with nothing landed.
  await expect(page.getByRole('status').getByText('Uploaded 0 item(s) · cancelled')).toBeVisible();
});

test('a drop from the file manager uploads to the home directory', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  // The drag hovers the terminal: the overlay says where it will land.
  const box = await page.locator('.xterm').boundingBox();
  expect(box).not.toBeNull();
  const center = { x: box!.x + box!.width / 2, y: box!.y + box!.height / 2 };
  await page.evaluate(
    ({ center }) => {
      const fire = (window as unknown as { __fireEvent: (e: string, p: unknown) => void }).__fireEvent;
      fire('tauri://drag-enter', { paths: ['/Users/me/dropped.txt'], position: center });
    },
    { center }
  );
  await expect(page.getByText('Drop to upload to ~')).toBeVisible();

  await page.evaluate(
    ({ center }) => {
      const fire = (window as unknown as { __fireEvent: (e: string, p: unknown) => void }).__fireEvent;
      fire('tauri://drag-drop', { paths: ['/Users/me/dropped.txt'], position: center });
    },
    { center }
  );
  await expect(page.getByLabel('transfer progress')).toContainText('dropped.txt');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(await uploadsSent(page)).toEqual(['./dropped.txt']);
});

// ---- The docked file panel ---------------------------------------------------------

// The panel aside, told apart from the monitor dock by its aria-label.
function panel(page: Page) {
  return page.locator('aside[aria-label="Remote files — web-1"]');
}

test('the file panel browses and edits without leaving the terminal', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  // The strip's file button opens the docked panel; it lists the host's home.
  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  const files = panel(page);
  await expect(files).toBeVisible();
  await expect(files.getByText('a.txt')).toBeVisible();
  await expect(files.getByText('logs')).toBeVisible();

  // A folder row navigates; the path line follows.
  await files.getByTitle('logs', { exact: true }).click();
  await expect(files.getByText('archive')).toBeVisible();
  await files.getByTitle('..', { exact: true }).click();
  await expect(files.getByText('a.txt')).toBeVisible();

  // A file row opens the viewer; the edit saves back over the same machinery.
  await files.getByTitle('a.txt', { exact: true }).click();
  const viewer = page.getByRole('dialog', { name: 'File viewer' });
  await expect(viewer).toContainText('alpha');
  await viewer.getByRole('button', { name: 'Edit', exact: true }).click();
  await viewer.locator('.cm-content').click();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.type('gamma\n');
  await viewer.getByRole('button', { name: 'Save', exact: true }).click();
  const confirm = page.getByRole('dialog', { name: 'Overwrite remote file' });
  await confirm.getByRole('button', { name: 'Save', exact: true }).click();

  // The write reports in the terminal's own transfer strip, then lands.
  const strip = page.getByLabel('transfer progress');
  await expect(strip).toContainText('Writing');
  await page.evaluate(() => (window as never as { __completeTransfer: () => void }).__completeTransfer());
  await expect(viewer).toContainText('saved');
  const sent = await page.evaluate(
    () => (window as unknown as { __fileWrites: Array<{ path: string; content: string }> }).__fileWrites
  );
  expect(sent).toEqual([{ path: './a.txt', content: 'gamma\n' }]);

  // Close the viewer: the panel and the terminal are both still there — the
  // whole round trip happened without leaving the terminal page.
  await viewer.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(viewer).toHaveCount(0);
  await expect(files).toBeVisible();
  await expect(page.locator('.xterm')).toBeVisible();
});

test('the panel resizes by drag and by keyboard, and remembers the size', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  const files = panel(page);
  await expect(files).toBeVisible();

  const before = (await files.boundingBox())!.width;
  const handle = files.getByRole('button', {
    name: 'Drag to resize the panel; left and right arrows adjust'
  });

  // Keyboard: two arrow nudges (24px each, plus any rounding).
  await handle.click();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowRight');
  const keyed = (await files.boundingBox())!.width;
  expect(keyed - before).toBeGreaterThanOrEqual(48);

  // Pointer: drag the inner edge out, and the size persists on release.
  const box = await handle.boundingBox();
  expect(box).not.toBeNull();
  await page.mouse.move(box!.x + 2, box!.y + 100);
  await page.mouse.down();
  await page.mouse.move(box!.x + 102, box!.y + 100, { steps: 5 });
  await page.mouse.up();
  const dragged = (await files.boundingBox())!.width;
  expect(dragged - keyed).toBeGreaterThanOrEqual(90);
  const saved = await page.evaluate(() => localStorage.getItem('next-td-file-panel'));
  expect(saved).toContain(`"size":${Math.round(dragged)}`);
});

test('the panel docks left or bottom, wherever the user puts it', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  const files = panel(page);
  await expect(files).toBeVisible();

  // Left: a tall column hugging the app's sidebar.
  const left = await files.boundingBox();
  expect(left).not.toBeNull();
  expect(left!.height).toBeGreaterThan(600);

  await files.getByRole('button', { name: 'Dock to the bottom' }).click();
  const bottom = await files.boundingBox();
  expect(bottom).not.toBeNull();
  // Bottom: a wide row under the terminal, near the foot of the window.
  expect(bottom!.width).toBeGreaterThan(left!.width + 200);
  expect(bottom!.y).toBeGreaterThan(left!.y + 300);

  // And back, remembered on the spot.
  await files.getByRole('button', { name: 'Dock to the left' }).click();
  const back = await files.boundingBox();
  expect(back!.width).toBeLessThan(bottom!.width);

  // The hide chevron puts it away; the strip button brings it back.
  await files.getByRole('button', { name: 'Hide the file panel' }).click();
  await expect(files).toHaveCount(0);
  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  await expect(files).toBeVisible();
});

test('the panel follows the active terminal tab', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  const files = panel(page);
  await expect(files.getByText('a.txt')).toBeVisible();

  // Walk the first tab's panel into a subfolder, so its listing is distinct.
  await files.getByTitle('logs', { exact: true }).click();
  await expect(files.getByText('archive')).toBeVisible();

  // A second terminal on the same host takes the wheel: the panel rebinds to
  // that tab's own hidden session, back at its home listing.
  await page.getByRole('button', { name: 'Dashboard', exact: true }).click();
  await page.getByTitle('sh on web-1').click();
  // Both tabs carry the same label; what matters is the panel rebinding to the
  // new tab's own session, back at its home listing.
  await expect(
    page.getByRole('button', { name: 'web-1 · terminal', exact: true })
  ).toHaveCount(2);
  await expect(files.getByText('a.txt')).toBeVisible();
  await expect(files.getByText('archive')).toHaveCount(0);
});

test('the file panel filters the listing and deep-searches subfolders', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  await page.getByRole('button', { name: 'Browse and edit remote files' }).click();
  const files = panel(page);
  await expect(files).toBeVisible();

  // Typing narrows the listing in place.
  const box = files.getByPlaceholder('Filter, or search subfolders');
  await box.fill('txt');
  await expect(files.getByText('a.txt')).toBeVisible();
  await expect(files.getByText('logs')).toHaveCount(0);

  // The deep search reaches into subfolders the listing never showed.
  await box.fill('arch');
  await files.getByTitle('Search subfolders recursively').click();
  await expect(files.getByText('1 matches under .')).toBeVisible();
  await expect(files.getByRole('button', { name: 'archive' })).toBeVisible();

  // Clicking the directory hit navigates into it; the stage returns to a listing.
  await files.getByRole('button', { name: 'archive' }).click();
  await expect(files.getByText('..')).toBeVisible();
  await expect(files.getByText('1 matches under .')).toHaveCount(0);
});
