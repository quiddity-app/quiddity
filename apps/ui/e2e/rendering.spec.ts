import { expect, test, editBlock, openEntity } from './fixtures';

import type { Locator, Page } from '@playwright/test';

/** Replaces the first block of Reading list with `markdown`, then stops editing. */
async function write(page: Page, markdown: string) {
  await openEntity(page, 'Reading list');
  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.press('Control+a');
  // Enter would split the block, so lines are joined with Shift-Enter.
  const lines = markdown.split('\n');
  for (const [i, line] of lines.entries()) {
    if (i > 0) {
      await page.keyboard.press('Shift+Enter');
    }
    await page.keyboard.type(line);
  }
  await page.keyboard.press('Escape');
  return page
    .locator('main article > ul > li')
    .first()
    .locator('[data-block-text]');
}

test("Markdown is rendered when a block isn't being edited", async ({
  page,
}) => {
  const block = await write(page, '**bold**, *italic*, `code` and ~~struck~~');
  await expect(block.locator('strong')).toHaveText('bold');
  await expect(block.locator('em')).toHaveText('italic');
  await expect(block.locator('code')).toHaveText('code');
  await expect(block.locator('del')).toHaveText('struck');
});

test('headings, lists and quotes render, and editing shows the source again', async ({
  page,
}) => {
  const block = await write(page, '## Title');
  await expect(
    block.getByRole('heading', { level: 2, name: 'Title' }),
  ).toBeVisible();
  await block.click();
  await expect(page.locator('.cm-content')).toHaveText('## Title');
});

test('a [[link]] works inside formatting and is left alone in code', async ({
  page,
}) => {
  const block = await write(page, '**see [[Loro]]** and `[[Loro]]`');
  await expect(
    block.locator('strong').getByRole('link', { name: 'Loro' }),
  ).toBeVisible();
  await expect(block.locator('code')).toHaveText('[[Loro]]');
  await expect(block.getByRole('link')).toHaveCount(1);
  await block.getByRole('link', { name: 'Loro' }).click();
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
});

test('line properties read as text, and the prose around them stays', async ({
  page,
}) => {
  const block = await write(page, 'A task\nstatus:: open\nowner:: [[Loro]]');
  await expect(block.getByText('A task')).toBeVisible();
  // The key is bold and a link, and its value is plain text unless it links.
  await expect(
    block.locator('a.font-bold', { hasText: 'status::' }),
  ).toBeVisible();
  await expect(block.getByText('status:: open')).toBeVisible();
  await expect(block.getByText('owner:: Loro')).toBeVisible();
  await expect(block.getByRole('link', { name: 'Loro' })).toBeVisible();
  await expect(block.getByRole('link', { name: 'open' })).toHaveCount(0);
});

test('a block of nothing but properties is only its properties', async ({
  page,
}) => {
  await page.goto('/');
  const day = page.locator('main section').first();
  const block = day.locator('[data-block-text]').first();
  // The day's `##journal(…)` line reads as a meta-property, not the source.
  await expect(block.getByText('##journal', { exact: true })).toBeVisible();
  await expect(block).not.toContainText('##journal(');
});

test("a block's ##id line isn't shown, unless it needs fixing", async ({
  page,
}) => {
  const block = await write(page, 'referred to\n##id(abc-1)');
  await expect(block).toContainText('referred to');
  await expect(block).not.toContainText('##id');
  await expect(block).not.toContainText('abc-1');

  // A line with no ID is flagged in place, so it can be found and corrected.
  const broken = await write(page, 'referred to\n##id');
  await expect(broken.getByText('##id')).toBeVisible();
  await expect(broken.locator('[data-flagged]')).toHaveCount(1);
});

test('tags are links in the text, hash included', async ({ page }) => {
  const block = await write(page, 'ship it #urgent #due soon');
  await expect(
    block.getByRole('link', { name: '#urgent', exact: true }),
  ).toBeVisible();
  await expect(
    block.getByRole('link', { name: '#due', exact: true }),
  ).toBeVisible();
  await expect(block).toContainText('ship it');
  await expect(block).toContainText('soon');
});

test('properties in code are just code', async ({ page }) => {
  const block = await write(page, '```\nnot:: a property\n```');
  await expect(block.locator('pre')).toContainText('not:: a property');
  await expect(block.getByText('not', { exact: true })).toHaveCount(0);
});

test('raw HTML is shown as text, never run', async ({ page }) => {
  const block = await write(
    page,
    '<img src=x onerror="window.__pwned=1"> <script>window.__pwned=1</script>',
  );
  await expect(block.locator('img, script')).toHaveCount(0);
  await expect(block).toContainText('<img src=x');
  expect(
    await page.evaluate(() => (window as { __pwned?: number }).__pwned),
  ).toBeUndefined();
});

