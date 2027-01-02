export type EntityId = string;

/** Where the app opens: the graph's `home` setting, with its entity found. */
export type Start =
  | { kind: 'journals' }
  | { kind: 'all' }
  | { kind: 'graph' }
  | { kind: 'entity'; id: EntityId };

export interface EntityRef {
  id: EntityId;
  title: string;
}

/** How this device stands with the others. */
export type SyncState =
  /** No other device is listed, and none is connected. */
  | 'alone'
  /** Others are listed, none is connected, and no attempt has failed yet. */
  | 'connecting'
  /** Others are listed, none is connected, and an attempt to connect failed. */
  | 'offline'
  /** Others are listed, none is connected, and one refused: see `refused`. */
  | 'refused'
  /** Connected, but something is missing on one side, or typing is held back. */
  | 'behind'
  /** Connected and up to date. */
  | 'synced'
  /** Connected and up to date, and another device has a block open. */
  | 'present';

/** How this device stands with the others, and what that rests on. */
export interface SyncDetails {
  state: SyncState;
  /** Other devices the graph lists, connected or not. */
  listed: number;
  /** The devices connected now, by ID. */
  connected: ConnectedDevice[];
  /** Blocks with typing held back until another device can see it. */
  held: number;
  /** Devices with a block open. */
  watching: number;
  /** This device's own ID, which the others must list. */
  device: string;
  /** What the network has lately done, oldest first. */
  log: SyncEvent[];
  /** Why the graph couldn't be saved the last time it was tried, or null.
   * A connection that is up says nothing of whether anything is kept. */
  saveProblem: string | null;
  /** Devices that refused to sync, or were refused, since they last
   * connected: waiting won't mend it. */
  refused: RefusedDevice[];
  /** Graphs that devices have sent, on a device that has none, waiting for
   * someone to say whether to take one. */
  offers: GraphOffer[];
}

/** A graph that another device has offered this one, which has none. */
export interface GraphOffer {
  device: string;
  /** The graph's ID, or null for one from before graphs had them. */
  graph: string | null;
  pages: number;
  /** What the graph's devices are called, for those that have a name. */
  names: string[];
}

/** Why two devices won't sync until someone acts. */
export type RefusalReason =
  /** This device is behind the other's history and must start again. */
  | 'behind'
  /** The other device is behind this one's history. */
  | 'peer-behind'
  /** The other device holds a different graph. */
  | 'other-graph'
  /** Both have gone on from a copy that kept this device's ID. */
  | 'twin'
  /** This device has been removed from the graph. */
  | 'removed'
  /** The other device doesn't list this one, or hasn't yet. */
  | 'not-listed';

/** A device that refused to sync, or was refused. */
export interface RefusedDevice {
  device: string;
  reason: RefusalReason;
}

/** What starting again from another device's graph did. */
export interface Rejoined {
  /** Blocks the others never received, made again. */
  made: number;
  /** Blocks whose text was merged with what the others had made of it. */
  merged: number;
  /** Blocks that couldn't be put where this device had moved them. */
  unplaced: number;
  /** Whether some edits may have been missed, because this device was put
   * back to an earlier state. */
  uncertain: boolean;
  /** Where the graph as it was is, as Markdown. */
  copy: string;
}

/** One thing the network did: a connection made, refused or ended. */
export interface SyncEvent {
  /** Milliseconds since the Unix epoch. */
  at: number;
  /** `problem` is what stops devices syncing. */
  level: 'info' | 'problem';
  /** The device it was about, by its whole ID. */
  device: string | null;
  message: string;
}

/** A device this one is connected to. */
export interface ConnectedDevice {
  device: string;
  /** Whether it is known to have something this device lacks. */
  ahead: boolean;
}

/**
 * Whether the system lets the app find devices on the local network:
 * `unneeded` where it doesn't ask, `askable` while it will still put the
 * question, and `refused` once only its settings can change the answer.
 */
export type LocalNetwork = 'unneeded' | 'allowed' | 'askable' | 'refused';

