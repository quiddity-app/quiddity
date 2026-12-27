import { expect, test } from './fixtures';

test('a system with no contacts has no section for them', async ({ page }) => {
  await page.goto('/devices/');
  await expect(
    page.getByRole('heading', { name: 'This device' }),
  ).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Contacts' })).toHaveCount(0);
});

test('contacts are turned on and off, asking the shell each time', async ({
  page,
}) => {
  await page.goto('/devices/?contacts');
  await expect(page.getByRole('heading', { name: 'Contacts' })).toBeVisible();
  const state = page
    .getByRole('region', { name: 'Contacts' })
    .getByRole('status');
  await expect(state).toHaveText('Off');

  await page.getByRole('button', { name: 'Turn on' }).click();
  await expect(state).toHaveText('On');
  await page.getByRole('button', { name: 'Turn off' }).click();
  await expect(state).toHaveText('Off');
  expect(await page.evaluate(() => window.__quiddityRemote?.contacts)).toEqual([
    'enable:Quiddity',
    'disable',
  ]);
});

test('contacts that are another graph’s are said to be, and can be made this one’s', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=elsewhere');
  const section = page.getByRole('region', { name: 'Contacts' });
  await expect(section.getByRole('status')).toHaveText(
    'On, for the graph Another',
  );
  // They can be turned off from here too.
  await expect(section.getByRole('button', { name: 'Turn off' })).toBeEnabled();

  await section.getByRole('button', { name: 'Use this graph' }).click();
  await expect(section.getByRole('status')).toHaveText('On');
  await expect(
    section.getByRole('button', { name: 'Use this graph' }),
  ).toHaveCount(0);
  expect(await page.evaluate(() => window.__quiddityRemote?.contacts)).toEqual([
    'enable:Quiddity',
  ]);
});

test('a permission that is refused says so and leaves them off', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=denied');
  await page.getByRole('button', { name: 'Turn on' }).click();
  await expect(
    page.getByRole('region', { name: 'Contacts' }).getByRole('alert'),
  ).toContainText("wasn't allowed");
  await expect(
    page.getByRole('region', { name: 'Contacts' }).getByRole('status'),
  ).toHaveText('Off');
  await expect(page.getByRole('button', { name: 'Turn on' })).toBeEnabled();
});

test('contacts that Quiddity may no longer use aren’t said to be gone', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=revoked');
  const section = page.getByRole('region', { name: 'Contacts' });
  await expect(section.getByRole('status')).toHaveText('Stopped');
  await expect(section).toContainText('no longer allowed');
  await expect(section.getByRole('button', { name: 'Turn on' })).toBeEnabled();
});

test('the phone is the same one after going to another page and back', async ({
  page,
}) => {
  // Not the Devices page, which mustn't be what first asks what phone it is.
  await page.goto('/journals/?contacts=denied');
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await page.waitForURL('**/settings/');
  await page
    .getByRole('main')
    .getByRole('link', { name: 'Devices' })
    .evaluate((link: HTMLElement) => link.click());
  await page.waitForURL('**/devices/');

  const section = page.getByRole('region', { name: 'Contacts' });
  await section.getByRole('button', { name: 'Turn on' }).click();
  await expect(section.getByRole('alert')).toContainText("wasn't allowed");
});

test('a phone that doesn’t answer leaves the rest of the page', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=silent');
  await expect(
    page.getByRole('region', { name: 'Contacts' }).getByRole('alert'),
  ).toContainText("didn't answer");
  await expect(
    page.getByRole('heading', { name: 'This device' }),
  ).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add device' })).toBeVisible();
});

test('contacts turned off in the system’s settings are off on coming back', async ({
  page,
}) => {
  await page.goto('/devices/?contacts');
  const section = page.getByRole('region', { name: 'Contacts' });
  await section.getByRole('button', { name: 'Turn on' }).click();
  await expect(section.getByRole('status')).toHaveText('On');

  await page.evaluate(() => {
    window.__quiddityRemote?.removeContacts();
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(section.getByRole('status')).toHaveText('Off');
  await expect(section.getByRole('button', { name: 'Turn on' })).toBeEnabled();
});

test('a contact that may be a page waits for the user to say', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=arrivals');
  const section = page.getByRole('region', { name: 'Contacts' });
  await section.getByRole('button', { name: 'Turn on' }).click();
  await expect(section).toContainText('Kept on the phone only: 1');

  const waiting = section.getByRole('listitem', { name: 'Acme' });
  await expect(waiting).toContainText('0131 496 0000');
  await waiting.getByRole('button', { name: 'Add to Acme' }).click();

  await expect(waiting).toHaveCount(0);
  await expect(section).toContainText('Added to pages you had: 1');

  await expect(
    section.getByRole('listitem', { name: 'Sam Hill' }),
  ).toContainText('a new page');
  await section
    .getByRole('button', { name: 'Add all that are clear: 1' })
    .click();
  await expect(section.getByRole('listitem', { name: 'Sam Hill' })).toHaveCount(
    0,
  );
  await expect(section).toContainText('New pages: 1');
  const review = section.getByRole('checkbox', { name: /Ask me before/ });
  await expect(review).toBeChecked();
  await review.click();
  await expect(review).not.toBeChecked();
  expect(await page.evaluate(() => window.__quiddityRemote?.contacts)).toEqual([
    'enable:Quiddity',
    'choose:1:1:acme',
    'accept:2:1',
    'review:false',
  ]);
});

test('a new page is listed as one, and arrivals are noticed', async ({
  page,
}) => {
  await page.goto('/devices/?contacts=arrivals');
  const section = page.getByRole('region', { name: 'Contacts' });
  await section.getByRole('button', { name: 'Turn on' }).click();
  await section
    .getByRole('listitem', { name: 'Acme' })
    .getByRole('button', { name: 'New page' })
    .click();
  await expect(section).toContainText('New pages: 1');
  await expect(section).not.toContainText('Added to pages you had');

  // Nothing in the graph or the window changes when one starts to wait.
  await page.evaluate(() => window.__quiddityRemote?.arriveContact('Sam'));
  await expect(section.getByRole('listitem', { name: 'Sam' })).toBeVisible({
    timeout: 15_000,
  });
});
