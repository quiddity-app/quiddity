import { expect, test, editor, openEntity } from './fixtures';

import type { Page } from '@playwright/test';

const block = (page: Page) =>
  page.locator('main article > ul').getByText('Local-first');

/** Starts a new line of text at the end of the block. */
async function typeAtEnd(page: Page, text: string) {
  await block(page).click();
  await page.keyboard.press('End');
  await page.keyboard.type(text);
}

const menu = (page: Page) => page.getByRole('menu', { name: 'Actions' });

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

test('Alt-Enter in a link that is ambiguous offers each entity it could mean', async ({
  page,
}) => {
  // Qualified links make the two entities; the bare one then matches both.
  await typeAtEnd(page, ' [[Mercury #type(planet)]] [[Mercury #type(metal)]]');
  // The entities are made when the block is left.
  await page.keyboard.press('Escape');
  await typeAtEnd(page, ' [[Mercury');
  await page.keyboard.press('Alt+Enter');
  const items = menu(page).getByRole('menuitem');
  await expect(items).toHaveCount(2);
  await expect(items.filter({ hasText: 'Mercury#type(planet)' })).toHaveCount(
    1,
  );
  // Arrow keys move through it, and Enter does the one marked.
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(menu(page)).toHaveCount(0);
  await expect(editor(page)).toContainText(
    /\[\[Mercury#type\((planet|metal)\)\]\]$/,
  );
  // The text is written, not typed: it opens no list of pages.
  await expect(page.getByRole('listbox')).toHaveCount(0);
});

test('Alt-Enter in a link to a name with aliases offers the other names', async ({
  page,
}) => {
  await typeAtEnd(page, ' [[Janet #alias(Jan)]]');
  await page.keyboard.press('Escape');
  await typeAtEnd(page, ' [[Jan');
  await page.keyboard.press('Alt+Enter');
  // The name it has now isn't offered: only the others.
  const items = menu(page).getByRole('menuitem');
  await expect(items).toHaveCount(1);
  await expect(items.first()).toContainText('Janet');
  await expect(items.first()).toContainText('title');
  await items.first().click();
  await expect(editor(page)).toContainText(/\[\[Janet\]\]$/);
});

test('Escape closes the menu without leaving the block, and says when there is nothing to do', async ({
  page,
}) => {
  await typeAtEnd(page, ' plain');
  await page.keyboard.press('Alt+Enter');
  await expect(menu(page)).toContainText('No actions here');
  await page.keyboard.press('Escape');
  await expect(menu(page)).toHaveCount(0);
  await expect(editor(page)).toBeVisible();
  // Alt-Enter again opens it, and again closes it.
  await page.keyboard.press('Alt+Enter');
  await expect(menu(page)).toBeVisible();
  await page.keyboard.press('Alt+Enter');
  await expect(menu(page)).toHaveCount(0);
  // Typing closes it too.
  await page.keyboard.press('Alt+Enter');
  await page.keyboard.type('x');
  await expect(menu(page)).toHaveCount(0);
});

test('Alt-Enter in a properties block offers the properties it is likeliest to lack', async ({
  page,
}) => {
  await page.goto('/all/');
  await page
    .locator('main')
    .getByRole('link', { name: 'Quiddity', exact: true })
    .first()
    .click();
  await page
    .locator('main article [data-properties-block] [data-block-text]')
    .first()
    .click();
  await page.keyboard.press('Alt+Enter');
  // Quiddity has `favourite` and `type`. Loro, which has `favourite` with the
  // same value, has `kind of`, so that comes before `merges`, which only a
  // page that shares nothing with it has. Neither of its own is offered.
  const items = menu(page).getByRole('menuitem');
  await expect(items).toHaveText([/^kind of::/, /^merges::/]);
  await items.first().click();
  await expect(menu(page)).toHaveCount(0);
  await expect(editor(page)).toContainText(/type:: project\s*kind of:: $/);
  // The value is typed next, where the caret is.
  await page.keyboard.type('x');
  await expect(editor(page)).toContainText('kind of:: x');
});