/** Where the phone's contacts stand: the graph's contacts, kept in the system's. */
export interface ContactsStatus {
  /** Whether the app may use them: `granted`, `denied`, or `prompt` (not asked yet). */
  permission: string;
  /** Whether they are on, for whichever graph. They aren't while the app may
   * not use them, though any there already stay on the phone. */
  enabled: boolean;
  /** The graph whose contacts the phone's are. A phone has one graph's, which
   * needn't be the one shown. */
  graph: string | null;
  /** The graph shown. */
  current: string;
  /** Contacts made on the phone that the user is to say the page of. */
  waiting: ContactArrival[];
  /** Whether contacts made on the phone wait to be looked over. */
  review: boolean;
  /** What has become of contacts made on the phone since they were turned on,
   * or the app started, by name. */
  recent: {
    matched: string[];
    made: string[];
    /** Values that are on the phone and in no page. */
    kept: { name: string; value: string }[];
  };
}

/** A contact made on the phone that may or may not be a page there is. */
export interface ContactArrival {
  row: string;
  name: string;
  values: string[];
  pages: { id: string; name: string }[];
  /** What accepting it would do, if there is no doubt: a new page, or joining
   * the page with this ID. */
  suggested: 'new-page' | { join: string } | null;
}

/** A device the graph records: one that holds it, or has been let in to it. */
export interface Device {
  /** Its endpoint ID, which another device needs to let it in. */
  id: string;
  /** When it last saved, as an RFC 3339 timestamp in UTC. */
  seen: string;
  /** What a person calls it, if anyone has said. */
  name: string | null;
}

export interface Block {
  id: string;
  text: string;
  /** The properties written in `text`, in order, for rendering. */
  properties: Property[];
  /** The file this block is, if its first line is a `##blob` line that can be
   * read. The rest of `text` is its caption. */
  blob: BlobInfo | null;
  /** Whether this is its entity's properties block, drawn and edited
   * differently from the blocks around it. */
  propertiesBlock: boolean;
  /** Whether `children` leaves some of the block's children out, because it
   * is shown only as the way to a reference. */
  partial: boolean;
  /** Whether it has children that `children` leaves out because they are
   * nested too deeply to show. */
  cut: boolean;
  children: Block[];
}

/** A property's value, as written. */
export type PropertyValue =
  | { kind: 'text'; text: string }
  /** `key` is how the link is written between its brackets: a key of `links`. */
  | { kind: 'link'; name: string; key: string }
  | { kind: 'ref'; id: string }
  | { kind: 'list'; items: PropertyValue[] }
  /** Text with links or block references in it: shown as it is, with no separators. */
  | { kind: 'parts'; items: PropertyValue[] };

/** One property written in a block's text. */
export interface Property {
  key: string;
  value: PropertyValue | null;
  /** A tag, `#key`, within the text, rather than `key:: value` on a line. */
  inline: boolean;
  /** Where it is written, in UTF-16 units of the block's text. For a line
   * property, the whole line. */
  start: number;
  end: number;
  /** The entity that defines the property, if anyone has. */
  definition: EntityId | null;
  /** A `##key(parameter)` or `##key:: value` line, whose parameter or value is its value. */
  meta: boolean;
  /** What doesn't fit the property's schema here, in words. */
  flags: string[];
}

/** A value an entity has from another, through `##inherits` or `##transitive`. */
export interface Inherited {
  key: string;
  value: PropertyValue | null;
  /** The entity it is written on. */
  from: EntityRef;
}

/** An entity in an inverse tree, with those related to it in turn. */
export interface InverseNode {
  entity: EntityRef;
  /**
   * False for an entity listed only to hold what is related to the one
   * above through it, such as a subclass under a class's instances.
   */
  direct: boolean;
  children: InverseNode[];
  /** Children not shown because the tree reached its limit. */
  hidden: number;
}

/** The entities related to one the other way round, under an `##inverse` label. */
export interface Inverse {
  label: string;
  tree: InverseNode[];
}

/** Where a `[[link]]` goes. */
export type LinkTarget =
  | { kind: 'entity'; id: EntityId }
  | { kind: 'ambiguous'; ids: EntityId[] }
  | { kind: 'missing' };

/** A link in a block: what is shown of it, and where it goes. */
export type ResolvedLink = LinkTarget & {
  /** What it is called, which is all that is shown of it. */
  name: string;
  /** The `#key(value)` qualifiers that narrow it, as written, or empty.
   * Shown on hover. */
  qualifiers: string;
};

