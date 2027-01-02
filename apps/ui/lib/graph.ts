import init, {
  Replica,
  mergeVersions,
  readDevice,
  versionCovers,
} from './wasm/quiddity_wasm';
import { commitContents } from './commit-changes';
import { debounce } from './debounce';
import { Handed } from './share';
import { noteUnopened, trackBoot } from './boot-progress';
import { guessMerge, mergeOutline, type Merge } from './outline-merge';
import { moveOutline, pruneOutline, type Move } from './outline-move';
import { guessSplit, splitAt, splitOutline, type Split } from './outline-split';
import { Unconfirmed } from './unconfirmed';
import { added, retype, Unseen, type Drawing } from './unseen';
import { Watches, type Answer, type Query, type Value } from './watch';
import { withTimeout } from './timeout';
import { wasmReady } from './wasm-ready';
import { subscribeSyncStatus, syncStatus } from './sync-status';
import { stopEditing } from './leaving';
import { chooseBackend } from './backend';
import {
  loadCapabilities,
  noCapabilities,
  type Capabilities,
  type Capability,
} from './capabilities';

import type { Begin, GraphList, Problem, Recovery } from './recovery';
import type {
  Block,
  AliasChoices,
  BlockHit,
  Check,
  Connections,
  ContactsStatus,
  Device,
  LocalNetwork,
  SyncDetails,
  Entity,
  EntityId,
  Dependents,
  EntityRef,
  Merged,
  PastedText,
  Pick,
  Picked,
  KeyHit,
  KeySuggestion,
  LinkChoice,
  Reference,
  Rejoined,
  Use,
  ValueHit,
  Start,
  Stats,
  AuditEvent,
  AuditLog,
  ChangeContents,
  CommitChanges,
  EntityHistoryLog,
  Summary,
  FileItem,
  TrashItem,
  TitleHit,
} from './model';

/** Where the graph lives: the Tauri shell, or memory for plain-browser dev. */
export interface Backend {
  /** What can be done here. A method that only some backends have is there if
   * its capability is named. */
  capabilities(): Promise<Capabilities>;
  load(): Promise<Uint8Array>;
  /** `typed` names the blocks the updates were typed in, when that is all
   * they are: the shell holds typing back from devices that can't see it. */
  push(updates: Uint8Array, typed: string[]): Promise<void>;
  /** The blocks being edited, which other devices see. Backends with no
   * other devices don't have it. */
  focus?(blocks: string[]): Promise<void>;
  /** The page is shown again, after the screen was off or the app in the
   * background, so the network may have changed under it. Backends with no
   * network don't have it. */
  networkChanged?(): Promise<void>;
  /** Someone is looking, and may have just let this device in on another:
   * tries again the devices that refused it. Backends with no network don't
   * have it. */
  retryRefused?(): Promise<void>;
  /** Calls `onUpdates` with what other devices change, for as long as the
   * page lives or until it is called again. `have` is the version the page is
   * at, and what it lacks is sent first. Backends with no other devices don't
   * have it. */
  subscribe?(
    onUpdates: (updates: Uint8Array) => void,
    have: Uint8Array,
  ): Promise<void>;
  /** While the backend is holding answers back, a promise of when it lets them
   * go; otherwise undefined. Only the memory backend does, to play a store
   * that takes its time. */
  held?(): Promise<void> | undefined;
  /** Calls `onStatus` with how this device stands with the others, now and
   * each time that changes. Backends with nothing to sync with don't have it. */
  subscribeStatus?(onStatus: (details: SyncDetails) => void): Promise<void>;
  /** Counts what was picked from a list, for ranking the next one. Backends
   * that remember nothing don't have it. */
  pick?(pick: Pick): Promise<void>;
  /** Calls `onPicked` with what has been picked, now and each time that
   * changes, for as long as the page lives. */
  subscribePicked?(onPicked: (picked: Picked) => void): Promise<void>;
  /** This device's ID, for letting it in from another device (`pairing`). */
  deviceId?(): Promise<string>;
  /** Lets another device in, given the ID it shows (`pairing`). Rejects with
   * the reason if the ID is not one. */
  allowDevice?(device: string): Promise<void>;
  /** Takes the graph `device` has offered this device, which has none, or
   * turns it down and stops letting that device in (`pairing`). */
  answerOffer?(device: string, answer: 'accept' | 'decline'): Promise<void>;
  /** Whether the app may find devices on the local network (`pairing`). */
  localNetwork?(): Promise<LocalNetwork>;
  /** Asks the user to allow it (`pairing`). */
  allowLocalNetwork?(): Promise<LocalNetwork>;
  /** Where the phone's contacts stand (`contacts`). */
  contactsStatus?(): Promise<ContactsStatus>;
  /** Makes the phone's contacts `graph`'s, the one shown, turning them on if
   * they are off, which asks for the permission if it hasn't been given
   * (`contacts`). Rejects with the reason if it couldn't be done, and if another
   * graph is shown by the time the shell hears of it. */
  contactsEnable?(graph: string): Promise<ContactsStatus>;
  /** Turns them off, whichever graph's they are (`contacts`). That graph first
   * takes in what was edited on the phone, if it can. */
  contactsDisable?(): Promise<ContactsStatus>;
  /** Says which page a waiting contact is, or with null that it is a new one
   * (`contacts`). */
  contactsChoose?(
    graph: string,
    row: string,
    page: string | null,
  ): Promise<ContactsStatus>;
  /** Takes every waiting contact of `graph` there is no doubt about
   * (`contacts`). */
  contactsAccept?(
    graph: string,
    shown: [string, string | null][],
  ): Promise<ContactsStatus>;
  /** Says whether contacts made on the phone wait to be looked over
   * (`contacts`). */
  contactsReview?(review: boolean): Promise<ContactsStatus>;
  /** Keeps a file's bytes and returns their hash, in hex, which is what the
   * graph then refers to them by (`files`). */
  putBlob?(bytes: Uint8Array): Promise<string>;
  /** The bytes with this hash (`files`). Rejects if this device doesn't have them (yet):
   * another device may have them, and they arrive when it is reached. */
  getBlob?(hash: string): Promise<Uint8Array>;
  /** Which of these files, by hash, this device doesn't have yet (`files`). */
  lackingBlobs?(hashes: readonly string[]): Promise<string[]>;
  /** What a commit changed, read from the blobs the shell keeps for it, so
   * it works where compaction has dropped the changes themselves. Rejects
   * with the reason if this device doesn't have them (yet)
   * (`commit-contents`). */
  commitChanges?(key: string): Promise<CommitChanges>;
  /** Why the graph on this device couldn't be opened, if it couldn't. Only
   * the app has a graph on disk to fail to open. */
  startupProblem?(): Promise<Problem | null>;
  /** Goes on after `startupProblem`, as the user chose. Rejects with the
   * reason if that didn't work either. */
  recover?(how: Recovery): Promise<void>;
  /** The graphs on this device and which is open, or null where there is
   * only the one (a browser, a published build). Only the app keeps several. */
  graphs?(): Promise<GraphList | null>;
  /** Opens another graph in the shell, which saves the one being left. The
   * page must start over afterwards: what it holds is the old graph. */
  switchGraph?(name: string): Promise<void>;
  /** Makes a graph and opens it: empty and of its own, or (`sync`) blank, to
   * be filled from another device that has the graph. Rejects with the reason
   * if the name won't do. */
  createGraph?(name: string, sync: boolean): Promise<void>;
  /** Takes a graph off this device's list, keeping its files until they are
   * deleted for good. If it is the one shown, another is shown in its place,
   * so the page must start over afterwards, as for `switchGraph`. Rejects with
   * the reason: it is the only graph, or has the phone's contacts. */
  removeGraph?(name: string): Promise<void>;
  /** Puts a removed graph back on the list, and resolves to its name there. */
  restoreGraph?(id: string): Promise<string>;
  /** Deletes a removed graph from this device for good. */
  deleteRemovedGraph?(id: string): Promise<void>;
  /** Starts again from the graph `device` holds, keeping what was changed here
   * that the others never received (`rejoin`). The page must start over
   * afterwards, as for `switchGraph`. Rejects with the reason, having changed
   * nothing, if it couldn't. */
  rejoin?(device: string): Promise<Rejoined>;
  /** Whether this device has no graph yet, and is waiting to be told to start
   * one or to join another device's. Only the app has a graph to lack. */
  firstRun?(): Promise<boolean>;
  /** Begins the graph on a device that has none, as the user chose. Rejects
   * with the reason if it couldn't. */
  beginGraph?(how: Begin): Promise<void>;
  /** Set where edits last only as long as the page, so that it can say so. */
  keeps?: 'nothing';
  /** Calls `save` when the app is about to close, which waits a while for it
   * to say that everything has been sent. Only the app can be held open. */
  onClosing?(save: () => Promise<boolean>): void;
  /** Whether this device is waiting for a graph from another device: it
   * chose to join, and none has arrived. */
  joining?(): Promise<boolean>;
}

