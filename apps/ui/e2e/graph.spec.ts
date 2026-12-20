import { expect, test } from './fixtures';

import type { Locator, Page } from '@playwright/test';

// The graph is drawn on a canvas, with a real link for each entity beside it
// for keyboards and screen readers. The links aren't positioned; they carry
// `data-x` and `data-y` (in the graph's own space) once the layout is still,
// and the canvas carries `data-view` (its pan and zoom) and `data-settled`.

const graph = (page: Page) =>
  page.getByRole('group', { name: 'Graph of entities' });
const canvas = (page: Page) => graph(page).locator('canvas');
const node = (page: Page, name: string) =>
  graph(page).getByRole('link', { name, exact: true });

/** Resolves after two animation frames, so a paint asked for has been made. */
const twoFrames = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        requestAnimationFrame(() => {
          requestAnimationFrame(() => {
            done();
          });
        });
      }),
  );

/** Hovers a node and leaves it three times, painting with nothing moving,
 * which is what makes a picture of the links. The highlight is not faded. */
async function hoverAndLeave(
  page: Page,
  box: { x: number; y: number },
  at: { x: number; y: number },
) {
  for (let i = 0; i < 3; i++) {
    await page.mouse.move(box.x + at.x, box.y + at.y);
    await expect(canvas(page)).toHaveAttribute('data-emphasis', '1.00');
    await twoFrames(page);
    await page.mouse.move(box.x + 2, box.y + 2);
    await expect(canvas(page)).toHaveAttribute('data-emphasis', '0.00');
    await twoFrames(page);
  }
}

async function openGraph(page: Page) {
  await page
    .locator('nav')
    .getByRole('link', { name: 'Graph', exact: true })
    .click();
  // The canvas isn't mounted until the replica has loaded (the page suspends
  // reading it), which can take a while on a busy runner.
  await expect(canvas(page)).toBeVisible({ timeout: 20_000 });
}

/** Waits for the layout to stop moving, and any framing to finish. */
async function settled(page: Page) {
  await expect(canvas(page)).toHaveAttribute('data-settled', 'true', {
    timeout: 20_000,
  });
  await steady(page);
}

/** Waits for the pan and zoom to stop changing. */
async function steady(page: Page) {
  await expect
    .poll(
      async () => {
        const before = await canvas(page).getAttribute('data-view');
        await page.waitForTimeout(150);
        return (
          before !== null &&
          before === (await canvas(page).getAttribute('data-view'))
        );
      },
      { timeout: 10_000 },
    )
    .toBe(true);
}

const view = async (page: Page) => {
  const [x = Number.NaN, y = Number.NaN, k = Number.NaN] = (
    (await canvas(page).getAttribute('data-view')) ?? ''
  )
    .split(',')
    .map(Number);
  return { x, y, k };
};

/** Where every node is, by name, in the graph's own space. */
const placements = (
  page: Page,
): Promise<Record<string, { x: number; y: number }>> =>
  graph(page)
    .locator('a')
    .evaluateAll((nodes) =>
      Object.fromEntries(
        nodes.map((n) => [
          n.getAttribute('aria-label') ?? '',
          {
            x: Number(n.dataset.x),
            y: Number(n.dataset.y),
          },
        ]),
      ),
    );

/** Where a node is within the canvas, as the person sees it. */
async function onScreen(page: Page, name: string) {
  const { x, y, k } = await view(page);
  const at = await node(page, name).evaluate((n) => ({
    x: Number(n.dataset.x),
    y: Number(n.dataset.y),
  }));
  return { x: x + at.x * k, y: y + at.y * k };
}

async function clickNode(
  page: Page,
  name: string,
  modifiers: Parameters<Locator['click']>[0] = {},
) {
  await canvas(page).click({
    ...modifiers,
    position: await onScreen(page, name),
  });
}

async function inView(page: Page, name: string) {
  const box = (await canvas(page).boundingBox())!;
  const { x, y } = await onScreen(page, name);
  return x >= 0 && y >= 0 && x <= box.width && y <= box.height;
}

