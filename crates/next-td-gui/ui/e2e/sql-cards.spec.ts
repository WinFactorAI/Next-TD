import { expect, test, type Page } from '@playwright/test';

// Database cards on the dashboard: the flat section, tag grouping under the
// same `g` toggle that groups host cards, and per-server tab scoping. e2e runs
// against the static SPA with Tauri absent, so we stub `__TAURI_INTERNALS__`
// (§6.4) and seed the api-servers mirror (localStorage, the store's first-paint
// path); the connections arrive from the page's own `sql_list_connections`
// load at mount.
const SERVERS = [
  { id: 'srv-a', name: 'Lab A', url: 'http://lab-a.example.com', token: 'ntpat_a', defaultUser: '' }
];

const CONNECTIONS = [
  { id: 1, name: 'shop', kind: 'mySql', host: '10.0.1.10', port: 3306, username: 'app', tags: ['prod'], apiServer: 'srv-a' },
  { id: 2, name: 'prod-pg', kind: 'postgres', host: '10.0.1.12', port: 5432, username: 'ro', tags: ['prod'] },
  { id: 3, name: 'cache', kind: 'mySql', host: '10.0.1.13', port: 3306, username: 'root', tags: ['dev'] },
  { id: 4, name: 'lab-mysql', kind: 'mySql', host: '10.0.1.11', port: 3306, username: 'root', tags: [] }
];

async function boot(page: Page): Promise<void> {
  await page.addInitScript(
    ({ connections, servers }) => {
      let cbid = 0;
      const listeners: Record<string, number[]> = {};
      const win = window as unknown as Record<string, unknown>;

      function fire(event: string, payload: unknown): void {
        for (const id of listeners[event] ?? []) {
          const cb = win[`__cb${id}`] as ((e: unknown) => void) | undefined;
          cb?.({ event, id, payload });
        }
      }

      localStorage.setItem('next-td-api-servers', JSON.stringify(servers));

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        invoke: (cmd: string) => {
          switch (cmd) {
            case 'list_hosts':
              return Promise.resolve([]);
            case 'reload_hosts':
              setTimeout(() => fire('hosts-loaded', []), 0);
              return Promise.resolve(null);
            case 'refresh_metrics':
              return Promise.resolve(null);
            case 'sql_list_connections':
              return Promise.resolve(connections.map((c: Record<string, unknown>) => ({ ...c })));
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
      // The event listener registration the app performs through `listen`.
      const internals = (
        win as { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> } }
      ).__TAURI_INTERNALS__;
      const baseInvoke = internals.invoke;
      internals.invoke = (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'plugin:event|listen') {
          const { event, handler } = (args ?? {}) as { event: string; handler: number };
          (listeners[event] ||= []).push(handler);
          return Promise.resolve(cbid++);
        }
        return baseInvoke(cmd, args);
      };
    },
    { connections: CONNECTIONS, servers: SERVERS }
  );
  await page.goto('/');
  await expect(page.getByRole('region', { name: 'Databases' })).toBeVisible();
}

test('db cards sit in one flat section with identity and kind', async ({ page }) => {
  await boot(page);

  const section = page.getByRole('region', { name: 'Databases' });
  await expect(section.getByText('shop', { exact: true })).toBeVisible();
  await expect(section.getByText('app@10.0.1.10:3306')).toBeVisible();
  await expect(section.getByText('PostgreSQL', { exact: true })).toBeVisible();
  await expect(section.getByText('lab-mysql', { exact: true })).toBeVisible();
  // Four connections, counted beside the heading.
  await expect(section.getByText('4', { exact: true })).toBeVisible();
});

test('`g` groups db cards under their first tag, Untagged last', async ({ page }) => {
  await boot(page);
  await page.keyboard.press('g');

  const prod = page.getByRole('region', { name: 'prod databases' });
  await expect(prod.getByText('shop', { exact: true })).toBeVisible();
  await expect(prod.getByText('prod-pg', { exact: true })).toBeVisible();
  await expect(prod.getByText('cache', { exact: true })).toHaveCount(0);

  await expect(page.getByRole('region', { name: 'dev databases' }).getByText('cache')).toBeVisible();
  await expect(
    page.getByRole('region', { name: 'Untagged databases' }).getByText('lab-mysql')
  ).toBeVisible();

  // `g` again: back to the single flat section.
  await page.keyboard.press('g');
  await expect(page.getByRole('region', { name: 'prod databases' })).toHaveCount(0);
  await expect(page.getByRole('region', { name: 'Databases' })).toBeVisible();
});

test('a server tab scopes db cards by their importing server', async ({ page }) => {
  await boot(page);

  const tabs = page.getByRole('tablist', { name: 'API server tabs' });
  await tabs.getByRole('tab', { name: 'Lab A' }).click();
  const imported = page.getByRole('region', { name: 'Databases' });
  await expect(imported.getByText('shop', { exact: true })).toBeVisible();
  await expect(imported.getByText('prod-pg', { exact: true })).toHaveCount(0);

  await tabs.getByRole('tab', { name: 'Local' }).click();
  const local = page.getByRole('region', { name: 'Databases' });
  await expect(local.getByText('lab-mysql', { exact: true })).toBeVisible();
  await expect(local.getByText('shop', { exact: true })).toHaveCount(0);
});
