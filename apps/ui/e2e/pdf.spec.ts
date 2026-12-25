import { readFileSync } from 'node:fs';

import { expect, openEntity, test } from './fixtures';
import { transfer } from './uploads';

import type { Page } from '@playwright/test';

/** A PDF's text drawn at a place on the page, from its bottom left. */
const words = (font: string, x: number, y: number, text: string) =>
  `BT /${font} 24 Tf ${x} ${y} Td (${text}) Tj ET`;

/**
 * A PDF of three pages, each saying which it is, written out by hand. The first
 * has a letter in Symbol, which isn't in the file, and two links: to the web,
 * and to the third page.
 */
function threePages(): string {
  const link = (y: number, action: string) =>
    `<< /Type /Annot /Subtype /Link /Rect [72 ${y} 300 ${y + 24}] /Border [0 0 0] ${action} >>`;
  const contents = [
    `${words('F1', 72, 700, 'This is page one')} ${words('F2', 72, 600, 'a')}`,
    words('F1', 72, 700, 'This is page two'),
    words('F1', 72, 700, 'This is page three'),
  ];
  const page = (contents: number, more = '') =>
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents ${contents} 0 R /Resources << /Font << /F1 9 0 R /F2 10 0 R >> >> ${more} >>`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>',
    page(6, '/Annots [11 0 R 12 0 R]'),
    page(7),
    page(8),
    ...contents.map(
      (c) => `<< /Length ${c.length} >>\nstream\n${c}\nendstream`,
    ),
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>',
    link(500, '/A << /S /URI /URI (https://example.test/paper) >>'),
    link(400, '/Dest [5 0 R /Fit]'),
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = objects.map((object, i) => {
    const at = pdf.length;
    pdf += `${i + 1} 0 obj\n${object}\nendobj\n`;
    return at;
  });
  const xref = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const at of offsets) {
    pdf += `${String(at).padStart(10, '0')} 00000 n \n`;
  }
  return `${pdf}trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
}

/** Adds a PDF with these contents to a page, which shows its block. */
async function addPdf(page: Page, contents = threePages()) {
  await openEntity(page, 'Reading list');
  await page.locator('main article h1').dispatchEvent('drop', {
    dataTransfer: await transfer(page, [
      {
        name: 'paper.pdf',
        type: 'application/pdf',
        data: Buffer.from(contents, 'latin1').toString('base64'),
      },
    ]),
  });
}

const show = (page: Page) =>
  page.getByRole('button', { name: 'Show paper.pdf' });
const viewer = (page: Page) =>
  page.getByRole('region', { name: 'paper.pdf', exact: true });
const pageNumber = (page: Page) =>
  page.getByRole('textbox', { name: 'Page', exact: true });

