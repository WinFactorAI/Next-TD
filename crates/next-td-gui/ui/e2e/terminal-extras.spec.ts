import { expect, test, type Page } from '@playwright/test';

// Terminal extras: appearance prefs (Settings → Terminal), the host info strip,
// find-in-scrollback (⌘F) and the host-details modal. Same stub family as
// terminal.spec.ts (channel-aware `terminal_open`), plus a `__fireMetrics`
// hook to deliver `metrics-updated` events like the poller does.
const HOSTS = [
  { name: 'web-1', hostname: 'web-1.example.com', user: 'deploy', port: 22, tags: ['prod'], source: 'manual', hasKey: true, monitoring: 'ssh', localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

const METRICS = {
  hostName: 'web-1',
  metrics: {
    cpuPercent: 12.4,
    ramPercent: 34.9,
    ramUsedBytes: 3221225472,
    ramTotalBytes: 8589934592,
    netInBps: 131072,
    netOutBps: 65536,
    diskPercent: 56,
    uptime: '3 days',
    loadAvg: '0.42 0.35 0.30',
    osInfo: 'Ubuntu 22.04.5 LTS',
    topProcesses: [{ name: 'postgres', cpuPercent: 9.1, memPercent: 4.2 }],
    disks: [
      { mount: '/', percent: 56, usedKb: 56_000_000, totalKb: 100_000_000 },
      { mount: '/data', percent: 81, usedKb: 810_000, totalKb: 1_000_000 }
    ],
    ageSeconds: 0
  }
};

async function boot(page: Page): Promise<void> {
  await page.addInitScript(
    ({ hosts }) => {
      let cbid = 0;
      const win = window as unknown as Record<string, unknown>;
      const listeners: Record<string, number[]> = {};
      const chIndex: Record<number, number> = {};
      const sessionChannel: Record<number, number> = {};
      let nextSession = 0;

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
      win.__fireMetrics = (payload: unknown) => fireEvent('metrics-updated', payload);

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        invoke: (cmd: string, args: Record<string, unknown>) => {
          switch (cmd) {
            case 'list_hosts':
              return Promise.resolve(hosts);
            case 'reload_hosts':
              setTimeout(
                () => fireEvent('hosts-loaded', hosts.map((h: Record<string, unknown>) => ({ ...h }))),
                0
              );
              return Promise.resolve(null);
            case 'refresh_metrics':
              return Promise.resolve(null);
            case 'set_tray_behavior':
              // A null here crashes the tray drive (`.available` of null) and
              // takes the app's reactivity with it — navigation stops working.
              return Promise.resolve({ available: false, minimize: false });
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
            case 'plugin:event|listen': {
              const { event, handler } = args as { event: string; handler: number };
              (listeners[event] ||= []).push(handler);
              return Promise.resolve(cbid);
            }
            case 'plugin:app|version':
              return Promise.resolve('1.1.5');
            case 'load_update_config':
              return Promise.resolve({ checkOnStartup: true, skipVersion: '' });
            default:
              return Promise.reject({ message: `unmocked ${cmd}` });
          }
        },
        transformCallback: (cb: unknown) => {
          const id = ++cbid;
          win[`__cb${id}`] = cb;
          return id;
        },
        unregisterCallback: (id: number) => delete win[`__cb${id}`]
      };
    },
    { hosts: HOSTS }
  );

  await page.goto('/');
  await expect(page.getByText('1 host', { exact: true })).toBeVisible();
}

async function openTerminal(page: Page): Promise<void> {
  await page.getByTitle('sh on web-1').click();
  await expect(page.locator('.xterm-rows')).toContainText('next-td-ready');
}

test('the info strip shows user@host and the live metrics', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  const strip = page.getByRole('button', { name: 'Host details (click)' });
  await expect(strip).toBeVisible();
  await expect(strip).toContainText('deploy@web-1.example.com');

  // No metrics yet: the chip group stays out entirely.
  await expect(page.getByText('CPU 12%')).toHaveCount(0);

  await page.evaluate((m) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m), METRICS);
  // Scoped to the strip: the docked monitor shows the same numbers.
  const stripBar = page.getByRole('button', { name: 'Host details (click)' }).locator('..');
  await expect(stripBar.getByText('CPU 12%')).toBeVisible();
  await expect(stripBar.getByText('RAM 35%')).toBeVisible();
  await expect(stripBar.getByText('Disk 56%')).toBeVisible();
  await expect(stripBar.getByText('load 0.42', { exact: true })).toBeVisible();
});

