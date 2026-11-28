const isPlain = (x: unknown): x is Record<string, unknown> => {
  if (typeof x !== 'object' || x === null) {
    return false;
  }
  const proto: unknown = Object.getPrototypeOf(x);
  return proto === Object.prototype || proto === null;
};

/**
 * `next`, but with every part that is equal to the same part of `previous`
 * being that part itself. A read of the graph makes new objects every time,
 * and React can only tell that a block hasn't changed, and skip drawing it,
 * if it is the very object it drew before. Only arrays and plain objects are
 * compared: that is all the replica's answers are made of.
 */
export function share<T>(previous: unknown, next: T): T {
  if (Object.is(previous, next)) {
    return next;
  }
  if (Array.isArray(next) && Array.isArray(previous)) {
    const parts = next.map((x: unknown, i) => share(previous[i], x));
    return (
      parts.length === previous.length &&
      parts.every((x, i) => x === previous[i])
        ? previous
        : parts
    ) as T;
  }
  if (isPlain(next) && isPlain(previous)) {
    const keys = Object.keys(next);
    const parts: Record<string, unknown> = {};
    for (const key of keys) {
      parts[key] = share(previous[key], next[key]);
    }
    const same =
      keys.length === Object.keys(previous).length &&
      keys.every((key) => key in previous && parts[key] === previous[key]);
    return (same ? previous : parts) as T;
  }
  return next;
}

/**
 * What was last handed out for each key, held weakly. A read is `share`d with
 * the answer before it, however long ago that was: an answer that wasn't asked
 * for during one edit's gap is still the one a view may be holding, and an
 * equal one made afresh would draw it all again. Weakly, so that an answer
 * nothing holds any more (a page that was left) is forgotten rather than kept
 * for the life of the session: with nobody to compare identity, there's
 * nothing to keep.
 */
export class Handed {
  private readonly last = new Map<string, WeakRef<object>>();
  /** Drops a key whose answer was collected, unless it has a newer one. */
  private readonly collected = new FinalizationRegistry<string>((key) => {
    if (this.last.get(key)?.deref() === undefined) {
      this.last.delete(key);
    }
  });

  /** `next`, as `share` makes it against what `key` was last given. */
  share<T>(key: string, next: T): T {
    const previous = this.last.get(key)?.deref();
    const shared = share(previous, next);
    if (typeof shared !== 'object' || shared === null) {
      // Equal primitives are already the same, so there is nothing to keep.
      this.last.delete(key);
    } else if (shared !== previous) {
      this.last.set(key, new WeakRef(shared));
      this.collected.register(shared, key);
    }
    return shared;
  }
}
