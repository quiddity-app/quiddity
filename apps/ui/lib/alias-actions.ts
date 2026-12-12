import type { Action, ActionProvider } from './actions';
import type { AliasChoices } from './model';

/** What the alias actions are made from. */
export interface AliasSource {
  /** Whether the editor is an entity's properties block. */
  active(): boolean;
  /** The aliases on the `alias::` line at `pos`, which the entity could be
   * renamed to. */
  choices(pos: number): AliasChoices;
  /** Renames the entity, which keeps its old title as an alias. */
  rename(entity: string, name: string): void;
}

/**
 * Actions for a caret on an `alias::` line in an entity's properties block:
 * one for each alias, which renames the entity to it. The alias stays, and the
 * old title becomes an alias as for any rename.
 */
export function aliasActions(source: AliasSource): ActionProvider {
  return ({ pos }) => {
    if (!source.active()) {
      return [];
    }
    const { entity, names } = source.choices(pos);
    return names.map((name): Action => ({
      id: `alias:${name}`,
      label: `Rename to ${name}`,
      note: 'alias',
      run: () => {
        // The menu was built from what the graph held then, and the alias may
        // since have gone, or the block been edited, so it is looked for again.
        if (source.active() && source.choices(pos).names.includes(name)) {
          source.rename(entity, name);
        }
      },
    }));
  };
}
