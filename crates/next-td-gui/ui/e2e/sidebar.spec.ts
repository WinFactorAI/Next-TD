import { expect, test } from '@playwright/test';

// Collapse is manual and sticky across a reload (tech-gui.md §2, Stage 1.1). Off
// Tauri the choice rides the localStorage mirror the ui store keeps, so a plain
// browser reload is a faithful stand-in for an app restart.
test('sidebar collapse persists across reload', async ({ page }) => {
  await page.goto('/');

  const collapse = page.getByRole('button', { name: 'Collapse sidebar' });
  await expect(collapse).toBeVisible();
  await collapse.click();

  // Collapsing swaps the header affordance to Expand.
  await expect(page.getByRole('button', { name: 'Expand sidebar' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Collapse sidebar' })).toHaveCount(0);

  await page.reload();

  // Sticky: still collapsed after the reload.
  await expect(page.getByRole('button', { name: 'Expand sidebar' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Collapse sidebar' })).toHaveCount(0);
});

// The chord is a first-class collapse path (tech-gui.md §2), so prove it is wired,
// not just the header button.
test('the ⌘B / Ctrl+B chord toggles collapse', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'Collapse sidebar' })).toBeVisible();

  await page.keyboard.press('Control+b');
  await expect(page.getByRole('button', { name: 'Expand sidebar' })).toBeVisible();

  await page.keyboard.press('Control+b');
  await expect(page.getByRole('button', { name: 'Collapse sidebar' })).toBeVisible();
});

// A collapsed sidebar shows icon-only rows with no room beside them, so the close
// button surfaces on hover at the rail's edge — without it a session could never be
// closed while collapsed. The stub is the minimal spawn path: hosts, a mute
// terminal_open, and the event-listen registry the palette and sessions need.
test('a collapsed sidebar can still close a session', async ({ page }) => {
  await page.addInitScript(() => {
    const win = window as unknown as Record<string, unknown>;
    let cbid = 0;
    let nextSession = 0;
    const listeners: Record<string, number[]> = {};
    (win as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      invoke: (cmd: string) => {
        switch (cmd) {
          case 'list_hosts':
            return Promise.resolve([
              {
                name: 'web-1',
                hostname: 'web-1.example.com',
                user: 'deploy',
                port: 22,
                tags: [],
                source: 'manual',
                hasKey: true,
                localForwards: [],
                tunnelAutostart: false,
                forwardAgent: false
              }
            ]);
          case 'reload_hosts':
            return Promise.resolve(null);
          case 'terminal_open':
            return Promise.resolve(++nextSession);
          case 'terminal_write':
          case 'terminal_resize':
          case 'terminal_close':
            return Promise.resolve(null);
          case 'plugin:event|listen':
            // Registered below via transformCallback ids; nothing needs firing.
            return Promise.resolve(cbid++);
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
    void listeners;
  });

  await page.goto('/');
  await page.getByRole('button', { name: 'Terminal', exact: true }).click();
  await page.getByRole('dialog').getByText('web-1', { exact: true }).click();
  const row = page.getByRole('button', { name: 'web-1 · terminal', exact: true });
  await expect(row).toBeVisible();

  // Collapsed: the row is icon-only, and its close sits hidden at the rail's edge.
  await page.getByRole('button', { name: 'Collapse sidebar' }).click();
  const close = page.getByRole('button', { name: 'Close web-1' });
  await expect(close).toHaveCSS('opacity', '0');
  await row.hover();
  await expect(close).toHaveCSS('opacity', '1');
  await close.click();

  // A user's own close asks first; cancel keeps the session.
  const confirm = page.getByRole('dialog', { name: 'Close session?' });
  await expect(confirm).toContainText('web-1 · terminal');
  await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(page.getByRole('button', { name: 'web-1 · terminal', exact: true })).toBeVisible();

  // Confirming closes it — collapsed and all.
  await row.hover();
  await close.click();
  await confirm.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(page.getByRole('button', { name: 'web-1 · terminal', exact: true })).toHaveCount(0);
});
