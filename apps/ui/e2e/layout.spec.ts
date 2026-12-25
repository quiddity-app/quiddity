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
  for (const index of ['__proto__', 'constructor', -1, 1.5, 3, NaN]) {
    layout.grab(index as number, 1, 2);
    layout.drop(index as number);
  }
  // `bodies['__proto__']` is `Array.prototype`, and a grab sets `fx` on it.
  // What a write through `__proto__` would have left on every array.
  // eslint-disable-next-line unicorn/no-nonstandard-builtin-properties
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

/** How far the direction from entity 2 to entity 5 in `p` has turned from the
 * one in `from`, as the sine of the angle: the line may slide sideways, but
 * must not rotate. */
const unturned = (p: Float64Array, from: Float64Array) => {
  const ax = (p[10] ?? 0) - (p[4] ?? 0);
  const ay = (p[11] ?? 0) - (p[5] ?? 0);
  const bx = (from[10] ?? 0) - (from[4] ?? 0);
  const by = (from[11] ?? 0) - (from[5] ?? 0);
  return (
    Math.abs(ax * by - ay * bx) / (Math.hypot(ax, ay) * Math.hypot(bx, by))
  );
};

/** The weights with the two busiest entities held to a line. */
const pinned = { ...DEFAULT_FORCES, hubPin: 'pinned' } as const;

/** A chain in which entities 2 and 5 are the busiest, and, if `placed`, start
 * a long way apart on a sloping line. */
const pairProblem = ({ placed = true } = {}): Problem => {
  const problem = chain(8);
  problem.degree[2] = 5;
  problem.degree[5] = 4;
  if (placed) {
    problem.position.set([800, 100], 4);
    problem.position.set([2000, 400], 10);
  }
  return problem;
};

/** How far entity `i` is from the line through entities `a` and `b` as they
 * are in `from`. */
const offLine = (
  p: Float64Array,
  from: Float64Array,
  a: number,
  b: number,
  i: number,
) => {
  const dx = (from[2 * b] ?? 0) - (from[2 * a] ?? 0);
  const dy = (from[2 * b + 1] ?? 0) - (from[2 * a + 1] ?? 0);
  const x = (p[2 * i] ?? 0) - (from[2 * a] ?? 0);
  const y = (p[2 * i + 1] ?? 0) - (from[2 * a + 1] ?? 0);
  return Math.abs(x * dy - y * dx) / Math.hypot(dx, dy);
};

test('the two busiest entities, already placed, are held to the line they are on, and free along it', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.tune(pinned);
  // Already placed, so the line is taken from where they are.
  layout.set(1, problem, 'cold');
  layout.tune(pinned);
  await new Promise((resolve) => setTimeout(resolve, 150));
  layout.stop();
  expect(frames.length).toBeGreaterThan(3);
  for (const f of frames) {
    expect(unturned(f.position, start)).toBeLessThan(1e-6);
  }
  const first = frames[0]?.position ?? new Float64Array();
  const last = frames.at(-1)?.position ?? new Float64Array();
  expect(distance(last, 2, 5)).not.toBeCloseTo(distance(first, 2, 5), 0);
  // Something not pinned leaves the line.
  expect(offLine(last, start, 2, 5, 0)).toBeGreaterThan(1);
});

test('ticking it later takes the line the two are on then, and a weight change keeps it', async () => {
  const problem = pairProblem({ placed: false });
  let positions: Float64Array = new Float64Array();
  const layout = new Layout((frame) => {
    positions = frame.position;
  });
  layout.set(1, problem, 'hot');
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.tune({ ...DEFAULT_FORCES });
  const at = new Float64Array(positions);
  layout.tune({ ...DEFAULT_FORCES, hubPin: 'pinned' });
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.tune({ ...DEFAULT_FORCES, hubPin: 'pinned', repulsion: 80 });
  await new Promise((resolve) => setTimeout(resolve, 100));
  layout.stop();
  expect(unturned(positions, at)).toBeLessThan(1e-3);
});

test('with the pin off, the busiest entities leave their starting line', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
  const frames: Frame[] = [];
  const layout = new Layout((frame) => frames.push(frame));
  layout.set(1, problem, 'hot');
  await new Promise((resolve) => setTimeout(resolve, 100));
  layout.stop();
  const last = frames.at(-1)?.position ?? new Float64Array();
  expect(
    offLine(last, start, 2, 5, 2) + offLine(last, start, 2, 5, 5),
  ).toBeGreaterThan(1);
});

test('a layout that is still finding its shape is pinned to the line it settles on', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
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
  layout.tune(pinned);
  layout.set(1, problem, 'hot');
  await done;
  const settled = frames.at(-1)?.position ?? new Float64Array();
  // Not held to where they started, which they were not placed.
  expect(offLine(settled, start, 2, 5, 2)).toBeGreaterThan(1);
  // But held to where they ended up.
  layout.tune({ ...pinned, repulsion: 80 });
  await new Promise((resolve) => setTimeout(resolve, 150));
  layout.stop();
  const later = frames.at(-1)?.position ?? new Float64Array();
  expect(later).not.toEqual(settled);
  expect(unturned(later, settled)).toBeLessThan(1e-3);
});

