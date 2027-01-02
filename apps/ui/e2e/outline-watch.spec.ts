import { readFileSync } from 'node:fs';

import { Graph, type Backend } from '../lib/graph';
import { initSync, Replica } from '../lib/wasm/quiddity_wasm';

import { expect, test } from './fixtures';

import type { Block, Entity } from '../lib/model';

// The page's graph over a real replica, run here without a browser.

test.beforeAll(() => {
  initSync({
    module: readFileSync(
      new URL('../lib/wasm/quiddity_wasm_bg.wasm', import.meta.url),
    ),
  });
});

/** A graph with one entity holding these blocks, and what a watcher of its
 * outline has been told. */
async function watched(...texts: string[]) {
  const replica = Replica.empty();
  const entity = replica.createEntity('Page');
  const ids = texts.map((text, i) => replica.createBlock(entity, i, text));
  const graph = new Graph(
    replica,
    { push: () => Promise.resolve() } as unknown as Backend,
    new Set(),
  );
  const told: string[] = [];
  let drawn: string[] = [];
  const stop = graph.watchOutline(entity, (answer) => {
    if ('value' in answer) {
      told.push(shown(answer.value.blocks));
      drawn = answer.value.blocks.map((block) => block.id);
    }
  });
  await expect.poll(() => told.length).toBeGreaterThan(0);
  const stored = () => shown((replica.entity(entity) as Entity).blocks);
  const drawnIds = () => drawn;
  return { graph, ids, drawnIds, told, stored, stop };
}

/** The outline's texts, without the empty block a new entity starts with. */
const shown = (blocks: Block[]): string =>
  blocks
    .filter((block) => block.text !== '' || block.children.length > 0)
    .map(
      (block) =>
        block.text +
        (block.children.length > 0 ? `[${shown(block.children)}]` : ''),
    )
    .join('|');

/** Every outline told after an edit shows it, before and after the store has
 * answered. */
async function stays(
  page: Awaited<ReturnType<typeof watched>>,
  edit: () => void,
  expected: string,
) {
  const before = page.told.length;
  edit();
  await expect.poll(page.stored).toBe(expected);
  // Long enough for the store to have been asked again and have answered.
  await new Promise((done) => setTimeout(done, 50));
  expect(page.told.length).toBeGreaterThan(before);
  expect([...new Set(page.told.slice(before))]).toEqual([expected]);
}

test('a split stays drawn until the answer includes it', async () => {
  const page = await watched('onetwo', 'after');
  await stays(page, () => page.graph.split(page.ids[0]!, 3), 'one|two|after');
  page.stop();
});

test('a merge, a move and a delete stay drawn', async () => {
  const page = await watched('a', 'b', 'c');
  const [, b, c] = page.ids as [string, string, string];
  const entity = page.graph.entities()[0]!.id;
  await stays(page, () => page.graph.move('indent', [b], entity), 'a[b]|c');
  await stays(page, () => page.graph.deleteBlocks([b]), 'a|c');
  await stays(page, () => page.graph.mergeIntoPrevious(c, entity), 'ac');
  page.stop();
});

test('an added block is drawn at once, and stays', async () => {
  const page = await watched('a');
  const entity = page.graph.entities()[0]!.id;
  const before = page.told.length;
  const id = page.graph.createBlock(entity, 0, '');
  // Told before the store has been asked again.
  expect(page.told).toHaveLength(before + 1);
  expect(page.drawnIds()[0]).toBe(id);
  await new Promise((done) => setTimeout(done, 50));
  expect(page.drawnIds().filter((drawn) => drawn === id)).toHaveLength(1);
  page.stop();
});

test('a paste is drawn with the next answer', async () => {
  const page = await watched('a');
  const before = page.told.length;
  page.graph.pasteBlocks(page.ids[0]!, '- b');
  expect(page.told).toHaveLength(before);
  await expect.poll(() => page.told.at(-1)).toBe('a|b');
  page.stop();
});

test('typing is drawn when it pauses, not at each keystroke', async () => {
  const page = await watched('a', 'b');
  const before = page.told.length;
  page.graph.spliceText(page.ids[0]!, 1, 0, 'bc');
  await expect.poll(page.stored).toBe('abc|b');
  expect(page.told).toHaveLength(before);
  await expect.poll(() => page.told.at(-1)).toBe('abc|b');
  expect([...new Set(page.told.slice(before))]).toEqual(['abc|b']);
  page.stop();
});