test('⌘F finds in the scrollback and Escape closes the bar', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  await page.locator('.xterm-helper-textarea').focus();
  await page.keyboard.press('Meta+f');
  const bar = page.getByRole('search');
  await expect(bar).toBeVisible();

  // Typing searches as you go; the streamed prompt matches.
  await page.keyboard.type('next-td');
  await expect(bar).toBeVisible();

  // Escape hands the keyboard back to the terminal and clears the bar.
  await page.keyboard.press('Escape');
  await expect(bar).toHaveCount(0);
  await expect(page.locator('.xterm')).toBeVisible();
});

test('a live session pins the monitor dock with every section', async ({ page }) => {
  await boot(page);
  await openTerminal(page);
  const fire = (m: unknown) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m);
  await page.evaluate(fire, METRICS);
  // A second sample gives the curves two points — enough to draw a polyline.
  await page.evaluate(fire, {
    hostName: 'web-1',
    metrics: { ...METRICS.metrics, cpuPercent: 22.6, netInBps: 262144, netOutBps: 131072 }
  });

  // The dock is pinned to the right by default while a session is active.
  const dock = page.getByRole('complementary', { name: 'Server monitor: web-1' });
  await expect(dock).toBeVisible();

  await expect(dock.getByText('Performance')).toBeVisible();
  // RAM carries its absolute values.
  await expect(dock.getByText(/3\.0 GiB \/ 8\.0 GiB/)).toBeVisible();
  // Network section: live rates from the second (latest) sample.
  await expect(dock.getByText('Network')).toBeVisible();
  await expect(dock.getByText('256 KiB/s')).toBeVisible();
  await expect(dock.getByText('128 KiB/s')).toBeVisible();
  // The curves drew: CPU and both network charts have polylines.
  await expect(dock.locator('svg[role="img"] polyline')).toHaveCount(4);
  await expect(dock.getByText('Ubuntu 22.04.5 LTS')).toBeVisible();
  await expect(dock.getByText('load 0.42 / 0.35 / 0.30')).toBeVisible();
  // Every real mount is listed with used/total.
  await expect(dock.getByText('/data')).toBeVisible();
  await expect(dock.getByText('postgres')).toBeVisible();

  // The strip's ⓘ and the dock's own chevron both collapse it; the state sticks.
  await dock.getByRole('button', { name: 'Hide the monitor panel' }).click();
  await expect(dock).toHaveCount(0);
  await page.getByRole('button', { name: 'Open host details' }).click();
  await expect(dock).toBeVisible();
  await page.getByRole('button', { name: 'Open host details' }).click();
  await expect(dock).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem('next-td-monitor-panel'))).toBe('false');
});

test('charts show the collecting state before two samples exist', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  const dock = page.getByRole('complementary', { name: 'Server monitor: web-1' });
  await expect(dock).toBeVisible();

  // One sample only: the charts say they are collecting, not silently empty.
  await page.evaluate((m) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m), METRICS);
  await expect(dock.getByText('collecting…')).toHaveCount(4);
});

test('the card info button opens the same modal from the dashboard', async ({ page }) => {
  await boot(page);
  await page.evaluate((m) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m), METRICS);

  await page.getByRole('button', { name: 'Host details: web-1' }).click();
  const modal = page.getByRole('dialog', { name: 'Host details: web-1' });
  await expect(modal).toBeVisible();
  await expect(modal.getByText('/data')).toBeVisible();
});

test('the card shows the load average next to uptime', async ({ page }) => {
  await boot(page);
  await page.evaluate((m) => (window as never as { __fireMetrics: (p: unknown) => void }).__fireMetrics(m), METRICS);
  await expect(page.getByText('up 3 days')).toBeVisible();
  await expect(page.getByText('load 0.42')).toBeVisible();
});