test('a new problem keeps the line the two were held to, even if one is off it', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
  let positions: Float64Array = new Float64Array();
  const layout = new Layout((frame) => {
    positions = frame.position;
  });
  layout.tune(pinned);
  layout.set(1, problem, 'cold');
  // What the page sends while an entity is being dragged off the line.
  const dragged: Problem = {
    ...problem,
    position: new Float64Array(problem.position),
  };
  dragged.position.set([2000, 900], 10);
  layout.set(2, dragged, 'cold');
  layout.tune(pinned);
  await new Promise((resolve) => setTimeout(resolve, 100));
  layout.stop();
  expect(unturned(positions, start)).toBeLessThan(1e-3);
});

test('a pinned entity that is dragged is not pulled back, and the two are held to a new line once the layout settles', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
  const frames: Frame[] = [];
  let finish: () => void = () => {};
  const layout = new Layout((frame) => {
    frames.push(frame);
    if (frame.state === 'done') {
      finish();
    }
  });
  layout.tune(pinned);
  layout.set(1, problem, 'cold');
  layout.stir();
  layout.grab(2, 800, 1500);
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.drop(2);
  const done = new Promise<void>((resolve) => {
    finish = resolve;
  });
  layout.cool();
  await done;
  const settled = frames.at(-1)?.position ?? new Float64Array();
  // Not snapped back to where the line was.
  expect(offLine(settled, start, 2, 5, 2)).toBeGreaterThan(100);
  // But held to the line it settled on.
  layout.tune({ ...pinned, repulsion: 80 });
  await new Promise((resolve) => setTimeout(resolve, 150));
  layout.stop();
  const later = frames.at(-1)?.position ?? new Float64Array();
  expect(later).not.toEqual(settled);
  expect(unturned(later, settled)).toBeLessThan(1e-3);
});

test('a layout with fewer than two entities left holds none to the old line', async () => {
  const still = { ...pinned, centring: 0 };
  const problem = pairProblem({ placed: false });
  let positions: Float64Array = new Float64Array();
  const layout = new Layout((frame) => {
    positions = frame.position;
  });
  layout.tune(pinned);
  layout.set(1, problem, 'cold');
  // Filtering leaves one entity, off the line the pair were on.
  layout.set(
    2,
    {
      degree: [3],
      position: Float64Array.of(50, 300),
      held: new Uint8Array(1),
      ends: new Uint32Array(0),
      weak: new Uint8Array(0),
    },
    'cold',
  );
  layout.tune(still);
  await new Promise((resolve) => setTimeout(resolve, 60));
  layout.stop();
  expect([...positions]).toEqual([50, 300]);
});

test('a cold problem after a drag has been released still gets its line', async () => {
  const problem = pairProblem();
  let positions: Float64Array = new Float64Array();
  const layout = new Layout((frame) => {
    positions = frame.position;
  });
  layout.tune(pinned);
  layout.set(1, problem, 'cold');
  layout.stir();
  layout.grab(2, 800, 1500);
  layout.drop(2);
  layout.cool();
  // A change to what is shown arrives before the layout has settled.
  const later: Problem = {
    ...problem,
    position: new Float64Array(problem.position),
  };
  later.position.set([800, 700], 4);
  layout.set(2, later, 'cold');
  layout.tune({ ...pinned, repulsion: 80 });
  await new Promise((resolve) => setTimeout(resolve, 100));
  layout.stop();
  expect(unturned(positions, later.position)).toBeLessThan(1e-3);
});

test('the line the two are held to keeps its direction but drifts towards the origin', async () => {
  const problem = pairProblem();
  const start = new Float64Array(problem.position);
  let positions: Float64Array = new Float64Array();
  const layout = new Layout((frame) => {
    positions = frame.position;
  });
  layout.tune(pinned);
  layout.set(1, problem, 'cold');
  layout.tune({ ...pinned, centring: 0.2 });
  await new Promise((resolve) => setTimeout(resolve, 300));
  layout.stop();
  // Moved sideways: neither is on the line it started on...
  expect(offLine(positions, start, 2, 5, 2)).toBeGreaterThan(10);
  expect(offLine(positions, start, 2, 5, 5)).toBeGreaterThan(10);
  // ...but the pair's own direction is what it was.
  const direction = (p: Float64Array) =>
    Math.atan2((p[11] ?? 0) - (p[5] ?? 0), (p[10] ?? 0) - (p[4] ?? 0));
  expect(direction(positions)).toBeCloseTo(direction(start), 6);
  // And the line is nearer the origin than it was.
  const distance = (p: Float64Array) => {
    const dx = (p[10] ?? 0) - (p[4] ?? 0);
    const dy = (p[11] ?? 0) - (p[5] ?? 0);
    return Math.abs((p[4] ?? 0) * dy - (p[5] ?? 0) * dx) / Math.hypot(dx, dy);
  };
  expect(distance(positions)).toBeLessThan(distance(start) / 2);
});