test('a PDF is shown in the page when asked for, and pdf.js is only fetched then', async ({
  page,
}) => {
  const fetched: { path: string; ok: boolean }[] = [];
  page.on('response', (response) => {
    fetched.push({
      path: new URL(response.url()).pathname,
      ok: response.ok(),
    });
  });
  const pdfjs = () =>
    fetched.filter(({ path }) => /pdf\.worker|\/pdfjs\//.test(path));

  await addPdf(page);
  await expect(show(page)).toBeVisible();
  await expect(
    page.getByRole('link', { name: 'Download paper.pdf' }),
  ).toBeVisible();
  expect(pdfjs()).toEqual([]);

  await show(page).click();
  await expect(viewer(page).getByText('This is page one')).toBeVisible();
  await expect(page.getByText('of 3', { exact: true })).toBeVisible();
  // The font the file names and doesn't have is the app's own copy.
  await expect
    .poll(() => pdfjs().map(({ path }) => path))
    .toContain('/pdfjs/standard_fonts/FoxitSymbol.pfb');
  expect(pdfjs().filter(({ ok }) => !ok)).toEqual([]);

  await page.getByRole('button', { name: 'Hide paper.pdf' }).click();
  await expect(viewer(page)).toHaveCount(0);
});

test('the text that can be selected lies over the drawing of it', async ({
  page,
}) => {
  await addPdf(page);
  await show(page).click();
  const text = viewer(page).getByText('This is page one');
  await expect(text).toBeVisible();

  // The words are 72 across and 700 up a page of 612 by 792, at 24 points.
  const sheet = (await viewer(page).locator('.page').first().boundingBox())!;
  const box = (await text.boundingBox())!;
  const point = sheet.width / 612;
  expect(sheet.height / sheet.width).toBeCloseTo(792 / 612, 1);
  expect((box.x - sheet.x) / point).toBeCloseTo(72, 0);
  expect(box.height / point).toBeGreaterThan(20);
  expect(box.height / point).toBeLessThan(32);
  const baseline = (sheet.y + sheet.height - (box.y + box.height)) / point;
  expect(baseline).toBeGreaterThan(690);
  expect(baseline).toBeLessThan(705);

  // And there is a drawing: something darker than paper where the words are.
  await expect
    .poll(() =>
      viewer(page)
        .locator('canvas')
        .first()
        .evaluate((canvas: HTMLCanvasElement) => {
          const scale = canvas.width / 612;
          const { data } = canvas
            .getContext('2d')!
            .getImageData(72 * scale, 70 * scale, 180 * scale, 24 * scale);
          return data.some((value, i) => i % 4 === 0 && value < 100);
        }),
    )
    .toBe(true);
});

test('its pages can be stepped through, gone to and zoomed', async ({
  page,
}) => {
  await addPdf(page);
  await show(page).click();
  const previous = page.getByRole('button', { name: 'Previous page' });
  const next = page.getByRole('button', { name: 'Next page' });
  await expect(previous).toBeDisabled();

  await next.click();
  await expect(pageNumber(page)).toHaveValue('2');
  await expect(viewer(page).getByText('This is page two')).toBeInViewport();

  // Past the end is the end, as is what isn't a number where it was.
  await pageNumber(page).fill('99');
  await pageNumber(page).press('Enter');
  await expect(pageNumber(page)).toHaveValue('3');
  await expect(next).toBeDisabled();
  await pageNumber(page).fill('x');
  await pageNumber(page).press('Enter');
  await expect(pageNumber(page)).toHaveValue('3');

  const sheet = viewer(page).locator('.page').last();
  const width = async () => (await sheet.boundingBox())!.width;
  const fitted = await width();
  await page.getByRole('button', { name: 'Zoom in' }).click();
  await expect.poll(width).toBeGreaterThan(fitted * 1.05);
  await page.getByRole('button', { name: 'Fit width' }).click();
  await expect.poll(width).toBeCloseTo(fitted, 0);
});

test("a PDF's links go out of the app, or to its own pages", async ({
  page,
}) => {
  await addPdf(page);
  await show(page).click();
  const opened: string[] = [];
  await page.exposeFunction('noteOpened', (url: string) => opened.push(url));
  await page.evaluate(() => {
    window.open = (url) => {
      (window as unknown as { noteOpened(url: string): void }).noteOpened(
        String(url),
      );
      return null;
    };
  });
  const address = page.url();
  const links = viewer(page).locator('.linkAnnotation a');
  await links.first().click();
  await expect.poll(() => opened).toEqual(['https://example.test/paper']);
  // From the keyboard as well.
  await links.first().press('Enter');
  await expect.poll(() => opened.length).toBe(2);
  await links.last().click();
  await expect(pageNumber(page)).toHaveValue('3');
  expect(page.url()).toBe(address);
});

test('selecting text in a PDF neither edits its block nor selects blocks', async ({
  page,
}) => {
  await addPdf(page);
  await show(page).click();
  const text = viewer(page).getByText('This is page one');
  await text.click();
  await expect(page.locator('.cm-content')).toHaveCount(0);

  // A drag out of the bottom of the viewer passes over the blocks after it.
  const from = (await text.boundingBox())!;
  await page.mouse.move(from.x + 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width - 2, from.y + from.height / 2, {
    steps: 5,
  });
  expect(await page.evaluate(() => getSelection()?.toString())).toContain(
    'page one',
  );
  await page.mouse.move(from.x, 5, { steps: 5 });
  await page.mouse.up();
  await expect(page.locator('[data-selected]')).toHaveCount(0);
  await expect(viewer(page)).toBeVisible();
});

test('a file that only says it is a PDF says so, and can still be downloaded', async ({
  page,
}) => {
  await addPdf(page, '<html>not a PDF</html>');
  await show(page).click();
  await expect(
    page.getByText('Can’t show paper.pdf. It isn’t a PDF'),
  ).toBeVisible();
  await expect(
    page.getByRole('link', { name: 'Download paper.pdf' }),
  ).toBeVisible();
});

test("a PDF opens under the app's content security policy", async ({
  page,
}) => {
  const { app } = JSON.parse(
    readFileSync('../app/src-tauri/tauri.conf.json', 'utf8'),
  ) as { app: { security: { csp: Record<string, string> } } };
  // Tauri adds the hashes of Next's inline scripts when it builds the app.
  const policy = Object.entries({
    ...app.security.csp,
    'script-src': `${app.security.csp['script-src']} 'unsafe-inline'`,
  })
    .map(([directive, sources]) => `${directive} ${sources}`)
    .join('; ');
  await page.route('**/*', async (route) => {
    if (route.request().resourceType() !== 'document') {
      await route.fallback();
      return;
    }
    const response = await route.fetch();
    await route.fulfill({
      response,
      headers: { ...response.headers(), 'content-security-policy': policy },
    });
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      console.error(`blocked ${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  const said: string[] = [];
  page.on('console', (message) => said.push(message.text()));

  await addPdf(page);
  await show(page).click();
  await expect(viewer(page).getByText('This is page one')).toBeVisible();
  await expect(viewer(page).locator('canvas').first()).toBeVisible();
  // pdf.js reads the file on the page's own thread if its worker is blocked.
  expect(said.filter((text) => /blocked|fake worker/.test(text))).toEqual([]);
});
