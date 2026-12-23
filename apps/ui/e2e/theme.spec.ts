import { expect, test, editor, openEntity, openSearch } from './fixtures';

import type { Page } from '@playwright/test';

// What follows the theme without a component spelling a colour: the floating
// layers, and the graph's canvas, which can't take a colour from a class.

/** A shadow's visible layers: Tailwind adds empty ones for its ring and inset shadows. */
const visible = (shadow: string) =>
  shadow.replaceAll(/rgba\(0, 0, 0, 0\) 0px 0px 0px 0px(, )?/g, '');

/** What makes a floating layer look like one. */
const styleOf = (el: Element) => {
  const s = getComputedStyle(el);
  return {
    shadow: s.boxShadow,
    radius: s.borderTopLeftRadius,
    ground: s.backgroundColor,
    edge: s.borderTopColor,
  };
};

test('the link list and the search panel are the same kind of layer', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' [[Lo');
  const list = page.locator('.cm-tooltip.cm-completions');
  await expect(list).toBeVisible();
  // CodeMirror may replace the tooltip's element as the list is refreshed, and a
  // detached element has no computed style (every property reads as ""), so read
  // again until it has one.
  let own = await list.evaluate(styleOf);
  await expect(async () => {
    own = await list.evaluate(styleOf);
    expect(own.radius).not.toBe('');
  }).toPass();
  await page.keyboard.press('Escape');
  await expect(editor(page)).toHaveCount(0);

  await openSearch(page);
  const panel = page.getByRole('dialog');
  await expect(panel).toBeVisible();
  const search = await panel.evaluate(styleOf);
  expect({ ...own, shadow: visible(own.shadow) }).toEqual({
    ...search,
    shadow: visible(search.shadow),
  });
});

test("the graph is painted in the theme's colour for a node", async ({
  page,
}) => {
  await page.goto('/');
  await page
    .locator('nav')
    .getByRole('link', { name: 'Graph', exact: true })
    .click();
  const graph = page.getByRole('group', { name: 'Graph of entities' });
  const canvas = graph.locator('canvas');
  await expect(canvas).toHaveAttribute('data-settled', 'true', {
    timeout: 20_000,
  });
  await page.waitForTimeout(400);

  // The theme says nodes are red, and the page is told the scheme changed.
  await page.evaluate(() => {
    document.documentElement.style.setProperty(
      '--graph-node',
      'rgb(255, 0, 0)',
    );
  });
  await page.emulateMedia({ colorScheme: 'dark' });

  // The view, the node and the pixels are read together, and again on every
  // poll: the graph may still be gliding to its frame, and a position read once
  // would be sampled after the node had moved on. A node is at least 3px
  // across, so a 3x3 window around its centre is all fill, except where another
  // node's label has been drawn over it: the layout starts from random places,
  // so now and then a glyph lands on the centre and a single pixel there is
  // blended with the label's colour. Any pixel of the window that is the
  // theme's colour will do.
  await expect
    .poll(() =>
      page.evaluate(() => {
        const group = document.querySelector(
          '[role="group"][aria-label="Graph of entities"]',
        )!;
        const canvas = group.querySelector('canvas')!;
        const node = [...group.querySelectorAll('a')].find(
          (a) => a.getAttribute('aria-label') === 'Loro',
        )!;
        const [x = 0, y = 0, k = 1] = (canvas.dataset.view ?? '')
          .split(',')
          .map(Number);
        const ratio = canvas.width / canvas.clientWidth;
        const at = {
          x: x + Number(node.dataset.x) * k,
          y: y + Number(node.dataset.y) * k,
        };
        const window = canvas
          .getContext('2d')!
          .getImageData(
            Math.round(at.x * ratio) - 1,
            Math.round(at.y * ratio) - 1,
            3,
            3,
          ).data;
        const pixels = Array.from({ length: 9 }, (_, i) =>
          // A plain array: a typed array is never `toEqual` to one.
          // eslint-disable-next-line unicorn/no-useless-spread
          [...window.slice(i * 4, i * 4 + 4)],
        );
        return (
          pixels.find(
            ([r, g, b, a]) => r === 255 && g === 0 && b === 0 && a === 255,
          ) ?? pixels[4]
        );
      }),
    )
    .toEqual([255, 0, 0, 255]);
});

