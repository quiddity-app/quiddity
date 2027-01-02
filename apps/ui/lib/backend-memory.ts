import { Replica } from './wasm/quiddity_wasm';
import { wasmReady } from './wasm-ready';

import type {
  ContactArrival,
  ContactsStatus,
  LocalNetwork,
  Picked,
  Rejoined,
  SyncDetails,
  SyncState,
} from './model';
import type { Begin, GraphList, Recovery } from './recovery';
import type { Capability } from './capabilities';
import type { Backend } from './graph';

interface Seed {
  text: string;
  children: Seed[];
}

const b = (text: string, ...children: Seed[]): Seed => ({ text, children });

const pad = (n: number) => String(n).padStart(2, '0');

function days(count: number): [string, Seed[]][] {
  return Array.from({ length: count }, (_, i) => {
    const d = new Date();
    d.setDate(d.getDate() - i);
    const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
    return [
      date,
      [
        b(`##journal(${date})`),
        b(i % 3 === 0 ? 'Worked on [[Quiddity]].' : 'A quiet day.'),
        ...(i % 5 === 0 ? [b('Read about loro again')] : []),
      ],
    ];
  });
}

const pages: [string, Seed[]][] = [
  [
    'Quiddity',
    [
      b('favourite:: true\ntype:: project'),
      b(
        'Local-first, multiplayer second brain.',
        b('Built on [[Loro]] and [[iroh]].'),
        b('Shift-click a link to open it at the side.'),
      ),
      b('Open questions', b('Eviction of unsynced edits.')),
    ],
  ],
  [
    'Loro',
    [
      b('favourite:: true\nkind of:: CRDT'),
      b('A CRDT library. Documents are movable trees of text.'),
    ],
  ],
  // A small taxonomy, for the meta-properties.
  [
    'kind of',
    [
      b('##transitive\n##inherits\n##inverse(kinds)'),
      b("What something is a kind of. It has that thing's properties too."),
    ],
  ],
  ['CRDT', [b('kind of:: data structure\nmerges:: without coordination')]],
  ['data structure', [b('#structure')]],
  ['iroh', [b('QUIC with hole punching, addressed by public key.')]],
  [
    'Reading list',
    [
      b('Designing Data-Intensive Applications'),
      b('Notes on loro and other CRDTs'),
    ],
  ],
];

function fill(replica: Replica, parent: string, seeds: Seed[]) {
  for (const seed of seeds) {
    fill(
      replica,
      replica.createBlock(parent, undefined, seed.text),
      seed.children,
    );
  }
}

/** A new entity starts with an empty block, which the first seed takes over. */
function entity(replica: Replica, name: string, [first, ...rest]: Seed[]) {
  const id = replica.createEntity(name);
  const { blocks } = replica.entity(id) as { blocks: { id: string }[] };
  const empty = blocks[0]!.id;
  replica.spliceText(empty, 0, 0, first?.text ?? '');
  fill(replica, empty, first?.children ?? []);
  fill(replica, id, rest);
}

/** A made-up graph, for working on the UI in a plain browser. */
function seeded(): Replica {
  const replica = Replica.empty();
  for (const [name, blocks] of [...pages, ...days(30)]) {
    entity(replica, name, blocks);
  }
  return replica;
}

/**
 * A large made-up graph, for measuring the graph view: `count` pages, each
 * linking to one to three earlier ones, picked in proportion to how many links
 * a page already has, so a few become hubs and most stay leaves, as in a real
 * graph. The same pages and links every time, so runs can be compared.
 */
