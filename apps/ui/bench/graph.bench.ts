import { mkdirSync, writeFileSync } from 'node:fs';

import { expect, test, type Page } from '@playwright/test';

// How smoothly the graph view pans, zooms and answers the pointer, on a graph
// of `?crowded=<n>` pages, zoomed out far enough to see all of it and zoomed in
// on a few. Each interaction is driven from inside the page, one event a frame,
// so that what is timed is the page keeping up and not Playwright's round trips.
//
//   pnpm ui build && pnpm ui bench
//
// `BENCH_PAGES=500,2000` picks the sizes. Headless Chromium paints a canvas in
// software, so the times say which changes help, not how a GPU would fare.

const sizes = (process.env.BENCH_PAGES ?? '1000,3000').split(',').map(Number);
for (const size of sizes) {
  // The backend quietly falls back to the small seeded graph outside this
  // range, which would be timed under the wrong name.
  if (!Number.isSafeInteger(size) || size < 1 || size > 10_000) {
    throw new Error(
      `BENCH_PAGES wants whole numbers from 1 to 10000, separated by commas: got ${size}`,
    );
  }
}

/**
 * Bencher's JSON format (BMF version 1): a benchmark's name, then a list of its
 * variants (there is one), each with its measures and the metrics of each.
 * Metrics have the names Criterion's results do (`median`) or Bencher's own
 * (`p95`, and `value` for a single number that isn't a statistic).
 */
type Results = Record<
  string,
  { measures: { latency: Record<string, number> } }[]
>;
const results: Results = {};
const NANOSECONDS = 1e6;

test.afterAll(() => {
  mkdirSync('bench-results', { recursive: true });
  writeFileSync('bench-results/graph.json', JSON.stringify(results, null, 2));
});

/** How long each interaction runs, in milliseconds. */
const RUN_MS = 3000;

type Interaction = 'pan' | 'zoom' | 'hover';

interface Frames {
  frames: number;
  /**
   * The median, 95th percentile and worst of what each frame cost, in
   * milliseconds: from the frame starting to the canvas being drawn on, which
   * is what the page asked for in the frame before, finished. Reading a pixel
   * back is what waits for the drawing: a canvas is otherwise rasterised later,
   * out of the page's sight, and the page looks as fast as it can record.
   */
  median: number;
  p95: number;
  worst: number;
  /** The share of frames that cost over 16 ms, so can't keep up with 60 Hz. */
  slow: number;
  /** Whether the view changed, which a pan or a hover has to have done. */
  moved: boolean;
  /** Total time in tasks of over 50 ms. */
  blocked: number;
}