/** One row of the list of every entity. */
export interface Summary extends EntityRef {
  /** Enough of its tags to tell it from others with the same title. */
  tags: string[];
  /** Words in its blocks, not counting its title or property lines. */
  words: number;
  /** Blocks in other entities that link to it. */
  incoming: number;
  /** Seconds since the Unix epoch. Null if it wasn't recorded, or the history
   * that says has been compacted away. */
  created: number | null;
  /** When a block of it was last added, moved or edited, as `created`. */
  modified: number | null;
  /** Whether it is a journal page. */
  journal: boolean;
}

/** A file in the graph and where it came from. */
export interface FileItem {
  /** The block that is the file. */
  block: string;
  /** The entity it is in. */
  entity: EntityRef;
  blob: BlobInfo;
  /** The device it was added on, if the graph lists it. */
  device: Device | null;
}

/** An entity in the trash. */
export interface TrashItem extends EntityRef {
  /** When it was deleted, in seconds since the Unix epoch, if that is known. */
  deleted: number | null;
  /** Whether another device has changed it since. */
  changed: boolean;
  /** Whether nobody deleted it: it was written on one device under what
   * another had deleted. `deleted` is then when it was found. */
  rescued: boolean;
}

/** What in the rest of the graph depends on some entities. */
export interface Dependents {
  /** How many of them there is something to delete of: a name that is only
   * linked to has nothing. */
  entities: number;
  /** Blocks in other entities with a link or a tag that will go nowhere. */
  links: number;
  /** Other entities with a property that one of them defines. */
  properties: number;
}

/** Numbers about the graph, for the Stats and debug page. */
export interface Stats {
  /** Every block, entities' root blocks included. */
  blocks: number;
  /** Entities that have been written, merged duplicates not counted. */
  entities: number;
  /** How many of them are journal pages. */
  journals: number;
  /** Entities made twice and merged into another, which are kept and hidden. */
  mergedDuplicates: number;
  /** Blocks that hold a file. */
  blobs: number;
  /** Links to entities that have been written, once for each link. */
  links: number;
  /** Links to a name nobody has made: the sum of the virtual entities' `links`. */
  linksToNowhere: number;
  /** Blocks with a link that matches more than one entity. */
  ambiguous: number;
  /** Entities nothing links to and that link to nothing, journal pages apart. */
  orphans: number;
  /** Virtual entities, most linked first. */
  virtuals: VirtualStat[];
}

/** One virtual entity, and how much it is wanted. */
export interface VirtualStat {
  /** `~` and the name as names are compared. */
  id: EntityId;
  title: string;
  /** Links to it, once for each. */
  links: number;
  /** The entities those links are in, once each. */
  linkedFrom: number;
  /** Entities that use the name as a property key. */
  keyUses: number;
}

/** What the consistency check found. */
export interface Check {
  /** What is derived from the graph, against the graph. A problem is a bug. */
  integrity: Outcome[];
  /** What is written, against what it says. A problem is in the text. */
  content: Outcome[];
}

/** One thing checked: a claim that is true if there are no problems. */
export interface Outcome {
  name: string;
  problems: Problem[];
}

export interface Problem {
  message: string;
  /** The entity it is about, if there is one to go to. */
  id: EntityId | null;
}

/** Every entity, and which link to which: one edge per pair, however many links. */
export interface Connections {
  nodes: (EntityRef & {
    /** Whether it is a journal page. */ journal: boolean;
    /** Whether it has no words outside its title and properties block. */
    empty: boolean;
  })[];
  /** `weak` ones are made by a property, between each end of it and the
   * entity that defines it, and are drawn lighter. `written` ones have at
   * least one link outside the source's properties block, in its own text;
   * a weak edge is never written. */
  edges: {
    source: EntityId;
    target: EntityId;
    weak: boolean;
    written: boolean;
  }[];
}

/** An entity that has a property, and the values it has it with. */
export interface Use {
  entity: EntityRef;
  values: string[];
}

export interface Entity extends EntityRef {
  /** False for journals and property entities: their date or name is what
   * identifies them. */
  renamable: boolean;
  blocks: Block[];
  /** Keyed by the text between a link's brackets, inherited values' included. */
  links: Record<string, ResolvedLink>;
  inherited: Inherited[];
  inverses: Inverse[];
  /** What doesn't fit a schema and has no chip to show on, in words. */
  flags: string[];
}

/** A file kept in the graph: what its block says about it. The bytes are not
 * in the graph; the shell has them, by `hash`. */