test('the graph is an entrypoint, and has a link for each entity', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await expect(
    page.locator('nav').getByRole('link', { name: 'Graph', exact: true }),
  ).toHaveClass(/font-medium/);
  await expect(node(page, 'Loro')).toBeAttached();
  await expect(node(page, 'Quiddity')).toBeAttached();
  // The canvas is what is seen, so the links add nothing for a screen reader to repeat.
  await expect(canvas(page)).toHaveAttribute('aria-hidden', 'true');
});

test('a node opens its entity, and shift-click opens it at the side', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  await clickNode(page, 'iroh', { modifiers: ['Shift'] });
  await expect(
    page.locator('aside article').getByRole('heading', { name: 'iroh' }),
  ).toBeVisible();
  await expect(canvas(page)).toBeVisible();
});

test('a keyboard can follow the links', async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await node(page, 'Loro').focus();
  await page.keyboard.press('Enter');
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
});

test('going away and back finds every entity where it was', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const before = await placements(page);

  await clickNode(page, 'Loro');
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
  await openGraph(page);
  await settled(page);
  const after = await placements(page);

  expect(Object.keys(after).sort()).toEqual(Object.keys(before).sort());
  for (const [name, was] of Object.entries(before)) {
    const now = after[name]!;
    // Held still, not merely close.
    expect(Math.hypot(was.x - now.x, was.y - now.y), name).toBeLessThan(1);
  }
});

test('coming back draws the links, not only the entities', async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const links = Number(await canvas(page).getAttribute('data-links'));
  expect(links).toBeGreaterThan(0);
  await expect(canvas(page)).toHaveAttribute('data-drawn', String(links));

  await clickNode(page, 'Loro');
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();
  await openGraph(page);
  await settled(page);
  // Every entity has a remembered place now, so nothing is laid out afresh.
  await expect(canvas(page)).toHaveAttribute('data-drawn', String(links));
});

test('the pan and zoom are kept too, and a new entity joins without moving the rest', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const framed = await view(page);
  await page.mouse.wheel(0, -400);
  await expect.poll(async () => (await view(page)).k).toBeGreaterThan(framed.k);
  await steady(page);
  const zoomed = await view(page);
  const before = await placements(page);

  // Make an entity by linking to it from today's journal, then come back.
  await page
    .locator('nav')
    .getByRole('link', { name: 'Journals', exact: true })
    .click();
  const today = page.locator('main section').first();
  await today.locator('[data-block-text]').last().click();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('[[Brand new]]');
  await page.keyboard.press('Escape');
  await expect(today.getByRole('link', { name: 'Brand new' })).toBeVisible();
  await openGraph(page);
  await showOptions(page);
  // The new entity is empty and linked only from a journal, so it is an orphan
  // unless journals are shown, and then an empty leaf unless those are too.
  // They weren't before, so none of them is compared.
  await option(page, 'Journal pages').check();
  await option(page, 'Empty leaf pages').check();
  await settled(page);

  expect(await view(page)).toEqual(zoomed);
  await expect(node(page, 'Brand new')).toBeAttached();
  const after = await placements(page);
  for (const [name, was] of Object.entries(before)) {
    const now = after[name]!;
    expect(Math.hypot(was.x - now.x, was.y - now.y), name).toBeLessThan(1);
  }
});

test('ticking a filter box shows more without moving what was there', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const before = await placements(page);
  await showOptions(page);
  await option(page, 'Journal pages').check();
  await option(page, 'Property links').check();
  await option(page, 'Empty leaf pages').check();
  await option(page, 'Orphan pages').check();
  await settled(page);
  // Everything is laid out whether or not it is drawn, so showing it
  // reflows nothing.
  const after = await placements(page);
  expect(Object.keys(after).length).toBeGreaterThan(Object.keys(before).length);
  for (const [name, was] of Object.entries(before)) {
    const now = after[name]!;
    expect(Math.hypot(was.x - now.x, was.y - now.y), name).toBeLessThan(1);
  }
});