/** Drives one interaction for `ms` and reports the time between frames. */
async function interact(
  page: Page,
  what: Interaction,
  ms: number,
): Promise<Frames> {
  // Hovering moves between nodes on screen, so each move changes the focus and
  // the whole graph is drawn again; over empty space nothing would be.
  const points = what === 'hover' ? await nodesOnScreen(page) : [];
  if (what === 'hover' && points.length < 2) {
    // One node would stay focused after the first move, and nothing more
    // would be drawn.
    throw new Error(
      `Hovering needs two nodes on screen to move between: found ${points.length}`,
    );
  }
  const grab = what === 'pan' ? await emptySpot(page) : ([0, 0] as const);
  if (what === 'hover') {
    // A highlight from nothing waits for the pointer to rest, so rest on a node
    // until it shows: what is timed is then the moves between nodes, which
    // are not held back, and not a pointer that never stops moving.
    // Not under a button laid over the graph, which would take the pointer.
    const [x, y] =
      (await page.evaluate(
        (candidates) =>
          candidates.find(
            ([px, py]) =>
              document.elementFromPoint(px, py)?.tagName === 'CANVAS',
          ),
        points,
      )) ?? points[0]!;
    await page.mouse.move(x, y);
    await page
      .locator('canvas[data-emphasis="1.00"]')
      .waitFor({ timeout: 5000 });
  }
  return page.evaluate(
    ({ what, ms, points, grab }) =>
      new Promise<Frames>((resolve) => {
        const canvas = document.querySelector('canvas')!;
        const box = canvas.getBoundingClientRect();
        const cx = box.left + box.width / 2;
        const cy = box.top + box.height / 2;
        const view = window;
        const mouse = (type: string, x: number, y: number, buttons = 0) =>
          new MouseEvent(type, {
            clientX: x,
            clientY: y,
            buttons,
            bubbles: true,
            cancelable: true,
            view,
          });
        let blocked = 0;
        const longTasks = new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            blocked += entry.duration;
          }
        });
        longTasks.observe({ type: 'longtask', buffered: false });

        // Pressing well away from any node, so it is a pan and not a drag.
        const [grabX, grabY] = grab;
        if (what === 'pan') {
          canvas.dispatchEvent(mouse('mousedown', grabX, grabY, 1));
        }

        const ctx = canvas.getContext('2d')!;
        const before = canvas.dataset.view;
        const costs: number[] = [];
        const start = performance.now();
        let n = 0;
        const step = (now: number) => {
          // The page's own frame callbacks ran first: the paint asked for in
          // the last frame is recorded. This waits for it to be drawn.
          ctx.getImageData(0, 0, 1, 1);
          costs.push(performance.now() - now);
          n++;
          const t = n / 20;
          if (what === 'pan') {
            view.dispatchEvent(
              mouse(
                'mousemove',
                grabX + 80 * Math.sin(t),
                grabY + 80 * Math.cos(t),
                1,
              ),
            );
          } else if (what === 'zoom') {
            // In and out about the middle, so the view comes back to where it began.
            canvas.dispatchEvent(
              new WheelEvent('wheel', {
                deltaY: 40 * Math.cos(t),
                clientX: cx,
                clientY: cy,
                bubbles: true,
                cancelable: true,
                view,
              }),
            );
          } else {
            const [x, y] = points[n % points.length]!;
            canvas.dispatchEvent(mouse('mousemove', x, y));
          }
          if (now - start < ms) {
            requestAnimationFrame(step);
            return;
          }
          if (what === 'pan') {
            view.dispatchEvent(mouse('mouseup', grabX, grabY));
          }
          longTasks.disconnect();
          // The first has nothing before it to wait for.
          const sorted = costs.slice(1).sort((a, b) => a - b);
          const at = (q: number) =>
            sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))]!;
          resolve({
            frames: sorted.length,
            median: at(0.5),
            p95: at(0.95),
            worst: sorted.at(-1)!,
            slow: sorted.filter((g) => g > 16).length / sorted.length,
            moved: canvas.dataset.view !== before,
            blocked,
          });
        };
        requestAnimationFrame(step);
      }),
    { what, ms, points, grab },
  );
}

/** Every node's place in the page, whether or not it is on screen. */
async function nodePlaces(page: Page) {
  const box = (await page.locator('canvas').boundingBox())!;
  const [x, y, k] = (await page.locator('canvas').getAttribute('data-view'))!
    .split(',')
    .map(Number) as [number, number, number];
  const at = await page
    .locator('canvas + div a')
    .evaluateAll((links) =>
      links.map((a) => [Number(a.dataset.x), Number(a.dataset.y)] as const),
    );
  return {
    box,
    places: at.map(
      ([nx, ny]) =>
        [box.x + nx * k + x, box.y + ny * k + y] as [number, number],
    ),
  };
}

/** The point of the canvas farthest from every node, for pressing to pan. */
async function emptySpot(page: Page): Promise<readonly [number, number]> {
  const { box, places } = await nodePlaces(page);
  let best: [number, number] = [box.x + 100, box.y + box.height - 100];
  let room = -1;
  for (let i = 1; i < 12; i++) {
    for (let j = 1; j < 8; j++) {
      const spot: [number, number] = [
        box.x + (box.width * i) / 12,
        box.y + (box.height * j) / 8,
      ];
      const nearest = Math.min(
        ...places.map(([px, py]) => Math.hypot(px - spot[0], py - spot[1])),
      );
      if (nearest > room) {
        room = nearest;
        best = spot;
      }
    }
  }
  return best;
}

