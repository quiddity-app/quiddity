import { expect, test } from '@playwright/test';

import { DEFAULT_FORCES } from '../lib/graph-forces';
import { startLayout } from '../lib/layout-client';

import type { Frame, Problem } from '../lib/layout';

// The client on its own, in Node, with a worker that fails when the test says.

class FailingWorker {
  static last: FailingWorker | undefined;
  onerror: ((event: unknown) => void) | null = null;
  onmessage: unknown = null;
  constructor() {
    FailingWorker.last = this;
  }
  postMessage() {}
  terminate() {}
}

const cold = (): Problem => ({
  degree: [1, 1, 1],
  position: new Float64Array([0, 0, 100, 0, 200, 0]),
  held: new Uint8Array(3),
  ends: new Uint32Array([0, 1, 1, 2]),
  weak: new Uint8Array(2),
});

/** A client whose worker fails when the test says, and what it reports. */
const failing = async (
  body: (
    layout: ReturnType<typeof startLayout>,
    frames: Frame[],
    told: () => number,
  ) => Promise<void>,
) => {
  const before = (globalThis as { Worker?: unknown }).Worker;
  (globalThis as { Worker?: unknown }).Worker = FailingWorker;
  let layout: ReturnType<typeof startLayout> | undefined;
  try {
    const frames: Frame[] = [];
    let told = 0;
    layout = startLayout(
      (frame) => frames.push(frame),
      () => told++,
    );
    await body(layout, frames, () => told);
  } finally {
    layout?.close();
    (globalThis as { Worker?: unknown }).Worker = before;
  }
};

test('a worker that fails during a drag hands the drag, and the news, to the page', async () => {
  await failing(async (layout, frames, told) => {
    expect(layout.where()).toBe('worker');
    // Nothing to do, so nothing is said; then a drag begins.
    layout.send({ kind: 'set', generation: 1, problem: cold(), heat: 'cold' });
    layout.send({ kind: 'stir' });
    layout.send({ kind: 'grab', index: 1, x: 700, y: -300 });
    FailingWorker.last?.onerror?.({});
    expect(layout.where()).toBe('page');
    expect(told()).toBe(1);
    // The page is stirring, with the entity held where the pointer was.
    await expect.poll(() => frames.length).toBeGreaterThan(1);
    for (const f of frames) {
      expect([f.position[2], f.position[3]]).toEqual([700, -300]);
    }
  });
});

test('a grab for the problem before is not handed on with the one after', async () => {
  await failing(async (layout, frames) => {
    layout.send({ kind: 'set', generation: 1, problem: cold(), heat: 'cold' });
    layout.send({ kind: 'stir' });
    layout.send({ kind: 'grab', index: 1, x: 700, y: -300 });
    // The entities changed, so index 1 is not the entity that was grabbed.
    layout.send({ kind: 'set', generation: 2, problem: cold(), heat: 'cold' });
    FailingWorker.last?.onerror?.({});
    await expect.poll(() => frames.length).toBeGreaterThan(1);
    for (const f of frames) {
      expect([f.position[2], f.position[3]]).not.toEqual([700, -300]);
    }
  });
});

test('a worker error that arrives after the layout was closed starts nothing', async () => {
  await failing(async (layout, frames, told) => {
    layout.send({ kind: 'set', generation: 1, problem: cold(), heat: 'hot' });
    layout.close();
    FailingWorker.last?.onerror?.({});
    expect(layout.where()).toBe('worker');
    expect(told()).toBe(0);
    await new Promise((resolve) => setTimeout(resolve, 60));
    expect(frames).toEqual([]);
  });
});

test('weights changed after a cold problem still move the page when the worker fails', async () => {
  await failing(async (layout, frames) => {
    layout.send({ kind: 'set', generation: 1, problem: cold(), heat: 'cold' });
    layout.send({
      kind: 'tune',
      forces: { ...DEFAULT_FORCES, repulsion: 120 },
    });
    FailingWorker.last?.onerror?.({});
    await expect.poll(() => frames.length).toBeGreaterThan(1);
  });
});

test('weights given before a cold problem leave the page still when the worker fails', async () => {
  await failing(async (layout, frames) => {
    layout.send({
      kind: 'tune',
      forces: { ...DEFAULT_FORCES, repulsion: 120 },
    });
    layout.send({ kind: 'set', generation: 1, problem: cold(), heat: 'cold' });
    FailingWorker.last?.onerror?.({});
    await new Promise((resolve) => setTimeout(resolve, 80));
    expect(frames).toEqual([]);
  });
});
