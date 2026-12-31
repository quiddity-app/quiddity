import { editor, expect, openEntity, test } from './fixtures';
import { drawn, hold, release } from './held';

import type { Page } from '@playwright/test';

// Tab and Shift-Tab move the block being typed in, before a store on the other
// side of IPC could have moved it. These hold the store's answers back.

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

const nested = (page: Page) =>
  page.locator('main article > ul > li li .cm-content');

test('a block is drawn indented and outdented before the store has moved it', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Open questions').click();
  await page.keyboard.press('End');
  await hold(page);
  await page.keyboard.press('Tab');
  await page.keyboard.type(' in');
  await expect(nested(page)).toHaveText('Open questions in');

  await page.keyboard.press('Shift+Tab');
  await page.keyboard.type(' out');
  await expect(editor(page)).toHaveText('Open questions in out');
  await expect(nested(page)).toHaveCount(0);

  await release(page);
  await page.keyboard.type('!');
  await expect(editor(page)).toHaveText('Open questions in out!');
  await expect(nested(page)).toHaveCount(0);
});

// With and without children, first and later among its siblings, and nested.
const cases = [
  'Local-first',
  'Built on',
  'Shift-click',
  'Open questions',
  'Eviction',
].flatMap((block) => ['Tab', 'Shift+Tab'].map((key) => ({ block, key })));

for (const { block, key } of cases) {
  test(`${key} in "${block}" draws what the store then makes`, async ({
    page,
  }) => {
    await page.locator('main article > ul').getByText(block).click();
    await hold(page);
    await page.keyboard.press(key);
    await page.keyboard.press('Escape');
    await expect(editor(page)).toHaveCount(0);
    const guessed = await drawn(page);

    await release(page);
    await expect.poll(() => drawn(page)).toEqual(guessed);
  });
}