test("dragging a node moves it, and doesn't open it", async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const url = page.url();
  const was = await onScreen(page, 'iroh');
  const box = (await canvas(page).boundingBox())!;
  await page.mouse.move(box.x + was.x, box.y + was.y);
  await page.mouse.down();
  await page.mouse.move(box.x + was.x + 80, box.y + was.y + 60, { steps: 8 });
  // The node stays where it was grabbed, relative to the pointer: it doesn't
  // jump on the first move. (`data-grabbed` is where the drag has it.)
  const [gx = Number.NaN, gy = Number.NaN] = (
    (await canvas(page).getAttribute('data-grabbed')) ?? ''
  )
    .split(',')
    .map(Number);
  expect(Math.hypot(gx - (was.x + 80), gy - (was.y + 60))).toBeLessThan(1);
  await page.mouse.up();
  await settled(page);
  expect(page.url()).toBe(url);
  // The layout settles once let go, so the node is near where it was dropped, not at it.
  const now = await onScreen(page, 'iroh');
  expect(Math.hypot(now.x - was.x, now.y - was.y)).toBeGreaterThan(10);
});

test('a first visit frames the linked entities', async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  // Quiddity links to Loro in the made-up graph.
  expect(await inView(page, 'Quiddity')).toBe(true);
  expect(await inView(page, 'Loro')).toBe(true);
});

test('Reset view frames everything again after panning and zooming', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const framed = await view(page);

  const box = (await canvas(page).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, 1200);
  await expect.poll(async () => (await view(page)).k).not.toBe(framed.k);

  await page.getByRole('button', { name: 'Reset view' }).click();
  await expect.poll(() => view(page)).toEqual(framed);
});

test('Alt-click looks closer at a node and its neighbours, without opening it', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const before = (await view(page)).k;
  const url = page.url();

  await clickNode(page, 'iroh', { modifiers: ['Alt'] });
  await expect.poll(async () => (await view(page)).k).toBeGreaterThan(before);
  await steady(page);
  expect(await inView(page, 'iroh')).toBe(true);
  expect(page.url()).toBe(url);
});

test('labels are dropped as the graph is zoomed out, and come back when it is zoomed in', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const labels = async () =>
    Number(await canvas(page).getAttribute('data-labels'));
  const box = (await canvas(page).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);

  // Framed, the whole graph is smaller than life and nothing is yet big enough
  // to name, so zoom in until some labels show before testing that they go.
  for (let i = 0; i < 40; i++) {
    await page.mouse.wheel(0, -400);
  }
  await expect.poll(labels).toBeGreaterThan(0);
  const zoomedIn = await labels();

  for (let i = 0; i < 60; i++) {
    await page.mouse.wheel(0, 400);
  }
  await expect.poll(labels).toBeLessThan(zoomedIn);
  const zoomedOut = await labels();

  for (let i = 0; i < 60; i++) {
    await page.mouse.wheel(0, -400);
  }
  await expect.poll(labels).toBeGreaterThan(zoomedOut);
});

/**
 * A link is a stroke just under a device pixel wide, whatever the zoom and the
 * display's pixel ratio: Skia draws that as a hairline, and anything wider the
 * slow way (see `LINK_DEVICE_PX`). The canvas says how wide it drew them.
 */
async function linksAreHairlines(page: Page) {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const zooms = new Set<number>();
  for (const dy of [-400, -400, 800, 1600, -2400]) {
    await page.mouse.wheel(0, dy);
    await steady(page);
    zooms.add((await view(page)).k);
    await expect(canvas(page)).toHaveAttribute('data-linkpx', /^0\.9\d\d$/);
  }
  // It was drawn at more than one zoom, not once.
  expect(zooms.size).toBeGreaterThan(1);
}

test('links are hairlines at every zoom', async ({ page }) => {
  await linksAreHairlines(page);
});

test('a hover fades in and out rather than switching', async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  const at = await onScreen(page, 'iroh');
  await page.mouse.move(box.x + 2, box.y + 2);
  await canvas(page).evaluate((c: HTMLCanvasElement) => {
    const seen: number[] = [];
    (window as unknown as { __levels: number[] }).__levels = seen;
    new MutationObserver(() => {
      seen.push(Number(c.dataset.emphasis));
    }).observe(c, { attributes: true, attributeFilter: ['data-emphasis'] });
  });
  const between = () =>
    page.evaluate(() =>
      (window as unknown as { __levels: number[] }).__levels.some(
        (v) => v > 0 && v < 1,
      ),
    );
  await page.mouse.move(box.x + at.x, box.y + at.y);
  await expect(canvas(page)).toHaveAttribute('data-emphasis', '1.00');
  expect(await between()).toBe(true);
  await page.evaluate(() => {
    (window as unknown as { __levels: number[] }).__levels.length = 0;
  });
  await page.mouse.move(box.x + 2, box.y + 2);
  await expect(canvas(page)).toHaveAttribute('data-emphasis', '0.00');
  expect(await between()).toBe(true);
});

