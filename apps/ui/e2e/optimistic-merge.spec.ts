import { editor, expect, openEntity, test } from './fixtures';
import { drawn, hold, release } from './held';

import type { Page } from '@playwright/test';

// Backspace at the start of a block moves the next character into the one
// before, before a store on the other side of IPC could have merged them.
// These hold the store's answers back.

const rows = (page: Page) => page.locator('main article > ul li');

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

test('typing goes into the merged block before the store has merged', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Shift-click').click();
  await page.keyboard.press('Home');
  const before = await rows(page).count();
  await hold(page);
  await page.keyboard.press('Backspace');
  await page.keyboard.type(' Also: ');

  await expect(editor(page)).toHaveText(
    'Built on [[Loro]] and [[iroh]]. Also: Shift-click a link to open it at the side.',
  );
  await expect(rows(page)).toHaveCount(before - 1);
  await release(page);
  await page.keyboard.type('and ');
  await expect(editor(page)).toContainText('Also: and Shift-click');
  await expect(rows(page)).toHaveCount(before - 1);
});

test('a block made by Enter can be merged back before either has happened', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  const before = await rows(page).count();
  await hold(page);
  await page.keyboard.press('Enter');
  await page.keyboard.press('Backspace');
  await page.keyboard.type(' still');

  await expect(editor(page)).toHaveText(
    'Local-first, multiplayer second brain. still',
  );
  await expect(rows(page)).toHaveCount(before);
  await release(page);
  await page.keyboard.press('Escape');
  await expect(rows(page)).toHaveCount(before);
  await expect(page.getByText('brain. still')).toBeVisible();
});

test('a block left before the store has merged it shows what was typed', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Shift-click').click();
  await page.keyboard.press('Home');
  await hold(page);
  await page.keyboard.press('Backspace');
  await page.keyboard.type(' Also: ');
  await page.keyboard.press('Escape');

  await expect(page.locator('main article > ul')).toContainText(
    'Loro and iroh. Also: Shift-click',
  );
  await release(page);
  await expect(page.locator('main article > ul')).toContainText(
    'Loro and iroh. Also: Shift-click',
  );
});

// Into a parent, a sibling and a sibling's child; after properties; and two that
// the store refuses.
for (const block of [
  'Local-first',
  'Built on',
  'Shift-click',
  'Open questions',
  'Eviction',
]) {
  test(`Backspace at the start of "${block}" draws what the store then makes`, async ({
    page,
  }) => {
    await page.locator('main article > ul').getByText(block).click();
    await page.keyboard.press('Home');
    await hold(page);
    await page.keyboard.press('Backspace');
    await page.keyboard.type('new ');
    await page.keyboard.press('Escape');
    await expect(editor(page)).toHaveCount(0);
    const guessed = await drawn(page);

    await release(page);
    await expect.poll(() => drawn(page)).toEqual(guessed);
  });
}
