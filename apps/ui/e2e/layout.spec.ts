import { expect, test } from '@playwright/test';

import { DEFAULT_FORCES, type Forces } from '../lib/graph-forces';
import { Layout, type Frame, type Problem } from '../lib/layout';

// No page needed: this is the layout on its own, in Node, where d3's timer
// runs on `setTimeout` as it does in a worker.

/** A chain of `count` entities, each linked to the next, in a line far wider
 * than the springs want, so that there is something for the layout to do. */
const chain = (count: number, held: number[] = []): Problem => {
  const position = new Float64Array(2 * count);
  for (let i = 0; i < count; i++) {
    position[2 * i] = i * 400;
    position[2 * i + 1] = (i % 2) * 7;
  }
  const flags = new Uint8Array(count);
  for (const i of held) {
    flags[i] = 1;
  }
  const links = count - 1;
  const ends = new Uint32Array(2 * links);
  for (let j = 0; j < links; j++) {
    ends[2 * j] = j;
    ends[2 * j + 1] = j + 1;
  }
  return {
    degree: Array.from({ length: count }, (_, i) =>
      i === 0 || i === count - 1 ? 1 : 2,
    ),
    position,
    held: flags,
    ends,
    weak: new Uint8Array(links),
  };
};

/** Runs a layout and says what it reported, up to and including the frame
 * that ends it. */
const run = async (
  problem: Problem,
  generation = 1,
): Promise<{ frames: Frame[]; layout: Layout }> => {
  const frames: Frame[] = [];
  let finish: () => void = () => {};
  const done = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const layout = new Layout((frame) => {
    frames.push(frame);
    if (frame.state === 'done') {
      finish();
    }
  });
  layout.set(generation, problem, 'hot');
  await done;
  return { frames, layout };
};

const distance = (p: Float64Array, a: number, b: number) =>
  Math.hypot(
    (p[2 * a] ?? 0) - (p[2 * b] ?? 0),
    (p[2 * a + 1] ?? 0) - (p[2 * b + 1] ?? 0),
  );

test('a layout runs until it has found its shape, and says so once', async () => {
  const { frames } = await run(chain(12));
  const last = frames.at(-1);
  expect(last?.state).toBe('done');
  expect(frames.filter((f) => f.state === 'done')).toHaveLength(1);
  expect(frames.length).toBeGreaterThan(10);
  for (const f of frames) {
    expect(f.position).toHaveLength(24);
    expect([...f.position].every((v) => Number.isFinite(v))).toBe(true);
  }
});

test('linked entities are drawn together', async () => {
  const problem = chain(8);
  const before = distance(problem.position, 0, 1);
  const { frames } = await run(problem);
  const after = frames.at(-1)?.position ?? new Float64Array();
  for (let i = 0; i < 7; i++) {
    expect(distance(after, i, i + 1)).toBeLessThan(before / 2);
  }
});

test('an entity that is held stays where it was put until the end', async () => {
  const { frames } = await run(chain(6, [0, 3]));
  for (const f of frames.filter((f) => f.state === 'running')) {
    expect([f.position[0], f.position[1]]).toEqual([0, 0]);
    expect([f.position[6], f.position[7]]).toEqual([1200, 7]);
  }
  // Let go at the end, and the layout may use them.
  expect(frames.at(-1)?.state).toBe('done');
});

test('a frame says which problem it is for', async () => {
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.set(7, chain(4), 'hot');
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.set(8, chain(5), 'hot');
  const seen = frames.length;
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.stop();
  expect(seen).toBeGreaterThan(0);
  expect(frames.slice(0, seen).every((f) => f.generation === 7)).toBe(true);
  const later = frames.slice(seen);
  expect(later.length).toBeGreaterThan(0);
  expect(
    later.every((f) => f.generation === 8 && f.position.length === 10),
  ).toBe(true);
});

test('a cold problem leaves everything still and says nothing', async () => {
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.set(1, chain(5), 'cold');
  await new Promise((resolve) => setTimeout(resolve, 80));
  expect(frames).toEqual([]);
});

test('a dragged entity is held where the pointer has it, and stirring lets the rest go', async () => {
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.set(1, chain(5, [0, 1, 2, 3, 4]), 'hot');
  layout.stir();
  layout.grab(2, 900, -300);
  await new Promise((resolve) => setTimeout(resolve, 80));
  layout.stop();
  expect(frames.length).toBeGreaterThan(2);
  for (const f of frames) {
    expect([f.position[4], f.position[5]]).toEqual([900, -300]);
  }
  // Everything else was let go, and moves.
  expect(frames.at(-1)?.position[0]).not.toBe(0);
});

test('letting go of a dragged entity lets the layout have it again', async () => {
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.set(1, chain(3), 'hot');
  layout.stir();
  layout.grab(1, 5000, 5000);
  await new Promise((resolve) => setTimeout(resolve, 40));
  layout.drop(1);
  layout.cool();
  const seen = frames.length;
  await new Promise((resolve) => setTimeout(resolve, 120));
  layout.stop();
  const p = frames.at(-1)?.position ?? new Float64Array();
  expect(frames.length).toBeGreaterThan(seen);
  expect(distance(p, 1, 0)).toBeLessThan(2000);
});

test('a command naming something that is not an entity changes nothing', () => {
  const layout = new Layout(() => {});
  layout.set(1, chain(3), 'cold');
  // What a message could carry, whatever the types say.
  for (const index of ['__proto__', 'constructor', -1, 1.5, 3, Number.NaN]) {
    layout.grab(index as number, 1, 2);
    layout.drop(index as number);
  }
  // `bodies['__proto__']` is `Array.prototype`, and a grab sets `fx` on it.
  expect(([] as unknown as { fx?: number }).fx).toBeUndefined();
  expect(layout.size).toBe(3);
});

/** How far apart the ends of a chain end up under `tune`, which is given
 * before the layout starts, and again once it has settled. */
const spread = async (tune: Partial<Forces>): Promise<number> => {
  let positions: Float64Array = new Float64Array();
  let settled = 0;
  let finish: () => void = () => {};
  const layout = new Layout((frame) => {
    positions = frame.position;
    if (frame.state === 'done') {
      settled += 1;
      finish();
    }
  });
  const done = () =>
    new Promise<void>((resolve) => {
      finish = resolve;
    });
  const first = done();
  layout.set(1, chain(8), 'hot');
  await first;
  const second = done();
  layout.tune({ ...DEFAULT_FORCES, ...tune });
  await second;
  expect(settled).toBe(2);
  return distance(positions, 0, 7);
};

test('tuned weights set a settled layout moving again, and change where it settles', async () => {
  const normal = await spread({});
  const pushed = await spread({ repulsion: 200, linkStrength: 0.2 });
  expect(pushed).toBeGreaterThan(normal * 1.2);
});