test('Settings → Terminal changes size, font and scheme, persisted to the mirror', async ({ page }) => {
  await boot(page);
  await page.getByRole('button', { name: 'Settings' }).click();
  const section = page.getByRole('heading', { name: 'Terminal', exact: true }).locator('..');

  await section.getByRole('button', { name: '16', exact: true }).click();
  await section.getByRole('combobox', { name: 'Font' }).selectOption('Menlo');
  await section.getByRole('combobox', { name: 'Terminal colors' }).selectOption('dracula');

  const mirror = await page.evaluate(() =>
    JSON.parse(localStorage.getItem('next-td-terminal-prefs') ?? '{}')
  );
  expect(mirror).toEqual({ fontFamily: 'Menlo', fontSize: 16, colorScheme: 'dracula' });

  // A fresh load (no interaction yet) boots from the mirror.
  await page.reload();
  await page.getByRole('button', { name: 'Settings' }).click();
  const section2 = page.getByRole('heading', { name: 'Terminal', exact: true }).locator('..');
  await expect(section2.getByRole('button', { name: '16', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(section2.getByRole('combobox', { name: 'Terminal colors' })).toHaveValue('dracula');
});

test('a terminal can override the global look for itself only', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  // Zoom tunes THIS tab: the badge appears, the global mirror does not move.
  await page.locator('.xterm-helper-textarea').focus();
  await page.keyboard.press('Meta+0');
  const globalBefore = await page.evaluate(() => localStorage.getItem('next-td-terminal-prefs'));
  await page.keyboard.press('Meta+=');
  await page.waitForTimeout(200);

  const tune = page.getByRole('button', { name: 'Terminal appearance for this tab' });
  await expect(tune.locator('.bg-accent')).toBeVisible();
  await page.keyboard.press('Meta+0');
  await expect(tune.locator('.bg-accent')).toHaveCount(0);
  const globalAfter = await page.evaluate(() => localStorage.getItem('next-td-terminal-prefs'));
  expect(globalAfter).toBe(globalBefore);

  // The popover edits scheme and font without touching the global either.
  await tune.click();
  const popover = page.getByRole('dialog', { name: 'Terminal appearance for this tab' });
  await expect(popover).toBeVisible();
  await popover.getByRole('combobox', { name: 'Terminal colors' }).selectOption('nord');
  await popover.getByRole('combobox', { name: 'Font' }).selectOption('Hack');
  await expect(tune.locator('.bg-accent')).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem('next-td-terminal-prefs'))).toBe(globalBefore);

  await popover.getByRole('button', { name: 'Reset to global' }).click();
  await expect(tune.locator('.bg-accent')).toHaveCount(0);

  // Clicking the terminal surface (outside) closes the popover; the button reopens it.
  await page.locator('.xterm').click();
  await expect(popover).toHaveCount(0);
  await tune.click();
  await expect(popover).toBeVisible();
  await page.locator('.xterm').click();
  await expect(popover).toHaveCount(0);

  // The tuning is remembered per host: set it again (the reset above emptied
  // it), then a reload (app restart, same world) reopens the terminal with
  // its override already applied. Session restore reopens the tab on its
  // own — no dashboard spawn step in between.
  await tune.click();
  await popover.getByRole('combobox', { name: 'Terminal colors' }).selectOption('nord');
  await popover.getByRole('combobox', { name: 'Font' }).selectOption('Hack');
  await page.locator('.xterm').click();
  await page.reload();
  await expect(page.getByText('1 host', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'web-1 · terminal', exact: true })).toBeVisible();
  await expect(page.locator('.xterm-rows')).toContainText('next-td-ready');
  const tune2 = page.getByRole('button', { name: 'Terminal appearance for this tab' });
  await expect(tune2.locator('.bg-accent')).toBeVisible();
  await tune2.click();
  const popover2 = page.getByRole('dialog', { name: 'Terminal appearance for this tab' });
  await expect(popover2.getByRole('combobox', { name: 'Terminal colors' })).toHaveValue('nord');
  await expect(popover2.getByRole('combobox', { name: 'Font' })).toHaveValue('Hack');
});

test('the monitor dock resizes by drag and keyboard, and remembers', async ({ page }) => {
  await boot(page);
  await openTerminal(page);

  const dock = page.getByRole('complementary', { name: 'Server monitor: web-1' });
  await expect(dock).toBeVisible();
  await expect(dock).toHaveCSS('width', '288px');

  // Keyboard: the inner edge is a focusable button; the arrows nudge it.
  const handle = page.getByRole('button', { name: 'Monitor panel width: drag, or the arrow keys to nudge' });
  await handle.focus();
  await page.keyboard.press('ArrowLeft');
  await expect(dock).toHaveCSS('width', '312px');
  await page.keyboard.press('ArrowRight');
  await expect(dock).toHaveCSS('width', '288px');
  // Clamped, not runaway: far past the band lands on its edge.
  for (let i = 0; i < 12; i++) await page.keyboard.press('Shift+ArrowLeft');
  await expect(dock).toHaveCSS('width', '560px');
  await expect.poll(() => page.evaluate(() => localStorage.getItem('next-td-monitor-width'))).toBe('560');

  // Pointer: dragging the inner edge left widens live, persists on release.
  const box = await handle.boundingBox();
  expect(box).not.toBeNull();
  await page.mouse.move(box!.x + box!.width / 2, box!.y + box!.height / 2);
  await page.mouse.down();
  await page.mouse.move(box!.x - 80, box!.y + box!.height / 2, { steps: 4 });
  await expect(dock).toHaveCSS('width', '560px', 'still clamped at the band edge');
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => localStorage.getItem('next-td-monitor-width'))).toBe('560');
});
