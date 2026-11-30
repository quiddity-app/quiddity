import assert from 'node:assert/strict';
import { test } from 'node:test';

import { convert } from './sonar-tests.mjs';

const spec = (title, status, extra = {}) => ({
  title,
  file: 'about.spec.ts',
  tests: [{ status, results: [{ duration: 12.4, ...extra }] }],
});

test('a file holds each of its tests, under a path from the repository root', () => {
  const report = {
    suites: [
      {
        title: 'about.spec.ts',
        file: 'about.spec.ts',
        specs: [spec('opens', 'expected')],
        suites: [{ title: 'menu', specs: [spec('closes', 'flaky')] }],
      },
    ],
  };
  const xml = convert(report, ['/repo/apps/ui/e2e'], '/repo');
  assert.match(xml, /<file path="apps\/ui\/e2e\/about\.spec\.ts">/);
  assert.match(xml, /<testCase name="opens" duration="12"\/>/);
  assert.match(xml, /<testCase name="menu › closes" duration="12"\/>/);
});

test('failures and skips say so, and what they say is escaped', () => {
  const report = {
    suites: [
      {
        specs: [
          spec('breaks <badly>', 'unexpected', { error: { message: 'expected "a" & got b\nmore' } }),
          spec('waits', 'skipped'),
        ],
      },
    ],
  };
  const xml = convert(report, ['/repo/apps/ui/e2e'], '/repo');
  assert.match(xml, /name="breaks &lt;badly&gt;"[^>]*><failure message="expected &quot;a&quot; &amp; got b"\/>/);
  assert.match(xml, /<skipped message="skipped"\/>/);
});
