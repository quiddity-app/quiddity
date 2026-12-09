import { EditorSelection } from '@codemirror/state';

import { fromAction } from './cm-annotations';

import type { Action, ActionProvider } from './actions';
import type { KeySuggestion } from './model';

/** How many properties the menu offers. */
const MAX_OFFERED = 8;
/** More than any graph has keys, for checking a suggestion still stands. */
const ALL = 100_000;

/** What the property actions are made from. */
export interface PropertySuggestions {
  /** Whether the editor is an entity's properties block. */
  active(): boolean;
  /** The keys the block probably lacks, likeliest first. */
  suggest(limit: number): KeySuggestion[];
}

/**
 * Actions for a caret in an entity's properties block: one for each property
 * the block probably lacks, the likeliest first (the ranking is the graph's:
 * `View::suggest_properties`). Choosing one starts a line for it at the end of
 * the block and leaves the caret where its value goes.
 */
export function propertyActions(source: PropertySuggestions): ActionProvider {
  return () => {
    if (!source.active()) {
      return [];
    }
    return source.suggest(MAX_OFFERED).map((suggestion): Action => ({
      id: `property:${suggestion.key}`,
      label: `${suggestion.key}::`,
      note: `${suggestion.uses} ${suggestion.uses === 1 ? 'use' : 'uses'}`,
      run: (view) => {
        // The menu was built from what the graph held then. Another device may
        // since have put a block before this one or given the entity the key,
        // and a line added now would be no property, or a repeat.
        if (
          !source.active() ||
          !source.suggest(ALL).some((s) => s.key === suggestion.key)
        ) {
          return;
        }
        const { doc } = view.state;
        // An empty last line was only waiting for a property.
        const line = `${suggestion.line} `;
        const waiting = doc.length === 0 || doc.line(doc.lines).length === 0;
        const insert = waiting ? line : `\n${line}`;
        view.dispatch({
          changes: { from: doc.length, insert },
          selection: EditorSelection.cursor(doc.length + insert.length),
          annotations: fromAction.of(true),
          userEvent: 'input.complete',
          scrollIntoView: true,
        });
      },
    }));
  };
}
