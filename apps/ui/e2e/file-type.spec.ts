import { expect, test } from '@playwright/test';

import { isPdf, servedType } from '../lib/file-type';

test('a type that is safe to open is kept', () => {
  expect(servedType('image/png')).toBe('image/png');
  expect(servedType('IMAGE/JPEG; charset=binary')).toBe('image/jpeg');
  expect(servedType('Application/PDF; version=1.7')).toBe('application/pdf');
});

test('anything else is served as opaque bytes', () => {
  for (const mime of [
    'text/html',
    'text/html; charset=utf-8',
    'image/svg+xml',
    'application/xhtml+xml',
    'image/png/../html',
    'application/pdfx',
    '',
  ]) {
    expect(servedType(mime)).toBe('application/octet-stream');
  }
});

test('a PDF is known by its type, however it is written', () => {
  expect(isPdf('application/pdf')).toBe(true);
  expect(isPdf('Application/PDF; version=1.7')).toBe(true);
  expect(isPdf('application/pdfx')).toBe(false);
});
