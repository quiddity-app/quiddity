import { expect, test, openEntity } from './fixtures';

test('the title follows the page: an app page, an entity, and its rename', async ({
  page,
}) => {
  await page.goto('/all/');
  await expect(page).toHaveTitle('All entities – Quiddity');

  await openEntity(page, 'Loro');
  await expect(page).toHaveTitle('Loro – Quiddity');

  await page.locator('main article h1').getByRole('button').click();
  await page.getByLabel('Name').fill('Loro CRDT');
  await page.keyboard.press('Enter');
  await expect(page).toHaveTitle('Loro CRDT – Quiddity');

  await page.locator('nav').getByRole('link', { name: 'Graph' }).click();
  await expect(page).toHaveTitle('Graph – Quiddity');
});
