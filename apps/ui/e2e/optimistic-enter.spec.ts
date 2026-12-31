import { editor, expect, openEntity, test } from './fixtures';

import type { Page } from '@playwright/test';

// Enter makes a block the next character has to go into, before a store on the
// other side of IPC could have named it. These hold the store's answers back.

const hold = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.holdAnswers());
const release = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.releaseAnswers());

const rows = (page: Page) => page.locator('main article > ul li');

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

test('typing goes into a block before the store has made it', async ({
  page,
}) => {
  const before = await rows(page).count();
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await hold(page);
  await page.keyboard.press('Enter');
  await page.keyboard.type('first');
  await page.keyboard.press('Enter');
  await page.keyboard.type('second');

  await expect(editor(page)).toHaveText('second');
  await expect(rows(page)).toHaveCount(before + 2);

  await release(page);
  // The same editor, still being typed in.
  await page.keyboard.type(' thought');
  await expect(editor(page)).toHaveText('second thought');
  await expect(rows(page)).toHaveCount(before + 2);
  await page.keyboard.press('Escape');
  await expect(rows(page).getByText('first', { exact: true })).toBeVisible();
  await expect(rows(page).getByText('second thought')).toBeVisible();
});

test('splitting a block moves its end before the store has', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' headtail');
  for (const _ of 'tail') {
    await page.keyboard.press('ArrowLeft');
  }
  await hold(page);
  await page.keyboard.press('Enter');
  await page.keyboard.type('the ');

  await expect(editor(page)).toHaveText('the tail');
  await release(page);
  await page.keyboard.press('Escape');
  await expect(rows(page).getByText('the tail')).toBeVisible();
  await expect(rows(page).getByText(/ head$/)).toBeVisible();
});

test('keys that change the outline follow a block not yet made', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await hold(page);
  await page.keyboard.press('Enter');
  await page.keyboard.type('under');
  await page.keyboard.press('Tab');
  await page.keyboard.type(' it');

  await expect(editor(page)).toHaveText('under it');
  await release(page);
  await expect(editor(page)).toHaveText('under it');
  await expect(
    page.locator('main article > ul > li li .cm-content'),
  ).toHaveText('under it');
});

test('a split of a block not yet made keeps what is typed, past an ##id line', async ({
  page,
}) => {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('Control+End');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('##id(split-1)');
  await page.keyboard.press('Control+Home');
  await page.keyboard.press('ArrowRight');
  await hold(page);
  await page.keyboard.press('Enter');
  // The page guesses the id line goes to the new block, so its end is further
  // on than the store's is: the store leaves the line where it was.
  await page.keyboard.press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('after');

  await release(page);
  await expect(editor(page)).toHaveText('after');
  await page.keyboard.press('Escape');
  await expect(rows(page).getByText('after', { exact: true })).toBeVisible();
});

test('a block the page named offers actions once it holds properties', async ({
  page,
}) => {
  await openEntity(page, 'Reading list');
  const first = page.locator('main article > ul > li').first();
  await first.locator('[data-block-text]').click();
  await page.keyboard.press('Home');
  await page.keyboard.press('Enter');
  // The empty block above, which is the entity's first and so its properties.
  await page.keyboard.press('ArrowUp');
  await page.keyboard.type('type:: project');
  await expect(
    page.locator('main article [data-properties-block]'),
  ).toHaveCount(1);
  await page.keyboard.press('Alt+Enter');

  await expect(page.getByRole('menu')).toContainText('favourite::');
});

/** The outline as drawn: each block's own text, nested as it is. */
const drawn = (page: Page) =>
  page.locator('main article > ul').evaluate(function read(list): unknown[] {
    return [...list.children].map((row) => {
      const body = row.lastElementChild!;
      const text = body.querySelector(':scope > :first-child')!.textContent;
      const children = body.querySelector('ul');
      return children ? [text, read(children)] : [text];
    });
  });

// A block with children, one without, and one nested; at each end and between.
const places = ['start', 'middle', 'end'] as const;
const cases = [
  'Local-first',
  'Shift-click',
  'Open questions',
  'Eviction',
].flatMap((block) => places.map((place) => ({ block, place })));

for (const { block, place } of cases) {
  test(`Enter at the ${place} of "${block}" draws what the store then makes`, async ({
    page,
  }) => {
    await page.locator('main article > ul').getByText(block).click();
    await page.keyboard.press(place === 'end' ? 'End' : 'Home');
    if (place === 'middle') {
      await page.keyboard.press('ArrowRight');
      await page.keyboard.press('ArrowRight');
    }
    await hold(page);
    await page.keyboard.press('Enter');
    await page.keyboard.type('new ');
    await page.keyboard.press('Escape');
    await expect(editor(page)).toHaveCount(0);
    const guessed = await drawn(page);

    await release(page);
    await expect.poll(() => drawn(page)).toEqual(guessed);
  });
}

/** Makes a block while answers are held, and selects it as a block. */
async function selectNew(page: Page) {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await hold(page);
  await page.keyboard.press('Enter');
  await page.keyboard.type('new');
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Control+a');
}

const selectedText = (page: Page) =>
  page.locator('main article [data-selected]');

test('a block selected before the store has made it stays selected', async ({
  page,
}) => {
  await selectNew(page);
  await expect(selectedText(page)).toHaveText(['new']);

  await release(page);
  await expect(selectedText(page)).toHaveText(['new']);
});

test('pasting after a block the store has not made goes after it', async ({
  page,
}) => {
  await selectNew(page);
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData('text/plain', '- pasted');
    document.body.dispatchEvent(
      new ClipboardEvent('paste', {
        bubbles: true,
        cancelable: true,
        clipboardData: data,
      }),
    );
  });

  await release(page);
  await expect(selectedText(page)).toHaveText(['pasted']);
});
