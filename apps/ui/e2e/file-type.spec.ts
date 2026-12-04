import { expect, test } from '@playwright/test';

import { servedType } from '../lib/file-type';

test('a safe image keeps its type', () => {
  expect(servedType('image/png')).toBe('image/png');
  expect(servedType('IMAGE/JPEG; charset=binary')).toBe('image/jpeg');
});

test('anything else is served as opaque bytes', () => {
  for (const mime of [
    'text/html',
    'text/html; charset=utf-8',
    'image/svg+xml',
    'application/xhtml+xml',
    'image/png/../html',
    '',
  ]) {
    expect(servedType(mime)).toBe('application/octet-stream');
  }
});
