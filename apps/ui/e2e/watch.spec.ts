import { expect, test } from '@playwright/test';

import { Watches, type Answer, type Query } from '../lib/watch';

// No page needed: this is `Watches` on its own, in Node, over a made-up store
// that answers only when told to.

const QUERY: Query = { read: 'favourites' };

function store() {
  const now = { revision: 0, edits: 0, value: ['a'] };
  const waiting: (() => void)[] = [];
  let asked = 0;
  const watches = new Watches(
    () =>
      new Promise((resolve) => {
        asked += 1;
        waiting.push(() => resolve({ ...now }));
      }),
  );
  return {
    now,
    watches,
    asked: () => asked,
    /** Answers what has been asked, and lets whatever follows happen. */
    async answer() {
      for (const resolve of waiting.splice(0)) {
        resolve();
      }
      await settled();
    },
  };
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 5));

test('a watcher hears each new value, and not one it has', async () => {
  const { now, watches, answer } = store();
  const heard: Answer<unknown>[] = [];
  watches.watch(QUERY, (a) => heard.push(a));
  await answer();
  expect(heard).toEqual([{ revision: 0, edits: 0, value: now.value }]);

  now.revision = 1;
  watches.changed();
  await settled();
  await answer();
  expect(heard).toHaveLength(1);

  now.revision = 2;
  now.value = ['b'];
  watches.changed();
  await settled();
  await answer();
  expect(heard.at(-1)).toEqual({ revision: 2, edits: 0, value: ['b'] });
});

test('an edit the answer has come to include is news', async () => {
  const { now, watches, answer } = store();
  const heard: number[] = [];
  watches.watch(QUERY, (a) => heard.push(a.edits));
  await answer();

  now.revision = 1;
  now.edits = 3;
  watches.changed();
  await settled();
  await answer();
  expect(heard).toEqual([0, 3]);
});

test('a question is out once at a time, and asked again if overtaken', async () => {
  const { now, watches, asked, answer } = store();
  const heard: unknown[] = [];
  watches.watch(QUERY, (a) => heard.push('value' in a && a.value));
  for (let i = 0; i < 3; i += 1) {
    watches.changed();
    await settled();
  }
  expect(asked()).toBe(1);

  await answer();
  expect(asked()).toBe(2);
  now.value = ['b'];
  await answer();
  expect(asked()).toBe(2);
  expect(heard).toEqual([['a'], ['b']]);
});

test('watchers of one thing share it, and the last to leave ends it', async () => {
  const { watches, asked, answer } = store();
  let first = 0;
  let second = 0;
  const leaveFirst = watches.watch(QUERY, () => (first += 1));
  await answer();
  const leaveSecond = watches.watch(QUERY, () => (second += 1));
  await settled();
  expect([asked(), first, second]).toEqual([1, 1, 1]);

  leaveFirst();
  leaveSecond();
  watches.changed();
  await settled();
  expect(asked()).toBe(1);
});
