import { Annotation } from '@codemirror/state';

/** Marks changes that came from the graph, which must not go back to it. */
export const fromGraph = Annotation.define<boolean>();

/** Marks a change made by an action of the actions menu: it isn't typing, so
 * it opens no completion list. */
export const fromAction = Annotation.define<boolean>();