/** "#f8fafc" as the browser writes a colour: "rgb(248, 250, 252)". */
const rgb = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((at) =>
    Number.parseInt(hex.slice(at, at + 2), 16),
  );
  return `rgb(${r}, ${g}, ${b})`;
};

// What the browser, or the system around a webview, paints outside the page
// (a tab strip, a status bar) is told the page's own ground, in each scheme.
for (const scheme of ['light', 'dark'] as const) {
  test(`the page names its ground to the system in ${scheme}`, async ({
    page,
  }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto('/devices/');
    const ground = await page.evaluate(
      () => getComputedStyle(document.body).backgroundColor,
    );
    const named = await page
      .locator('meta[name="theme-color"]')
      .evaluateAll((metas) =>
        metas.map((m) => ({
          media: m.getAttribute('media'),
          colour: m.getAttribute('content') ?? '',
        })),
      );
    const mine = named.find(
      (m) => m.media === `(prefers-color-scheme: ${scheme})`,
    );
    expect(mine, 'a theme-color for this scheme').toBeDefined();
    expect(rgb(mine!.colour)).toBe(ground);
  });
}

/** The text drawn in the muted colour on a ground other than the page's own,
 * where it is under 4.5:1 for contrast. */
const mutedOffSurface = (page: Page) =>
  page.evaluate(() => {
    const resolved = (name: string) => {
      const probe = document.createElement('div');
      probe.style.color = `var(${name})`;
      document.body.append(probe);
      const { color } = getComputedStyle(probe);
      probe.remove();
      return color;
    };
    const muted = resolved('--ink-muted');
    const surface = resolved('--surface');
    const ground = (el: Element | null): string => {
      if (!el) {
        return surface;
      }
      const { backgroundColor } = getComputedStyle(el);
      return backgroundColor === 'rgba(0, 0, 0, 0)'
        ? ground(el.parentElement)
        : backgroundColor;
    };
    return [...document.body.querySelectorAll('*')]
      .filter(
        (el) =>
          [...el.childNodes].some(
            (n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim(),
          ) &&
          getComputedStyle(el).color === muted &&
          ground(el) !== surface,
      )
      .map((el) => el.textContent);
  });

test("muted text is only on the page's own ground", async ({ page }) => {
  // Favourites or Recents is empty on a first visit, which the sidebar says in
  // text of its own.
  await page.goto('/settings/');
  await expect(page.getByText('Nothing yet.').first()).toBeVisible();
  expect(await mutedOffSurface(page)).toEqual([]);

  // A page whose properties block has meta-properties in it.
  await openEntity(page, 'kind of');
  await expect(page.getByText('##transitive').first()).toBeVisible();
  expect(await mutedOffSurface(page)).toEqual([]);
});

test('a link among words is underlined, and one in a list only on hover', async ({
  page,
}) => {
  await page.goto('/all/');
  const listed = page
    .locator('main')
    .getByRole('link', { name: 'Quiddity', exact: true })
    .first();
  await expect(listed).toHaveCSS('text-decoration-line', 'none');
  await listed.hover();
  await expect(listed).toHaveCSS('text-decoration-line', 'underline');

  await openEntity(page, 'Quiddity');
  const inText = page.locator('main article > ul [data-block-text] p a');
  await expect(inText.first()).toBeVisible();
  const lines = await inText.evaluateAll((links) =>
    links.map((a) => getComputedStyle(a).textDecorationLine),
  );
  expect(new Set(lines)).toEqual(new Set(['underline']));
});