function crowded(count: number): Replica {
  const replica = Replica.empty();
  let state = 0x2_f6_e2_b1;
  const random = () => {
    // mulberry32: small, and the same sequence on every machine.
    state = (state + 0x6d_2b_79_f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t ^= t + Math.imul(t ^ (t >>> 7), 61 | t);
    return ((t ^ (t >>> 14)) >>> 0) / 4_294_967_296;
  };
  // Every end of every link so far, so a pick from it is a pick by degree.
  const ends: number[] = [];
  for (let i = 0; i < count; i++) {
    const wanted = i === 0 ? 0 : 1 + (i % 3);
    const chosen = new Set<number>();
    for (let j = 0; j < wanted; j++) {
      const pick =
        ends.length > 0 && random() < 0.8
          ? ends[Math.floor(random() * ends.length)]!
          : Math.floor(random() * i);
      chosen.add(pick);
    }
    const links = [...chosen].map((n) => `[[Page ${n}]]`).join(', ');
    entity(replica, `Page ${i}`, [
      b(links === '' ? 'The first.' : `See ${links}.`),
    ]);
    for (const n of chosen) {
      ends.push(n, i);
    }
  }
  return replica;
}

/** The block of `page` with this text. */
function blockWith(replica: Replica, page: string, text: string): string {
  const entities = replica.entities() as { id: string; title: string }[];
  const id = entities.find((e) => e.title === page)?.id;
  interface Found {
    id: string;
    text: string;
    children: Found[];
  }
  const withChildren = (block: Found): Found[] => [
    block,
    ...block.children.flatMap((child) => withChildren(child)),
  ];
  const { blocks } = replica.entity(id!) as { blocks: Found[] };
  return blocks.flatMap((b) => withChildren(b)).find((b) => b.text === text)!
    .id;
}

/** What the page was started from, which another device would have too. */
let started: Uint8Array | undefined;

/** The other device's replica, once the page listens to it. */
let otherDevice: Replica | undefined;

/** For tests: what a test can see and do as the shell and as other devices,
 * reaching the page the way the shell's updates do. */
export interface Remote {
  createEntity(name: string): void;
  /** Another device makes an entity, and the page never hears of it. */
  createUnsent(name: string): void;
  /** `count` devices that have never written before each make an entity, and
   * the page hears of each in turn. */
  createFromStrangers(count: number): void;
  /** Another device deletes the block with this text from a page. */
  deleteBlock(page: string, text: string): void;
  /** Another device types `typed` before the first `before` in the block with
   * this text, as it has it. */
  typeBefore(page: string, text: string, before: string, typed: string): void;
  /** A file another device has added to a page, whose bytes this one doesn't have. */
  createBlob(
    page: string,
    name: string,
    hash: string,
    mime: string,
    size: number,
  ): void;
  /** Another device lets a third in and, if it says so, names it: the device
   * the page then lists. */
  listDevice(id: string, name?: string): void;
  holdAnswers(): void;
  releaseAnswers(): void;
  /** The hashes of the files this page has kept. */
  kept: string[];
  /** The blocks the page last said it was editing. */
  focus: string[];
  /** What each push said it was typing in. */
  typed: string[][];
  /** Makes every push fail with this message, as a shell that can't be
   * reached would; null lets them through. */
  pushFailure: string | null;
  /** How many times the page said the network may have changed. */
  networkChanges: number;
  /** How many times the page asked for refused devices to be tried again. */
  refusedRetries: number;
  /** Plays the app closing: what the page saves with, and whether all of it
   * was sent. */
  close(): Promise<boolean>;
  /** How many times the page asked to be allowed the local network. */
  localNetworkRequests: number;
  /** The devices the page asked to let in. */
  allowed: string[];
  /** How the page asked to go on from a graph that wouldn't open. */
  recovered: Recovery[];
  /** What starting again from another device does: what came of it, or why it
   * couldn't be done. */
  rejoin: Rejoined | string;
  /** What the page asked of the shell about graphs: `switch:<name>`, `new:<name>`,
   * `sync:<name>` or `rejoin:<device>`. */
  graphRequests: string[];
  /** How the page asked to begin, on a device with no graph. */
  started: Begin[];
  /** Plays the shell telling the page how this device stands. */
  setStatus(status: SyncState, details?: Partial<SyncDetails>): void;
  /** What the page asked of the phone's contacts, in order: `enable:<graph>` or
   * `disable`. */
  contacts: string[];
  /** Plays the user removing the account in the system's settings. */
  removeContacts(): void;
  /** Plays a contact made on the phone coming to wait, with `?contacts`. */
  arriveContact(name: string): void;
}

/** Files kept for the life of the page, by hash. The hash is SHA-256, not the
 * BLAKE3 the app uses: nothing here is shared with a device that would check,
 * and the browser has no BLAKE3. It has the same shape. */
const files = new Map<string, Uint8Array>();

async function hashOf(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', bytes as BufferSource);
  return [...new Uint8Array(digest)]
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

const LIBRARY_KEY = 'quiddity-test-graphs';
const BEHIND_KEY = 'quiddity-test-graphs-behind';

/**
 * A library of graphs, for trying the picker outside the app: `?graphs` starts
 * one with a single graph, and `?behind=<name>` says that graph is behind. It lives in `sessionStorage` because choosing a
 * graph reloads the page, as it does in the app; without `?graphs` there is
 * one graph and no picker.
 */
function library(): GraphList | null {
  try {
    const query = new URLSearchParams(window.location.search);
    if (query.has('graphs')) {
      // Kept with the library, because the page redirects from `/` and loses
      // the query before the picker asks.
      sessionStorage.setItem(BEHIND_KEY, query.get('behind') ?? '');
      sessionStorage.setItem(
        LIBRARY_KEY,
        sessionStorage.getItem(LIBRARY_KEY) ??
          JSON.stringify({ current: 'Quiddity', all: ['Quiddity'] }),
      );
    }
    const kept = sessionStorage.getItem(LIBRARY_KEY);
    if (!kept) {
      return null;
    }
    const graphs = JSON.parse(kept) as GraphList;
    // `?behind=<name>` has that graph out of date and the rest up to date,
    // as the app reports graphs it keeps syncing out of sight.
    const keptBehind = sessionStorage.getItem(BEHIND_KEY);
    const behind = keptBehind === '' ? null : keptBehind;
    return {
      ...graphs,
      switchable: true,
      ...(behind !== null && {
        sync: Object.fromEntries(
          graphs.all.map((name) => [
            name,
            name === behind ? 'behind' : 'synced',
          ]),
        ),
      }),
    };
  } catch {
    return null;
  }
}

function keepLibrary(graphs: GraphList) {
  // `sync` is worked out again from `?behind` each time, so it isn't kept:
  // clearing `?behind` must clear it.
  const { sync: _sync, ...kept } = graphs;
  sessionStorage.setItem(LIBRARY_KEY, JSON.stringify(kept));
}
/** The most pages `?crowded` will make. */
const MAX_CROWDED = 10_000;

/**
 * What the page starts with: the small made-up graph, or with `?crowded=<n>`
 * one of `n` pages, to see how the graph view copes with a big one.
 */
function startingReplica(): Replica {
  const count = Number(
    new URLSearchParams(window.location.search).get('crowded'),
  );
  // A link can name any size, so there is a limit: it is a way to look at a
  // big graph, not to hang the page.
  const replica =
    Number.isSafeInteger(count) && count > 0 && count <= MAX_CROWDED
      ? crowded(count)
      : seeded();
  // `?paired` is a graph that another device is already in.
  if (new URLSearchParams(window.location.search).has('paired')) {
    replica.listDevice('ab12'.repeat(16), Date.now());
  }
  return replica;
}

/** What `?firstrun` said, once the page has been asked. */
let firstRun: string | false | undefined;

/** How the made-up phone's local network stands, once it has been asked
 * after. */
let localNetworkNow: LocalNetwork | undefined;

/** `?localNetwork=askable` or `=refused` is a phone that has to be asked. */
function localNetworkStands(): LocalNetwork {
  localNetworkNow ??=
    (new URLSearchParams(window.location.search).get(
      'localNetwork',
    ) as LocalNetwork | null) ?? 'unneeded';
  return localNetworkNow;
}

/** What `?contacts` said when it was first asked for: the phone is the same one
 * once the page has moved on from the address that said so. */
let contactsAsked: string | null | undefined;

function contactsQuery(): string | null {
  if (contactsAsked === undefined) {
    const query = new URLSearchParams(window.location.search);
    contactsAsked = query.get('contacts');
  }
  return contactsAsked;
}

/** The name of the graph shown, which has none here without `?graphs`. */
const shownGraph = () => library()?.current ?? 'Quiddity';

/** The graph the made-up phone's contacts are of, once the page has said. */
let contactsGraph: string | null | undefined;

let contactsWaiting: ContactArrival[] = [
  {
    row: '1:1',
    name: 'Acme',
    values: ['0131 496 0000'],
    pages: [{ id: 'acme', name: 'Acme' }],
    suggested: null,
  },
  {
    row: '2:1',
    name: 'Sam Hill',
    values: ['0131 496 0001'],
    pages: [],
    suggested: 'new-page' as const,
  },
];
let contactsUnderReview = true;
let contactsMatched: string[] = [];
let contactsMade: string[] = [];

function contactsNow(): ContactsStatus {
  const query = contactsQuery();
  if (contactsGraph === undefined) {
    contactsGraph = query === 'elsewhere' ? 'Another' : null;
    if (query === 'revoked') {
      contactsGraph = shownGraph();
    }
  }
  const refused = query === 'denied' || query === 'revoked';
  const enabled = contactsGraph !== null && !refused;
  const allowed = enabled ? 'granted' : 'prompt';
  return {
    permission: refused ? 'denied' : allowed,
    enabled,
    graph: contactsGraph,
    waiting: enabled && query === 'arrivals' ? [...contactsWaiting] : [],
    review: contactsUnderReview,
    recent: {
      matched: [...contactsMatched],
      made: [...contactsMade],
      kept:
        query === 'arrivals'
          ? [{ name: 'Sam', value: 'https://sam.example' }]
          : [],
    },
    current: shownGraph(),
  };
}

/** What `?damaged` said, once the page has been asked. */
let damaged: string | false | undefined;

/** No counts yet, and no `constructor` either: a key can have any name. */
function counts() {
  return Object.create(null) as Record<string, number>;
}

/** What has been picked in this page, which doesn't fade in its lifetime, and
 * who to tell. */
const picked: Picked = { entities: counts(), qualifiers: counts() };
let tellPicked: ((picked: Picked) => void) | undefined;

export const memoryBackend: Backend = {
  keeps: 'nothing',
  held: () => holding?.answered,
  // Played by the page, so that they can be tried and tested outside the app.
  async capabilities() {
    const offered = new Set<Capability>([
      'pairing',
      'files',
      'audit-log',
      'rejoin',
    ]);
    // Asked as the page loads, while it still has the query.
    if (contactsQuery() !== null) {
      offered.add('contacts');
    }
    return offered;
  },
  async load() {
    // `?graphs` is read now, while the page still has it: the picker asks
    // later, and by then `/` may have redirected and lost the query.
    library();
    // Making a replica needs the WASM, which starts up beside this.
    await wasmReady();
    // `?blank` is a device that has joined nothing yet.
    started = new URLSearchParams(window.location.search).has('blank')
      ? Replica.blank().snapshot()
      : startingReplica().snapshot();
    return started;
  },
  // `?damaged` is a graph the shell couldn't open, and `?damaged=stubborn`
  // one that still can't be after trying. It is read once, because the page
  // redirects from `/` and loses the query; going on then reloads the page
  // without it, as the shell's cleared problem would.
  async startupProblem() {
    damaged ??=
      new URLSearchParams(window.location.search).get('damaged') ?? false;
    return damaged === false
      ? null
      : {
          dir: '/home/someone/graph',
          message: 'the snapshot is not valid: unexpected end of data',
        };
  },
  async recover(how) {
    remote().recovered.push(how);
    if (damaged === 'stubborn') {
      throw new Error('permission denied');
    }
    // What reloading would otherwise find again.
    const url = new URL(window.location.href);
    url.searchParams.delete('damaged');
    window.history.replaceState(null, '', url);
  },
  async graphs() {
    return library();
  },
  async switchGraph(name) {
    const graphs = library();
    if (!graphs?.all.includes(name)) {
      throw new Error(`there is no graph called “${name}”`);
    }
    remote().graphRequests.push(`switch:${name}`);
    keepLibrary({ ...graphs, current: name });
  },
  async removeGraph(name) {
    const graphs = library();
    const all = graphs?.all.filter((n) => n !== name) ?? [];
    const [next] = all;
    if (!graphs || next === undefined) {
      throw new Error('this is the only graph on this device');
    }
    remote().graphRequests.push(`remove:${name}`);
    const removed = [
      { id: String(Date.now()), name },
      ...(graphs.removed ?? []),
    ];
    const current = graphs.current === name ? next : graphs.current;
    keepLibrary({ ...graphs, current, all, removed });
  },
  async restoreGraph(id) {
    const graphs = library();
    const found = graphs?.removed?.find((r) => r.id === id);
    if (!graphs || !found) {
      throw new Error('there is no removed graph like that');
    }
    remote().graphRequests.push(`restore:${found.name}`);
    keepLibrary({
      ...graphs,
      all: [...graphs.all, found.name].sort((a, b) => a.localeCompare(b)),
      removed: graphs.removed?.filter((r) => r.id !== id),
    });
    return found.name;
  },
  async deleteRemovedGraph(id) {
    const graphs = library();
    if (graphs) {
      keepLibrary({
        ...graphs,
        removed: graphs.removed?.filter((r) => r.id !== id),
      });
    }
  },
  async createGraph(name, sync) {
    const graphs = library();
    const made = name.trim();
    if (!graphs) {
      throw new Error('this page has no graphs to add to');
    }
    if (!made || /[/\\:]/.test(made)) {
      throw new Error(`“${name}” can’t be the name of a graph`);
    }
    if (graphs.all.some((n) => n.toLowerCase() === made.toLowerCase())) {
      throw new Error(`there is already a graph called “${made}”`);
    }
    remote().graphRequests.push(`${sync ? 'sync' : 'new'}:${made}`);
    keepLibrary({ ...graphs, current: made, all: [...graphs.all, made] });
  },
  // `?firstrun` is a device with no graph yet, and `?firstrun=stubborn` one
  // that can't be started. Joining reloads into `?blank&joining`: a replica
  // with nothing, which is waiting to be given a graph. Read once, like
  // `?damaged`.
  async firstRun() {
    firstRun ??=
      new URLSearchParams(window.location.search).get('firstrun') ?? false;
    return firstRun !== false;
  },
  async beginGraph(how) {
    remote().started.push(how);
    if (firstRun === 'stubborn') {
      throw new Error('permission denied');
    }
    const url = new URL(window.location.href);
    url.searchParams.delete('firstrun');
    if (how === 'join') {
      url.searchParams.set('blank', '');
      url.searchParams.set('joining', '');
    }
    window.history.replaceState(null, '', url);
  },
  async joining() {
    return new URLSearchParams(window.location.search).has('joining');
  },
  // Nothing outlives the page: this is for looking at the UI. What the
  // shell would be told is kept for tests to read.
  async push(_updates, typed) {
    const { pushFailure } = remote();
    if (pushFailure !== null) {
      throw new Error(pushFailure);
    }
    remote().typed.push(typed);
  },
  async focus(blocks) {
    remote().focus = blocks;
  },
  async networkChanged() {
    remote().networkChanges += 1;
  },
  async retryRefused() {
    remote().refusedRetries += 1;
  },
  // A made-up device, and somewhere for the ones let in to go, so the screen
  // can be tried and tested outside the app.
  async rejoin(device) {
    const { rejoin } = remote();
    remote().graphRequests.push(`rejoin:${device}`);
    if (typeof rejoin === 'string') {
      throw new TypeError(rejoin);
    }
    return rejoin;
  },
  async deviceId() {
    return 'f00d'.repeat(16);
  },
  async answerOffer(device, answer) {
    remote().graphRequests.push(`${answer}:${device}`);
  },
  async allowDevice(device) {
    remote().allowed.push(device);
  },
  // `?contacts` is a phone that has contacts to put the graph's in, and
  // `?contacts=denied` one whose user won't allow it, and
  // `?contacts=elsewhere` one that has another graph's, and
  // `?contacts=revoked` one whose user has stopped allowing it, and
  // `?contacts=silent` one that doesn't answer.
  async localNetwork() {
    return localNetworkStands();
  },
  async allowLocalNetwork() {
    remote().localNetworkRequests += 1;
    if (localNetworkStands() === 'askable') {
      localNetworkNow = 'allowed';
    }
    return localNetworkStands();
  },
  async contactsStatus() {
    remote().arriveContact = (name) => {
      contactsWaiting.push({
        row: name,
        name,
        values: [],
        pages: [],
        suggested: null,
      });
    };
    remote().removeContacts = () => {
      contactsGraph = null;
    };
    if (contactsQuery() === 'silent') {
      throw new Error("the phone's contacts didn't answer");
    }
    return contactsNow();
  },
  async contactsEnable(graph) {
    remote().contacts.push(`enable:${graph}`);
    if (contactsQuery() === 'denied') {
      throw new Error("Quiddity wasn't allowed to use contacts");
    }
    contactsGraph = graph;
    [contactsMatched, contactsMade] = [[], []];
    return contactsNow();
  },
  async contactsDisable() {
    remote().contacts.push('disable');
    contactsGraph = null;
    [contactsMatched, contactsMade] = [[], []];
    return contactsNow();
  },
  async contactsChoose(_graph, row, page) {
    remote().contacts.push(`choose:${row}:${page ?? 'new'}`);
    contactsWaiting = contactsWaiting.filter((w) => w.row !== row);
    (page === null ? contactsMade : contactsMatched).push('Acme');
    return contactsNow();
  },
  async contactsAccept(_graph, shown) {
    remote().contacts.push(`accept:${shown.map(([row]) => row).join(',')}`);
    for (const { row, name, suggested } of contactsWaiting) {
      if (shown.some(([of]) => of === row)) {
        (suggested === 'new-page' ? contactsMade : contactsMatched).push(name);
      }
    }
    contactsWaiting = contactsWaiting.filter((w) =>
      shown.every(([of]) => of !== w.row),
    );
    return contactsNow();
  },
  async contactsReview(review) {
    remote().contacts.push(`review:${review}`);
    contactsUnderReview = review;
    return contactsNow();
  },
  // Nothing is shared outside the app: this device is alone, until a test
  // says otherwise.
  async subscribeStatus(onStatus) {
    // What a test says about the rest defaults to nothing: no devices, no
    // typing held, nobody here.
    remote().setStatus = (state, details = {}) => {
      onStatus({
        state,
        listed: 0,
        connected: [],
        held: 0,
        watching: 0,
        device: 'this-device',
        log: [],
        saveProblem: null,
        refused: [],
        offers: [],
        ...details,
      });
    };
    remote().setStatus('alone');
  },
  onClosing(save) {
    remote().close = save;
  },
  async pick({ entity, qualifiers }) {
    if (entity !== null) {
      picked.entities[entity] = (picked.entities[entity] ?? 0) + 1;
    }
    for (const key of qualifiers) {
      picked.qualifiers[key] = (picked.qualifiers[key] ?? 0) + 1;
    }
    tellPicked?.(structuredClone(picked));
  },
  async subscribePicked(onPicked) {
    tellPicked = onPicked;
    onPicked(structuredClone(picked));
  },
  async putBlob(bytes) {
    const hash = await hashOf(bytes);
    files.set(hash, bytes);
    remote().kept.push(hash);
    return hash;
  },
  async lackingBlobs(hashes) {
    return hashes.filter((hash) => !files.has(hash));
  },
  async getBlob(hash) {
    const bytes = files.get(hash);
    if (!bytes) {
      throw new Error(`no file with hash ${hash} on this device yet`);
    }
    return bytes;
  },
  async subscribe(onUpdates, have) {
    if (otherDevice) {
      // Asked again: the page is sent what it says it lacks.
      onUpdates(otherDevice.exportUpdates(have));
    }
    // A blank page's other device is the one with the graph, which it sends
    // whole with the first thing it makes.
    const blank = Replica.blank().snapshot().length === started!.length;
    otherDevice ??= blank ? seeded() : new Replica(started!);
    const other = otherDevice;
    let before = blank ? undefined : other.version();
    Object.assign(remote(), {
      createUnsent(name: string) {
        other.createEntity(name);
        before = other.version();
      },
      createEntity(name: string) {
        other.createEntity(name);
        onUpdates(before ? other.exportUpdates(before) : other.snapshot());
        before = other.version();
      },
      createFromStrangers(count: number) {
        for (let n = 0; n < count; n += 1) {
          const stranger = new Replica(other.snapshot());
          const version = other.version();
          stranger.createEntity(`From a stranger ${other.version().length}`);
          const updates = stranger.exportUpdates(version);
          other.import(updates);
          onUpdates(updates);
        }
      },
      deleteBlock(page: string, text: string) {
        const before = other.version();
        other.deleteBlocks([blockWith(other, page, text)]);
        onUpdates(other.exportUpdates(before));
      },
      typeBefore(page: string, text: string, before: string, typed: string) {
        const version = other.version();
        const block = blockWith(other, page, text);
        other.spliceText(block, text.indexOf(before), 0, typed);
        onUpdates(other.exportUpdates(version));
      },
      createBlob(
        page: string,
        name: string,
        hash: string,
        mime: string,
        size: number,
      ) {
        const before = other.version();
        other.attachBlob(page, hash, mime, BigInt(size), name);
        onUpdates(other.exportUpdates(before));
      },
      listDevice(id: string, name?: string) {
        const before = other.version();
        other.listDevice(id, Date.now());
        if (name !== undefined) {
          other.nameDevice(id, name);
        }
        onUpdates(other.exportUpdates(before));
      },
    });
  },
};

/** Set while a test holds answers back: `answered` settles when it lets go. */
let holding: { answered: Promise<void>; release: () => void } | undefined;

/** The test hook, made when first needed. */
function remote(): Remote {
  const w = window as unknown as { __quiddityRemote?: Remote };
  w.__quiddityRemote ??= {
    createEntity() {},
    createUnsent() {},
    createFromStrangers() {},
    deleteBlock() {},
    typeBefore() {},
    createBlob() {},
    listDevice() {},
    holdAnswers() {
      if (holding) {
        return;
      }
      let release = () => {};
      const answered = new Promise<void>((resolve) => {
        release = resolve;
      });
      holding = { answered, release };
    },
    releaseAnswers() {
      holding?.release();
      holding = undefined;
    },
    kept: [],
    focus: [],
    typed: [],
    pushFailure: null,
    networkChanges: 0,
    refusedRetries: 0,
    close: () => Promise.resolve(false),
    allowed: [],
    recovered: [],
    graphRequests: [],
    rejoin: {
      made: 2,
      merged: 1,
      unplaced: 0,
      uncertain: false,
      copy: '/home/someone/copies/Quiddity 2026-12-24 220509',
    },
    started: [],
    localNetworkRequests: 0,
    setStatus() {},
    contacts: [],
    removeContacts() {},
    arriveContact() {},
  };
  return w.__quiddityRemote;
}