test('only web and mail links are links; the rest are inert text', async ({
  page,
}) => {
  const block = await write(
    page,
    '[bad](javascript:window.__pwned=1) [local](/entity/?id=x) [fine](https://example.com/x)',
  );
  await expect(block.locator('a[href^="javascript"]')).toHaveCount(0);
  await expect(block.getByRole('link')).toHaveCount(1);
  await expect(block.getByText('bad')).toBeVisible();
  await expect(block.getByText('local')).toBeVisible();
});

test('[text](dest) links to an entity, a block or an app page', async ({
  page,
}) => {
  const block = await write(
    page,
    '[the db]([[Loro]]) [the list]([[Reading list]]) [all](/all/) [graph](/graph/)\n' +
      '[here](((self-1))) [nowhere](((nope)))\n##id(self-1)',
  );
  await expect(block.getByRole('link', { name: 'graph' })).toHaveAttribute(
    'href',
    /\/graph\/$/,
  );
  await expect(block.getByRole('link', { name: 'the list' })).toBeVisible();
  await block.getByRole('link', { name: 'the db' }).click();
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
  await page.goBack();
  await block.getByRole('button', { name: 'nowhere' }).click();
  await expect(block.getByRole('button', { name: 'nowhere' })).toHaveAttribute(
    'title',
    /No block/,
  );
  await block.getByRole('button', { name: 'here', exact: true }).click();
  await expect(
    page.getByRole('heading', { name: 'Reading list', level: 1 }),
  ).toBeVisible();
});

test('brackets that are not a link or a reference are text', async ({
  page,
}) => {
  const block = await write(
    page,
    'a [[Reading [[Loro]] list]] and print((x)) and [see](#heading)',
  );
  await expect(block).toHaveText(
    /a \[\[Reading Loro list\]\] and print\(\(x\)\) and see/,
  );
  await expect(block.getByRole('link')).toHaveCount(1);
  await expect(block.getByRole('link', { name: 'Loro' })).toBeVisible();
});

