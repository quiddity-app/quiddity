import {
  editor,
  expect,
  openEntity,
  openSearch,
  searched,
  test,
} from './fixtures';

type Page = import('@playwright/test').Page;

/** Another device makes a page, so that there are two to rank. */
const makePage = (page: Page, name: string) =>
  page.evaluate(
    (name) =>
      (
        window as unknown as {
          __quiddityRemote: { createEntity(name: string): void };
        }
      ).__quiddityRemote.createEntity(name),
    name,
  );

async function typeAtEnd(page: Page, text: string) {
  await page
    .locator('main article > ul')
    .getByText('Local-first')
    .click({ position: { x: 5, y: 5 } });
  await page.keyboard.press('End');
  await page.keyboard.type(text);
}

test('a page picked in search comes first in the same search next time', async ({
  page,
}) => {
  await openEntity(page, 'Loro');
  await makePage(page, 'Quill');
  await openSearch(page);
  const box = page.getByRole('combobox');
  const pages = page
    .getByRole('group', { name: 'Pages' })
    .getByRole('option')
    .filter({ hasText: /^Qui/ });
  await box.fill('qui');
  await expect(pages).toHaveText(['Quill', 'Quiddity']);
  await pages.last().click();
  await expect(
    page.getByRole('heading', { name: 'Quiddity', level: 1 }),
  ).toBeVisible();

  await openSearch(page);
  await box.fill('qui');
  await expect(pages).toHaveText(['Quiddity', 'Quill']);
});

test('a search at the side keeps its order when something in it is picked', async ({
  page,
}) => {
  await openEntity(page, 'Loro');
  await makePage(page, 'Quill');
  await openSearch(page);
  await page.getByRole('combobox').fill('qui');
  await page.keyboard.press('Control+Enter');
  const pages = page
    .getByRole('region', { name: 'Search at the side' })
    .getByRole('group', { name: 'Pages' })
    .getByRole('option')
    .filter({ hasText: /^Qui/ });
  await expect(pages).toHaveText(['Quill', 'Quiddity']);
  await pages.last().click();
  await expect(
    page.getByRole('heading', { name: 'Quiddity', level: 1 }),
  ).toBeVisible();
  // Another device's change has it search again.
  await makePage(page, 'Quilt');
  await expect(pages).toHaveText(['Quill', 'Quilt', 'Quiddity']);
});

test('an entry left in a link is counted, and one taken back is not', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await makePage(page, 'Lorry');
  const options = page.getByRole('option');
  // Escape puts back what was typed, so nothing was picked.
  await typeAtEnd(page, ' [[lo');
  await expect(options).toHaveText([/^Loro/, /^Lorry/]);
  await searched(page);
  await page.keyboard.press('ArrowUp');
  expect(await editor(page).textContent()).toMatch(/\[\[Lorry\]\]$/);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Backspace');
  await page.keyboard.type('o');
  await expect(options).toHaveText([/^Loro/, /^Lorry/]);
  await searched(page);
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  await page.keyboard.type(' [[lo');
  await expect(options).toHaveText([/^Lorry/, /^Loro/]);
});

test('an entry another device has since changed is not counted', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await makePage(page, 'Lorry');
  const options = page.getByRole('option');
  const text = 'Built on [[Loro]] and [[iroh]].';
  await page
    .locator('main article > ul')
    .getByText('Built on')
    .click({ position: { x: 5, y: 5 } });
  await page.keyboard.press('Home');
  for (const _ of 'Built on [[Loro') {
    await page.keyboard.press('ArrowRight');
  }
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await expect(options).toHaveText([/^Loro/, /^Lorry/]);
  await searched(page);
  await page.keyboard.press('ArrowUp');
  await expect(editor(page)).toContainText('[[Lorry]]');
  await page.evaluate((text) => {
    window.__quiddityRemote!.typeBefore('Quiddity', text, 'oro', 'x');
  }, text);
  await expect(editor(page)).toHaveText(/\[\[\S*x\S*\]\] and/);
  await page.keyboard.press('Enter');
  await page.keyboard.press('End');
  await page.keyboard.type(' [[lo');
  // The link is to a page of its own now, which nobody has made.
  await expect(options).toHaveText([/^Loro/, /^Lorry$/, /^Lorryx$/]);
});

test('the key picked to tell a page apart is offered first next time', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await typeAtEnd(
    page,
    ' [[Jane#alias(JD)#class(Persons)]] [[Jane#alias(J)#class(Cats)]]',
  );
  await page.keyboard.press('Escape');
  const options = page.getByRole('option').filter({ hasText: /^Jane#/ });
  await typeAtEnd(page, ' [[Jane');
  await expect(options).toHaveText([/alias/, /class/, /alias/, /class/]);
  await options.filter({ hasText: '#class(Persons)' }).click();
  await page.keyboard.press('Enter');
  await page.keyboard.type(' [[Jane');
  await expect(options).toHaveText([/class/, /alias/, /class/, /alias/]);
});
