import type { ChangeContents, CommitChanges, EntityId } from './model';

/**
 * What the shell read of a commit, as the page shows any change. The shell
 * names each entity as it was; `titleNow` is what one that is still there is
 * called, by whichever ID, and undefined for one that isn't.
 */
export function commitContents(
  { changes, names }: CommitChanges,
  titleNow: (id: EntityId) => string | undefined,
): ChangeContents {
  return {
    changes: changes.map(({ block, entity: id, ...change }) => {
      const now = titleNow(id);
      return {
        block,
        entity: {
          id,
          title: now ?? names[id] ?? id,
          live: now !== undefined,
        },
        change,
      };
    }),
    total: changes.length,
    elsewhere: 0,
  };
}
