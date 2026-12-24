import { expect, test } from './fixtures';

test('a deleted entity can be put back from the trash, or deleted for good', async ({
  page,
}) => {
  await page.goto('/trash/');
  await expect(page.getByText('Nothing here.')).toBeVisible();

  await page.locator('nav').getByRole('link', { name: 'All entities' }).click();
  await page
    .getByRole('checkbox', { name: 'Select Loro', exact: true })
    .check();
  await page.getByRole('button', { name: 'Delete…' }).click();
  const question = page.getByRole('alertdialog');
  await expect(question).toContainText(
    '1 block elsewhere links to it: that link will go nowhere.',
  );
  await question.getByRole('button', { name: 'Delete' }).click();

  // What is left is a name that something links to, with nothing to delete.
  await page
    .getByRole('checkbox', { name: 'Select Loro', exact: true })
    .check();
  await page.getByRole('button', { name: 'Delete…' }).click();
  await expect(question).toContainText('1 name has no page, and stays');
  await expect(question).not.toContainText('trash');
  await question.getByRole('button', { name: 'Cancel' }).click();

  // Followed rather than loaded, since a browser keeps no edits.
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Trash' }).click();
  const items = page.locator('main li');
  await expect(items).toHaveCount(1);
  await expect(items).toContainText('Loro');
  await expect(items).not.toContainText('Changed since');

  await page.getByRole('button', { name: 'Put back Loro' }).click();
  await expect(items).toHaveCount(0);
  await page.getByRole('status').getByRole('link', { name: 'Loro' }).click();
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
  await expect(page.locator('main [data-block-text]').first()).toBeVisible();

  // Deleting it from its own page puts it there too.
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Delete Entity' }).click();
  await expect(question).toContainText('It goes to the trash');
  await question.getByRole('button', { name: 'Delete' }).click();
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Trash' }).click();
  await expect(items).toHaveCount(1);

  // Deleting for good asks, and asking changes nothing.
  await page.getByRole('button', { name: 'Delete Loro for good' }).click();
  await expect(question).toContainText('Delete “Loro” for good');
  await question.getByRole('button', { name: 'Cancel' }).click();
  await expect(items).toHaveCount(1);
  await page.getByRole('button', { name: 'Empty the trash…' }).click();
  await question.getByRole('button', { name: 'Delete for good' }).click();
  await expect(page.getByText('Nothing here.')).toBeVisible();
});
