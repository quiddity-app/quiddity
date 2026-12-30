import {
  clickAway,
  editor,
  expect,
  openEntity,
  openSearch,
  searched,
  test,
} from './fixtures';

import type { Page } from '@playwright/test';

// The replica in the page answers at once. A store on the other side of IPC
// won't, so these hold the answers back and let them go when they choose to.

const hold = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.holdAnswers());
const release = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.releaseAnswers());

async function typeAtEnd(page: Page, text: string) {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(text);
}

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

test('a character is on screen before anything has answered it', async ({
  page,
}) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await expect(editor(page)).toContainText('[[Lor]]');
  await searched(page);
  await expect(page.getByRole('option')).toHaveCount(0);

  await release(page);
  await expect(page.getByRole('option').first()).toContainText('Loro');
});

test('a key pressed before the list is there is the text’s, and chooses nothing', async ({
  page,
}) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await page.keyboard.press('ArrowDown');

  // With no list to move through it went to the next block, and nothing was
  // written into the link that was left.
  await expect(editor(page)).toContainText('Built on');
  await release(page);
  await clickAway(page);
  const outline = page.locator('main article > ul');
  await expect(outline).toContainText('second brain. Lor');
  await expect(page.getByRole('option')).toHaveCount(0);
});

test('an answer to what has since changed is not shown', async ({ page }) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await searched(page);
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await page.keyboard.type('Read');
  await release(page);
  await expect(page.getByRole('option').first()).toContainText('Reading list');
  await expect(page.getByRole('option', { name: /^Loro/ })).toHaveCount(0);
});

test('nothing is chosen from a list that is behind what is typed', async ({
  page,
}) => {
  await typeAtEnd(page, ' [[Lor');
  const options = page.getByRole('option');
  await expect(options.first()).toContainText('Loro');

  await hold(page);
  await page.keyboard.type('x');
  await page.keyboard.press('ArrowDown');
  await expect(editor(page)).toContainText('[[Lorx]]');
  await release(page);
});

test('Enter takes nothing from a list of keys that is behind what is typed', async ({
  page,
}) => {
  await openEntity(page, 'CRDT');
  await page
    .locator('main article [data-properties-block] [data-block-text]')
    .first()
    .click();
  await page.keyboard.press('End');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('mer');
  const list = page.getByRole('listbox');
  await expect(list.getByRole('option', { name: /^merges/ })).toBeVisible();

  await hold(page);
  await page.keyboard.type('g');
  await page.keyboard.press('Enter');
  await expect(editor(page)).toContainText('merg');
  await expect(editor(page)).not.toContainText('merges:: merg');

  await release(page);
  await expect(list.getByRole('option', { name: /^merges/ })).toBeVisible();
  await searched(page);
  await page.keyboard.press('Enter');
  await expect(editor(page)).toContainText('merg');
  await expect(list).toHaveCount(0);
  await clickAway(page);
});

test('search shows what it finds when it is found', async ({ page }) => {
  await hold(page);
  await openSearch(page);
  await page.keyboard.type('Loro');
  const panel = page.getByRole('dialog', { name: 'Search' });
  await searched(page);
  // Only the offer to make one is there, which needs no answer.
  await expect(panel.getByRole('option')).toHaveText([/^Create entity/]);

  await release(page);
  await expect(panel.getByRole('option').first()).toContainText('Loro');
});

test('references stay up while newer ones are fetched', async ({ page }) => {
  await openEntity(page, 'Loro');
  const linked = page.getByRole('region', { name: 'Linked references' });
  await expect(linked).toContainText('Built on');

  await hold(page);
  await page.evaluate(() =>
    window.__quiddityRemote!.typeBefore(
      'Quiddity',
      'Built on [[Loro]] and [[iroh]].',
      'Built',
      'Proudly ',
    ),
  );
  await searched(page);
  await expect(linked).toContainText('Built on');
  await expect(linked).not.toContainText('Proudly');

  await release(page);
  await expect(linked).toContainText('Proudly Built on');
});

test('references to the page before are not shown on the next', async ({
  page,
}) => {
  const linked = page.getByRole('region', { name: 'Linked references' });
  await expect(linked).toContainText('Worked on');

  await hold(page);
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'iroh' })
    .click();
  await expect(
    page.getByRole('heading', { name: 'iroh', level: 1 }),
  ).toBeVisible();
  await expect(linked).toHaveCount(0);

  await release(page);
  await expect(linked).toContainText('Built on');
});
