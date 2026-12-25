import { EditorSelection } from '@codemirror/state';

import { fromAction } from './cm-annotations';
import { linkAt } from './completion';

import type { Action, ActionProvider } from './actions';
import type { LinkChoice, Pick } from './model';

/** What the link actions are made from. */
export interface LinkSource {
  /** Every way of writing the link `key` so that it reaches an entity it
   * reaches now. Throws for text that isn't a link. */
  choices(key: string): LinkChoice[];
  /** Counts the choice that was made. */
  pick(pick: Pick): void;
}

/** What a choice tells a person who has to pick between them. */
function detail(choice: LinkChoice): string {
  return choice.properties
    .map((p) => (p.value === null ? `#${p.key}` : `${p.key}: ${p.value}`))
    .join(' · ');
}

/**
 * Actions for a caret inside a `[[link]]`:
 *
 * - **Ambiguous**: a link that reaches several entities offers a way of
 *   writing it for each one, as the name already written with the qualifiers
 *   that pick it out.
 * - **Aliases**: a link that reaches one entity offers each of the names it
 *   answers to (its title and its aliases), with whatever qualifiers that name
 *   needs to still reach it.
 *
 * Each replaces the link's text and leaves the caret at the end of it.
 */
export function linkActions(source: LinkSource): ActionProvider {
  return ({ state, pos }) => {
    const span = linkAt(state, pos);
    if (!span) {
      return [];
    }
    const key = state.doc.sliceString(span.from, span.to);
    let choices: LinkChoice[];
    try {
      choices = source.choices(key);
    } catch {
      return []; // Not a link the graph can read, so nothing to say of it.
    }
    const replace =
      (choice: LinkChoice): Action['run'] =>
      (view) => {
        // The graph can change under an open menu without this block's text
        // changing (another device made a second Jane), so the choice is
        // checked again: View only offers a link that reaches its entity and
        // no other, so being offered still is being valid still.
        try {
          const now = source.choices(key);
          if (
            now.every(
              (c) =>
                !(c.link === choice.link && c.entity.id === choice.entity.id),
            )
          ) {
            return;
          }
        } catch {
          return;
        }
        view.dispatch({
          changes: { from: span.from, to: span.to, insert: choice.link },
          selection: EditorSelection.cursor(span.from + choice.link.length),
          annotations: fromAction.of(true),
          userEvent: 'input.complete',
          scrollIntoView: true,
        });
        source.pick({ entity: choice.entity.id, qualifiers: choice.keys });
      };
    const others = choices.filter((c) => c.link !== key);
    const entities = new Set(choices.map((c) => c.entity.id));
    if (entities.size > 1) {
      return others
        .filter((c) => c.written)
        .map((c) => ({
          id: `link:entity:${c.entity.id}`,
          label: c.link,
          note: 'this one',
          detail: detail(c),
          run: replace(c),
        }));
    }
    return others.map((c) => ({
      id: `link:name:${c.link}`,
      label: c.link,
      note: c.alias ? 'alias' : 'title',
      run: replace(c),
    }));
  };
}
