import { expect, test } from './fixtures';

// What the test backend says this device's ID is, as it is shown.
const mine = 'qdi_uvJ17KqNjNWThP7EJZVZCaXd0hXozK39WIAqhcqquVB1pYXGx';
const theirs = 'ab12'.repeat(16);
const theirsWritten = 'qdi_eZ8Ehcrg3nRUSQY4DxnVzCFBXWI8LS6hBmwZsw85cQM392mJF';

test("the Devices page is reached from Settings and shows this device's ID", async ({
  page,
}) => {
  await page.goto('/settings/');
  await page
    .locator('main')
    .getByRole('link', { name: 'Devices', exact: true })
    .click();
  await expect(
    page.getByRole('heading', { name: 'Devices', level: 1 }),
  ).toBeVisible();
  await expect(
    page.getByRole('heading', { name: 'This device' }),
  ).toBeVisible();
  await expect(page.getByText(mine)).toBeVisible();
});

test('adding a device asks the shell to let it in, and says so', async ({
  page,
}) => {
  await page.goto('/devices/');
  const add = page.getByRole('button', { name: 'Add device' });
  await expect(add).toBeDisabled();

  await page.getByLabel('Device ID').fill(` ${theirsWritten} `);
  await add.click();
  await expect(page.getByRole('status')).toContainText('Added');
  await expect(page.getByLabel('Device ID')).toHaveValue('');
  expect(await page.evaluate(() => window.__quiddityRemote?.allowed)).toEqual([
    theirs,
  ]);
});

test('an ID in the form older versions show is still taken', async ({
  page,
}) => {
  await page.goto('/devices/');
  await page.getByLabel('Device ID').fill(theirs);
  await page.getByRole('button', { name: 'Add device' }).click();
  await expect(page.getByRole('status')).toContainText('Added');
  expect(await page.evaluate(() => window.__quiddityRemote?.allowed)).toEqual([
    theirs,
  ]);
});

test('a mistyped ID is caught before anything is let in', async ({ page }) => {
  await page.goto('/devices/');
  await page
    .getByLabel('Device ID')
    .fill(theirsWritten.replace('Ehcrg', 'Ehcgr'));
  await page.getByRole('button', { name: 'Add device' }).click();
  await expect(page.locator('main').getByRole('alert')).toContainText(
    'has a mistake in it',
  );
  expect(
    await page.evaluate(() => window.__quiddityRemote?.allowed ?? []),
  ).toEqual([]);
});

test('something that is not a device ID is refused, with the reason', async ({
  page,
}) => {
  await page.goto('/devices/');
  await page.getByLabel('Device ID').fill('not a device');
  await page.getByRole('button', { name: 'Add device' }).click();
  await expect(page.locator('main').getByRole('alert')).toContainText(
    'is not a device ID',
  );
  expect(
    await page.evaluate(() => window.__quiddityRemote?.allowed ?? []),
  ).toEqual([]);
  // What was typed is kept to correct.
  await expect(page.getByLabel('Device ID')).toHaveValue('not a device');
});

test('each other device says whether it is connected', async ({ page }) => {
  const laptop = 'a1'.repeat(32);
  const phone = 'b2'.repeat(32);
  await page.goto('/devices/');
  // The hook exists once the page has started and subscribed to the status.
  await expect(page.getByRole('button', { name: /^Sync:/ })).toBeVisible();
  await page.evaluate(
    ([laptop, phone]) => {
      window.__quiddityRemote!.listDevice(laptop!, 'Laptop');
      window.__quiddityRemote!.listDevice(phone!, 'Phone');
      window.__quiddityRemote!.setStatus('behind', {
        listed: 2,
        connected: [{ device: laptop!, ahead: true }],
      });
    },
    [laptop, phone],
  );
  const row = (name: string) =>
    page.getByRole('listitem').filter({ hasText: name });
  await expect(row('Laptop')).toContainText('connected, has more than this');
  await expect(row('Phone')).toContainText('not connected');
  // The start of the ID as Iroh's log lines write it.
  await expect(row('Phone')).toContainText('In Iroh’s own logs: b2b2b2b2b2');

  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('offline', { listed: 2 });
  });
  await expect(row('Laptop')).toContainText('not connected');
});
