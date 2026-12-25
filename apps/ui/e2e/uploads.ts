import type { Page } from '@playwright/test';

export interface Upload {
  name: string;
  type: string;
  /** Base64, so that binary survives the trip into the page. */
  data: string;
}

export const text = (name: string, contents: string): Upload => ({
  name,
  type: 'text/plain',
  data: Buffer.from(contents).toString('base64'),
});

/** What a drop or a paste carries: files, as a person would bring them. */
export function transfer(page: Page, files: Upload[]) {
  return page.evaluateHandle((files) => {
    const data = new DataTransfer();
    for (const f of files) {
      const bytes = Uint8Array.from(atob(f.data), (c) => c.codePointAt(0)!);
      data.items.add(new File([bytes], f.name, { type: f.type }));
    }
    return data;
  }, files);
}