/** A step undone or redone, and the entities it changed that are still there. */
export interface Stepped {
  kind: 'undo' | 'redo';
  entities: EntityRef[];
}

/** Views catch up this long after typing stops; structure changes at once.
 * Typing that doesn't stop is caught up with every `NOTIFY_MAX_MS` instead. */
const NOTIFY_MS = 120;
const NOTIFY_MAX_MS = 1000;
/** Typing is one undo step until it pauses this long. */
const TYPING_MS = 800;
/** The shell hears of edits this long after the last one, and no more than
 * `PUSH_MAX_MS` after the first it hasn't heard of: saving can't wait for
 * someone to stop typing. */
const PUSH_MS = 300;
const PUSH_MAX_MS = 1000;
const RETRY_MS = 2000;
/** How often closing tries to send what the shell hasn't seen. */
const SETTLE_TRIES = 5;
/** A push that hasn't been answered by now is taken as failed and tried again,
 * since one that never returns would hold up every push behind it. */
const PUSH_TIMEOUT_MS = 15_000;

/** Today's date as `YYYY-MM-DD`, where the user is. */
export function today(): string {
  const d = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** The reads that say which entities there are, what they are called and
 * what decides that: not what is written in their blocks. Typing in an
 * ordinary block can't change them (`spliceText` says when), and the list of
 * every entity is the dearest thing to read again. `journals` isn't one: it
 * leaves out an earlier day with nothing written in it, so typing the first
 * words into one changes it. */
const aboutEntities = (key: string) =>
  ['entities', 'favourites', 'start', 'devices'].includes(key) ||
  key.startsWith('m:');

/** What was typed in a block that was deleted elsewhere before the store had
 * it: the whole block as the person typing saw it. */
export interface LostTyping {
  /** Tells the entries apart: one block can lose typing more than once. */
  key: number;
  text: string;
}

/** A change to the outline that the page draws before the store has made it. */
type Structural =
  | ({ kind: 'split' } & Split)
  | ({ kind: 'merge' } & Merge)
  | { kind: 'move'; how: Move; ids: string[] }
  | { kind: 'delete'; ids: string[] };

/** What the store hasn't taken yet, in the order it was done. */
type Queued =
  /** `edit` is the number of the first edit in the step: see `Stamp.edits`. */
  | { kind: 'typing'; id: string; typing: Unconfirmed; edit: number }
  | (Structural & { edit: number })
  /** Anything else that had to wait for one of those: it may name a new block,
   * or be about the text either side of a cut or a join. */
  | { kind: 'then'; run: () => void };

/**
 * The UI's replica of the graph. Reads are answered locally and kept until the
 * next edit; edits apply locally, tell subscribers, and go to the shell as
 * updates a moment later, so a character typed appears without waiting on IPC.
 *
 * A read made again after an edit gives back, for each part of the answer that
 * the edit didn't change, the object it gave before, however long ago
 * (`Handed`), so a view can
 * tell that a block is the same block and not draw it again.
 */
export class Graph {
  private revision = 0;
  private readonly listeners = new Set<() => void>();
  private cache = new Map<string, unknown>();
  /** `propertyTakesRefs`, until the next `notify`. */
  private readonly takesRefs = new Map<string, boolean>();
  /** What was last handed out for each read, however long ago, for the next
   * to share with. */
  private readonly handed = new Handed();
  private pushed: Uint8Array;
  /** Blocks typed in since the last push, and whether anything else changed. */
  private readonly typed = new Set<string>();
  private structural = false;
  /** The block being edited, as other devices are told. */
  private focused: string | undefined;
  /** Whether the page is hidden, as a phone's screen going off hides it. */
  private hidden = false;
  /** What the shell was last told, to say nothing twice. */
  private reported = '';
  private pushing: Promise<void> = Promise.resolve();
  private readonly pushSoon = debounce(
    () => void this.flush(),
    PUSH_MS,
    PUSH_MAX_MS,
  );
  private retryTimer: ReturnType<typeof setTimeout> | undefined;
  /** Typing views haven't been told of yet. */
  private readonly typingNotice = debounce(
    () => this.notify(),
    NOTIFY_MS,
    NOTIFY_MAX_MS,
  );
  private typingTimer: ReturnType<typeof setTimeout> | undefined;
  /** What has been picked, as the backend last said. */
  private picked: Picked = { entities: {}, qualifiers: {} };
  /** What the replica ranks by at the moment. */
  private rankedBy = this.picked;

  constructor(
    private replica: Replica,
    private backend: Backend,
    private readonly capabilities: Capabilities,
  ) {
    this.pushed = replica.version();
  }

  /** For `useSyncExternalStore`. */
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** Changes whenever something a view may have read has. */
  getRevision = () => this.revision;

  private notify() {
    this.typingNotice.cancel();
    this.takesRefs.clear();
    this.revision++;
    for (const l of this.listeners) {
      l();
    }
    this.watches.changed();
  }

  /** Tells subscribers now of typing they haven't heard about yet. Call
   * before a view that was being typed in goes back to showing the graph. */
  settle() {
    // Typing the store hasn't taken tells nobody, and a block it hasn't made
    // is drawn from that typing.
    if (this.typingNotice.pending || this.restructuring) {
      this.notify();
    }
  }

  /** Forgets what has been read, except, if `entitiesKept`, what only says
   * which entities there are and what they are called, which typing that
   * kept them leaves true. `handed` remembers what each read gave, for the
   * next to share with. */
  private invalidate(entitiesKept = false) {
    const kept = new Map<string, unknown>();
    if (entitiesKept) {
      for (const [key, value] of this.cache) {
        if (aboutEntities(key)) {
          kept.set(key, value);
        }
      }
    }
    this.cache = kept;
  }

  private read<T>(key: string, read: () => unknown): T {
    if (!this.cache.has(key)) {
      this.cache.set(key, this.handed.share(key, read()));
    }
    return this.cache.get(key) as T;
  }

  entity = (id: EntityId) =>
    this.asQueued(this.read<Entity>(`e:${id}`, () => this.replica.entity(id)));
  entities = () =>
    this.read<EntityRef[]>('entities', () => this.replica.entities());
  summaries = () =>
    this.read<Summary[]>('summaries', () => this.replica.summaries());
  /** The files in the graph, whether or not their bytes are on this device. */
  files = () => this.read<FileItem[]>('files', () => this.replica.files());
  /** What is in the trash, the latest deleted first. */
  trash = () => this.read<TrashItem[]>('trash', () => this.replica.trash());
  /** What in the rest of the graph depends on these entities. */
  dependents = (ids: readonly EntityId[]) =>
    this.read<Dependents>(`dependents:${JSON.stringify(ids)}`, () =>
      this.replica.dependents([...ids]),
    );
  /** The formats besides its name that a journal's day may be written in to
   * link to it: a setting of the graph. */
  journalAliases = () =>
    this.read<string[]>('journalAliases', () => this.replica.journalAliases());

  /** Sets them: each journal then answers to its day in all of them. */
  setJournalAliases(formats: readonly string[]) {
    this.confirm();
    this.replica.setJournalAliases([...formats]);
    this.edited(undefined);
  }

  stats = () => this.read<Stats>('stats', () => this.replica.stats());
  /** Reads the whole graph again, so it is asked for only when wanted. */
  check = () => this.read<Check>('check', () => this.replica.check());

  /** The retained history by node and by entity. */
  audit = () => this.read<AuditLog>('audit', () => this.replica.audit());
  /** What the retained history says about one entity, all of its changes. */
  entityAudit = (id: EntityId) =>
    this.read<EntityHistoryLog>(`ea:${id}`, () => this.replica.entityAudit(id));
  /** What a change did, or only what it did in the entity `only`. It isn't
   * kept: someone opens a change now and then, and it is theirs to hold. The
   * work is done in this thread, and can take a second for an old change to a
   * big graph, so it waits for what the page has to say about that to be drawn. */
  async changeContents(
    { node, counter, ops }: AuditEvent,
    only?: EntityId,
  ): Promise<ChangeContents> {
    await new Promise((drawn) => {
      requestAnimationFrame(() => setTimeout(drawn, 0));
    });
    return this.replica.changeContents(
      node,
      counter,
      ops,
      only,
    ) as ChangeContents;
  }

  connections = () =>
    this.read<Connections>('connections', () => this.replica.connections());
  favourites = () =>
    this.read<EntityRef[]>('favourites', () => this.replica.favourites());
  start = () => this.read<Start>('start', () => this.replica.start());
  journals = () =>
    this.read<EntityRef[]>('journals', () => this.replica.journals(today()));
  /** The days with a journal that has something written in it, oldest
   * first. Typing can change it, so it is asked again after an edit. */
  journalDays = () =>
    this.read<string[]>('journalDays', () => this.replica.journalDays());
  /** The day `id` is the journal of, or null: a journal, or a link to a day
   * nobody has written to. */
  journalDay = (id: EntityId) =>
    this.read<string | null>(`jd:${id}`, () => this.replica.journalDay(id));
  references = (id: EntityId) =>
    this.read<Reference[]>(`r:${id}`, () => this.replica.references(id));
  /** The entities a link matches, for choosing between them when it is
   * ambiguous. `key` is as for `followLink`. */
  linkMatches = (key: string) =>
    this.read<EntityId[]>(`m:${key}`, () => this.replica.linkMatches(key));
  uses = (id: EntityId) =>
    this.read<Use[]>(`use:${id}`, () => this.replica.uses(id));

  unlinkedReferences = (id: EntityId) =>
    this.read<Reference[]>(`u:${id}`, () =>
      this.replica.unlinkedReferences(id),
    );

  /** Entities whose titles match `query`, best first. Not kept: a query is
   * rarely asked twice, and the answer needn't be stable between edits. */
  /** An answer the store gives in its own time: a promise even from the
   * replica, which has it at once, so that nothing comes to rely on that. It is
   * the start of reading from the shell instead (`docs/Optimistic rendering.md`). */
  async answer<T>(read: () => T): Promise<T> {
    await this.backend.held?.();
    return read();
  }

  private readonly watches = new Watches((query) => this.answerTo(query));

  /** Tells `listener` the answer to `query`, now and whenever there is news,
   * until the function returned is called. */
  watch: Watches['watch'] = (query, listener) =>
    this.watches.watch(query, listener);

  /** The answer to `query` as things stand, for a published site's export,
   * which draws each page at build time and can't wait for an answer. */
  now<Q extends Query>(query: Q): Value<Q> {
    return this.asked(query) as Value<Q>;
  }

  private answerTo(query: Query): Promise<Answer<unknown>> {
    return this.answer(() => {
      const stamp = { revision: this.revision, edits: this.editsTaken() };
      try {
        return { ...stamp, value: this.asked(query) };
      } catch (error) {
        return { ...stamp, error };
      }
    });
  }

  private asked(query: Query) {
    switch (query.read) {
      case 'entity': {
        // As the store has it, without what is queued: the stamp says so.
        return this.read<Entity>(`e:${query.id}`, () =>
          this.replica.entity(query.id),
        );
      }
      case 'title': {
        try {
          return this.entity(query.id).title;
        } catch {
          return null;
        }
      }
      case 'entities': {
        return this.entities();
      }
      case 'favourites': {
        return this.favourites();
      }
      case 'references': {
        return this.references(query.id);
      }
      case 'unlinkedReferences': {
        return this.unlinkedReferences(query.id);
      }
      case 'uses': {
        return this.uses(query.id);
      }
    }
  }

  /** Not cached: asked for on every keystroke in a properties block. */
  propertyKeys = (query: string, limit: number) =>
    this.answer(() => this.replica.propertyKeys(query, limit) as KeyHit[]);

  /** Kept until views are next told of a change, not until the next edit:
   * asked for on every keystroke after `key::`, and answering it reads the
   * index, which typing in a properties block makes stale and so builds again
   * each time. What decides it is a schema, which a keystroke in a value
   * can't change, though a line of `##` can: typing in a block that has (or
   * had) one forgets it. */
  propertyTakesRefs = (key: string) =>
    this.answer(() => {
      let takes = this.takesRefs.get(key);
      if (takes === undefined) {
        takes = this.replica.propertyTakesRefs(key);
        this.takesRefs.set(key, takes);
      }
      return takes;
    });

  propertyValues = (key: string, query: string, limit: number) =>
    this.answer(
      () => this.replica.propertyValues(key, query, limit) as ValueHit[],
    );

  /** Every way of writing the link `key` so that it reaches an entity it
   * reaches now. Not cached: asked for when the actions menu opens. */
  linkChoices = (key: string) => {
    this.rankBy(this.picked);
    return this.replica.linkChoices(key) as LinkChoice[];
  };

  /** The keys the properties block `block` probably lacks, likeliest first. */
  suggestProperties = (block: string, limit: number) =>
    this.store.suggestProperties(this.resolve(block), limit) as KeySuggestion[];

  /** The aliases on the `alias::` line at `pos` of the properties block
   * `block`. Not cached: asked for when the actions menu opens. */
  aliasChoices = (block: string, pos: number) =>
    this.store.aliasChoices(this.resolve(block), pos) as AliasChoices;

  /** The names an entity answers to besides its title. Not cached. */
  aliasNames = (entity: string) => this.replica.aliasNames(entity) as string[];

  /** Pages whose names match, ranked by what has been picked, or by the
   * `ranking` that a list which is asked for more began with. */
  searchTitles = (query: string, limit: number, ranking = this.picked) =>
    this.answer(() => {
      this.rankBy(ranking);
      return this.replica.searchTitles(query, limit) as TitleHit[];
    });

  /** What has been picked so far. Things are picked, here and on other
   * devices, while a list is up, so one that can be asked for more holds on to
   * this, to be given the same hits and then more. */
  getRanking = () => this.picked;

  private rankBy(picked: Picked) {
    if (picked !== this.rankedBy) {
      this.replica.setPicked(picked);
      this.rankedBy = picked;
    }
  }

  /** What has been picked before, from the backend. */
  setPicked(picked: Picked) {
    this.picked = picked;
  }

  /** Counts something picked from a list. A name that is only linked to
   * (`~name`) isn't an entity to count. */
  pick({ entity, qualifiers }: Pick) {
    const real = entity?.startsWith('~') ? null : entity;
    if (real === null && qualifiers.length === 0) {
      return;
    }
    // Nothing is lost but a place in a list, so nobody is told.
    this.backend
      .pick?.({ entity: real, qualifiers })
      .catch((error: unknown) => console.warn('Could not count a pick', error));
  }

  /** Blocks whose text matches `query`, best first. Not kept, as above. */
  searchText = (query: string, limit: number) =>
    this.answer(() => this.replica.searchText(query, limit) as BlockHit[]);

  private readonly statusListeners = new Set<() => void>();
  private status: SyncDetails | undefined;

  /** For `useSyncExternalStore`: how this device stands with the others. */
  subscribeToStatus = (listener: () => void) => {
    this.statusListeners.add(listener);
    return () => {
      this.statusListeners.delete(listener);
    };
  };

  /** How this device stands with the others, once the backend has said. */
  getStatus = () => this.status;

  private pushProblem: string | null = null;

  /** For `useSyncExternalStore`: why the shell isn't getting this page's
   * edits, or null while it is. The shell's own status can't say: it never
   * hears of an edit that didn't arrive, so its cloud stays green. */
  getPushProblem = () => this.pushProblem;

  private setPushProblem(problem: string | null) {
    if (this.pushProblem === problem) {
      return;
    }
    this.pushProblem = problem;
    for (const l of this.statusListeners) {
      l();
    }
  }

  setStatus(status: SyncDetails) {
    if (JSON.stringify(this.status) === JSON.stringify(status)) {
      return;
    }
    this.status = status;
    for (const l of this.statusListeners) {
      l();
    }
  }

  /** Whether this replica has joined no graph yet: it has no history and
   * makes nothing until one arrives. */
  isBlank = () => this.replica.isBlank();

  /** The devices the graph records, most recently seen first. */
  devices = () => this.read<Device[]>('devices', () => this.replica.devices());

  /** Names a listed device, or clears its name if `name` is blank. An edit
   * like any other, so it reaches other devices by syncing. */
  nameDevice(id: string, name: string) {
    return this.edited(this.replica.nameDevice(id, name));
  }

  /** Takes a device out of the list, so it can no longer connect once the
   * others have the edit. */
  removeDevice(id: string) {
    return this.edited(this.replica.removeDevice(id));
  }

  /** Whether `capability` is offered where this graph is. */
  can = (capability: Capability) => this.capabilities.has(capability);

  private id: Promise<string> | undefined;

  /** This device's ID. Asked for once: a promise to `use`. */
  deviceId = () => (this.id ??= this.backend.deviceId!());

  /** Whether the app may find devices on the local network. Asked each time,
   * as the user can change it in the system's settings. */
  async localNetwork(): Promise<LocalNetwork> {
    return await this.backend.localNetwork!();
  }

  /** Asks the user to allow it, and says how it stands once they have. */
  async allowLocalNetwork(): Promise<LocalNetwork> {
    return await this.backend.allowLocalNetwork!();
  }

  /** Where the phone's contacts stand now. Not a promise to `use`: they change
   * without the page, so it is asked for each time. Rejects with a message the
   * user can read. */
  async contactsStatus(): Promise<ContactsStatus> {
    try {
      return await this.backend.contactsStatus!();
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Turns the phone's contacts on, as those of `graph`, the one the status says
   * is shown, or with null off, whichever graph's they are. Rejects with a
   * message the user can read. */
  async setContacts(graph: string | null): Promise<ContactsStatus> {
    try {
      return await (graph === null
        ? this.backend.contactsDisable!()
        : this.backend.contactsEnable!(graph));
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Settles contacts of `graph` waiting on the user: says which page one is
   * (or with null that it is a new one), takes all there is no doubt about, or
   * says whether they are to wait. Rejects with a message the user can
   * read. */
  async settleContacts(
    graph: string,
    settle:
      | { accept: [string, string | null][] }
      | { row: string; page: string | null }
      | { review: boolean },
  ): Promise<ContactsStatus> {
    try {
      if ('accept' in settle) {
        return await this.backend.contactsAccept!(graph, settle.accept);
      }
      return await ('row' in settle
        ? this.backend.contactsChoose!(graph, settle.row, settle.page)
        : this.backend.contactsReview!(settle.review));
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Takes the graph another device has offered, or turns it down. */
  answerOffer = async (device: string, answer: 'accept' | 'decline') => {
    await this.backend.answerOffer?.(device, answer);
  };

  /** Lets another device in, by its ID as a person gives it. Rejects with a
   * message the user can read, such as that the ID was mistyped. */
  async allowDevice(device: string) {
    try {
      await this.backend.allowDevice!(readDevice(device));
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Hands a file's bytes to the shell to keep, and returns their hash. Files
   * can be kept at the same time: the page is only edited by `attachFile`.
   * Rejects with a message the user can read. */
  async keepFile(file: File): Promise<string> {
    try {
      return await this.backend.putBlob!(
        new Uint8Array(await file.arrayBuffer()),
      );
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Adds a kept file to a page: a block at its end that is the file, as one
   * edit. Returns the block. It makes no entity: the file shows inline, on the
   * page it was added to. */
  attachFile(page: EntityId, file: File, hash: string): string {
    return this.edited(
      this.store.attachBlob(
        page,
        hash,
        file.type || 'application/octet-stream',
        BigInt(file.size),
        file.name || undefined,
      ),
    );
  }

  /** Which of these files, by hash, this device doesn't have yet. */
  lackingFiles(hashes: readonly string[]): Promise<string[]> {
    return this.backend.lackingBlobs!(hashes);
  }

  /** The bytes of a file the graph names. Rejects with the reason if this
   * device doesn't have them yet. */
  async readFile(hash: string): Promise<Uint8Array> {
    try {
      return await this.backend.getBlob!(hash);
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** What an entity that isn't in `entities` is called: one merged into another
   * isn't listed, but its ID still leads to the page it is part of. */
  private titleUnlisted(id: EntityId): string | undefined {
    try {
      return (this.replica.entity(id) as Entity).title;
    } catch {
      return undefined;
    }
  }

  /** What a commit changed, from the shell, and the commit that was measured
   * from. Rejects with a message the user can read. */
  async commitChanges(
    key: string,
  ): Promise<{ from: string | null; contents: ChangeContents }> {
    try {
      const read = await this.backend.commitChanges!(key);
      const listed = new Map(this.entities().map((e) => [e.id, e.title]));
      const contents = commitContents(
        read,
        (id) => listed.get(id) ?? this.titleUnlisted(id),
      );
      return { from: read.from, contents };
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error), {
        cause: error,
      });
    }
  }

  /** Which graph this is, for what this device keeps about it outside it. The
   * graphs that have no ID (from before there were any) are as one. */
  graphId = () => this.replica.graphId() ?? '';

  /** A block's text as it is now, which a rendered view may lag behind, with
   * what has been typed in it here whether or not the store has that yet. */
  blockText = (id: string): string => {
    const text = this.queuedText(id);
    if (text === undefined) {
      throw new Error(`No block ${id}`);
    }
    return text;
  };

  /** `blockText`, or undefined for a block that has gone: an outline can draw
   * one for a moment after it has, until the store answers. */
  blockTextIfThere = (id: string): string | undefined => {
    try {
      return this.queuedText(id);
    } catch {
      return undefined;
    }
  };

  /** `blockText`, or undefined for a block that a queued merge takes away. */
  private queuedText(id: string): string | undefined {
    const block = this.resolve(id);
    let text: string | undefined;
    for (const step of this.queue) {
      if (step.kind === 'typing' && this.resolve(step.id) === block) {
        text = step.typing.text;
      } else if (step.kind === 'split' && this.resolve(step.id) === block) {
        text = step.head;
      } else if (step.kind === 'split' && step.name === block) {
        text = step.tail;
      } else if (step.kind === 'merge' && this.resolve(step.into) === block) {
        text = step.text;
      } else if (
        (step.kind === 'merge' && this.resolve(step.id) === block) ||
        (step.kind === 'delete' && this.resolveAll(step.ids).includes(block))
      ) {
        return undefined;
      }
    }
    return text ?? this.replica.blockText(block);
  }

  /** What the page calls a block: the name it gave one it made before the
   * store had, which it keeps so that the block's row and editor stay, and
   * otherwise the block's ID. Every method that takes a block takes either. */
  nameOf = (id: string) => this.pageNames.get(id) ?? id;

  private resolve = (id: string) => this.ids.get(id) ?? id;

  private resolveAll(ids: string[]) {
    return ids.map((id) => this.resolve(id));
  }

  /** An entity with the changes to its outline that the store hasn't made yet
   * drawn in it, each block cut or joined with what has been typed in it
   * since, so that one left before the store has it still shows it. */
  private asQueued(entity: Entity): Entity {
    let blocks = entity.blocks;
    for (const step of this.queue) {
      blocks = this.drawStep(blocks, step);
    }
    return blocks === entity.blocks ? entity : { ...entity, blocks };
  }

  private drawStep(blocks: Block[], step: Queued): Block[] {
    // A block that a later step merges away has no text, and is about to go.
    const now = (id: string) => this.queuedText(id) ?? '';
    switch (step.kind) {
      case 'split': {
        return splitOutline(
          blocks,
          { ...step, head: now(step.id), tail: now(step.name) },
          this.isBlock(step.id),
        );
      }
      case 'merge': {
        return mergeOutline(blocks, step, now(step.into), {
          gone: this.isBlock(step.id),
          into: this.isBlock(step.into),
        });
      }
      case 'move': {
        const moved = this.guessMove(blocks, step.how, step.ids);
        return typeof moved === 'string' ? blocks : moved;
      }
      case 'delete': {
        const wanted = new Set(this.resolveAll(step.ids));
        return pruneOutline(blocks, (block) =>
          wanted.has(this.resolve(block.id)),
        );
      }
      case 'typing':
      case 'then': {
        return blocks;
      }
    }
  }

  /** Takes changes made on another device, which the shell passes on.
   * Views are told at once, as for any change that isn't typing. They are not
   * pushed back: the shell has them. */
  receive(updates: Uint8Array) {
    // A split or a merge is made at an offset in the text as it was, which
    // what has arrived may move: it goes first, as if it had got there first.
    if (this.restructuring) {
      this.confirm();
    }
    let brought: Uint8Array;
    try {
      brought = this.replica.import(updates);
    } catch (error) {
      // They rest on something that never got here, and so would all that
      // follow. The shell counts what it sends as received, so it has to be
      // told what is here to send the rest again.
      console.warn("Couldn't take changes from the shell; asking again", error);
      this.listenTimer ??= setTimeout(() => {
        this.listenTimer = undefined;
        this.listen();
      }, RETRY_MS);
      return;
    }
    // The shell has these: sending from before them would send them back,
    // and a replica that joined a compacted graph has no history to send.
    this.pushed = mergeVersions(this.pushed, brought);
    this.rebaseTyping();
    this.begin();
    this.invalidate();
    this.notify();
  }

  private listenTimer: ReturnType<typeof setTimeout> | undefined;

  /** Asks for what other devices change, from what this replica has on. */
  listen() {
    this.backend
      .subscribe?.((updates) => this.receive(updates), this.replica.version())
      .catch((error) =>
        console.error("Couldn't listen for other devices", error),
      );
  }

  private begun = false;

  /** Makes today's page, once there is a graph to make it in. A replica that
   * has joined nothing stays untouched: an edit there would rest on history the
   * graph it joins won't have. Making the page isn't the user's doing, so it
   * isn't theirs to undo. */
  begin() {
    if (this.begun || this.replica.isBlank()) {
      return;
    }
    this.begun = true;
    this.ensureToday();
    this.replica.clearUndo();
  }

  private touched = false;

  /** Whether there are edits that will be lost with the page, as nothing
   * keeps them. */
  losesEdits() {
    return this.touched && this.backend.keeps === 'nothing';
  }

  /** Records an edit of the user's. */
  private edited<T>(
    result: T,
    typing = false,
    entitiesKept = false,
    stepped: Stepped | null = null,
    drawing?: Drawing,
  ): T {
    this.touched = true;
    this.stepped = stepped;
    if (!this.taking) {
      // Not one from the queue: numbered, for outlines to tell whether an
      // answer includes it.
      this.numbered += 1;
      if (drawing && this.outlines.size > 0) {
        this.unseen.add(this.numbered, drawing);
      }
    }
    return this.changed(result, typing, entitiesKept);
  }

  /** Records a change. Typing notifies after a pause, so a view of the block
   * being typed in isn't rebuilt per keystroke; structure notifies at once. */
  private changed<T>(result: T, typing = false, entitiesKept = false): T {
    if (!typing) {
      this.structural = true;
    }
    this.invalidate(entitiesKept);
    this.pushSoon.call();
    if (typing) {
      this.typingNotice.call();
    } else {
      this.notify();
    }
    return result;
  }

  private readonly queue: Queued[] = [];
  /** The blocks this page named before the store did, each way round. */
  private readonly ids = new Map<string, string>();
  private readonly pageNames = new Map<string, string>();
  private made = 0;
  /** How many edits have been numbered. */
  private numbered = 0;

  /** The last numbered edit that is in the store, with all before it. */
  private editsTaken() {
    for (const step of this.queue) {
      if (step.kind !== 'then') {
        return step.edit - 1;
      }
    }
    return this.numbered;
  }

  /** Takes a splice typed in a block. The store gets it as it answers reads,
   * and until then it is kept here, over whatever the store says next. */
  spliceText(id: string, pos: number, len: number, insert: string) {
    this.numbered += 1;
    this.typingIn(id).type(pos, len, insert);
    this.touched = true;
    void this.confirmLater();
  }

  /** The queued typing that more in this block adds to, which is none made
   * before the block was last split. */
  private typingIn(id: string): Unconfirmed {
    const block = this.resolve(id);
    for (let i = this.queue.length - 1; i >= 0; i -= 1) {
      const step = this.queue[i]!;
      if (step.kind === 'typing' && this.resolve(step.id) === block) {
        return step.typing;
      }
      if (
        (step.kind === 'split' &&
          (this.resolve(step.id) === block || step.name === block)) ||
        (step.kind === 'merge' &&
          (this.resolve(step.id) === block ||
            this.resolve(step.into) === block))
      ) {
        break;
      }
    }
    const typing = new Unconfirmed(this.blockText(id));
    this.queue.push({ kind: 'typing', id, typing, edit: this.numbered });
    return typing;
  }

  private async confirmLater() {
    await this.backend.held?.();
    this.confirm();
  }

  /** Gives the store all that is queued, in order. Typing alone redraws no
   * outline here: like every view, they catch up after a pause in it. */
  private confirm() {
    const outer = this.taking;
    this.taking = true;
    let step: Queued | undefined;
    let structure = false;
    while ((step = this.queue.shift())) {
      structure ||= step.kind !== 'typing';
      try {
        this.take(step);
        this.keepUnseen(step);
      } catch (error) {
        console.warn("Couldn't apply an edit to the graph", error);
      }
    }
    this.taking = outer;
    if (structure) {
      this.drawOutlines();
    }
  }

  /** The watched outlines, each with the edits its last answer includes. */
  private readonly outlines = new Set<{ edits: number; draw: () => void }>();
  private readonly unseen = new Unseen();
  /** Whether the queue is going to the store, and the outlines are between
   * the two. */
  private taking = false;

  /**
   * Watches an entity's outline: its answers, each with the edits it doesn't
   * include yet drawn over it, so that an edit drawn once stays drawn. It is
   * told again when the page edits, without waiting for the store.
   *
   * What is typed, Enter, moving and deleting, and adding an empty block are
   * drawn by the page. Anything else that goes straight to the store, such as
   * pasting or undo, is seen when the store next answers.
   */
  watchOutline(
    id: EntityId,
    listener: (answer: Answer<Entity>) => void,
  ): () => void {
    let answer: Answer<Entity> | undefined;
    let told: Entity | Answer<Entity> | undefined;
    const outline = {
      edits: 0,
      draw: () => {
        if (answer === undefined || this.taking) {
          return;
        }
        if ('error' in answer) {
          if (told !== answer) {
            told = answer;
            listener(answer);
          }
          return;
        }
        const value = this.drawOver(answer.value, answer.edits);
        if (told !== value) {
          told = value;
          listener({ ...answer, value });
        }
      },
    };
    this.outlines.add(outline);
    const unwatch = this.watch({ read: 'entity', id }, (next) => {
      answer = next;
      outline.edits = next.edits;
      this.unseen.forget(
        Math.min(...[...this.outlines].map(({ edits }) => edits)),
      );
      outline.draw();
    });
    const unsubscribe = this.subscribe(outline.draw);
    return () => {
      unwatch();
      unsubscribe();
      this.outlines.delete(outline);
      if (this.outlines.size === 0) {
        this.unseen.forget(this.numbered);
      }
    };
  }

  private drawOutlines() {
    for (const { draw } of this.outlines) {
      draw();
    }
  }

  /** `entity`, from an answer including the edits up to `edits`, with what the
   * store has taken since and what is queued drawn over it. */
  private drawOver(entity: Entity, edits: number): Entity {
    let blocks = this.unseen.over(entity.blocks, entity.id, edits);
    for (const step of this.queue) {
      blocks =
        step.kind === 'typing'
          ? retype(blocks, this.isBlock(step.id), step.typing.text)
          : this.drawStep(blocks, step);
    }
    return blocks === entity.blocks ? entity : { ...entity, blocks };
  }

  /** Keeps what the store has just taken for any outline that was answered
   * before it did. */
  private keepUnseen(step: Queued) {
    if (this.outlines.size > 0 && step.kind !== 'then') {
      this.unseen.add(this.numbered, this.taken(step));
    }
  }

  /** How to draw a step the store has taken, with the text it left: the queue
   * that said what that was has gone on. */
  private taken(step: Exclude<Queued, { kind: 'then' }>): Drawing {
    const text = (id: string) => {
      try {
        return this.replica.blockText(this.resolve(id));
      } catch {
        // A later step takes the block away.
        return '';
      }
    };
    switch (step.kind) {
      case 'split': {
        const split = { ...step, head: text(step.id), tail: text(step.name) };
        return (blocks) => splitOutline(blocks, split, this.isBlock(step.id));
      }
      case 'merge': {
        const merged = text(step.into);
        return (blocks) =>
          mergeOutline(blocks, step, merged, {
            gone: this.isBlock(step.id),
            into: this.isBlock(step.into),
          });
      }
      case 'typing': {
        const typed = text(step.id);
        return (blocks) => retype(blocks, this.isBlock(step.id), typed);
      }
      case 'move':
      case 'delete': {
        return (blocks) => this.drawStep(blocks, step);
      }
    }
  }

  /** Whether a block is the one `id` names. */
  private isBlock(id: string) {
    return (block: Block) => this.resolve(block.id) === this.resolve(id);
  }

  private take(step: Queued) {
    switch (step.kind) {
      case 'move': {
        this.askToMove(step.how, step.ids);
        this.edited(undefined);
        break;
      }
      case 'delete': {
        this.replica.deleteBlocks(this.resolveAll(step.ids));
        this.edited(undefined);
        break;
      }
      case 'then': {
        step.run();
        break;
      }
      case 'merge': {
        this.replica.mergeIntoPrevious(this.resolve(step.id));
        this.edited(undefined);
        break;
      }
      case 'split': {
        const block = this.resolve(step.id);
        // Where the store divided an earlier block differently from the guess,
        // the caret was that much further on than in the store's text.
        const created = this.replica.split(
          block,
          splitAt(step, this.replica.blockText(block)),
        );
        this.ids.set(step.name, created);
        this.pageNames.set(created, step.name);
        this.edited(undefined);
        // Other devices couldn't be told it was open until it had an ID.
        if (this.focused === step.name) {
          void this.report();
        }
        break;
      }
      case 'typing': {
        const block = this.resolve(step.id);
        // The store may not have cut or joined it quite as was guessed.
        step.typing.rebase(this.replica.blockText(block));
        for (const splice of step.typing.splices()) {
          this.apply(block, ...splice);
        }
        break;
      }
    }
  }

  /** Whether a change to the outline is queued. */
  private get restructuring() {
    return this.queue.some(
      (step) => step.kind !== 'typing' && step.kind !== 'then',
    );
  }

  private lost: readonly LostTyping[] = [];
  private losses = 0;

  /** What was typed and had nowhere to go, until it is dismissed. */
  lostTyping = () => this.lost;

  dismissLostTyping(dismissed: LostTyping) {
    this.lost = this.lost.filter((entry) => entry !== dismissed);
    this.notify();
  }

  /** Moves what the store hasn't taken over what it has just been told. */
  private rebaseTyping() {
    for (let i = this.queue.length - 1; i >= 0; i -= 1) {
      const step = this.queue[i]!;
      if (step.kind !== 'typing') {
        continue;
      }
      try {
        step.typing.rebase(this.replica.blockText(this.resolve(step.id)));
      } catch (error) {
        console.warn('A block being typed in has gone', error);
        this.queue.splice(i, 1);
        this.losses += 1;
        this.lost = [
          ...this.lost,
          { key: this.losses, text: step.typing.text },
        ];
      }
    }
  }

  /** The replica, for an edit that can't be queued yet: it goes after what
   * is, as it would in the one queue to the store. */
  private get store() {
    this.confirm();
    return this.replica;
  }

  private apply(id: string, pos: number, len: number, insert: string) {
    const defined = this.hasSchemaLine(id);
    const entitiesKept = this.replica.spliceText(id, pos, len, insert);
    this.typed.add(id);
    if (defined || this.hasSchemaLine(id)) {
      this.takesRefs.clear();
    }
    clearTimeout(this.typingTimer);
    this.typingTimer = setTimeout(() => this.replica.endTyping(), TYPING_MS);
    this.edited(undefined, true, entitiesKept);
  }

  /** Whether the block has a `##` line, which can define a property. Typing
   * in a block that has one, or that is given one, can change what
   * `propertyTakesRefs` says, so it can't wait for the next notification. */
  private hasSchemaLine(id: string) {
    return this.replica.blockText(id).includes('##');
  }

  /** Undoes the latest step of the user's own edits. False if there is none. */
  undo() {
    return this.step('undo');
  }

  redo() {
    return this.step('redo');
  }

  private step(kind: Stepped['kind']) {
    const before = this.store.version();
    const done = this.replica[kind]();
    const stepped = done
      ? {
          kind,
          entities: this.replica.changedSince(before) as EntityRef[],
        }
      : null;
    return this.edited(done, false, false, stepped);
  }

  private stepped: Stepped | null = null;

  /** What the latest undo or redo changed, until the next edit. */
  lastStep() {
    return this.stepped;
  }

  /** Lets go of what the latest undo or redo changed: it has been said. */
  forgetStep() {
    this.stepped = null;
    this.notify();
  }

  createBlock(parent: string, index: number | undefined, text: string) {
    const id = this.store.createBlock(parent, index, text);
    // An empty block is drawn without waiting: what is typed next is for it.
    const drawing = text === '' ? added(parent, id, index) : undefined;
    return this.edited(id, false, false, null, drawing);
  }

  createEntity(name: string) {
    return this.edited(this.store.createEntity(name));
  }

  /** Renames an entity, keeping the old name as an alias. */
  renameEntity(id: string, name: string) {
    return this.edited(this.store.renameEntity(id, name));
  }

  /** Puts entities in the trash with everything in them, as one undo step. */
  deleteEntities(ids: string[]) {
    return this.edited(this.store.deleteEntities(ids, Date.now()));
  }

  /** Takes entities out of the trash, as one undo step. */
  restoreEntities(ids: string[]) {
    return this.edited(this.store.restoreEntities(ids));
  }

  /** Deletes entities in the trash for good, as one undo step. */
  purgeEntities(ids: string[]) {
    return this.edited(this.store.purgeEntities(ids));
  }

  /** The entity a link goes to, made first if there is none. `key` is the
   * text between the brackets, as an entity's `links` has it. */
  followLink(key: string) {
    return this.edited(this.store.followLink(key));
  }

  /** The entity holding the block whose `##id` is `id`. Throws if there is none. */
  followBlockRef(id: string): string {
    return this.replica.followBlockRef(id);
  }

  /** The entity that defines the property `key`, made first if there is none. */
  defineProperty(key: string) {
    return this.edited(this.store.defineProperty(key));
  }

  /** Settles a block after editing, given its text from before editing began:
   * links it gained that go nowhere get an entity, and one made from a link
   * just corrected is renamed. Returns the ids made. */
  commitBlock(id: string, before: string) {
    // A block that is to be merged away has nothing left to settle.
    if (this.queuedText(id) === undefined) {
      return [];
    }
    // It reads the block and what is around it, so those go first.
    if (this.restructuring) {
      this.queue.push({
        kind: 'then',
        run: () => void this.commitBlock(id, before),
      });
      return [];
    }
    // Leaving a block mostly changes nothing, and then it is no edit: no
    // views to tell, nothing read to forget, and nothing structural for the
    // shell, which would otherwise not hold back the typing that came before.
    const version = this.store.version();
    const made = this.replica.commitBlock(this.resolve(id), before);
    return versionCovers(version, this.replica.version())
      ? made
      : this.edited(made);
  }

  /** Splits a block at `at` and returns what the page is to call the new one,
   * which it can type in at once: the store makes it as it answers reads, and
   * until then the outline is drawn as it will be. */
  split(id: string, at: number) {
    this.made += 1;
    const name = `new:${this.made}`;
    this.enqueue({
      kind: 'split',
      ...guessSplit(id, this.blockText(id), at, name),
    });
    return name;
  }

  /** Moves blocks of `entity`, each with its children, as one undo step, and
   * says whether any moves. The page draws them moved until the store has
   * moved them, unless what it has drawn doesn't say what the store would do. */
  move(how: Move, ids: string[], entity: EntityId): boolean {
    const guess = this.guessMove(this.entity(entity).blocks, how, ids);
    if (guess === 'nothing') {
      return false;
    }
    if (guess === 'unsure') {
      this.confirm();
      return this.edited(this.askToMove(how, ids));
    }
    this.enqueue({ kind: 'move', how, ids });
    return true;
  }

  private guessMove(blocks: Block[], how: Move, ids: string[]) {
    const wanted = new Set(this.resolveAll(ids));
    return moveOutline(blocks, how, {
      is: (block) => wanted.has(this.resolve(block.id)),
      count: wanted.size,
    });
  }

  private askToMove(how: Move, ids: string[]): boolean {
    const blocks = this.resolveAll(ids);
    switch (how) {
      case 'indent': {
        return this.replica.indentBlocks(blocks);
      }
      case 'outdent': {
        return this.replica.outdentBlocks(blocks);
      }
      case 'up': {
        return this.replica.moveBlocks(blocks, -1);
      }
      case 'down': {
        return this.replica.moveBlocks(blocks, 1);
      }
    }
  }

  /** Deletes each block with its children, as one undo step. The page draws
   * them gone until the store has deleted them. */
  deleteBlocks(ids: string[]) {
    this.enqueue({ kind: 'delete', ids });
  }

  /** Queues a change to the outline, which views are told of at once. */
  private enqueue(step: Structural) {
    this.numbered += 1;
    this.queue.push({ ...step, edit: this.numbered });
    this.touched = true;
    this.notify();
    void this.confirmLater();
  }

  /** Deletes an entity's first block if it is empty: the offer of a properties
   * block that nothing was typed in. Says whether it went. */
  dropEmptyFirstBlock(id: string): boolean {
    if (this.restructuring) {
      this.queue.push({
        kind: 'then',
        run: () => {
          this.dropEmptyFirstBlock(id);
        },
      });
      return false;
    }
    return this.edited(this.store.dropEmptyFirstBlock(this.resolve(id)));
  }

  /** The blocks with their children as the text to copy: a Markdown outline. */
  copyBlocks(ids: string[]) {
    return this.store.copyBlocks(this.resolveAll(ids));
  }

  /** Adds the blocks `text` is an outline of after `after`, as one undo step.
   * Returns every block made, children included. */
  pasteBlocks(after: string, text: string) {
    return this.edited(this.store.pasteBlocks(this.resolve(after), text));
  }

  /** What pasting `text` into a block being edited should do. */
  classifyPaste(text: string) {
    return this.replica.classifyPaste(text) as PastedText;
  }

  /** Pastes the outline `text` into the block `id` being edited, replacing
   * it if it is empty, as one undo step. Returns every block made. */
  pasteIntoBlock(id: string, text: string) {
    return this.edited(this.store.pasteIntoBlock(this.resolve(id), text));
  }

  /** Merges a block of `entity` into the one before it, and says where
   * editing goes on. As with a split, the page draws it until the store has
   * done it, unless what it has drawn doesn't say what the store would do. */
  mergeIntoPrevious(id: string, entity: EntityId): Merged | undefined {
    const block = this.resolve(id);
    const guess = guessMerge(
      this.entity(entity).blocks,
      (other) => this.resolve(other.id) === block,
      (other) => this.blockText(other.id),
    );
    if (guess === 'nothing') {
      return undefined;
    }
    if (guess === 'unsure') {
      return this.edited(
        this.store.mergeIntoPrevious(block) as Merged | undefined,
      );
    }
    this.enqueue({ kind: 'merge', ...guess });
    return { into: guess.into, at: guess.at };
  }

  /** The journal page for `day` (`YYYY-MM-DD`), made if there isn't one. */
  ensureJournal(day: string): EntityRef {
    const before = this.store.version();
    const page = this.replica.ensureJournal(day) as EntityRef;
    if (!versionCovers(before, this.replica.version())) {
      this.changed(undefined);
    }
    return page;
  }

  ensureToday(): EntityRef {
    return this.ensureJournal(today());
  }

  /** Makes today's page if there isn't one, for a page left open past
   * midnight: the journals call it when they are opened, so a new day's page
   * is made the first time it is wanted. Like `begin`, it isn't the user's
   * doing, so making one forgets what could be undone (an undo would otherwise
   * delete a page they never asked for). Nothing is touched when today's page
   * is there, or in a replica that has joined nothing. */
  refreshToday() {
    if (this.replica.isBlank()) {
      return;
    }
    const before = this.replica.version();
    this.ensureToday();
    if (!versionCovers(before, this.replica.version())) {
      this.replica.clearUndo();
    }
  }

  clearUndo() {
    this.replica.clearUndo();
  }

  /** Sends the shell everything, including what is changed while it is being
   * sent, and says whether it has all been told. For the app closing, which
   * can't wait for the debounce. A few tries, since a failed push is retried
   * only after a delay that closing won't wait for. */
  async flushForClose(): Promise<boolean> {
    this.confirm();
    for (let attempt = 0; attempt < SETTLE_TRIES; attempt += 1) {
      await this.flush();
      if (versionCovers(this.pushed, this.replica.version())) {
        return true;
      }
    }
    return false;
  }

  /** Sends the shell what it hasn't seen. Resolves once it has been told. */
  flush(): Promise<void> {
    this.pushSoon.cancel();
    clearTimeout(this.retryTimer);
    this.pushing = this.pushing.then(async () => {
      const version = this.replica.version();
      if (versionCovers(this.pushed, version)) {
        return;
      }
      // Only typing can be held back: anything else goes at once.
      const typed = this.structural ? [] : [...this.typed];
      const structural = this.structural;
      this.typed.clear();
      this.structural = false;
      try {
        await withTimeout(
          this.backend.push(this.replica.exportUpdates(this.pushed), typed),
          PUSH_TIMEOUT_MS,
          'the shell',
        );
        // `receive` may have moved `pushed` on while this was awaited.
        this.pushed = mergeVersions(this.pushed, version);
        this.setPushProblem(null);
      } catch (error) {
        console.error("Couldn't save to the shell; will retry", error);
        this.setPushProblem(
          error instanceof Error ? error.message : String(error),
        );
        for (const id of typed) {
          this.typed.add(id);
        }
        this.structural ||= structural;
        this.retryTimer = setTimeout(() => void this.flush(), RETRY_MS);
      }
    });
    return this.pushing;
  }

  /** `id` is the block being edited. The shell is told after it has what was
   * typed before, so moving between blocks ends the typing in the last. */
  focus(id: string) {
    if (this.focused === id) {
      return;
    }
    this.focused = id;
    void this.report();
  }

  /** `id` is no longer being edited, unless another block has been since. */
  blur(id: string) {
    if (this.focused !== id) {
      return;
    }
    this.focused = undefined;
    void this.report();
  }

  /** The page has been hidden or shown. A hidden page has no block open, so
   * the shell ends the typing it was holding back, and sends it, while it can:
   * a phone that is put to sleep stops the shell too, and its timers with it.
   * Shown again, the block being edited is open once more, and the network is
   * told it may have changed: a phone's sockets don't survive being asleep. */
  setHidden(hidden: boolean) {
    if (this.hidden === hidden) {
      return;
    }
    this.hidden = hidden;
    void this.report();
    if (!hidden) {
      this.networkMayHaveChanged();
      this.retryRefused();
    }
  }

  /** Tries again the devices that refused this one, which a change of
   * network leaves alone: for when a person has just come to look. */
  retryRefused() {
    this.backend
      .retryRefused?.()
      .catch((error) => console.error("Couldn't try again", error));
  }

  /** Tells the shell the network may have changed: the page was shown again,
   * or the browser says the device is online (a phone moving from Wi-Fi to
   * mobile data, say, which iroh can't see on every system). The shell then
   * rebinds and dials the devices it had given up on for a while. */
  networkMayHaveChanged() {
    this.backend
      .networkChanged?.()
      .catch((error) =>
        console.error("Couldn't tell the network it may have changed", error),
      );
  }

  /** Tells the shell which block is open, as it is by the time it hears:
   * a move from one block to another is one report, not two. */
  private async report() {
    try {
      await this.flush();
      const open = this.hidden ? undefined : this.focused;
      // A block the store hasn't made yet is reported once it has.
      const block = open === undefined ? undefined : this.resolve(open);
      const blocks =
        block === undefined || block.startsWith('new:') ? [] : [block];
      const key = blocks.join(',');
      if (key === this.reported) {
        return;
      }
      this.reported = key;
      await this.backend.focus?.(blocks);
    } catch (error) {
      console.error("Couldn't say which block is open", error);
    }
  }
}

let booted: Promise<Graph> | undefined;

/**
 * The replica a published build's export renders pages from: the snapshot it
 * is publishing, read from disk. Nothing is edited, listened for or saved, and
 * today's page isn't made, so the pages are the published graph and no more.
 */
async function bootForExport(): Promise<Graph> {
  const { wasmBytes, snapshotBytes } = await import('./prerender');
  await init({ module_or_path: wasmBytes() });
  return new Graph(
    new Replica(snapshotBytes()),
    {
      capabilities: async () => noCapabilities,
      load: async () => snapshotBytes(),
      push: async () => {},
    },
    noCapabilities,
  );
}

/**
 * `load`, unless the shell says it couldn't open the graph, which fails at
 * once: it will never have one to give, and waiting for it to start (as
 * `load` does) would only end in a refusal that says nothing useful.
 */
function unlessUnopened(
  backend: Backend,
  load: Promise<Uint8Array>,
): Promise<Uint8Array> {
  const refused = new Promise<never>((_, reject) => {
    backend.startupProblem?.().then(
      (problem) => {
        if (problem) {
          // Before the load fails, or the startup notice would say so too,
          // under the recovery screen and with a Try again of its own.
          noteUnopened();
          reject(new Error(`The graph couldn’t be opened: ${problem.message}`));
        }
      },
      // Not being able to ask leaves it to the load.
      () => {},
    );
  });
  return Promise.race([load, refused]);
}

/**
 * Loads the replica from wherever the graph lives. Once per page, or, when a
 * published site is exported, once per build: that is the one place it is
 * loaded outside a browser, to render the pages it can on the server.
 */
export function bootGraph(): Promise<Graph> {
  if (typeof window === 'undefined') {
    if (!process.env.NEXT_PUBLIC_QUIDDITY_STATIC_GRAPH) {
      return Promise.reject(
        new Error(
          'The graph only exists in the browser, or in a published build.',
        ),
      );
    }
    booted ??= bootForExport();
    return booted;
  }
  booted ??= (async () => {
    // Only making the replica needs the WASM, so it compiles while the
    // backend is chosen and the snapshot is on its way.
    const loading = trackBoot(
      'Reading the graph',
      chooseBackend().then(async (chosen) => ({
        backend: chosen,
        snapshot: await unlessUnopened(chosen, chosen.load()),
      })),
    );
    const [, { backend, snapshot }, capabilities] = await Promise.all([
      trackBoot('Loading the engine', wasmReady()),
      loading,
      loadCapabilities(),
    ]);
    const graph = new Graph(new Replica(snapshot), backend, capabilities);
    // Before today's page is made, so nothing that arrives is missed.
    graph.listen();
    const passStatus = () => {
      const status = syncStatus();
      if (status) {
        graph.setStatus(status);
      }
    };
    subscribeSyncStatus(passStatus);
    // The Sync page may have heard already.
    passStatus();
    backend
      .subscribePicked?.((picked) => graph.setPicked(picked))
      .catch((error) =>
        console.error("Couldn't hear what has been picked", error),
      );
    graph.begin();
    // Leaving the page saves what was typed and lets go of the block being
    // edited, which sends it to other devices (`Graph.setHidden`).
    window.addEventListener('pagehide', () => graph.setHidden(true));
    const sync = () => graph.setHidden(document.hidden);
    document.addEventListener('visibilitychange', sync);
    window.addEventListener('pageshow', sync);
    // The app closing: the shell holds it until this has been sent. Editing
    // stops first, so that nothing is typed after the last push.
    backend.onClosing?.(() => {
      stopEditing();
      return graph.flushForClose();
    });
    // The browser's word that connectivity came back or changed, which is
    // when a device that couldn't be reached may be reachable.
    window.addEventListener('online', () => graph.networkMayHaveChanged());
    return graph;
  })();
  return booted;
}
