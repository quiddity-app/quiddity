/*
 * Whether the journal calendar fits in the margin beside the page's column.
 * The margin measures it (`components/journal-picker.tsx`) and the strip's
 * button reads it, so the two never disagree and neither has a width written
 * into it: the calendar is as wide as its content, and the room is however
 * much the page leaves.
 */
let fits = false;
const listeners = new Set<() => void>();

export const journalRoom = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  get: (): boolean => fits,
  set(next: boolean) {
    if (next !== fits) {
      fits = next;
      for (const listener of listeners) {
        listener();
      }
    }
  },
};