/** Whether a pixel lighter than the strokes made it counts as a stray. */
type Overlap = 'counted' | 'lighter';

test('a hover draws the links from a picture of them, which is the same picture', async ({
  page,
}) => {
  // The picture is judged paint by paint, so the highlight is not faded.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await openGraph(page);
  // Both weights of link, which are stroked at different strengths.
  await showOptions(page);
  await option(page, 'Property links').check();
  await expect
    .poll(async () => Number(await canvas(page).getAttribute('data-weak')))
    .toBeGreaterThan(0);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  const frames = () => twoFrames(page);
  // A picture is rounded to eight bits when it is made and again when it is
  // drawn, where stroking rounds once, so a pixel may differ by a few levels,
  // and where two links cross by rather more. So the pictures are the same
  // when only a few pixels differ by more than `ROUNDING`, and different when
  // the dimming, over every link, has changed a great many.
  //
  // Links that lie over one another, as those from a hub to near neighbours
  // may for a stretch, are the exception. Stroked, each is blended with what is
  // already there; in a picture, each sort is drawn at full strength onto a
  // clear canvas, so the overlap is one link's worth and the picture is
  // lighter than the strokes, by up to half where two lie over each other and
  // more where more do. How much depends on where the layout put the nodes,
  // which is not the same on every run, so that is allowed (`'lighter'`)
  // wherever the picture is still at least `LAYERED` of the strokes. A link
  // that is missing, or drawn somewhere else, is not.
  const keep = (name: string) =>
    canvas(page).evaluate((c: HTMLCanvasElement, key: string) => {
      const shots = ((
        window as unknown as { __shots?: Record<string, Uint8ClampedArray> }
      ).__shots ??= {});
      shots[key] = c
        .getContext('2d')!
        .getImageData(0, 0, c.width, c.height).data;
    }, name);
  const apart = (name: string, overlap: Overlap = 'counted') =>
    canvas(page).evaluate(
      (
        c: HTMLCanvasElement,
        [key, tolerance, forgiven, layered]: [string, number, boolean, number],
      ) => {
        const was = (
          window as unknown as { __shots: Record<string, Uint8ClampedArray> }
        ).__shots[key];
        const now = c
          .getContext('2d')!
          .getImageData(0, 0, c.width, c.height).data;
        if (!was) {
          throw new Error(`no picture was kept as ${key}`);
        }
        let count = 0;
        // Premultiplied, since a nearly clear pixel's colour is all rounding.
        for (let i = 0; i < now.length; i += 4) {
          const alpha = now[i + 3] ?? 0;
          const wasAlpha = was[i + 3] ?? 0;
          let most = Math.abs(alpha - wasAlpha);
          for (let k = 0; k < 3; k++) {
            const colour = (now[i + k] ?? 0) * alpha;
            const before = (was[i + k] ?? 0) * wasAlpha;
            most = Math.max(most, Math.abs(colour - before) / 255);
          }
          if (most > tolerance) {
            // Lighter than the strokes, but not by much: links over one another.
            if (forgiven && alpha < wasAlpha && alpha >= layered * wasAlpha) {
              continue;
            }
            count++;
          }
        }
        return count;
      },
      [name, ROUNDING, overlap === 'lighter', LAYERED] as [
        string,
        number,
        boolean,
        number,
      ],
    );
  // The highlight fades in after the pointer rests, and out after it leaves.
  const emphasis = (level: string) =>
    expect(canvas(page)).toHaveAttribute('data-emphasis', level);
  const ROUNDING = 10;
  const STRAYS = 10;
  const DIMMED = 500;
  // Two links lying over each other leave the picture at half the strokes'
  // strength at the least (one over two); three would leave a third.
  const LAYERED = 0.3;

  // A zoom is the links in new places, so they are stroked as they always were.
  // The pointer is in a corner, where it is over no node to hover.
  await page.mouse.move(box.x + 2, box.y + 2);
  await page.mouse.wheel(0, -200);
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'direct');
  await keep('stroked');

  // Held still, the links are stroked as before for a paint or two and then
  // a picture is made, and drawn dimmed behind the node's neighbours.
  const at = await onScreen(page, 'iroh');
  await page.mouse.move(box.x + at.x, box.y + at.y);
  await emphasis('1.00');
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'direct');
  await keep('hoveredDirect');
  await page.mouse.move(box.x + 2, box.y + 2);
  await emphasis('0.00');
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'built');
  expect(await apart('stroked', 'lighter')).toBeLessThanOrEqual(STRAYS);

  await page.mouse.move(box.x + at.x, box.y + at.y);
  await emphasis('1.00');
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'cached');
  // Dimmed, it is the picture the strokes made of the same hover.
  expect(await apart('stroked')).toBeGreaterThan(DIMMED);
  expect(await apart('hoveredDirect', 'lighter')).toBeLessThanOrEqual(STRAYS);

  // Leaving it is every link at full strength again, from the same picture:
  // the canvas is as it was before the hover.
  await page.mouse.move(box.x + 2, box.y + 2);
  await emphasis('0.00');
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'cached');
  expect(await apart('stroked', 'lighter')).toBeLessThanOrEqual(STRAYS);

  // A pointer that only passes over a node lights nothing: it has gone again
  // before it has rested.
  await canvas(page).evaluate((c: HTMLCanvasElement) => {
    const seen: string[] = [];
    (window as unknown as { __emphasis: string[] }).__emphasis = seen;
    new MutationObserver(() => {
      seen.push(c.dataset.emphasis ?? '');
    }).observe(c, { attributes: true, attributeFilter: ['data-emphasis'] });
  });
  // Both moves in one task, so that nothing can come between them.
  await canvas(page).evaluate(
    (c: HTMLCanvasElement, [x, y, ax, ay]: number[]) => {
      for (const [px, py] of [
        [x, y],
        [ax, ay],
      ] as const) {
        c.dispatchEvent(
          new MouseEvent('mousemove', {
            clientX: px,
            clientY: py,
            bubbles: true,
            cancelable: true,
          }),
        );
      }
    },
    [box.x + at.x, box.y + at.y, box.x + 2, box.y + 2],
  );
  await page.waitForTimeout(300);
  await emphasis('0.00');
  expect(
    await page.evaluate(
      () => (window as unknown as { __emphasis: string[] }).__emphasis,
    ),
  ).toEqual([]);

  // Anything that moves the links asks for them again.
  await page.mouse.wheel(0, 200);
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'direct');
});

