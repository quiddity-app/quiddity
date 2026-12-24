import { expect, test, openEntity } from './fixtures';

test('the audit log lists what this device changed, by node and by entity, and says nothing was compacted', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' and audited');
  await page.keyboard.press('Escape');

  // Reached by clicking: a reload would rebuild the made-up graph without the edit.
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await page
    .locator('main')
    .getByRole('link', { name: 'Audit log', exact: true })
    .click();
  await expect(
    page.getByRole('heading', { name: 'Audit log', level: 1 }),
  ).toBeVisible();
  await expect(page.getByRole('status')).toHaveText(
    'History has not been compacted: every change is kept.',
  );

  // The made-up graph was built by one node, and the edit is by the UI's own.
  const nodes = page.getByRole('region', { name: 'By node' });
  await expect(nodes.getByRole('row')).toHaveCount(3);

  const entities = page.getByRole('region', { name: 'By entity' });
  await expect(
    entities.getByRole('link', { name: 'Quiddity', exact: true }),
  ).toBeVisible();

  const changes = page.getByRole('region', { name: 'Changes' });
  // The newest change is the edit just made.
  await expect(
    changes
      .getByRole('listitem')
      .first()
      .getByRole('link', { name: 'Quiddity', exact: true }),
  ).toBeVisible();
});

test('a change opens on what it did, a word at a time, and closes', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  const block = page.locator('main article > ul').getByText('Local-first');
  await block.click();
  await page.keyboard.press('End');
  // In one go: what is typed across the turn of a second is two changes.
  await page.keyboard.insertText(' and audited');
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await page
    .locator('main')
    .getByRole('link', { name: 'Audit log', exact: true })
    .click();
  const newest = page
    .getByRole('region', { name: 'Changes' })
    .getByRole('listitem')
    .first();
  await newest.getByRole('button', { name: 'Show changes' }).click();
  await expect(newest.getByText('Edited', { exact: true })).toBeVisible();
  await expect(newest.getByRole('insertion')).toHaveText(' and audited');
  await expect(newest.getByRole('deletion')).toHaveCount(0);

  await newest.getByRole('button', { name: 'Hide changes' }).click();
  await expect(newest.getByRole('insertion')).toHaveCount(0);
});

test('deleting a page is a change that says so', async ({ page }) => {
  await openEntity(page, 'Loro');
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Delete Entity' }).click();
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Delete' })
    .click();
  await expect(page.getByRole('alertdialog')).toHaveCount(0);

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await page
    .locator('main')
    .getByRole('link', { name: 'Audit log', exact: true })
    .click();
  const newest = page
    .getByRole('region', { name: 'Changes' })
    .getByRole('listitem')
    .first();
  await newest.getByRole('button', { name: 'Show changes' }).click();
  await expect(newest.getByText('Loro', { exact: true })).toBeVisible();
  await expect(
    newest.getByText('Deleted, with everything on it'),
  ).toBeVisible();
});
