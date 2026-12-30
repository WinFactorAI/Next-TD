import { expect, test, type Page } from '@playwright/test';

// Per-API-server tabs on the dashboard and the snippets screen. e2e runs against
// the static SPA with Tauri absent, so we stub `__TAURI_INTERNALS__` (§6.4) and
// seed both the api-servers mirror (localStorage, the store's first-paint path)
// and hosts/snippets carrying their importing server's id.
const SERVERS = [
  { id: 'srv-a', name: 'Lab A', url: 'http://lab-a.example.com', token: 'ntpat_a', defaultUser: '' },
  { id: 'srv-b', name: 'Lab B', url: 'http://lab-b.example.com', token: 'ntpat_b', defaultUser: 'root' }
];

const HOSTS = [
  { name: 'a-web', hostname: '10.0.1.1', user: 'deploy', port: 22, tags: [], source: 'manual', hasKey: false, apiServer: 'srv-a', localForwards: [], tunnelAutostart: false, forwardAgent: false },
  { name: 'a-db', hostname: '10.0.1.2', user: 'root', port: 22, tags: [], source: 'manual', hasKey: false, apiServer: 'srv-a', localForwards: [], tunnelAutostart: false, forwardAgent: false },
  { name: 'b-jump', hostname: '10.0.2.1', user: 'ops', port: 22, tags: [], source: 'manual', hasKey: false, apiServer: 'srv-b', localForwards: [], tunnelAutostart: false, forwardAgent: false },
  { name: 'handmade', hostname: '192.168.1.9', user: 'admin', port: 22, tags: [], source: 'manual', hasKey: false, localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

const SNIPPETS = [
  { name: 'deploy-a', command: 'systemctl restart a', scope: 'global', origin: 'srv-a' },
  { name: 'deploy-b', command: 'systemctl restart b', scope: 'global', origin: 'srv-b' },
  { name: 'handmade-check', command: 'uptime', scope: 'global' }
];

async function boot(page: Page): Promise<void> {
  await page.addInitScript(
    ({ hosts, snippets, servers }) => {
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
              return Promise.resolve(hosts.map((h: Record<string, unknown>) => ({ ...h })));
            case 'reload_hosts':
              setTimeout(
                () => fire('hosts-loaded', hosts.map((h: Record<string, unknown>) => ({ ...h }))),
                0
              );
              return Promise.resolve(null);
            case 'refresh_metrics':
              return Promise.resolve(null);
            case 'list_snippets':
              return Promise.resolve(snippets.map((s: Record<string, unknown>) => ({ ...s })));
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
    { hosts: HOSTS, snippets: SNIPPETS, servers: SERVERS }
  );
  await page.goto('/');
  await expect(page.getByText('a-web', { exact: true }).first()).toBeVisible();
}

const card = (page: Page, name: string) => page.locator('[data-card]').filter({ hasText: name });

test('the dashboard tabs filter cards by their importing server, with search inside', async ({ page }) => {
  await boot(page);

  const tabs = page.getByRole('tablist', { name: 'API server tabs' });
  await expect(tabs).toBeVisible();
  await expect(tabs.getByRole('tab', { name: 'All' })).toBeVisible();
  await expect(tabs.getByRole('tab', { name: 'Local' })).toBeVisible();
  await expect(tabs.getByRole('tab', { name: 'Lab A' })).toBeVisible();

  // All: every card.
  await expect(page.locator('[data-card]')).toHaveCount(4);

  // Lab A: only its two imports.
  await tabs.getByRole('tab', { name: 'Lab A' }).click();
  await expect(page.locator('[data-card]')).toHaveCount(2);
  await expect(card(page, 'a-web')).toBeVisible();
  await expect(card(page, 'a-db')).toBeVisible();
  await expect(card(page, 'b-jump')).toHaveCount(0);

  // Search narrows inside the tab.
  await page.getByRole('button', { name: 'Search hosts' }).click();
  await page.getByRole('textbox', { name: 'Search hosts' }).fill('db');
  await expect(page.locator('[data-card]')).toHaveCount(1);
  await expect(card(page, 'a-db')).toBeVisible();
  await page.getByRole('textbox', { name: 'Search hosts' }).fill('');

  // Local: the hand-made host.
  await tabs.getByRole('tab', { name: 'Local' }).click();
  await expect(page.locator('[data-card]')).toHaveCount(1);
  await expect(card(page, 'handmade')).toBeVisible();

  // The choice survives a reload (persisted per screen).
  await tabs.getByRole('tab', { name: 'Lab B' }).click();
  await expect(page.locator('[data-card]')).toHaveCount(1);
  await expect(card(page, 'b-jump')).toBeVisible();
  await page.reload();
  await expect(page.locator('[data-card]')).toHaveCount(1);
  await expect(card(page, 'b-jump')).toBeVisible();
  await expect(card(page, 'a-web')).toHaveCount(0);
});

test('the snippets screen carries the same tabs over the same servers', async ({ page }) => {
  await boot(page);
  await page.getByRole('button', { name: 'Snippets', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Snippets' })).toBeVisible();

  const tabs = page.getByRole('tablist', { name: 'API server tabs' });
  await expect(tabs).toBeVisible();
  await expect(page.getByRole('button', { name: 'Run deploy-a' })).toBeVisible();

  await tabs.getByRole('tab', { name: 'Lab B' }).click();
  await expect(page.getByRole('button', { name: 'Run deploy-b' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Run deploy-a' })).toHaveCount(0);

  // Local holds the hand-made snippet.
  await tabs.getByRole('tab', { name: 'Local' }).click();
  await expect(page.getByRole('button', { name: 'Run handmade-check' })).toBeVisible();

  // Search applies inside the tab too.
  await tabs.getByRole('tab', { name: 'All' }).click();
  await page.getByRole('textbox', { name: 'Search snippets' }).fill('restart b');
  await expect(page.getByRole('button', { name: 'Run deploy-b' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Run deploy-a' })).toHaveCount(0);
});
