import { ChangeSet, Text } from '@codemirror/state';

import { smallestEdit } from './smallest-edit';

/** One splice of a block's text: at `pos`, `len` taken out and `insert` put
 * in. */
export type Splice = [pos: number, len: number, insert: string];

const lines = (text: string) => Text.of(text.split('\n'));

/**
 * What has been typed in a block that the store hasn't confirmed: its text as
 * the store last had it, and the changes made to that here. When the store's
 * text changes under them (another device typing), they are moved over it, so
 * that both stand.
 */
export class Unconfirmed {
  private pending: ChangeSet;

  constructor(private base: string) {
    this.pending = ChangeSet.empty(base.length);
  }

  /** The block as the person typing it sees it. */
  get text(): string {
    return this.pending.apply(lines(this.base)).toString();
  }

  /** A splice of `text`, typed here. */
  type(...[pos, len, insert]: Splice) {
    this.pending = this.pending.compose(
      ChangeSet.of(
        { from: pos, to: pos + len, insert },
        this.pending.newLength,
      ),
    );
  }

  /** The store's text is now `store`: moves what was typed over the change. */
  rebase(store: string) {
    if (store === this.base) {
      return;
    }
    const theirs = ChangeSet.of(
      smallestEdit(this.base, store),
      this.base.length,
    );
    this.pending = this.pending.map(theirs, true);
    this.base = store;
  }

  /** What was typed, as splices of the store's text to be applied in the order
   * given: from the end backwards, so each leaves the offsets before it
   * standing. */
  splices(): Splice[] {
    const made: Splice[] = [];
    this.pending.iterChanges((from, to, _fromB, _toB, inserted) =>
      made.push([from, to - from, inserted.toString()]),
    );
    return made.reverse();
  }
}