export interface BlobInfo {
  /** The BLAKE3 hash of the bytes, in hex. */
  hash: string;
  mime: string;
  /** In bytes. */
  size: number;
  name: string | null;
}

/** What pasting text into a block being edited should do. */
export type PastedText =
  /** Not an outline: it goes in as text. */
  | { kind: 'plain' }
  /** One block of an outline: its text goes in, without the bullet. */
  | { kind: 'block'; text: string }
  /** Several blocks, or one with children: they become blocks. */
  | { kind: 'outline' };

/** What typing Backspace at the start of a block did: joined it to another. */
export interface Merged {
  /** The block that took the text. */
  into: string;
  /** Where the joined text begins in it, in UTF-16 units: the caret. */
  at: number;
}

/** The blocks of one entity that mention another. */
export interface Reference {
  source: EntityRef;
  /** The day the source is of, `YYYY-MM-DD`: a journal's own, or the one day
   * a `##date-for` property gives it. Those with one come first, latest
   * first. */
  date: string | null;
  /** Each with its children, for context, under the ancestors that lead to
   * it (but not their other children). */
  blocks: Block[];
  links: Record<string, ResolvedLink>;
}

/** An entity whose title matched a search. */
export interface TitleHit {
  entity: EntityRef;
  score: number;
  /** The matched text, as ascending `[start, end)` runs of UTF-16 units: in
   * `alias` if there is one, else in the title. */
  ranges: [number, number][];
  /** The alias that matched better than the title did, if one did. A link
   * to it is still written with the title. */
  alias: string | null;
  /** The entity's properties, each once, in the order written. */
  properties: { key: string; value: string | null }[];
  /** The `#key(value)` qualifiers that pick this entity out from others of
   * the same title, as written after the name. Empty if it needs none. */
  qualifiers: string;
  /** What to write between a link's brackets to reach this entity. */
  link: string;
  /** The keys of the qualifiers, as names are compared, or none where there is
   * no other way to qualify the name: what picking this says of how the person
   * tells pages apart. */
  keys: string[];
}

/** Something picked from a list, for ranking what is offered next. */
export interface Pick {
  entity: EntityId | null;
  /** The keys it was told apart by: a hit's `keys`. */
  qualifiers: string[];
}

/** How much each thing has been picked before, as counts that fade. */
export interface Picked {
  /** By entity ID. */
  entities: Record<string, number>;
  /** By property key, as names are compared. */
  qualifiers: Record<string, number>;
}

/** One way of writing a link so that it reaches an entity it reaches now. */
export interface LinkChoice {
  entity: EntityRef;
  /** The title, or one of the entity's aliases. */
  name: string;
  alias: boolean;
  /** Whether `name` is the name the link already has. */
  written: boolean;
  /** The `#key(value)` qualifiers that tell it from entities of the same
   * name, as written after it. Empty if it needs none. */
  qualifiers: string;
  /** What to write between the brackets. */
  link: string;
  /** As a hit's. */
  keys: string[];
  /** The entity's properties, each once, in the order written. */
  properties: { key: string; value: string | null }[];
}

/** The aliases on the `alias::` line a caret is on. */
export interface AliasChoices {
  /** The entity whose properties block it is; empty if the caret is on no
   * alias line. */
  entity: string;
  /** The aliases that aren't the entity's title. */
  names: string[];
}

/** A property key a properties block probably lacks. */
export interface KeySuggestion {
  key: string;
  /** How many entities write it. */
  uses: number;
  /** The start of a line that adds it, `key::`, bracketed if it needs to be. */
  line: string;
}

/** A block whose text matched a search. */
export interface BlockHit {
  /** The entity the block is on. */
  entity: EntityRef;
  block: string;
  text: string;
  score: number;
  /** The words that matched, as ascending `[start, end)` runs of `text` in UTF-16 units. */
  ranges: [number, number][];
}

/** A property key to offer while typing in a properties block. */
export interface KeyHit {
  /** As the first entity to use it wrote it. */
  key: string;
  /** How many entities write it. */
  uses: number;
  /** The start of a line that adds it, `key::`, bracketed if it needs to be. */
  line: string;
}

/** A value to offer for a key, as it is written after `key::`. */
export interface ValueHit {
  value: string;
  /** How many entities have it. */
  uses: number;
}