test('a pan moves the picture of the links rather than stroking them again', async ({
  page,
}) => {
  // Each hover is one paint, not a fade.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  const frames = () => twoFrames(page);
  // Hovering a node and leaving it paints with nothing moving, which is what
  // makes a picture: it is made on the second paint and drawn after.
  let at = await onScreen(page, 'iroh');
  const rest = () => hoverAndLeave(page, box, at);
  await rest();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'cached');

  // Dragging the background pans, and the picture is drawn where the pan has
  // taken it, not made again.
  await page.mouse.down();
  await page.mouse.move(box.x + 42, box.y + 22, { steps: 4 });
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'panned');
  await page.mouse.up();
  const shot = () =>
    canvas(page).evaluate((c: HTMLCanvasElement) => [
      ...c.getContext('2d')!.getImageData(0, 0, c.width, c.height).data,
    ]);
  const panned = await shot();
  at = await onScreen(page, 'iroh');

  // Held still where it ended, a picture is made there, and is the same
  // picture: nothing was left bare by the move.
  await rest();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', /built|cached/);
  const rebuilt = await shot();
  const ROUNDING = 10;
  const STRAYS = 10;
  let apart = 0;
  for (let i = 0; i < panned.length; i += 4) {
    const alpha = panned[i + 3] ?? 0;
    const was = rebuilt[i + 3] ?? 0;
    if (Math.abs(alpha - was) > ROUNDING) {
      apart++;
    }
  }
  expect(apart).toBeLessThanOrEqual(STRAYS);
});