test('an external link opens outside the page instead of replacing it', async ({
  page,
}) => {
  // Nothing leaves the test: the page is answered here.
  await page.context().route('https://example.com/**', (route) =>
    route.fulfill({
      body: '<title>example</title>',
      contentType: 'text/html',
    }),
  );
  const block = await write(page, '[example](https://example.com/x)');
  const popup = page.waitForEvent('popup');
  await block.getByRole('link', { name: 'example' }).click();
  const opened = await popup;
  expect(opened.url()).toContain('example.com');
  await opened.close();
  await expect(page).toHaveURL(/\/entity\//);
  await expect(
    page.getByRole('heading', { name: 'Reading list', level: 1 }),
  ).toBeVisible();
});

test("remote images aren't fetched", async ({ page }) => {
  const requests: string[] = [];
  page.on('request', (r) => requests.push(r.url()));
  const block = await write(
    page,
    '![a picture](https://tracker.example/pixel.png)',
  );
  await expect(block.getByText('[a picture]')).toBeVisible();
  expect(requests.filter((u) => u.includes('tracker.example'))).toEqual([]);
});

test('task lists and tables render', async ({ page }) => {
  const block = await write(
    page,
    '- [x] done\n- [ ] not yet\n\n| a | b |\n|---|---|\n| 1 | 2 |',
  );
  await expect(block.locator('input[type="checkbox"]')).toHaveCount(2);
  await expect(block.locator('table td')).toHaveCount(2);
});

test("clicking a link or chip doesn't start editing, and selecting text doesn't either", async ({
  page,
}) => {
  const block = await write(page, 'see [[Loro]] there');
  await block.getByText('there').dblclick();
  // A double-click selects a word; the second click must not have opened an editor over it.
  await expect(page.locator('.cm-content')).toHaveCount(1);
});

test("a property's key goes to the entity that defines it, making it the first time", async ({
  page,
}) => {
  const block = await write(page, 'A task\nstatus:: open');
  // Nothing defines it yet, but it reads as a link all the same.
  const key = block.getByRole('link', { name: 'status::', exact: true });
  await expect(key).toHaveAttribute('href', '#');
  await key.click();
  await expect(
    page.getByRole('heading', { name: 'status', level: 1 }),
  ).toBeVisible();

  // Defined now, so the key goes somewhere real, and it leads to the same place.
  await page
    .locator('nav')
    .getByRole('link', { name: 'Reading list' })
    .first()
    .click();
  const again = page
    .locator('main article > ul > li')
    .first()
    .locator('[data-block-text]');
  const defined = again.getByRole('link', { name: 'status::', exact: true });
  await expect(defined).not.toHaveAttribute('href', '#');
  await defined.click();
  await expect(
    page.getByRole('heading', { name: 'status', level: 1 }),
  ).toBeVisible();
});

test('a valueless property is a link too', async ({ page }) => {
  const block = await write(page, 'todo\n#urgent');
  await block.getByRole('link', { name: '#urgent' }).click();
  await expect(
    page.getByRole('heading', { name: 'urgent', level: 1 }),
  ).toBeVisible();
});

test('a block of nothing but properties has no bullet, until it is edited', async ({
  page,
}) => {
  const first = await write(page, 'status:: open');
  const row = page.locator('main article > ul > li').first();
  await expect(first.getByText('status:: open')).toBeVisible();
  await expect(row.locator('[data-bullet]')).toHaveClass(/invisible/);
  // The next block has prose, so it has its bullet.
  await expect(
    page.locator('main article > ul > li').nth(1).locator('[data-bullet]'),
  ).not.toHaveClass(/invisible/);
  // Editing shows the source, and the bullet comes back with it.
  await first.click();
  await expect(row.locator('[data-bullet]')).not.toHaveClass(/invisible/);
});

test("a link's qualifiers are in its tooltip, not its text", async ({
  page,
}) => {
  const block = await write(page, 'see [[Loro#type(library)]] there');
  const link = block.getByRole('link', { name: 'Loro', exact: true });
  await expect(link).toBeVisible();
  await expect(block.getByText('#type(library)')).toHaveCount(0);
  await expect(link).toHaveAttribute('title', /#type\(library\)/);
});

/**
 * How tall a row's track is, and how far its bottom edge is above the row's
 * bottom, with how far the baseline of the last line of text in the row is
 * above it: the two should be the same.
 */
const trackAgainstBaseline = (row: Locator) =>
  row.evaluate((li) => {
    const track = getComputedStyle(li, '::after');
    const texts = [...li.querySelectorAll('[data-block-text]')];
    const last = texts.at(-1)!;
    // A zero-sized inline box sits on the baseline of the line it ends.
    const mark = document.createElement('span');
    mark.style.cssText =
      'display:inline-block;width:0;height:0;vertical-align:baseline';
    (last.querySelector('p') ?? last).append(mark);
    const baseline = mark.getBoundingClientRect().bottom;
    mark.remove();
    return {
      height: Number.parseFloat(track.height) || 0,
      edge: Number.parseFloat(track.bottom),
      baseline: li.getBoundingClientRect().bottom - baseline,
    };
  });

test("a last sibling's track ends at the baseline of its last line, if there is more than one", async ({
  page,
}) => {
  await openEntity(page, 'Reading list');
  const rows = page.locator('main article > ul > li');
  // The first row has a next sibling, so its track runs on to the next dot.
  expect((await trackAgainstBaseline(rows.first())).height).toBeGreaterThan(10);
  // The last is a single line, which has no track.
  expect((await trackAgainstBaseline(rows.last())).height).toBe(0);
  // Wrapped on to a second line, it has one, ending on that line's baseline.
  await editBlock(page, 'Notes on loro and other CRDTs');
  await page.keyboard.press('Control+a');
  await page.keyboard.type('first line');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('second line');
  await page.keyboard.press('Escape');
  const wrapped = await trackAgainstBaseline(rows.last());
  expect(wrapped.height).toBeGreaterThan(10);
  expect(wrapped.edge).toBeCloseTo(wrapped.baseline, 0);
});

test("a last sibling's track runs to the baseline of its last descendant", async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  const open = page
    .locator('main article > ul > li')
    .filter({ hasText: 'Open questions' });
  await expect(open).toContainText('Eviction of unsynced edits');
  const track = await trackAgainstBaseline(open);
  expect(track.height).toBeGreaterThan(10);
  expect(track.edge).toBeCloseTo(track.baseline, 0);
});

test('the properties block has no track', async ({ page }) => {
  await openEntity(page, 'Quiddity');
  const properties = page.locator('main article [data-properties-block]');
  await expect(properties).toBeVisible();
  expect(
    await properties.evaluate(
      (row) => getComputedStyle(row, '::after').display,
    ),
  ).toBe('none');
});

test('numbered items keep their own numbers and stand in for the bullet', async ({
  page,
}) => {
  const block = await write(page, '3. Third\n3. Again\n10) Tenth');
  await expect(block.locator('li > span')).toHaveText(['3.', '3.', '10)']);
  const row = page.locator('main article > ul > li').first();
  await expect(row.locator('> [data-bullet]')).toBeHidden();
});

test('a number that is only part of the text keeps the bullet', async ({
  page,
}) => {
  await write(page, '3.5 miles');
  const row = page.locator('main article > ul > li').first();
  await expect(row.locator('> [data-bullet]')).toBeVisible();
});
