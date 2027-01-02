import { editBlock, expect, openEntity, test } from './fixtures';

const states = [
  ['alone', 'No other devices to sync with'],
  ['connecting', 'Connecting to other devices'],
  ['offline', 'Not connected to any other device'],
  ['refused', "Can't sync with another device"],
  ['behind', 'Connected, but out of date'],
  ['synced', 'Connected and up to date'],
  ['present', 'Another device is here'],
] as const;

test('the sync indicator sits left of search, and starts with nobody to sync with', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toHaveAttribute('data-state', 'alone');
  await expect(indicator).toHaveAccessibleName(
    'Sync: No other devices to sync with',
  );

  const here = await indicator.boundingBox();
  const search = await page
    .getByRole('button', { name: /^Search/ })
    .boundingBox();
  expect(here!.x + here!.width).toBeLessThanOrEqual(search!.x);
});

test('it shows each state the shell can report', async ({ page }) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  for (const [state, label] of states) {
    await page.evaluate((state) => {
      window.__quiddityRemote!.setStatus(state);
    }, state);
    await expect(indicator).toHaveAttribute('data-state', state);
    await expect(indicator).toHaveAccessibleName(`Sync: ${label}`);
  }
});

test('each state has a colour of its own, except that connecting is as behind', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  const colours = new Map<string, string>();
  for (const [state] of states) {
    await page.evaluate((state) => {
      window.__quiddityRemote!.setStatus(state);
    }, state);
    await expect(indicator).toHaveAttribute('data-state', state);
    colours.set(
      state,
      await indicator
        .locator('span')
        .evaluate((dot) => getComputedStyle(dot).backgroundColor),
    );
  }
  // Both are yellow: not there yet, which the label says more exactly.
  expect(colours.get('connecting')).toBe(colours.get('behind'));
  colours.delete('connecting');
  expect(new Set(colours.values()).size).toBe(colours.size);
});

test('a refusal says which device and what to do about it', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('refused', {
      refused: [{ device: 'a-stranded-device-id', reason: 'behind' }],
    });
  });
  await indicator.click();
  const details = page.getByRole('dialog', { name: 'Sync details' });
  await expect(details).toContainText('a-stranded-d…');
  await expect(details).toContainText('start again from another device');
});

test('a device that has not been let in says it is waiting, and asks again from the Devices page', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('refused', {
      refused: [{ device: 'a-desktop-device-id', reason: 'not-listed' }],
    });
  });
  await expect(indicator).toHaveAccessibleName('Sync: Waiting to be let in');
  await indicator.click();
  const details = page.getByRole('dialog', { name: 'Sync details' });
  await expect(details).toContainText("hasn't let this one in yet");

  const retries = () =>
    page.evaluate(() => window.__quiddityRemote?.refusedRetries);
  expect(await retries()).toBe(0);
  await details.getByRole('link', { name: /Devices/ }).click();
  await expect.poll(retries).toBeGreaterThan(0);
});

test('a device left behind can start again from the other, and is told what came of it', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('refused', {
      refused: [
        { device: 'one-that-kept-going', reason: 'behind' },
        { device: 'one-behind-this', reason: 'peer-behind' },
      ],
    });
    window.__quiddityRemote!.rejoin = 'timed out making the connection';
  });
  await indicator.click();
  // Only from the device that is ahead: the other is the one to start again.
  const start = page.getByRole('button', { name: 'Start again from this' });
  await expect(start).toHaveCount(1);
  await start.click();
  const ask = page.getByRole('dialog', { name: 'Start again from the other' });
  await expect(ask).toContainText('can’t be carried over');

  // It couldn't: nothing has changed, and it can be tried again.
  await ask.getByRole('button', { name: 'Start again' }).click();
  await expect(ask).toContainText(
    'Nothing was changed: timed out making the connection',
  );
  await page.evaluate(() => {
    window.__quiddityRemote!.rejoin = {
      made: 2,
      merged: 1,
      unplaced: 0,
      uncertain: true,
      copy: '/copies/Quiddity',
    };
  });
  await ask.getByRole('button', { name: 'Start again' }).click();
  const done = page.getByRole('dialog', { name: 'Started again' });
  await expect(done).toContainText('2 blocks made here were added to it.');
  await expect(done).toContainText('Text in 1 block had changed');
  await expect(done).toContainText('may be missing');
  await expect(done).toContainText('/copies/Quiddity');
  expect(
    await page.evaluate(() => window.__quiddityRemote!.graphRequests),
  ).toEqual(['rejoin:one-that-kept-going', 'rejoin:one-that-kept-going']);

  // The page holds the old graph, so going on loads it again.
  await done.getByRole('button', { name: 'Continue' }).click();
  await expect(done).toBeHidden();
  await expect
    .poll(() =>
      page.evaluate(() => window.__quiddityRemote?.graphRequests.length),
    )
    .toBe(0);
});

test('pressing it shows the details, and a way to the Devices page', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toHaveAttribute('aria-expanded', 'false');
  await indicator.click();
  await expect(indicator).toHaveAttribute('aria-expanded', 'true');

  const details = page.getByRole('dialog', { name: 'Sync details' });
  await expect(details).toContainText('No other devices to sync with');
  await expect(details.getByText('Connected', { exact: true })).toBeVisible();

  await details.getByRole('link', { name: 'Devices' }).click();
  await expect(
    page.getByRole('heading', { name: 'Devices', level: 1 }),
  ).toBeVisible();
  await expect(details).toBeHidden();
});

