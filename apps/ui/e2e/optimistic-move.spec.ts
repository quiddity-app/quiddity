import { editor, expect, openEntity, test } from './fixtures';
import { drawn, hold, release } from './held';

import type { Page } from '@playwright/test';

// Moving and deleting blocks, before a store on the other side of IPC could
// have done it. These hold the store's answers back.

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

const block = (page: Page, text: string) =>
  page.locator('main article > ul').getByText(text);

/** Selects a block as a block, with its children if it has any. */
async function select(page: Page, text: string, presses: number) {
  await block(page, text).click();
  for (let i = 0; i < presses; i += 1) {
    await page.keyboard.press('Control+a');
  }
  await expect(editor(page)).toHaveCount(0);
}

/** How many times the shell has been sent something. */
const pushes = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.typed.length);

/** Longer than an edit waits before the shell is sent it. */
const PUSHED_MS = 600;

/** Does something while the store holds back, and checks that what is drawn
 * then is a change, that the store hasn't made it, and that it is the change
 * the store goes on to make. */
async function drawnBeforeTheStore(page: Page, key: string) {
  await page.waitForTimeout(PUSHED_MS);
  const before = await drawn(page);
  const sent = await pushes(page);
  await hold(page);
  await page.keyboard.press(key);
  await expect.poll(() => drawn(page)).not.toEqual(before);
  const guessed = await drawn(page);
  await page.waitForTimeout(PUSHED_MS);
  expect(await pushes(page)).toBe(sent);
  await release(page);
  await expect.poll(() => pushes(page)).toBeGreaterThan(sent);
  expect(await drawn(page)).toEqual(guessed);
}

test('a block being typed in is drawn moved before the store has moved it', async ({
  page,
}) => {
  await block(page, 'Shift-click').click();
  await drawnBeforeTheStore(page, 'Alt+Shift+ArrowUp');
  await drawnBeforeTheStore(page, 'Alt+Shift+ArrowDown');
});

for (const key of ['Alt+Shift+ArrowUp', 'Tab', 'Delete']) {
  test(`${key} on a selected block is drawn before the store has done it`, async ({
    page,
  }) => {
    await select(page, 'Open questions', 2);
    await drawnBeforeTheStore(page, key);
  });
}

test('a run of selected blocks is drawn indented, and out again', async ({
  page,
}) => {
  // Its two children, as a run.
  await select(page, 'Shift-click', 3);
  await hold(page);
  await page.keyboard.press('Shift+Tab');
  const out = await drawn(page);
  await page.keyboard.press('Tab');
  const back = await drawn(page);
  expect(back).not.toEqual(out);
  await release(page);
  await expect.poll(() => drawn(page)).toEqual(back);
});
