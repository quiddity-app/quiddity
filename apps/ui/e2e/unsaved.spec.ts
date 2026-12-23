import { expect, test, editBlock, openEntity } from './fixtures';

test('a page that keeps nothing says so once something is typed, and asks before it goes', async ({
  page,
}) => {
  const asked: string[] = [];
  page.on('dialog', (dialog) => {
    asked.push(dialog.type());
    void dialog.accept();
  });
  await openEntity(page, 'Reading list');
  const notice = page.getByRole('note').filter({ hasText: /aren.t saved/ });
  await expect(notice).toHaveCount(0);
  // Reading loses nothing, though today's page has been made.
  await openEntity(page, 'Reading list');
  expect(asked).toEqual([]);

  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.type('!');
  await expect(notice).toBeVisible();
  await openEntity(page, 'Reading list');
  expect(asked).toEqual(['beforeunload']);
  await expect(notice).toHaveCount(0);
});
