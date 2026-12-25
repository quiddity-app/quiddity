import { editor, expect, openEntity, openSearch, test } from './fixtures';

import type { Page } from '@playwright/test';

declare global {
  interface Window {
    /** What the page has the shell call, while it listens. */
    pressBack?: (() => void) | undefined;
  }
}

/** The page as in Android's webview, with the test making the gesture. */
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    window.__quiddityBackGesture = {
      listen: (pressed) => {
        window.pressBack = pressed;
        return Promise.resolve(() => {
          window.pressBack = undefined;
          return Promise.resolve();
        });
      },
    };
  });
});

const listening = (page: Page) =>
  page.evaluate(() => window.pressBack !== undefined);

async function back(page: Page) {
  await expect.poll(() => listening(page)).toBe(true);
  await page.evaluate(() => {
    window.pressBack?.();
  });
}

const heading = (page: Page, name: string) =>
  page.getByRole('heading', { name, level: 1 });

const follow = (page: Page, name: string) =>
  page.locator('main article > ul').getByRole('link', { name }).first().click();

const phone = { width: 400, height: 800 };

/**
 * Narrows the window to a phone's, and waits for the page to have heard. The
 * size has changed before the page is told that a media query has, and until
 * then the side pane isn't over the page for back to close.
 */
async function shrink(page: Page) {
  // Asked after the page has asked, so answered after it too.
  const heard = await page.evaluateHandle(() => {
    const narrow = window.matchMedia('(width < 64rem)');
    return {
      told: new Promise((resolve) => {
        narrow.addEventListener('change', resolve, { once: true });
      }),
    };
  });
  await page.setViewportSize(phone);
  await heard.evaluate(async ({ told }) => {
    await told;
  });
}

/**
 * Presses back in the moment something matching `selector` is drawn. What it
 * returns waits for that to have happened.
 */
async function backOnceDrawn(page: Page, selector: string) {
  const pressing = await page.evaluateHandle(
    (selector) => ({
      pressed: new Promise<void>((resolve) => {
        new MutationObserver((_, observer) => {
          if (document.querySelector(selector)) {
            observer.disconnect();
            window.pressBack?.();
            resolve();
          }
        }).observe(document, { childList: true, subtree: true });
      }),
    }),
    selector,
  );
  return () => pressing.evaluate(({ pressed }) => pressed);
}

test('back steps through the pages, then leaves the app', async ({ page }) => {
  await page.goto('/all/');
  const entries = await page.evaluate(() => window.history.length);
  await page
    .locator('main')
    .getByRole('link', { name: 'Quiddity', exact: true })
    .first()
    .click();
  await expect(heading(page, 'Quiddity')).toBeVisible();
  await follow(page, 'Loro');
  await expect(heading(page, 'Loro')).toBeVisible();

  await back(page);
  await expect(heading(page, 'Quiddity')).toBeVisible();
  await back(page);
  await expect(page).toHaveURL(/\/all\/$/);

  // Nobody listens and the webview has nowhere to go: the system leaves.
  await expect.poll(() => listening(page)).toBe(false);
  expect(await page.evaluate(() => window.history.length)).toBe(entries);
});

test('back closes what is open over the page, latest first', async ({
  page,
}) => {
  await page.setViewportSize(phone);
  await openEntity(page, 'Quiddity');

  await page.getByRole('button', { name: 'Open navigation' }).click();
  const drawer = page.getByRole('button', { name: 'Close navigation' });
  await expect(drawer).toBeVisible();
  await back(page);
  await expect(drawer).toBeHidden();

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: /Delete/ }).click();
  const dialog = page.getByRole('alertdialog');
  await expect(dialog).toBeVisible();
  await back(page);
  await expect(dialog).toBeHidden();

  await page.getByRole('button', { name: 'More' }).click();
  await expect(page.getByRole('menu')).toBeVisible();
  await back(page);
  await expect(page.getByRole('menu')).toBeHidden();

  await openSearch(page);
  await back(page);
  await expect(page.getByRole('dialog', { name: 'Search' })).toBeHidden();

  // None of that moved the page.
  await expect(heading(page, 'Quiddity')).toBeVisible();
});

test('back closes the side pane where it covers the page, and only there', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await follow(page, 'Loro');
  await expect(heading(page, 'Loro')).toBeVisible();
  await page
    .locator('main article')
    .getByRole('link')
    .first()
    .click({ modifiers: ['Shift'] });
  await expect(page).toHaveURL(/open=/);

  await back(page);
  await expect(heading(page, 'Quiddity')).toBeVisible();
  await expect(page).toHaveURL(/open=/);

  await shrink(page);
  await back(page);
  await expect(page).not.toHaveURL(/open=/);
  await expect(heading(page, 'Quiddity')).toBeVisible();

  // A search at the side is in the pane too.
  await openSearch(page);
  await page.getByRole('button', { name: /side/ }).click();
  await expect(page).toHaveURL(/search=/);
  await back(page);
  await expect(page).not.toHaveURL(/search=/);
  await expect(heading(page, 'Quiddity')).toBeVisible();
});

test('back closes what has only just been drawn, and not the page under it', async ({
  page,
}) => {
  await page.setViewportSize(phone);
  await openEntity(page, 'Quiddity');
  await expect.poll(() => listening(page)).toBe(true);
  await openSearch(page);
  const pressed = await backOnceDrawn(
    page,
    '[aria-label="Search at the side"]',
  );
  await page.getByRole('button', { name: /side/ }).click();
  await pressed();
  await expect(page).not.toHaveURL(/search=/);
  await expect(heading(page, 'Quiddity')).toBeVisible();
});

test('going back from a block being edited keeps what was typed', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await follow(page, 'Loro');
  await expect(heading(page, 'Loro')).toBeVisible();
  await page.locator('main article > ul [data-block-text]').first().click();
  await editor(page).press('End');
  await page.keyboard.type(' kept');
  await back(page);
  await expect(heading(page, 'Quiddity')).toBeVisible();
  await expect(editor(page)).toHaveCount(0);
  await follow(page, 'Loro');
  await expect(page.locator('main article > ul').first()).toContainText('kept');
});

test.describe('in the shell', () => {
  // There is no graph behind this shell, which the page reports.
  test.use({
    allowedErrors: [/./],
    userAgent: 'Mozilla/5.0 (Linux; Android 16)',
    viewport: phone,
  });

  test('a listener left by the page before is removed, and the new one kept', async ({
    page,
  }) => {
    await page.addInitScript(() => {
      delete window.__quiddityBackGesture;
      sessionStorage.setItem('quiddity.back-listener', '7');
      const calls: unknown[] = [];
      let id = 100;
      Object.assign(window, {
        calls,
        __TAURI_INTERNALS__: {
          transformCallback: () => id++,
          invoke: (command: string, args: Record<string, unknown>) => {
            if (!command.endsWith('_listener')) {
              return new Promise(() => {});
            }
            calls.push([command, args.event, args.channelId]);
            return Promise.resolve();
          },
        },
      });
    });
    await page.goto('/all/');
    const calls = () =>
      page.evaluate(() => (window as unknown as { calls: unknown[] }).calls);
    const removed = ['plugin:app|remove_listener', 'back-button', 7];
    await expect.poll(calls).toEqual([removed]);

    await page.getByRole('button', { name: 'Open navigation' }).click();
    await expect
      .poll(calls)
      .toEqual([
        removed,
        ['plugin:app|register_listener', 'back-button', undefined],
      ]);
    await expect
      .poll(() =>
        page.evaluate(() => sessionStorage.getItem('quiddity.back-listener')),
      )
      .toMatch(/^1\d\d$/);
  });
});
