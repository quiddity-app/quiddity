import { expect, test } from '@playwright/test';

import { commitContents } from '../lib/commit-changes';

test("a commit's changes name each entity as it is now, or was if it has gone", () => {
  const contents = commitContents(
    {
      from: null,
      changes: [
        { kind: 'edited', block: '2@1', entity: '1@1', from: 'a', to: 'b' },
        { kind: 'removed', block: '3@1', entity: '3@1', text: 'Gone' },
      ],
      names: { '1@1': 'Then', '3@1': 'Gone' },
    },
    (id) => (id === '1@1' ? 'Now' : undefined),
  );
  expect(contents).toEqual({
    changes: [
      {
        block: '2@1',
        entity: { id: '1@1', title: 'Now', live: true },
        change: { kind: 'edited', from: 'a', to: 'b' },
      },
      {
        block: '3@1',
        entity: { id: '3@1', title: 'Gone', live: false },
        change: { kind: 'removed', text: 'Gone' },
      },
    ],
    total: 2,
    elsewhere: 0,
  });
});