/** What the retained history says happened, by node and by entity. */
export interface AuditLog {
  /** Whether compaction has thrown away any of the op log. */
  compacted: boolean;
  nodes: AuditNode[];
  /** Entities with a retained edit or a kept commit, most recently edited first. */
  entities: AuditEntity[];
  /** The newest changes, newest first, cut short at a limit. */
  events: AuditEvent[];
  /** How many changes there are in all, bookkeeping apart. */
  eventsTotal: number;
  /** The commits still in history, newest first, cut short at a limit. */
  commits: AuditCommit[];
  commitsTotal: number;
}

/** A commit still in history. Its record lives in the document, so it outlasts the op log it was cut from. */
export interface AuditCommit {
  /** Names the commit when asking the shell what it changed. */
  key: string;
  node: string;
  device: string | null;
  deviceName: string | null;
  at: string;
  /** The entity it touched, when only one. */
  entity: { id: EntityId; title: string } | null;
  beginsSession: boolean;
  /** Whether its content is written down, so what it held can still be read after the op log is gone. */
  hasContent: boolean;
  /** Whether the op log has lost its changes: only the record is left. */
  dropped: boolean;
}

/** What a commit changed from the commit before it, read by the shell from the blobs kept for it. */
export interface CommitChanges {
  /** The commit it was measured from, if it has one before it. */
  from: string | null;
  changes: CommitChange[];
  /** What each entity in `changes` was called then, by ID. */
  names: Record<EntityId, string>;
}

export type CommitChange =
  | { kind: 'added'; block: string; entity: string; text: string }
  | { kind: 'removed'; block: string; entity: string; text: string }
  | { kind: 'edited'; block: string; entity: string; from: string; to: string };

/** An entity a change was in, by its name now, or its name then if it has gone. */
export interface EntityThen {
  id: EntityId;
  title: string;
  live: boolean;
}

/** Where a block was. `parent` is null for an entity. */
export interface PlaceThen {
  entity: EntityThen;
  parent: { id: string; text: string } | null;
}

/** What a change did to one block. */
export interface BlockChanged {
  block: string;
  /** The entity it was in after the change, or before it if it was removed. */
  entity: EntityThen;
  change:
    | { kind: 'added'; text: string }
    | { kind: 'removed'; text: string }
    | { kind: 'edited'; from: string; to: string }
    | { kind: 'moved'; text: string; from: PlaceThen; to: PlaceThen }
    | { kind: 'trashed'; text: string }
    | { kind: 'restored'; text: string };
}

/** What a retained change did, in document order and cut short at a limit. */
export interface ChangeContents {
  changes: BlockChanged[];
  total: number;
  /** How many more were in other entities, when one was asked about. */
  elsewhere: number;
}

/** What one node (a replica that edited) did, and what has been lost of it. */
export interface AuditNode {
  /** The node's ID, as a string. */
  node: string;
  /** The device that claimed the node, if any has. */
  device: string | null;
  /** What a person calls that device. */
  deviceName: string | null;
  retainedOps: number;
  /** Operations compaction threw away: what the node did before is gone. */
  droppedOps: number;
  /** Changes that edited text, changed the tree, or did neither. A change can be both of the first two. */
  text: number;
  structure: number;
  bookkeeping: number;
  /** Changes with no time recorded. */
  untimed: number;
  first: string | null;
  last: string | null;
  commitsKept: number;
  commitsFolded: number;
}

export interface AuditEntity {
  id: EntityId;
  title: string;
  /** Whether it is still in the graph: history can name one that was deleted. */
  live: boolean;
  /** Retained changes that edited the text of its blocks. */
  edits: number;
  /** The nodes that made them. */
  nodes: string[];
  first: string | null;
  last: string | null;
  /** Commits still in history that touched only this entity. */
  commitsKept: number;
}

/** What the retained history says about one entity: every change of it, not only the newest. */
export interface EntityHistoryLog {
  compacted: boolean;
  /** Operations compaction threw away, over every node. */
  droppedOps: number;
  /** Its row, if any change or commit of it is retained. */
  entity: AuditEntity | null;
  /** The nodes that edited it. */
  nodes: AuditNode[];
  /** Newest first. */
  events: AuditEvent[];
  commits: AuditCommit[];
}

export interface AuditEvent {
  node: string;
  counter: number;
  ops: number;
  at: string | null;
  /** The entities whose text it edited. */
  entities: { id: EntityId; title: string }[];
  /** Whether it also created, moved or deleted blocks. */
  structure: boolean;
}
