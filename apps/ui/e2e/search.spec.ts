import { expect, test, openSearch } from './fixtures';

test('Ctrl-K opens search, and fuzzy title search opens a page', async ({
  page,
}) => {
  await page.goto('/');
  await openSearch(page);
  const panel = page.getByRole('dialog', { name: 'Search' });
  await expect(panel.getByRole('combobox')).toBeFocused();
  await panel.getByRole('combobox').fill('rdng');
  const pages = panel.getByRole('group', { name: 'Pages' });
  await expect(pages.getByRole('option').first()).toHaveText('Reading list');
  await page.keyboard.press('Enter');
  await expect(panel).toHaveCount(0);
  await expect(
    page.getByRole('heading', { name: 'Reading list', level: 1 }),
  ).toBeVisible();
});

test('capitals match the first letters of words', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /^Search/ }).click();
  const box = page.getByRole('combobox');
  await box.fill('RL');
  await expect(
    page.getByRole('option', { name: 'Reading list' }),
  ).toBeVisible();
  await box.fill('Rl');
  await expect(
    page.getByRole('option', { name: 'Reading list' }),
  ).toBeVisible();
  await box.fill('LR');
  await expect(page.getByText('Nothing found.')).toBeVisible();
});

test('arrows choose, Shift-Enter opens at the side, Escape closes', async ({
  page,
}) => {
  await page.goto('/');
  await openSearch(page);
  const box = page.getByRole('combobox');
  await box.fill('d');
  const options = page.getByRole('option');
  // Wait for the list to be the answer to "d": before that it is the answer to
  // nothing, and the entry read below could be replaced before it is chosen.
  await expect(options.first().locator('mark').first()).toBeVisible();
  await expect(options.first()).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowDown');
  await expect(options.nth(1)).toHaveAttribute('aria-selected', 'true');
  const name = (await options.nth(1).textContent()) ?? '';
  await page.keyboard.press('Shift+Enter');
  await expect(
    page.locator('aside article').getByRole('heading', { name }),
  ).toBeVisible();

  await openSearch(page);
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('text search finds blocks by their words, and opens the page they are on', async ({
  page,
}) => {
  await page.goto('/');
  await openSearch(page);
  // Order doesn't matter, and the last word may be unfinished.
  await page.getByRole('combobox').fill('crdts note');
  const text = page.getByRole('group', { name: 'Text' });
  const hit = text.getByRole('option').first();
  await expect(hit).toContainText('Notes on loro and other CRDTs');
  await expect(hit.locator('mark')).toHaveText(['Notes', 'CRDTs']);
  await hit.click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(
    'Reading list',
  );
});

test('a result chosen before / has redirected is not overwritten by the redirect', async ({
  page,
}) => {
  // Choose the first text result the moment it is drawn, which is when the
  // graph has loaded and before the redirect has run, and make the page it
  // leads to slow, so that the navigation is still under way when the
  // redirect fires. Otherwise the race is there, but too narrow to hit.
  await page.route('**/entity/**', async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await route.continue();
  });
  await page.addInitScript(() => {
    const watch = new MutationObserver(() => {
      const hit = document.querySelector<HTMLElement>(
        '[role="group"][aria-label="Text"] [role="option"]',
      );
      if (hit) {
        watch.disconnect();
        hit.click();
      }
    });
    watch.observe(document, { childList: true, subtree: true });
  });
  await page.goto('/');
  await openSearch(page);
  await page.getByRole('combobox').fill('crdts note');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(
    'Reading list',
  );
  await expect(page).toHaveURL(/\/entity\//);
});

test('a word that is nowhere finds nothing', async ({ page }) => {
  await page.goto('/');
  await openSearch(page);
  await page.getByRole('combobox').fill('loro zzzz');
  await expect(page.getByText('Nothing found.')).toBeVisible();
});

test('a section with more to show loads it on request, and a new query starts short again', async ({
  page,
}) => {
  await page.goto('/');
  await openSearch(page);
  const box = page.getByRole('combobox');
  const pages = page.getByRole('group', { name: 'Pages' });
  const options = pages.getByRole('option');
  const more = pages.getByRole('option', { name: 'Load more…' });
  // The made-up graph has thirty journals, each named for its day.
  await box.fill('20');
  await expect(more).toBeVisible();
  await expect(options).toHaveCount(9);
  const before = await options.allTextContents();

  // Up from the first row wraps to the last, so go down to it.
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press('ArrowDown');
  }
  await expect(more).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(options).toHaveCount(29);
  // What was there stays put, and the first new hit takes the row's place.
  const after = await options.allTextContents();
  expect(after.slice(0, 8)).toEqual(before.slice(0, 8));
  await expect(options.nth(8)).toHaveAttribute('aria-selected', 'true');

  await more.click();
  await expect(more).toHaveCount(0);
  await expect(box).toBeFocused();
  expect(await options.count()).toBeGreaterThanOrEqual(30);

  await box.fill('202');
  await expect(options).toHaveCount(9);
});

test('the arrow keys keep the highlighted result in view', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 400 });
  await page.goto('/');
  await openSearch(page);
  await page.getByRole('combobox').fill('20');
  const last = page
    .getByRole('dialog', { name: 'Search' })
    .getByRole('option')
    .last();
  await expect(last).toBeVisible();
  await expect(last).not.toBeInViewport();
  await page.keyboard.press('ArrowUp');
  await expect(last).toHaveAttribute('aria-selected', 'true');
  await expect(last).toBeInViewport();
});

