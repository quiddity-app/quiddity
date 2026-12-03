import { expect, test } from '@playwright/test';

import { parseMenuCommand } from '../lib/menu';
import { channelFor, type Channel } from '../lib/update-channel';
import { NOTE_MS, Updates, type Invoke } from '../lib/updates';

const found = { version: '1.2.3', notes: null };

/** A shell that answers each command from `answers`, and records what it was asked. */
function shell(answers: Record<string, unknown>) {
  const asked: string[] = [];
  const channels: unknown[] = [];
  const invoke: Invoke = (command, args) => {
    asked.push(command);
    if (command === 'check_for_update') {
      channels.push(args?.channel);
    }
    const answer = answers[command];
    return answer instanceof Error
      ? Promise.reject(answer)
      : Promise.resolve(answer as never);
  };
  return { asked, channels, invoke };
}

/** The channel a test's user has chosen, which a test can change. */
function chosen(channel: Channel) {
  const choice = { channel };
  return { choice, read: () => Promise.resolve(choice.channel) };
}

test('a manual check that finds nothing says so, then goes quiet', async () => {
  const { invoke } = shell({
    updates_supported: true,
    check_for_update: null,
  });
  const updates = new Updates(invoke, () => true, chosen('stable').read);
  await updates.check(true);
  expect(updates.get()).toEqual({
    supported: true,
    update: null,
    status: 'current',
  });
  await new Promise((done) => setTimeout(done, NOTE_MS + 100));
  expect(updates.get().status).toBe('idle');
});

test('the check made when the app opens is quiet about nothing and failure', async () => {
  const quiet = new Updates(
    shell({ updates_supported: true, check_for_update: null }).invoke,
    () => true,
    chosen('stable').read,
  );
  await quiet.check(false);
  expect(quiet.get().status).toBe('idle');

  const failing = new Updates(
    shell({ updates_supported: true, check_for_update: new Error('offline') })
      .invoke,
    () => true,
    chosen('stable').read,
  );
  await failing.check(false);
  expect(failing.get().status).toBe('idle');
});

test('a manual check that fails says so', async () => {
  const updates = new Updates(
    shell({ updates_supported: true, check_for_update: new Error('offline') })
      .invoke,
    () => true,
    chosen('stable').read,
  );
  await updates.check(true);
  expect(updates.get().status).toBe('failed');
});

test('an update that is found is kept, and a later check that finds none drops it', async () => {
  const answers: Record<string, unknown> = {
    updates_supported: true,
    check_for_update: found,
  };
  const updates = new Updates(
    shell(answers).invoke,
    () => true,
    chosen('stable').read,
  );
  await updates.check(true);
  expect(updates.get()).toMatchObject({ update: found, status: 'idle' });
  answers.check_for_update = null;
  await updates.check(true);
  expect(updates.get().update).toBeNull();
});

test('a check under way is joined, not repeated', async () => {
  const { asked, invoke } = shell({
    updates_supported: true,
    check_for_update: null,
  });
  const updates = new Updates(invoke, () => true, chosen('stable').read);
  await Promise.all([updates.check(true), updates.check(true)]);
  expect(asked.filter((c) => c === 'check_for_update')).toHaveLength(1);
});

test('where the app cannot update, nothing is offered', async () => {
  const phone = shell({ updates_supported: false });
  const updates = new Updates(phone.invoke, () => true, chosen('stable').read);
  await updates.check(true);
  expect(updates.get()).toEqual({
    supported: false,
    update: null,
    status: 'idle',
  });
  expect(phone.asked).toEqual(['updates_supported']);

  const browser = shell({});
  await new Updates(browser.invoke, () => false, chosen('stable').read).check(
    true,
  );
  expect(browser.asked).toEqual([]);
});

test('a check says which channel to look at', async () => {
  const { choice, read } = chosen('unstable');
  const { channels, invoke } = shell({
    updates_supported: true,
    check_for_update: null,
  });
  const updates = new Updates(invoke, () => true, read);
  await updates.check(false);
  choice.channel = 'stable';
  await updates.check(false);
  expect(channels).toEqual(['unstable', 'stable']);
});

test('changing channel forgets what the old one found and looks again', async () => {
  const { choice, read } = chosen('unstable');
  const answers: Record<string, unknown> = {
    updates_supported: true,
    check_for_update: found,
  };
  const { channels, invoke } = shell(answers);
  const updates = new Updates(invoke, () => true, read);
  await updates.check(false);
  expect(updates.get().update).toEqual(found);

  // Even if looking on the new channel fails, the old one's find must go: it
  // would be installed from a channel the user has left.
  choice.channel = 'stable';
  answers.check_for_update = new Error('no stable release yet');
  await updates.channelChanged();
  expect(updates.get().update).toBeNull();
  expect(channels).toEqual(['unstable', 'stable']);
});

test('a change of channel waits for a check already asking the old one', async () => {
  const { choice, read } = chosen('unstable');
  const asked: unknown[] = [];
  let release = () => {};
  const gate = new Promise<void>((done) => {
    release = done;
  });
  const invoke: Invoke = async (command, args) => {
    if (command === 'updates_supported') {
      return true as never;
    }
    asked.push(args?.channel);
    if (asked.length === 1) {
      await gate;
    }
    return found as never;
  };
  const updates = new Updates(invoke, () => true, read);
  const under = updates.check(false);
  while (asked.length === 0) {
    await new Promise((done) => setTimeout(done, 0));
  }
  choice.channel = 'stable';
  const changed = updates.channelChanged();
  // Nothing has asked the new channel while the old one's check is open.
  await new Promise((done) => setTimeout(done, 20));
  expect(asked).toEqual(['unstable']);
  release();
  await Promise.all([under, changed]);
  expect(asked).toEqual(['unstable', 'stable']);
});

test('someone on a pre-release follows the unstable channel until they choose', () => {
  expect(channelFor('0.1.0-alpha.8')).toBe('unstable');
  expect(channelFor('1.2.3-rc.1')).toBe('unstable');
  expect(channelFor('1.2.3')).toBe('stable');
  expect(channelFor(null)).toBe('stable');
});

test('the menu can ask for the About page', () => {
  expect(parseMenuCommand('about')).toEqual({ kind: 'go', path: '/about/' });
  expect(parseMenuCommand('go:/about/')).toBeNull();
});

test('the menu can ask for Settings, as Preferences', () => {
  expect(parseMenuCommand('preferences')).toEqual({
    kind: 'go',
    path: '/settings/',
  });
  expect(parseMenuCommand('preference')).toBeNull();
});

test('the menu can ask for a check', () => {
  expect(parseMenuCommand('check-for-updates')).toEqual({
    kind: 'check-for-updates',
  });
  expect(parseMenuCommand('check-for-update')).toBeNull();
});
