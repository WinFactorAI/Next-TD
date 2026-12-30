import { expect, test, type Page } from '@playwright/test';

// ⌘F find-in-scrollback over streamed output (tech-gui.md §4.2). The stub mirrors
// terminal.spec.ts but the load-bearing piece is `__sendOutput`, which pours a large
// `cat`-style dump into the session channel so the needle ends up far above the
// viewport — only a buffer search can reach it.
const HOSTS = [
  { name: 'web-1', hostname: 'web-1.example.com', user: 'deploy', port: 22, tags: ['prod'], source: 'manual', hasKey: true, localForwards: [], tunnelAutostart: false, forwardAgent: false }
];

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

      (win as { __sendOutput: unknown }).__sendOutput = (sessionId: number, text: string) => {
        const chId = sessionChannel[sessionId];
        if (chId == null) return false;
        sendToChannel(chId, text);
        return true;
      };

      (win as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        invoke: (cmd: string, args: Record<string, unknown>) => {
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
            case 'plugin:event|listen': {
              const { event, handler } = args as { event: string; handler: number };
              (listeners[event] ||= []).push(handler);
              return Promise.resolve(cbid);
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
    { hosts: HOSTS }
  );

  await page.goto('/');
  await expect(page.getByText('1 host')).toBeVisible();
}

// A `cat`-style dump: 220 lines whose two needle lines sit deep in the scrollback
// once the viewport parks on the last screenful.
function dump(): string {
  const lines: string[] = [];
  for (let i = 0; i < 220; i++) {
    if (i === 1 || i === 149) lines.push(`NEEDLE-4242 line ${i}`);
    else lines.push(`filler-${String(i).padStart(4, '0')} the quick brown fox jumps over`);
  }
  lines.push('DUMP-END\r\nnext-td-ready> ');
  return lines.join('\r\n');
}

test('⌘F finds a needle that only exists in the scrollback above the viewport', async ({
  page
}) => {
  await boot(page);
  await page.getByTitle('sh on web-1').click();
  await expect(page.locator('.xterm-rows')).toContainText('next-td-ready');

  // Pour the dump; the end marker proves it all landed.
  await page.evaluate((text) => (window as unknown as { __sendOutput: (id: number, t: string) => boolean }).__sendOutput(1, text), dump());
  await expect(page.locator('.xterm-rows')).toContainText('DUMP-END');
  // The needle is above the viewport: the live rows must NOT show it yet.
  await expect(page.locator('.xterm-rows')).not.toContainText('NEEDLE-4242');

  // ⌘F with the terminal focused opens the find bar, which takes the keyboard.
  await page.locator('.xterm-helper-textarea').focus();
  await page.keyboard.press('Meta+f');
  const bar = page.getByRole('search');
  await expect(bar).toBeVisible();
  await expect(bar.getByRole('textbox')).toBeFocused();

  await page.keyboard.type('NEEDLE-4242');

  // Both scrollback matches are counted, the matches are highlighted on their
  // cells, and the viewport jumps to the active one — the needle becomes visible.
  const counter = bar.locator('span');
  await expect(counter).toHaveText(/\d+\/\d+/, { timeout: 10_000 });
  const [, count] = (await counter.textContent())!.split('/').map(Number);
  expect(count).toBeGreaterThanOrEqual(2);
  // xterm 6 paints decoration backgrounds per cell; the active match is also
  // covered by the selection overlay.
  await expect(page.locator('.xterm-rows span[style*="background-color"]').first()).toBeVisible();
  await expect(page.locator('.xterm-selection > div[style*="width"]').first()).toBeVisible();
  await expect(page.locator('.xterm-rows')).toContainText('NEEDLE-4242');
});
