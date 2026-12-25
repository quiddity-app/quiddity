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

test('a search put at the side before / has redirected is still there afterwards', async ({
  page,
}) => {
  // The panel is asked for while the graph is still loading, so it is drawn
  // along with the page that redirects, and its button is pressed the moment
  // it is. There is nothing to choose that early, since a panel with nothing
  // typed in it has no results; the button is the way to leave it, and any
  // later there is no race.
  let load = () => {};
  const loading = new Promise<void>((resolve) => {
    load = resolve;
  });
  await page.route('**/*.wasm', async (route) => {
    await loading;
    await route.continue();
  });
  await page.addInitScript(() => {
    const watch = new MutationObserver(() => {
      const aside = document.querySelector<HTMLElement>(
        '[role="dialog"] [aria-label="Open this search at the side"]',
      );
      if (aside) {
        watch.disconnect();
        aside.click();
      }
    });
    watch.observe(document, { childList: true, subtree: true });
  });
  await page.goto('/');
  const search = page.getByRole('button', { name: /^Search/ });
  await expect(search).toBeVisible();
  await page.keyboard.press('Control+k');
  // Gone until the graph has loaded, as the panel can't be drawn without it.
  await expect(search).toBeHidden();
  load();
  await expect(page).toHaveURL(/\/journals\//);
  await expect(page.getByRole('dialog', { name: 'Search' })).toBeHidden();
  await expect(page.getByRole('combobox', { name: 'Search' })).toBeVisible();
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

test('a search opened at the side stays while its results are opened', async ({
  page,
}) => {
  await page.goto('/');
  await openSearch(page);
  const panel = page.getByRole('dialog', { name: 'Search' });
  await page.getByRole('combobox').fill('crdt');
  await page.keyboard.press('Control+Enter');
  await expect(panel).toHaveCount(0);
  const side = page.getByRole('region', { name: 'Search at the side' });
  const box = side.getByRole('combobox');
  await expect(box).toHaveValue('crdt');

  const title = page.getByRole('heading', { level: 1 });
  await side.getByRole('option', { name: /^CRDT/ }).first().click();
  await expect(title).toHaveText('CRDT');
  await side.getByRole('option', { name: /^Notes on loro/ }).click();
  await expect(title).toHaveText('Reading list');
  await expect(box).toHaveValue('crdt');

  // Edited there, it is still there on another page, and one can open beside it.
  await box.fill('iroh');
  await expect(page).toHaveURL(/search=iroh/);
  await expect(
    side.getByRole('option', { name: 'iroh' }).first(),
  ).toBeVisible();
  await page.keyboard.press('Shift+Enter');
  await expect(
    page.locator('aside article').getByRole('heading', { name: 'iroh' }),
  ).toBeVisible();
  await expect(title).toHaveText('Reading list');
  await expect(box).toHaveValue('iroh');

  // Another takes its place, and what was in it can be searched for again.
  await openSearch(page);
  await panel.getByRole('combobox').fill('quid');
  await panel
    .getByRole('button', { name: 'Open this search at the side' })
    .click();
  await expect(box).toHaveValue('quid');
  await side.getByRole('button', { name: 'Previous searches' }).click();
  await expect(side.getByRole('menuitem')).toHaveText([
    'quid',
    'iroh',
    'crdt',
    'Clear previous searches',
  ]);
  await page.keyboard.press('Escape');

  await side.getByRole('link', { name: 'Close search at the side' }).click();
  await expect(side).toHaveCount(0);
  await expect(page.locator('aside article')).toHaveCount(1);
});

test('a link followed straight after typing keeps what was typed at the side', async ({
  page,
}) => {
  await page.goto('/journals/?search=loro');
  const side = page.getByRole('region', { name: 'Search at the side' });
  await side.getByRole('combobox').fill('loro notes');
  await page
    .getByRole('navigation')
    .or(page.locator('aside').first())
    .getByRole('link', { name: 'Quiddity', exact: true })
    .first()
    .click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Quiddity');
  await expect(page).toHaveURL(/search=loro(\+|%20)notes/);
  await expect(side.getByRole('combobox')).toHaveValue('loro notes');
});

test('a search that takes the place of the one at the side starts at its first result', async ({
  page,
}) => {
  await page.goto('/journals/?search=loro');
  const side = page.getByRole('region', { name: 'Search at the side' });
  const box = side.getByRole('combobox');
  const create = side.getByRole('option', { name: /Create entity/ });
  await expect(create).toBeVisible();
  await box.press('ArrowUp');
  await expect(create).toHaveAttribute('aria-selected', 'true');

  await openSearch(page);
  await page.getByRole('dialog').getByRole('combobox').fill('crdt');
  await page.keyboard.press('Control+Enter');
  await expect(box).toHaveValue('crdt');
  await expect(side.getByRole('option').first()).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await expect(create).toHaveAttribute('aria-selected', 'false');
});

test('going back straight after typing at the side is not undone by what was typed', async ({
  page,
}) => {
  await page.goto('/journals/?search=loro');
  const box = page
    .getByRole('region', { name: 'Search at the side' })
    .getByRole('combobox');
  await expect(box).toHaveValue('loro');
  await openSearch(page);
  await page.getByRole('dialog').getByRole('combobox').fill('crdt');
  await page.keyboard.press('Control+Enter');
  await expect(box).toHaveValue('crdt');

  await box.fill('crdts');
  // As the keyboard's Back does, which leaves the focus in the box.
  await page.evaluate(() => {
    window.history.back();
  });
  await expect(box).toHaveValue('loro');
  // Longer than typing waits before it is written to the address.
  await page.waitForTimeout(600);
  await expect(page).toHaveURL(/search=loro$/);
  await expect(box).toHaveValue('loro');
});

test('going back to a page with the same search drops what was being typed', async ({
  page,
}) => {
  await page.goto('/journals/?search=loro');
  const side = page.getByRole('region', { name: 'Search at the side' });
  const box = side.getByRole('combobox');
  await side.getByRole('option').first().click();
  await expect(page).toHaveURL(/\/entity\/.*search=loro$/);

  await box.fill('loro notes');
  await page.evaluate(() => {
    window.history.back();
  });
  await expect(page).toHaveURL(/\/journals\//);
  // Longer than typing waits before it is written to the address.
  await page.waitForTimeout(600);
  await expect(page).toHaveURL(/search=loro$/);
  await expect(box).toHaveValue('loro');
});

test('the box at the side shows when it has the focus', async ({ page }) => {
  await page.goto('/journals/?search=loro');
  const side = page.getByRole('region', { name: 'Search at the side' });
  const frame = side.locator('> div').last();
  await expect(side.getByRole('combobox')).toBeVisible();
  await expect(frame).toHaveCSS('outline-style', 'none');
  await side.getByRole('combobox').focus();
  await expect(frame).toHaveCSS('outline-style', 'solid');
});