/** Where nodes are on the canvas, as page coordinates, a spread of those in view. */
async function nodesOnScreen(page: Page): Promise<[number, number][]> {
  const { box, places } = await nodePlaces(page);
  const seen = places.filter(
    ([px, py]) =>
      px > box.x + 8 &&
      px < box.x + box.width - 8 &&
      py > box.y + 8 &&
      py < box.y + box.height - 8,
  );
  expect(seen.length, 'nodes on screen to hover').toBeGreaterThan(0);
  // A spread, so that the pointer travels between them.
  return seen.filter((_, i) => i % Math.ceil(seen.length / 200) === 0);
}

/** The zoom the graph is at, from the canvas's `data-view`. */
const scale = async (page: Page) =>
  Number(
    (await page.locator('canvas').getAttribute('data-view'))!.split(',', 3)[2],
  );

for (const pages of sizes) {
  test(`${pages} pages`, async ({ page }) => {
    const began = Date.now();
    await page.goto(`/graph/?crowded=${pages}`);
    const canvas = page.locator('canvas');
    await expect(canvas).toHaveAttribute('data-settled', 'true', {
      timeout: 300_000,
    });
    const settling = Date.now() - began;
    const links = Number(await canvas.getAttribute('data-links'));

    // Framed, which is where the layout leaves it, and where a person starts.
    await page.getByRole('button', { name: 'Reset view' }).click();
    await page.waitForTimeout(1000);
    const out = await scale(page);

    const frames: Record<string, Frames> = {};
    const box = (await canvas.boundingBox())!;
    // The view each phase starts from is put back first: a pan or a zoom
    // leaves it somewhere else, and a hover would then be of another view,
    // and a faster build, which makes more events, of another again.
    const IN = 3;
    const views = {
      out: async () => {
        await page.getByRole('button', { name: 'Reset view' }).click();
        await page.waitForTimeout(1000);
      },
      // Zoomed in on the middle, where only some of the graph is on screen.
      // One wheel step to exactly this zoom: d3-zoom scales by two to the
      // power of 0.002 for each unit of delta.
      in: async () => {
        await views.out();
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.wheel(0, -Math.log2(IN / (await scale(page))) / 0.002);
        await expect.poll(() => scale(page)).toBeCloseTo(IN, 1);
      },
    };
    for (const name of ['out', 'in'] as const) {
      for (const what of ['pan', 'zoom', 'hover'] as const) {
        await views[name]();
        const key = `zoomed ${name}, ${what}`;
        frames[key] = await interact(page, what, RUN_MS);
        expect(frames[key].moved, `${what} moved the view`).toBe(
          what !== 'hover',
        );
      }
    }
    const rows = Object.entries(frames).map(([name, r]) => ({
      name,
      frames: r.frames,
      'median ms': +r.median.toFixed(1),
      'p95 ms': +r.p95.toFixed(1),
      'worst ms': +r.worst.toFixed(1),
      'slow %': +(r.slow * 100).toFixed(0),
      'blocked ms': +r.blocked.toFixed(0),
    }));
    console.log(
      `\n${pages} pages, ${links} links; settled in ${(settling / 1000).toFixed(1)} s; zoom ${out.toFixed(2)} out, ${IN.toFixed(2)} in`,
    );
    console.table(rows);

    // The median and the 95th percentile of a frame are metrics of their own,
    // so each has a threshold: the median says what a frame usually costs, and
    // the 95th is where the frames that are dropped are. Bencher measures
    // latency in nanoseconds, as Criterion's results are.
    for (const [name, r] of Object.entries(frames)) {
      results[`graph view/${pages} pages/${name}`] = [
        {
          measures: {
            latency: {
              median: r.median * NANOSECONDS,
              p95: r.p95 * NANOSECONDS,
            },
          },
        },
      ];
    }
    // Settling is one wall-clock time, not a statistic of many frames.
    results[`graph view/${pages} pages/settling`] = [
      { measures: { latency: { value: settling * NANOSECONDS } } },
    ];

    test.info().annotations.push({
      type: 'result',
      description: JSON.stringify({ pages, links, settling, rows }),
    });
  });
}