test('a picture of the links is not used once a node has moved', async ({
  page,
}) => {
  // Each hover is one paint, not a fade, and rests long enough to be shown.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await openGraph(page);
  await settled(page);
  const box = (await canvas(page).boundingBox())!;
  const frames = () => twoFrames(page);
  // The view is the same throughout, so only the nodes can say it is stale.
  const at = await onScreen(page, 'iroh');
  const there = [box.x + at.x, box.y + at.y] as const;
  await hoverAndLeave(page, box, at);
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'cached');

  await page.mouse.move(...there);
  await page.mouse.down();
  await page.mouse.move(there[0] + 60, there[1] + 40, { steps: 6 });
  await frames();
  await expect(canvas(page)).toHaveAttribute('data-linklayer', 'direct');
  await page.mouse.up();
});

test.describe('on a dense display', () => {
  test.use({ deviceScaleFactor: 2 });

  test('the canvas has twice the pixels, but the view is in CSS pixels', async ({
    page,
  }) => {
    await page.goto('/');
    await openGraph(page);
    await settled(page);
    const size = await canvas(page).evaluate((c: HTMLCanvasElement) => ({
      backing: c.width,
      css: c.getBoundingClientRect().width,
    }));
    expect(size.backing).toBe(Math.round(size.css * 2));
    // Framing uses the CSS size, so the graph fits the same as on any display.
    const { x } = await view(page);
    expect(x).toBeLessThan(size.css);
  });

  test('links are hairlines of the device pixels, not the CSS ones', async ({
    page,
  }) => {
    await linksAreHairlines(page);
  });
});

test.describe('the layout', () => {
  /** The graph is laid out and drawn: every link has its ends, and the entity
   * links know where their nodes are. */
  async function laidOut(page: Page) {
    await page.goto('/');
    await openGraph(page);
    await settled(page);
    await expect(node(page, 'Loro')).toHaveAttribute('data-x', /\d/);
    await expect(canvas(page)).not.toHaveAttribute('data-drawn', '0');
  }

  test('runs in a worker, off the page that draws', async ({ page }) => {
    await laidOut(page);
    await expect(canvas(page)).toHaveAttribute('data-layout', 'worker');
  });

  test('runs on the page where the browser has no workers', async ({
    page,
  }) => {
    await page.addInitScript(() => {
      Object.defineProperty(window, 'Worker', { value: undefined });
    });
    await laidOut(page);
    await expect(canvas(page)).toHaveAttribute('data-layout', 'page');
  });

  test('moves to the page when the worker will not start', async ({ page }) => {
    // A worker whose script is refused (a content security policy, say) is
    // made, and then fails.
    await page.addInitScript(() => {
      window.Worker = class {
        onerror: ((event: Event) => void) | null = null;
        constructor() {
          setTimeout(() => this.onerror?.(new Event('error')), 0);
        }
        postMessage() {}
        terminate() {}
      } as unknown as typeof Worker;
    });
    await laidOut(page);
    await expect(canvas(page)).toHaveAttribute('data-layout', 'page');
  });
});

const options = (page: Page) =>
  graph(page).getByRole('group', { name: 'Graph options' });
const option = (page: Page, name: string) =>
  options(page).getByRole('checkbox', { name });
/** The panel is closed when the page opens. */
const showOptions = (page: Page) =>
  graph(page).getByRole('button', { name: 'Options' }).click();
const today = () => {
  const d = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
};

test('the options panel starts closed, with property links, journal pages, empty leaves and orphans left out', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await expect(options(page)).toBeHidden();
  await showOptions(page);
  for (const name of [
    'Property links',
    'Journal pages',
    'Empty leaf pages',
    'Orphan pages',
  ]) {
    await expect(option(page, name)).not.toBeChecked();
  }
  await expect(canvas(page)).toHaveAttribute('data-weak', '0');
  await expect(node(page, today())).toHaveCount(0);
  await expect(node(page, 'Reading list')).toHaveCount(0);
  // Linked from the journals as well as itself linking on, so it stays.
  await expect(node(page, 'Quiddity')).toBeAttached();
});