test('an entity can be created with a name that others already have', async ({
  page,
}) => {
  await page.goto('/');
  const panel = page.getByRole('dialog', { name: 'Search' });
  const pages = panel.getByRole('group', { name: 'Pages' });
  const create = panel.getByRole('option', { name: 'Create entity “iroh”' });
  await openSearch(page);
  await page.getByRole('combobox').fill('iroh');
  await expect(pages.getByRole('option')).toHaveCount(1);
  await expect(pages.getByRole('option')).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await expect(create).toContainText('Separate from the one');
  await page.keyboard.press('ArrowUp');
  await expect(create).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');

  // The new one, not the one with something written in it.
  await expect(
    page.getByRole('heading', { name: 'iroh', level: 1 }),
  ).toBeVisible();
  await expect(page.locator('main article > ul > li')).toHaveCount(1);
  await expect(page.getByText('QUIC with hole punching')).toHaveCount(0);

  // A property tells the new one apart, in the results too.
  await page.locator('main article > ul [data-block-text]').click();
  await page.keyboard.type('type:: person');
  await page.keyboard.press('Escape');
  await openSearch(page);
  await page.getByRole('combobox').fill('iroh');
  await expect(pages.getByRole('option')).toHaveCount(2);
  await expect(pages.getByRole('option', { name: 'type' })).toHaveCount(1);
});

test('Enter creates nothing unless creating was chosen', async ({ page }) => {
  await page.goto('/');
  await openSearch(page);
  const panel = page.getByRole('dialog', { name: 'Search' });
  const box = page.getByRole('combobox');
  await box.fill('Zanzibar');
  await expect(page.getByText('Nothing found.')).toBeVisible();
  const create = panel.getByRole('option', { name: /^Create entity/ });
  await expect(create).toHaveText('Create entity “Zanzibar”');
  await expect(create).toHaveAttribute('aria-selected', 'false');
  await page.keyboard.press('Enter');
  await expect(panel).toBeVisible();

  // Nor is it left chosen for the next query.
  await page.keyboard.press('ArrowDown');
  await expect(create).toHaveAttribute('aria-selected', 'true');
  await box.fill('Zanzibars');
  await expect(create).toHaveAttribute('aria-selected', 'false');

  // A day's page is its journal, and it has only one.
  await box.fill('2020-01-01');
  await expect(create).toHaveCount(0);

  await box.fill('Zanzibar');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Shift+Enter');
  await expect(
    page.locator('aside article').getByRole('heading', { name: 'Zanzibar' }),
  ).toBeVisible();
});

test('previous searches drop down from the box, to be searched for again', async ({
  page,
}) => {
  await page.goto('/');
  const panel = page.getByRole('dialog', { name: 'Search' });
  const box = page.getByRole('combobox');
  const button = panel.getByRole('button', { name: 'Previous searches' });
  const items = panel.getByRole('menuitem');
  await openSearch(page);
  await expect(button).toHaveCount(0);

  // One ended by choosing a result, one by Escape, and one by Ctrl-K.
  await box.fill('reading');
  await panel.getByRole('option', { name: 'Reading list' }).click();
  await expect(panel).toHaveCount(0);
  await openSearch(page);
  await box.fill('crdt');
  await page.keyboard.press('Escape');
  await expect(panel).toHaveCount(0);
  await openSearch(page);
  await box.fill('iroh');
  await page.keyboard.press('Control+k');
  await expect(panel).toHaveCount(0);

  // They outlive the page. (Not a reload: the made-up graph's IDs, one of which
  // is in the address, don't.)
  await page.goto('/');
  await openSearch(page);
  await button.click();
  await expect(items).toHaveText([
    'iroh',
    'crdt',
    'reading',
    'Clear previous searches',
  ]);
  // Escape closes the menu and not the panel.
  await page.keyboard.press('Escape');
  await expect(items).toHaveCount(0);
  await expect(box).toBeFocused();

  await page.keyboard.press('ArrowDown');
  await expect(items.first()).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(box).toHaveValue('reading');
  await expect(box).toBeFocused();
  await expect(items).toHaveCount(0);
  await expect(
    panel.getByRole('option', { name: 'Reading list' }).first(),
  ).toBeVisible();

  // Searched for again, it is the newest, and is there once.
  await page.keyboard.press('Escape');
  await openSearch(page);
  await button.click();
  await expect(items).toHaveText([
    'reading',
    'iroh',
    'crdt',
    'Clear previous searches',
  ]);
  await items.last().click();
  await expect(button).toHaveCount(0);
  await expect(box).toBeFocused();
});
