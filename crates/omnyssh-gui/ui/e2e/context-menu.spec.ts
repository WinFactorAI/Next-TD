import { expect, test } from '@playwright/test';

// The app suppresses the native webview context menu (it cannot be localized)
// and opens its own instead: an editable-field menu, a copy item over a page
// selection, and nothing over plain chrome. These specs pin that behaviour;
// the locale is pinned to en by the Playwright config's init script.
test.describe('the right-click menu', () => {
  test('plain chrome shows no menu at all', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('heading', { name: 'Dashboard' }).click({ button: 'right' });
    await expect(page.getByRole('menu')).toHaveCount(0);
  });

  test('an editable field opens the localized edit menu', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Search hosts' }).click();
    const field = page.getByLabel('Search hosts');
    await expect(field).toBeEnabled();
    await field.click({ button: 'right' });

    const menu = page.getByRole('menu');
    await expect(menu).toBeVisible();
    const items = menu.getByRole('menuitem');
    await expect(items).toHaveText(['Cut', 'Copy', 'Paste', 'Select All']);
    // Nothing is selected in the field, so cut/copy wait for one.
    await expect(items.nth(0)).toBeDisabled();
    await expect(items.nth(1)).toBeDisabled();
    await expect(items.nth(2)).toBeEnabled();
    await expect(items.nth(3)).toBeEnabled();
  });

  test('Escape closes it and a second right-click reopens it', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Search hosts' }).click();
    const field = page.getByLabel('Search hosts');
    await field.click({ button: 'right' });
    const menu = page.getByRole('menu');
    await expect(menu).toBeVisible();

    await page.keyboard.press('Escape');
    await expect(menu).toHaveCount(0);

    await field.click({ button: 'right' });
    await expect(menu).toBeVisible();
  });

  test('arrow keys move the highlight and Enter runs the item', async ({ page }) => {
    // Paste reads the clipboard through the `read_clipboard` command (the webview
    // denies a JS read); stub the Tauri boundary as the other specs do. Unknown
    // commands reject, like a preview run with no backend: the app's own catch
    // paths keep the page alive.
    await page.addInitScript((text) => {
      const win = window as unknown as { __TAURI_INTERNALS__: unknown };
      win.__TAURI_INTERNALS__ = {
        invoke: (cmd: string) =>
          cmd === 'read_clipboard' ? Promise.resolve(text) : Promise.reject(new Error(`stubbed: ${cmd}`))
      };
    }, 'e2e');

    await page.goto('/');
    await page.getByRole('button', { name: 'Search hosts' }).click();
    const field = page.getByLabel('Search hosts');
    await field.click({ button: 'right' });
    const items = page.getByRole('menu').getByRole('menuitem');

    // Down past the two disabled rows lands on Paste; Enter splices the stubbed
    // clipboard text into the field.
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(field).toHaveValue('e2e');
    await expect(page.getByRole('menu')).toHaveCount(0);
  });
});