test('each option has a note behind a circled i, which Escape closes', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  const i = options(page).getByRole('button', { name: 'About Node repulsion' });
  await expect(i).toHaveAttribute('aria-expanded', 'false');
  await i.click();
  await expect(i).toHaveAttribute('aria-expanded', 'true');
  await expect(options(page).getByRole('note')).toContainText(
    'pushes every other away',
  );
  // One at a time.
  await options(page)
    .getByRole('button', { name: 'About Orphan pages' })
    .click();
  await expect(options(page).getByRole('note')).toHaveCount(1);
  await expect(options(page).getByRole('note')).toContainText('no links');
  await page.keyboard.press('Escape');
  await expect(options(page).getByRole('note')).toHaveCount(0);
  await expect(
    options(page).getByRole('button', { name: 'About Orphan pages' }),
  ).toBeFocused();
});

test('the slack box tells layout which end sets the slack, and Reset forces unticks it', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  const box = option(page, 'Slack follows the busier end');
  const reset = options(page).getByRole('button', { name: 'Reset forces' });
  await expect(box).not.toBeChecked();
  await expect(reset).toBeDisabled();
  await box.check();
  await expect(reset).toBeEnabled();
  await options(page)
    .getByRole('button', { name: 'About Slack follows the busier end' })
    .click();
  await expect(options(page).getByRole('note')).toContainText('more links');
  await reset.click();
  await expect(box).not.toBeChecked();
});

test('each option brings back what it names, and only that', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  const links = async () =>
    Number(await canvas(page).getAttribute('data-links'));
  const before = await links();

  await option(page, 'Property links').check();
  await expect
    .poll(async () => Number(await canvas(page).getAttribute('data-weak')))
    .toBeGreaterThan(0);
  expect(await links()).toBeGreaterThan(before);
  await expect(node(page, today())).toHaveCount(0);
  await expect(node(page, 'Reading list')).toHaveCount(0);
  await option(page, 'Property links').uncheck();
  await expect(canvas(page)).toHaveAttribute('data-weak', '0');

  await option(page, 'Orphan pages').check();
  await expect(node(page, 'Reading list')).toBeAttached();
  await expect(node(page, today())).toHaveCount(0);
  await option(page, 'Orphan pages').uncheck();
  await expect(node(page, 'Reading list')).toHaveCount(0);

  await option(page, 'Journal pages').check();
  await expect(node(page, today())).toBeAttached();
  await expect(node(page, 'Reading list')).toHaveCount(0);
});

test('orphans are judged after journals are hidden', async ({ page }) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  // Pages only journals link to are orphans once the journals are hidden.
  await option(page, 'Journal pages').check();
  const withJournals = await graph(page).locator('a').count();
  await option(page, 'Journal pages').uncheck();
  expect(await graph(page).locator('a').count()).toBeLessThan(withJournals);
  await expect(node(page, 'Quiddity')).toBeAttached();
});

// What is left when nothing is new to place used to lose its lines: the
// simulation was only told of the links when something had to be placed.
test('hiding what an option showed leaves the other links drawn', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  const links = async () =>
    Number(await canvas(page).getAttribute('data-links'));
  const before = await links();
  expect(before).toBeGreaterThan(0);

  await option(page, 'Journal pages').check();
  await expect.poll(links).toBeGreaterThan(before);
  await option(page, 'Journal pages').uncheck();
  await expect.poll(links).toBe(before);
});

test('the options panel can be hidden and shown, and keeps its choices', async ({
  page,
}) => {
  await page.goto('/');
  await openGraph(page);
  await showOptions(page);
  await option(page, 'Orphan pages').check();
  const toggle = graph(page).getByRole('button', { name: 'Hide options' });
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await toggle.click();
  await expect(options(page)).toBeHidden();
  // Hiding the panel doesn't undo what it chose.
  await expect(node(page, 'Reading list')).toBeAttached();
  await graph(page).getByRole('button', { name: 'Options' }).click();
  await expect(option(page, 'Orphan pages')).toBeChecked();
});
