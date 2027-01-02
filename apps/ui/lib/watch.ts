// Questions the page asks once and goes on being told the answer to. The replica
// answers them for now and the shell will, so a question is plain data and an
// answer says what it rests on (`docs/Optimistic rendering.md`).

import type { Entity, EntityId, EntityRef, Reference, Use } from './model';

/** What can be watched. It must survive `JSON.stringify`, which is how it will
 * cross to the shell and how two askers of one thing share it. */
export type Query =
  | { read: 'entities' }
  /** An entity as the store has it: `Graph.watchOutline` draws over it. */
  | { read: 'entity'; id: EntityId }
  /** An entity's title alone, or null where it has gone. */
  | { read: 'title'; id: EntityId }
  | { read: 'favourites' }
  | { read: 'references'; id: EntityId }
  | { read: 'unlinkedReferences'; id: EntityId }
  | { read: 'uses'; id: EntityId };

interface Values {
  entities: EntityRef[];
  entity: Entity;
  title: string | null;
  favourites: EntityRef[];
  references: Reference[];
  unlinkedReferences: Reference[];
  uses: Use[];
}

export type Value<Q extends Query> = Values[Q['read']];

/** What an answer rests on. */
export interface Stamp {
  /** The store's state as it answered: it goes up with each change the store
   * tells of. */
  revision: number;
  /** The page numbers the edits it draws before the store has them, counting
   * up from one. The answer includes all of them up to this one. */
  edits: number;
}

export type Answer<T> = Stamp & ({ value: T } | { error: unknown });

type Listener = (answer: Answer<unknown>) => void;

interface Watched {
  readonly query: Query;
  readonly listeners: Set<Listener>;
  last?: Answer<unknown>;
  /** `overtaken`: something changed after the store was asked, so it is asked
   * again once it has answered. */
  asking: 'idle' | 'waiting' | 'overtaken';
}

/** Whether a watcher has anything to hear. A new revision alone is nothing:
 * the value is what it was. More of the page's edits being included is, as
 * the page can then stop drawing them itself. */
function news(
  last: Answer<unknown> | undefined,
  next: Answer<unknown>,
): boolean {
  if (last === undefined || next.edits > last.edits) {
    return true;
  }
  if ('error' in next) {
    return !('error' in last) || String(next.error) !== String(last.error);
  }
  // The graph hands out the same object for an answer that hasn't changed.
  return !('value' in last) || !Object.is(next.value, last.value);
}

/**
 * The questions being watched, and when each is asked again: every one, after
 * any change, with only what is news passed on. So no watcher has to know what
 * affects its answer.
 */
export class Watches {
  private readonly watched = new Map<string, Watched>();
  private due = false;

  /** `ask` answers in the store's own time, and doesn't reject: a question
   * that can't be answered has an `error`. */
  constructor(
    private readonly ask: (query: Query) => Promise<Answer<unknown>>,
  ) {}

  /** Tells `listener` the answer to `query`, now and each time there is news,
   * until the function returned is called. */
  watch<Q extends Query>(
    query: Q,
    listener: (answer: Answer<Value<Q>>) => void,
  ): () => void {
    const key = JSON.stringify(query);
    const heard = listener as Listener;
    let entry = this.watched.get(key);
    if (entry === undefined) {
      entry = { query, listeners: new Set([heard]), asking: 'idle' };
      this.watched.set(key, entry);
      void this.refresh(entry);
    } else {
      const { listeners } = entry;
      listeners.add(heard);
      const shared = entry;
      queueMicrotask(() => {
        if (listeners.has(heard) && shared.last !== undefined) {
          heard(shared.last);
        }
      });
    }
    const { listeners } = entry;
    return () => {
      listeners.delete(heard);
      if (
        listeners.size === 0 &&
        this.watched.get(key)?.listeners === listeners
      ) {
        this.watched.delete(key);
      }
    };
  }

  /** The graph has changed: asks again, once whatever the change has to draw
   * at once is on its way, and once for a run of changes made together. */
  changed() {
    if (this.due || this.watched.size === 0) {
      return;
    }
    this.due = true;
    setTimeout(() => {
      this.due = false;
      for (const entry of this.watched.values()) {
        void this.refresh(entry);
      }
    }, 0);
  }

  /** Asks about `entry`, with never more than one question out for it. */
  private async refresh(entry: Watched): Promise<void> {
    if (entry.asking !== 'idle') {
      entry.asking = 'overtaken';
      return;
    }
    entry.asking = 'waiting';
    const answer = await this.ask(entry.query);
    if (news(entry.last, answer)) {
      entry.last = answer;
      for (const listener of entry.listeners) {
        listener(answer);
      }
    }
    // `changed` may have been called while the store was answering.
    const overtaken = (entry.asking as Watched['asking']) === 'overtaken';
    entry.asking = 'idle';
    if (overtaken && entry.listeners.size > 0) {
      void this.refresh(entry);
    }
  }
}
