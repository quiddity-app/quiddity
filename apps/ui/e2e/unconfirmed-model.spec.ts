import { expect, test } from '@playwright/test';

import { Unconfirmed, type Splice } from '../lib/unconfirmed';

/** A repeatable stream of numbers, so that a failing case can be run again. */
function numbers(seed: number) {
  let state = seed;
  return (below: number) => {
    state = (state * 48_271) % 2_147_483_647;
    return state % below;
  };
}

const spliced = (text: string, [pos, len, insert]: Splice) =>
  text.slice(0, pos) + insert + text.slice(pos + len);

test('the store, given what was typed, ends with the text on screen', () => {
  for (let seed = 1; seed <= 500; seed++) {
    const next = numbers(seed);
    let store = 'one [[two]]\nthree';
    const typing = new Unconfirmed(store);
    let typed = 0;
    for (let step = 0; step < 8; step++) {
      // Each side writes its own letter, to be counted afterwards.
      if (next(3) === 0) {
        const at = next(store.length + 1);
        const gone = Math.min(next(3), store.length - at);
        const kept = store.slice(at, at + gone).replaceAll(/[^Y]/g, '');
        store = spliced(store, [at, gone, `${kept}Z`]);
        typing.rebase(store);
      } else {
        const at = next(typing.text.length + 1);
        typing.type(at, 0, 'Y');
        typed += 1;
      }
    }
    const shown = typing.text;
    let sent = store;
    for (const splice of typing.splices()) {
      sent = spliced(sent, splice);
    }
    expect(sent, `seed ${seed}`).toBe(shown);
    expect(shown.split('Y').length - 1, `seed ${seed}`).toBe(typed);
  }
});
