import { expect, test } from '@playwright/test';

import { staticBackend } from '../lib/backend-static';
import { offered } from '../lib/capabilities';
import { pages, panes, parseView, viewHref } from '../lib/nav';

test('what needs a capability is offered only where there is one', () => {
  const things = [
    { title: 'anywhere' },
    { title: 'files', needs: 'files' as const },
    { title: 'updates', needs: 'updates' as const },
  ];
  const titles = (capabilities: Parameters<typeof offered>[1]) =>
    offered(things, capabilities).map((t) => t.title);
  expect(titles(new Set())).toEqual(['anywhere']);
  expect(titles(new Set(['files']))).toEqual(['anywhere', 'files']);
});

test('a published site offers nothing of who edited it, nor files', async () => {
  const capabilities = await staticBackend.capabilities();
  const titles = [...pages, ...panes].map((t) => t.title);
  const there = new Set(
    offered([...pages, ...panes], capabilities).map((t) => t.title),
  );
  expect(titles.filter((t) => !there.has(t))).toEqual([
    'Audit log',
    'Missing files',
    'MCP activity',
    'Entity History',
  ]);
});

test('every page is recognised at its address', () => {
  for (const { href } of pages) {
    expect(parseView(href, new URLSearchParams()).path).toBe(href);
  }
});

test('the open panes are kept in the address of an entity, and only there', () => {
  for (const { pane, param } of panes) {
    const view = { path: '/', main: '1@2', open: [], panes: [pane] };
    const url = new URL(viewHref(view), 'http://localhost');
    expect(url.searchParams.get(param)).toBe('1');
    expect(parseView(url.pathname, url.searchParams).panes).toEqual([pane]);
    expect(viewHref({ ...view, main: null })).toBe('/');
  }
});
