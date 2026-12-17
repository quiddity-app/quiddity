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