test('the details name who is connected and what is held back', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('behind', {
      listed: 3,
      connected: [{ device: 'a'.repeat(64), ahead: true }],
      held: 2,
      watching: 1,
    });
  });
  await indicator.click();
  const details = page.getByRole('dialog', { name: 'Sync details' });
  const value = (term: string) =>
    details
      .getByText(term, { exact: true })
      .locator('xpath=following-sibling::dd[1]');
  await expect(value('Connected')).toContainText('qdi_eT9vAd5R…');
  await expect(value('Connected')).toContainText('has more than this');
  await expect(value('Connected').locator('code')).toHaveAttribute(
    'title',
    'qdi_eT9vAd5ROvi0mE12WBgNgW5YtVPWUXGnRMU3uGcl1sg2yik2L',
  );
  await expect(value('Listed')).toHaveText('3');
  await expect(value('Typing held back')).toHaveText('2');
  await expect(value('Here now')).toHaveText('1');

  // It keeps up while it is open.
  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('synced', { listed: 3 });
  });
  await expect(value('Connected')).toHaveText('None');
  await expect(details).toContainText('Connected and up to date');
});

test('the details lead with device names, and say who is expected but not connected', async ({
  page,
}) => {
  const laptop = 'a1'.repeat(32);
  const phone = 'b2'.repeat(32);
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toBeVisible();
  await page.evaluate(
    ([laptop, phone]) => {
      window.__quiddityRemote!.listDevice(laptop!, 'Laptop');
      window.__quiddityRemote!.listDevice(phone!, 'Phone');
      window.__quiddityRemote!.setStatus('synced', {
        listed: 2,
        connected: [{ device: laptop!, ahead: false }],
      });
    },
    [laptop, phone],
  );
  await indicator.click();
  const details = page.getByRole('dialog', { name: 'Sync details' });
  const value = (term: string) =>
    details
      .getByText(term, { exact: true })
      .locator('xpath=following-sibling::dd[1]');
  await expect(value('Connected')).toContainText('Laptop');
  await expect(value('Connected')).toContainText('qdi_cKJyLN9t…');
  await expect(value('Connected')).not.toContainText('Phone');
  await expect(value('Not connected')).toContainText('Phone');
  await expect(value('Not connected')).not.toContainText('Laptop');
});

test('Escape and a press elsewhere close the details', async ({ page }) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  const details = page.getByRole('dialog', { name: 'Sync details' });
  await indicator.click();
  await expect(details).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(details).toBeHidden();
  await expect(indicator).toBeFocused();

  await indicator.click();
  await expect(details).toBeVisible();
  await page.getByRole('heading', { level: 1 }).first().click({ force: true });
  await expect(details).toBeHidden();
});

test('a save that failed outranks the connection, and says why', async ({
  page,
}) => {
  await page.goto('/');
  const indicator = page.getByRole('button', { name: /^Sync:/ });
  await expect(indicator).toHaveAttribute('data-saving', 'ok');

  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('synced', {
      saveProblem: 'database is locked',
    });
  });
  await expect(indicator).toHaveAttribute('data-saving', 'failed');
  await expect(indicator).toHaveAccessibleName(
    "Sync: Couldn't save changes on this device",
  );
  // It is still connected and up to date, which is what made it misleading.
  await expect(indicator).toHaveAttribute('data-state', 'synced');
  await indicator.click();
  await expect(
    page.getByRole('dialog', { name: 'Sync details' }),
  ).toContainText('Failed: database is locked');

  await page.evaluate(() => {
    window.__quiddityRemote!.setStatus('synced');
  });
  await expect(indicator).toHaveAttribute('data-saving', 'ok');
  await expect(indicator).toHaveAccessibleName(
    'Sync: Connected and up to date',
  );
});

test.describe('edits the shell never gets', () => {
  test.use({ allowedErrors: [/Couldn't save to the shell/] });

  test('a push that fails turns the cloud red, and says so until one gets through', async ({
    page,
  }) => {
    await openEntity(page, 'Loro');
    const indicator = page.getByRole('button', { name: /^Sync:/ });
    await expect(indicator).toHaveAttribute('data-sending', 'ok');

    // The shell's own state stays "alone", as it would: it hears nothing.
    await page.evaluate(() => {
      window.__quiddityRemote!.pushFailure = 'the shell went away';
    });
    await editBlock(
      page,
      'A CRDT library. Documents are movable trees of text.',
    );
    await page.keyboard.press('End');
    await page.keyboard.type(' More.');
    await expect(indicator).toHaveAttribute('data-sending', 'failed');
    await expect(indicator).toHaveAttribute('data-state', 'alone');
    await expect(indicator).toHaveAccessibleName(
      "Sync: Changes aren't reaching this device's app",
    );
    await indicator.click();
    await expect(
      page.getByRole('dialog', { name: 'Sync details' }),
    ).toContainText('the shell went away');

    // It retries by itself, so the cloud recovers once a push is let through.
    await page.evaluate(() => {
      window.__quiddityRemote!.pushFailure = null;
    });
    await expect(indicator).toHaveAttribute('data-sending', 'ok', {
      timeout: 10_000,
    });
  });
});
