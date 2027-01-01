import { editBlock, editor, expect, openEntity, test } from './fixtures';
import { hold, release } from './held';

import type { Page } from '@playwright/test';

// A store across IPC may not have what was typed when another device deletes
// the block. These hold its answers back.

const block = 'Designing Data-Intensive Applications';

async function typeAndDelete(page: Page) {
  await openEntity(page, 'Reading list');
  await editBlock(page, block);
  await page.keyboard.press('End');
  await hold(page);
  await page.keyboard.type(' 2e');
  await expect(editor(page)).toContainText(`${block} 2e`);
  await page.evaluate(
    (text) => window.__quiddityRemote!.deleteBlock('Reading list', text),
    block,
  );
}

test('text typed in a block deleted elsewhere stays on screen until dismissed', async ({
  page,
}) => {
  await typeAndDelete(page);
  const notice = page.getByRole('alert').filter({ hasText: 'deleted' });
  await expect(notice).toContainText(`${block} 2e`);
  await release(page);
  await expect(notice).toContainText(`${block} 2e`);
  await notice.getByRole('button', { name: 'Dismiss' }).click();
  await expect(notice).toHaveCount(0);
});
