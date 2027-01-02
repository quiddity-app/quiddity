# quiddity-node

Sync over iroh (`Peer`), the on-disk `Store`, and the `quiddity-node` CLI.

- **A `Peer` relays.** Updates from one connection call `changed()`, which
  flushes every other connection, so the headless node passes edits between
  devices that are never online together.
- **`Peer::tidy` merges duplicates and tells connected devices.** `serve`
  calls it, then saves, shortly after every change (debounced 500 ms).
  Devices don't have to merge for themselves to get the result.
  **It only says the order**: `merge_arrivals`, `record_history`, then
  `fold_history`, each of which does one of them and knows nothing of the rest.
- **What takes time is offered to other crates only as async.** `Store::init`,
  `load`, `load_to_read`, `previous` and `save`, and `Peer::tidy` and
  `record_history`, do their work on Rayon (`quiddity-offload`) or, for disk
  writes, a blocking thread. The synchronous forms (`*_blocking`) are private
  to the crate, so nothing outside it can hold up an async thread by mistake.
- **`serve` saves as changes arrive**, not only on Ctrl-C. The CLI test
  kills the server outright to check that.
- **`serve --export DIR` exports on SIGUSR1** (unix), from the live graph in
  memory, into `DIR.new` (assets too, through the `Blobs` handle `serve` already holds: opening a second would fail) and then swapped over `DIR` by moving the old one to `DIR.old` first (a `DIR.old` with no `DIR` is put back before anything else, since it is then the only export). It refuses a `DIR` with files but no `quiddity.json`. It prints
  `exported N entities to DIR` when done: the signal can't report that, so
  callers wait for the line. Without `--export` the signal is logged and
  ignored (the default action would kill the process). **The handler is
  installed (`Stop::listen`) before `serving` is printed**, since callers send
  the signal as soon as they read that line, and one that arrives first kills
  the node; a test reads the process's caught signals rather than racing it.
- **`serve` takes `--graph` more than once** (`Node` in `main.rs`: store, peer,
  blobs and export directory for each; one endpoint each, since a graph's device
  ID is its own). A graph's name is its directory's, and two the same are
  refused. One graph behaves as it always did (the `serving ID` line, `--export
  DIR`, `/status`), which scripts rely on; several say `serving NAME ID`, export
  to `DIR/NAME` and answer at `/NAME/status`. `mcp` takes several
  too (`mcp::Several` adds a `graph` argument to each tool for stdio; HTTP is a
  service per graph at `/NAME`, any path for one graph). Other commands refuse
  more than one `--graph`. **`--allow` is `[NAME=]ID`** (`Grant`, `Admission` in `main.rs`): each
  graph's `Peer` gets its own `Allowed`, a bare ID in all of them.
- **`serve --debug-http ADDR` is `debug_http.rs`**: a hand-written HTTP/1.1
  responder (no HTTP dependency, one request per connection, `GET /` or
  `/status` only) over tokio's `TcpListener`. It is how anything learns about a
  running node, since the store allows one process at a time. It has no
  authentication and must stay free of graph content: state, device IDs and
  when they last saved, nothing a user wrote. The JSON is written by hand
  (`quote` escapes it); don't add a field that holds text from the graph.
- **The graph is one SQLite file, `graph.quiddity`**, with a `snapshot` row,
  an `update_log` of chunks that follow it, a `slot` row (a random salt) and, only in a graph made before the device's key
  was kept apart, an `endpoint_key` row (`store.rs`). `save` is one transaction in a rollback journal with `synchronous=FULL`, so it
  is atomic and durable. **It appends `updates_since(durable)` to the log
  and leaves the snapshot alone** (`Store::updates_to_append`), and writes a
  new snapshot, folding the log in, only when the log would pass half the
  snapshot's size, there is no snapshot, or `can_update(durable)` fails. A fold
  keeps the snapshot and log it replaces as generation 2, which `load` falls
  back to if generation 1 (snapshot or any chunk) can't be applied. **History is
  compacted only at a fold**: a lone device is its own compaction point, so
  compacting on every save would fold on every save. Tests that mean a fold call
  `write(graph, true)`; `save` decides by size, which tiny test graphs make
  unpredictable.
  **One process edits a graph at a time**: `Store::load` takes an exclusive lock on `graph.quiddity.lock` and the store (all clones) holds it until dropped, failing with `StoreError::InUse` rather than waiting. Two processes would edit as the same node, so a merge can't tell their saves from one node's. `Store::init` takes it too, and keeps it, so make and use a graph with one `Store`. Commands that only read, and every `--dry-run`, use `load_to_read`, which takes none, writes nothing (it has a new node ID, not the file's) and must never be saved. Two `Store`s of one graph in one process conflict too, so a test drops the first.
  Saves are serialised in-process by the `durable` mutex shared by clones, and
  across processes by the file's lock (`BUSY` bounds the wait). **The file
  is untrusted input**: `open` checks `application_id`, `user_version` and that
  the schema is *exactly* the `CREATE` statements in `TABLES`, so extend a table
  by changing both the statement and `LAYOUT`, with a conversion. Connections
  set defensive mode and turn triggers, views and trusted schema off; don't
  loosen those to make something convenient work. The file is made 0600 before
  SQLite touches it (the key is in it, and SQLite gives its journal the file's
  mode). Journal mode is `WAL`, so readers and the writer don't block each
  other. While a graph is open there are `-wal`/`-shm` beside it, so copy or
  move it only when it is closed (the last connection to close checkpoints them
  away). `set_aside` moves them with the file. The key is made inside a transaction, so two
  processes starting together agree on it.
- **`blob_store` is an iroh-blobs store on SQLite, and `Blobs` is a thin wrapper of it.**
  iroh-blobs' `Store` is a client of a command channel, and `FsStore` and
  `MemStore` are actors serving it. `blob_store::spawn` is a third, built from
  `Store::from_client`, which iroh-blobs documents for this,
  so **a new iroh-blobs release may still break it: pin the version and read its
  `store/mem.rs` first.** It is modelled on that file and tested against
  `MemStore` as an oracle (`tests/blob_store.rs`): the encoding of any part of
  any blob must match byte for byte. Things that aren't obvious:
  - **Deleting is `SqliteBlobs::delete`, not the protocol's.** iroh-blobs hides
    deletion from clients (only its own collector sends `DeleteBlobs`).
  - **Only whole blobs are rows, and only bytes are imported.** A fetch from
    another device is in memory, grown by verified data only (never by a size
    the peer claims, which is checked against the limit first), and written in
    one transaction when whole; a crash loses it and it is fetched again. A
    partial blob is served only in whole groups of 16 chunks, as iroh-blobs'
    own store does (`a_partial_blob_is_served_as_it_is_held`). Importing a
    stream or a path and exporting to a path are refused: the node reads and
    writes files itself.
  - **No tags are kept, temp tags protect nothing, and every batch is in
    `Scope::GLOBAL`** (a `Scope` can't be made outside iroh-blobs): nothing is
    deleted for being untagged, so nothing needs protecting. Asking for a tag
    works and listing tags finds none. Don't build on them. Keeping them cost a
    fifth of this file's mutants for nothing that reads them.
  - **The size limit is `open_limited`'s argument** (`MAX_BLOB`, SQLite's limit
    on one value, by default), so tests reach it without a gigabyte.
  - **A PR's mutants must finish within the CI job's timeout** (`ci.yml`),
    at about 14 seconds each. It was 20 minutes, roughly 60 mutants, when this
    store was written, which is why it came in two PRs, and why code that
    nothing reads (tags, other import paths) isn't written.
  - **`outboard` comes before `data` in the table**, so reading the small one
    doesn't walk the overflow pages of the large one. Data is read through
    SQLite's incremental blob I/O, under the connection's lock, in blocking
    code inside async tasks: fine at this size, not for many large concurrent
    exports.
  - **A write waits for the graph's own saves, and the other way round**, both
    being transactions on one file; `BUSY` bounds the wait.
  - **The test data must not repeat**: a short period made a read at the wrong
    offset return the right bytes, and a mutant survived because of it.
- **The device's key is in a `Keyring`, not in any graph** (`keyring.rs`: one
  `device.key` of `qdk_` text in the configuration directory, made by a staged
  file and a hard link so that processes starting together agree on it, and
  never replaced if it can't be read). A `Store` is made with the keyring it
  uses, so say where it is: `--config-dir`/`QUIDDITY_CONFIG_DIR` on the CLI,
  the app's config directory in the shell, and a directory of the test's own
  in a test, never the real one. `Store::key` is the file's own `endpoint_key`
  if it has one (so an old graph's device ID is unchanged, and it never asks for
  the device key), and otherwise derived from the device key and the file's
  salt (`quiddity-identity`). **Layout 3** added `slot` (layout 2 was the `blob`
  table) and **layout 4** `node`, **layout 5** `unreferenced`; an earlier layout is
  converted on `open` by `upgrade`, which checks
  that the file is exactly that layout *under the write lock*, not before it:
  two processes opening one old file together used to see the other's tables
  and call it damaged. Extending the schema again is a new layout and a
  conversion.
- **A replica edits as a kept node ID.** `Store::load` and `init` set it
  (`Graph::set_node_id`; `init` makes the graph as that node, so nothing is
  written under a throwaway peer). It is stored sealed, with a mask derived from
  the device's key and the file's salt, so a file from another device doesn't
  open it and gets a new one. A *copy beside the original on one device* opens
  as the same node, so `Store::node_id` also asks the table of places
  (`places.rs`, `places.sqlite3` beside the key): the claim and the record are
  one write transaction, so copies opened together can't both be first. A graph
  seen at another path whose old place still has the node ID is a copy and forks
  (`fork_node_id`); one whose old place has gone, or lost it, was moved. Looking
  at the other place is `peek_node_id` on a read-only connection: **never use
  `open` there**, which converts an older layout, and the graph may be another
  process's. If the other can't be read it is *assumed to hold* the node. If the
  table can't be used the graph opens and a warning says so: a safeguard, not a
  precondition. Two processes that load one
  graph and both edit have always lost one's edits (each saves a whole
  snapshot); as one node they would also be a twin, so don't run a command
  beside `serve` that edits. `save` keeps the graph's node ID when the graph
  gave one up (`retired_node_ids`, `keep_node_id`) and only then: a graph handed
  to `save` that edits as some other node doesn't change what is stored.
- **`Store::new` takes the graph as it was named: a directory, or the file** (and the keyring).
  An existing directory is a directory, an existing file is the file whatever
  it is called (so a copy can be renamed), and a path that isn't there yet is a
  file if it ends in `.quiddity` and a directory if not, so every path that has
  named a directory still does. Pass `store.dir()`, the path as named, to
  whatever else opens the graph (`Blobs::open`, `gc::collect`): they make their
  own `Store::file_only`, which never asks for the device's key.
- **Never publish or copy a graph's file as a snapshot**: a graph made before the
  device's key was kept apart holds its endpoint key. `quiddity-node snapshot` writes the Loro snapshot of the content, without sync metadata, for the
  static build, and a test checks the key isn't in it.
- **A directory with `graph.loro` and no `graph.quiddity` is refused**
  (`StoreError::OldLayout`), not `Missing`: the app and `init` make a graph
  where one is missing, which would hide the old one. 0.1.0 converts it.
- **A claim is only ever about what is already durable.** `Store` keeps the
  version the file is known to hold (`durable`, set by `load` and after each
  successful write), and a save records *that* (`record_stored_at`), not the
  version it is about to write: peers compact on the record as soon as it
  arrives, so a failed write must not have run ahead of the file. The record
  lags one save. Compaction doesn't: it uses `compaction_point_as`, as if this
  device had already stored what the save writes, which is safe because the
  file will hold it. A one-shot CLI command therefore records what it loaded.
- **Saving records and compacts.** `Store::save` records this device (its
  endpoint ID) in the graph's device list, then writes a shallow snapshot
  at the compaction point (devices more than the graph's `evict_beyond` setting, `EVICT_BEYOND`
  by default, changes behind don't count, however long they have been silent). The graph in memory keeps its history, so open sessions aren't
  affected; only what's on disk is compacted. A blank replica records
  nothing, and `import` refuses one: it must join by syncing first.
- **The graph's device list is the allow list.** `accept` lets in a device
  that is listed (checked on each connection) or in `Allowed::Only`.
  `Peer::allow` / `quiddity-node allow` list a device with nothing stored,
  which also stops compaction past what it might lack until it has synced;
  a blank replica refuses, since an edit with nothing beneath it can't be
  applied by a compacted device. A device that connects is listed by the
  session's vouching, so one explicit `--allow` is enough to start. Listing
  is one device's say-so for all of them: that is the model, but it means
  any member can add one. Nothing revokes yet.
- **`Peer::dial_listed` dials the listed devices** (`serve` runs it, except
  with `--local`). One task per device, spawned in a `JoinSet` so aborting
  the dialler stops them, and aborted individually (by the handle kept in
  `dialling`) when the device stops being listed or trusted: a removed device
  must not go on being dialled. `address` is called for every attempt: a device
  that came back elsewhere would otherwise be dialled at its old address.
  **Connecting has its own timeout** (10 s): QUIC waits far longer for a dead
  address, and that wait is the redial. Devices that both dial may hold two
  connections at once; it works but doubles the traffic. **The wait between
  attempts doubles from 10 s to 24 h** (`REDIAL_MAX`), so a phone that is off
  isn't pestered by an always-on node: it dials in when it is back. It starts
  again on `Peer::retry_now`, which `dial_listed` calls when the endpoint's
  addresses change, and when the device's own `link_epochs` entry moves (a
  connection to it ended, whichever side dialled; nothing is dialled while one
  lasts, so a connection coming up needs no count). That is a presence link
  ending, not the QUIC handshake, so a device that accepts and closes before
  its hello still backs off. **A device that has refused, or been refused, is
  left for `REDIAL_MAX` at once** (`Peer::refusal`): a twin connects before it
  is found out, which would otherwise start the waits again every time.
  **Except one that says we aren't listed** (close code `NOT_LISTED`,
  `Refusal::NotListed`), whose wait only doubles up to `UNLISTED_MAX`, or
  `JOINING_MAX` for a blank replica. **`retry_now` doesn't dial a refused
  device**: it is called for every change of address, and a phone has many,
  some in pairs (`network_change` and then the address watcher), which is what
  made an unlisted phone dial several times a minute. `retry_refused` is for a
  person looking.
- **Dialling is by `AvailabilityTier`** (`tiers.rs`, `docs/Availability tiers.md`).
  `dial_listed` works out the tier each wanted device is dialled as
  (`tier_dialled`: no tier recorded counts as `Always`, and tiers below this
  device's own are not dialled at all) into `Tiering::dialled`, and each
  device's task waits its turn (`wait_for_turn`, `may_dial`) until every device
  in a higher tier is in `Tiering::unreachable` and not linked. **A device is
  unreachable only if a dial failed with no link coming and going meanwhile**
  (`keep_connected` compares `link_epochs`), never because its session ended.
  **`unreachable` is cleared by `retry_now` and by `restart_tiers`, which
  `disconnected` calls when the last link goes.** `restart_tiers` resets the
  delays through `delay_resets` and does *not* dial at once, unlike `retry_now`:
  a device that connects, says hello and closes (behind, or another graph)
  would otherwise be dialled in a loop. Never hold the `presence` and `tiering`
  locks together (`may_dial` copies the links first). The device's tier is set
  by whoever starts the peer (`set_tier`: the CLI says `Always`, or `McpServer`
  for `mcp` over stdio, the app `Mains`, or `Phone` on mobile), recorded by `record_tier` after each save
  (a device is listed by its first save) and only when it differs, so it adds
  nothing to the history. A `Peer` never told a tier dials as `Always`, which
  with no tiers recorded anywhere is the old behaviour: everyone.
  **A device that comes into view is dialled at once** (`in_view`: live in the
  presence network, our own links included), skipping its turn (`wait_for_turn`
  returns) and its wait, but only on the change from out of view to in view
  (`sighted`, kept by `wait_for_turn` and the wait's presence arm). A device
  that can't be reached isn't dialled on every presence change, and one that is
  still live through others when our link to it ends hasn't come into view, so
  a device that connects and closes isn't dialled in a loop.
- **Devices heard on the local network rank ahead if they are in a higher tier**
  (`Rank`, `rank_dialled`; `docs/Availability tiers.md`). `nearby.rs` only
  hears (and holds a loss back 30 s); `Peer::found_nearby` and `lost_nearby` are
  how it says so, which tests call directly, mDNS being untestable here.
  **A dialling task is only aborted when its device is no longer wanted, or is
  not chosen and not linked**: aborting it can drop the connection.
- **`serve` and `save_on_change` are the library's, shared by the CLI and
  the app shell.** `serve` binds the endpoint, runs the router and (unless
  `local`) the dialler; dropping the `Server` stops the dialler, and
  `shutdown` closes the endpoint. **`Peer::trust` is for now only**: it lets a
  device connect without listing it, for a blank replica to let in the device
  it joins through; that device lists it on connecting. `Peer::admit` is the
  pairing action: it lists a device, or trusts it if this replica has not joined
  a graph yet. **`dial_listed` also dials the trusted devices** (it wakes on
  `trust`), because a blank replica lists no one: waiting to be dialled meant
  both sides had to be reachable and awake at the right time.
- **`Peer::events` is the network log** (`events.rs`, `docs/Network log.md`): a
  ring of the last 200 things the peer did, kept so the debug page can say why
  two devices don't sync (refused, another graph, couldn't connect, closed by
  the peer and why). `record` adds one and bumps the status watch, so the UI
  hears it; `connect` and `accept` log how a connection began and ended, `sync`
  logs both graph IDs when it finds another graph (only the side that reads the
  hello first has them: the other is told by the close code). **Keep it free of
  graph content**, as `debug_http` is: devices and reasons only.
- **`Peer::sync_details` is what the app's cloud shows** (`sync_state` is its `state`) (`docs/Sync status.md`).
  Each connection records what its peer is known to have (`Session::theirs`)
  in `Peer::syncs` with the device it is to, and the details are worked out when asked (`classify`, pure
  and tested on its own). **Behind is not "the versions differ"**: saving
  records this device in the graph without sending it, so they would differ
  for ever. It is *this device lacks something a peer has*, or *typing is held
  back*. `subscribe_status` is bumped when a link comes or goes, a peer's
  version moves, presence changes, and typing is held or sent.
- **`serve_at` is `serve` told where some devices are** (`known_addresses`
  reads `ID=ADDRESS,…`). With `local` there is no lookup, so a device can only
  be dialled where it is told; with any known address the listed devices are
  dialled even in local mode. The app's `QUIDDITY_PEERS` feeds it. It is how
  two instances on one machine find each other.
- **`Picks` (`picks.rs`) is what has been picked, in `graph.quiddity.picks`**, not
  a table in the graph's file: a table is a new layout, which older builds refuse
  to open, and the file would say what its owner looks at. It is disposable, so
  nothing about it is an error: a file that can't be read is started again, and
  one that can't be written is a warning. `Peer::sync` sends each connection
  what `told` lacks, once `link.device` is set.
- **A device behind its peer's history** gets `Error::Behind`. The side
  that finds its peer behind closes with code `BEHIND`, so the other can say
  why even if the close arrives before the peer's hello is read. **Another
  graph** is the same: `Error::OtherGraph`, close code `OTHER_GRAPH`. Without
  the code the side that didn't notice first reads only "done", and a test that
  looks for the error is flaky. **Change the hello and you change `ALPN`.**
- **The hello's device ID must be the connection's** (`Error::OtherDevice`,
  close code `OTHER_DEVICE`): the session vouches for it and presence is keyed
  by it. So a `Peer` in a test that connects to another needs its endpoint's
  ID, not a made-up name (`id` in `tests/iroh.rs`).
- **A one-off sync (`Peer::connect` with `idle`) ends well only when nothing is
  owed.** Quiet for `idle` is the end once this device has all the peer is known
  to have (`finished`). Until then it waits for `STALLED`, and then says what is
  missing. It closes its stream and waits for the peer to close too
  (`farewell`), since closing the connection drops whatever the peer hasn't
  read. A peer closes when it reads the end of the stream, so this needs no
  message of its own.
- **Presence rides the sync connection** (`Peer::set_focus`, `watched`,
  `present`). A connection becomes a presence link once the peer's hello has
  arrived, and is withdrawn when its task ends, however it ends (`Link`
  drops, so a cancelled task counts). Two devices that dial each other at
  once have two connections, so links are counted, and the survivor starts
  afresh when one goes. A device that vanishes is noticed only when iroh
  gives up on its connection (keepalive 5 s, then the idle timeout): there
  are no timers of ours, so don't lengthen those without thinking about it.
  Epochs come from the clock, so a clock set back can leave a restarted
  device's records ignored.
- **Typing is not streamed to devices that can't see it.** Three signals
  with three jobs: `changes` (`subscribe`) fires on every graph change and
  drives saving, so saving is never held back; `publish` makes connections
  flush; `gate_changes` only makes them re-read the gate's deadline. A local
  edit reported with `edited(block)` publishes at once if another device has
  that block open, and otherwise waits, with whatever follows, until the
  edit ends: `edit_idle` (2 s) after the latest, this device leaving the
  block (`set_focus`), `end_edit`, someone opening the block, or any
  `changed()`. Loro keeps every op however often we publish, so time travel
  is unaffected: only when peers hear differs. The op log is linear, so a
  publish sends everything up to that point, not just the watched block. A
  connection's hello still sends everything, held edits included. The
  timers live in the connection tasks, so there is nothing to spawn.
- **`Blobs` is the bytes of the graph's binaries**, kept in the graph's file by
  `blob_store`. Hashes are BLAKE3. `get` checks `has` first so that an absent
  blob is `Missing`, not a store error. `Blobs::open` makes the file if there is
  none (so it may be opened before the graph is). It opens the file through a `Store` whose
  keyring is never asked: the blobs don't need the device's key, so it takes none. Anything `put` is tagged in name only: no tags are kept.
- **Export and import of files are `Blobs::export_assets` and `import_assets`**,
  called by the CLI after the Markdown's. Core does the Markdown and knows
  nothing of the store, and names the file (`Asset::file_name`). Import keeps a
  file only if its name's stem is the BLAKE3 hash *of its contents*, so a
  Logseq `assets/` isn't swept in as bytes nothing refers to, and a corrupt file
  isn't kept under a hash it doesn't have. For a Logseq graph `logseq::attach_from`
  keeps the files that blocks link to, and `quiddity_core::logseq_files` changes
  the links in the graph, not in the Markdown read, so that `import-files` can
  do it for a graph imported long ago. The CLI opens the store only if
  there is something to do, so an export of a graph with no files does nothing
  to the file.
- **`gc` deletes only what the rule in `gc.rs` allows, and deleting is
  `Blobs::delete`**, one transaction that removes exactly the hashes named. It
  was a collector run on a stopped store while iroh-blobs kept its own database;
  now there is nothing to collect. **The node must still not be serving**, for
  another reason: `gc` saves the graph it loaded, which would be written over
  what a serving node saved since. The old store's lock stopped that by
  accident, and nothing does now. The empty file is built in: `has` is always
  true for it and `stored` never lists it. **The ledger is the `unreferenced`
  table**, saved whole in one transaction; a row that can't be read only starts that
  file's clock again. A file goes
  only when unreferenced now, unreferenced for the grace, *and* first seen
  unreferenced at a version `compaction_point` includes; no compaction point,
  no deletion. Versions are per-peer counts, so only versions of the same graph
  compare: a test that builds each in a fresh graph tests nothing.
- **Blobs travel on iroh-blobs' own ALPN, gated by `Peer::permits`**, the
  rule `accept` uses for sync (`Blobs::provider` asks it on every
  connection, in intercept mode, before anything is read; pushes stay
  disabled). **Each device must list the other**: the one that has the
  bytes checks its own list, so `admit` both ways in a test or the fetch
  is refused with `permission`. `Peer::set_blobs` is what turns it on in
  `serve`; without a store nothing is offered or fetched. `fetch_blobs`
  looks at what `missing_blobs` says on a graph change, a connection
  change and every 30 s while anything is missing (a history manifest found
  whole isn't read again until `Blobs::delete` is called, as it can't change:
  `Blobs::whole`); it connects by ID, which
  works on localhost because iroh keeps the address of a device that
  connected to it. Don't conclude "addressing" from a failed fetch in a
  test: `connection lost` was the gate refusing.
- **A phone fetches no history unasked.** `missing_blobs` leaves history's
  contents out when `set_tier` said `Phone` or `McpServer`
  (`history_blobs::keeps_all_history`), so call it before `serve`.
  `commit_changes` asks for what it lacks (`history_blobs::lacking`: the two
  manifests, then only the chunks they don't share) through a channel to
  `answer_asks`, which runs beside `fetch_blobs` in the same task, so it ends
  with the server and a peer that isn't served answers `Elsewhere` at once.
- **`--local ADDR`** binds to that address only, with no relays or address
  lookup. The tests use it on `127.0.0.1:0`, and iroh tests use
  `presets::Minimal` with relays disabled, so nothing leaves the machine.

## The MCP server

- **`quiddity-node mcp` is `serve` with `mcp.rs` on stdio** (`docs/MCP server.md`).
  The tools work on the running `Peer`'s graph, and a write is `commit` then
  `Peer::changed`, so `save_on_change` saves it and connections send it. Never
  open the store from a tool: the node holds it.
- **Standard output is the protocol.** Nothing in `mcp` or in what it starts may
  `println!`; the log is on stderr, and `cli.rs` runs it at `-vv` and checks that
  every line of stdout is JSON. `serve`'s `println!`s are why `mcp` logs at info
  instead.
- **It adds, and never changes or deletes, unless `--edit-properties` or `--editable`.** That is a decision, not a gap: an
  assistant's mistake in a synced graph is on every device. Reading tools carry
  `read_only_hint`, and a test pins which. Writes refuse a blank replica (as
  `import` does) and a name more than one entity has.
  Edits address blocks by ID, never a page's root. `EditProperties` is a page's
  properties and name and must reach nothing else on it: those operations go
  through core's `entries.rs`, which takes an entry by its whole line.
- **A few tools, many operations.** Every tool's definition is read into every
  session of every client that loads them up front, so there are four (`Kind`:
  what an operation can do to the graph, which is what a client's approvals are
  given by) and each thing to do is a row of `OPS`. **A new one is a row, not a
  tool**, with `needs: Access::Editable` unless it is safe to offer more widely
  (a test lists each set). Keep the definitions short: a signature and no
  argument descriptions, with the rest in the row's `help`. Listing, `help` and
  calls all go through `Mcp::ops`, which is the only place access is checked.
- **The access level can change under a running server** (`Level::Changing`,
  which the desktop app uses). So read it from `Level::now` at each call and
  never keep a copy, and advertise `listChanged` only where it can change.
  Clients with a session are told from `on_initialized`, and those without
  from `listen`.
- **A journal's default day is UTC**: there is no time zone database here.

## Recording history

- **`tidy` runs on every save, so it must cost what changed, not what there
  is.** The recorder remembers how much of each node's changes it has cut
  (`cut_commits_after`), since a run of records is never itself recorded and
  would otherwise be walked every time. The graph is read whole for things to
  merge only when `Graph::written_since` finds changes made at once, or
  writing in what `left_to_merge` names.
- **The shell cuts commits, in `recorder.rs`** (`Peer::record_history`), since
  the editor has no clock or device ID. Cutting is `Graph::cut_commits`; the
  recorder adds what only a device knows: which nodes are its own, and sessions.
- **Cut before importing what others changed.** `cut_commits` reads a commit's
  entity from the tree as it is now, so a move that arrived since would put an
  earlier edit under the block's new entity. `connect` records just before each
  `receive`, and `apply_updates` records straight after the UI's import, with
  `new_authors` naming the UI's replica, which the recorder then claims for
  the device. A change that arrives between the cut and the import is a small,
  accepted race.
- **Claim, cut and record are one step** under the recorder's lock, so two cuts
  never overlap and record the same change twice.
- **Recording saves but doesn't publish** (`changes`, not `changed()`): the
  records go out with the next publish, since `changed()` also sends edits
  held back as typing, and recording must not end one.
- **A blank replica stays blank**: it records nothing, since an edit with
  nothing beneath it couldn't be applied by a compacted replica.
- **Sessions use the process's monotonic clock** (`Instant`), 30 minutes' gap or
  2 hours' length, and only a call that records something counts as activity.
  One session begins on one commit, whichever node it was cut for.

## History's contents

- **`history_blobs.rs` keeps a commit's content as blobs**: each chunk, then the
  manifest, each under its own digest, which is the BLAKE3 hash of its bytes, so
  `Hash::from_bytes(*digest.as_bytes())` is the blob's hash. A chunk already
  here isn't written again, which is how a commit shares what it didn't change,
  and the manifest goes last, so one that is there has its chunks.
- **`read_base` is what a returning device rebases from**: the commit's blocks
  as a scan read them, with no op log needed, so it works on a commit this
  device compacted past, so long as the content's blobs are here. A blob that
  isn't is `BlobError::Missing`, and one whose bytes aren't an outline is
  `BadContent`, not a panic: they may have come from another device.
- **`write_contents` takes the commits to write; it doesn't choose them.** A
  rebuild costs about a second at 38,000 blocks and a manifest lists every
  entity, so writing every commit cut would be hours of CPU a day. Nothing calls
  it until something tidies history and says which commits are left. It runs on
  the calling task and blocks it for that second: spawn it, and never call it
  from a task that serves the network.
- **A commit that can't be rebuilt is counted, not an error** (`unavailable`):
  this replica lacks changes it holds, or has compacted past it. That is the
  case where a blob has to come from a device that wrote it. A record that names
  other content than was rebuilt is left as it is (`disagreed`).
- **A content counts as here only if it can be read** (`held`, and
  `local_content_point` for a save). A blob that can't be read is mended if only
  its outboard is damaged, and otherwise deleted (`Blobs::mend`), so that it is
  missed and got again: `put` leaves a blob that is there as it is, so it can't
  be written over. `Held::Nonsense` is sound bytes of something that isn't a
  content, which no device has better of: nothing is fetched, and
  `write_contents` corrects the record if it can rebuild the commit. What was
  found sound is remembered while the process runs (`Blobs::whole_manifests`,
  `sound_chunks`, `Store::sound`), so damage done since is noticed after a
  restart.
- **`gc` keeps the blobs of the commits still in history** (`kept_by_history`):
  each commit's manifest and the chunks it lists, since nothing in the graph's
  text names them. **It looks at the previous generation as well as the graph in
  hand** (`Store::previous`): `load` falls back to that generation when the
  current snapshot can't be decoded, and it may still list a commit the current
  graph has folded, so a fallback would otherwise be left with history it can't
  read. Each distinct manifest is read once, however many commits name it. A
  commit folded away from both stops protecting its blobs, and they go once
  nothing else shares them and the usual rule allows it. A manifest that
  is missing or unreadable protects only itself.
- **A store built with `Contents::Kept`** retains the changes needed to
  rebuild any commit whose manifest or chunks are absent from the local graph
  file, and any commit with no content recorded (`local_content_point`): history
  from there on stays in the file, which is larger for it, and the debug log says
  where it compacted. A hash in a synced record alone does not release history,
  since it can arrive before its bytes. **A phone, or an MCP server over stdio, is the
  exception**: a commit
  whose hash is recorded and that a desktop or server in the device list says it
  holds (`history_blobs::keepers`, `kept_elsewhere`) doesn't hold it back, nor
  does the writer write it. That device has the bytes, or keeps the op log until
  it does, by this same rule. **Having stored the commit isn't enough**: a device
  that joined after compaction has neither until it has fetched them. So each
  says what it holds (`Device::held`, set by `Peer::record_held` after each look
  by `fetch_blobs`, from `history_blobs::claim`), and `record_tier` takes it back
  for a tier that doesn't keep everything. Both read the phone's tier from the graph, so
  until its first save has recorded one it is treated as any device. The scan runs *before* the save's
  write transaction, not in it: it reads every manifest (about 170 kB each at
  38,000 blocks), and holding the write lock for that would stall blob writes
  and other saves. It reads only blobs, which nothing removes while a graph is
  saved, so a blob written since can only make it hold history back longer.
  It reads one manifest at a time, and each chunk the first time it is listed;
  after that a query says the chunk is still there. Commits that share chunks
  repeat those queries, which is slow for a long history and not yet cached. A save that finds the graph changed while
  it scanned keeps all its history (`snapshot_after_content_scan`) rather than
  compact past a commit recorded in the meantime. A `Store` is built with
  `Contents::Ignored` by default; the CLI builds every command's store with
  `Kept`, so a one-shot save can't compact history away before `serve` has
  written it, and `save_on_change` turns it on for a peer that keeps a blob store,
  in the same place it starts the writer: never one without the other, or a graph
  would stop compacting at its first commit. **The app is the exception**: it
  builds its store `Kept` (`Session::from_graph`) whatever it does next, so one
  that starts with no blob store (on a metered network, say) has no writer and
  compacts no further than its first unwritten commit until it gets one.
- **The writer is `write_on_change`, a task of its own** that `save_on_change`
  starts and stops with itself (a `JoinSet` dropped with the saving task). A
  minute after a change it writes the commits that have settled and have no
  content, or whose manifest or a chunk is missing from this device's blobs, which
  it rebuilds (`Peer::write_settled`): every device still being waited for has stored them and this
  device has seen them for a day (`Tidier::settled`). Rebuilding costs about a
  second a commit at 38,000 blocks, on that task, so it never holds up saving.
  Settling takes time, not a change, so the writer also wakes when the next
  commit is due to (`Tidier::settles_in`, via `Peer::settles_in`) and writes it
  then. It tidies before each batch, after its minute's delay too, so it doesn't rebuild a commit that is about to fold. The tidier's ages are on tokio's clock so that a test can stop it and
  wait a day (`start_paused`). A peer given a blob store after `save_on_change` is
  called saves as one without.

## Horizons

- **`Peer::record_horizons` records, after each save, what this device knows
  each connected device has seen** (`Graph::record_horizon`): the heads of what
  this device and that one are both known to have (`Session::theirs` met with
  this device's version), since only what this replica holds can be named.
  **It records only once a device has moved `HORIZON_STEP` changes on from the
  last horizon**: a horizon is a change the other device hears, so one at every
  step would be heard, move its `theirs`, and be recorded again for ever. A
  horizon this coarse is enough to compare with a budget of tens of thousands.
  Eviction reads them: `compaction_point_as` (the save) measures from this
  device's horizon for each device, falling back to its stored version;
  `compaction_point_by` (`gc`) measures the same way as this device but has
  nothing new to store, so a file is not deleted while a device the horizon
  keeps in compaction has yet to store the version at which it was dropped.

## Tidying history

- **`Peer::tidy` folds old commits** through `Tidier` (`tidier.rs`), after it
  has recorded the device's own. The rules are `quiddity_core::tidy`; the
  node supplies the two things only a device can say. A commit's age is how long
  ago this device first saw it by its own monotonic clock, kept in memory, so a
  restart starts the ages again and only delays folding. A commit counts as seen
  by everyone only if every device compaction still waits for (`Graph::waited_for`,
  with the graph's `evict_beyond` budget) has stored a version that includes it. With no device listed
  nothing is folded.
- **It runs when the graph changes**, from `save_on_change` and the command line,
  and when the writer wakes (it tidies before it chooses what to write): an old commit is folded at the next of those after it is old
  enough. The folds are sent with whatever is published next, like commits.
- **Tidying comes before the writer.** The writer tidies at the start of each
  pass, after its minute's delay, so it doesn't rebuild commits the next tidy
  would fold. A session that reaches a day old during a batch can still be
  rebuilt once.
  Rebuilding a commit's state costs about
  a second at 38,000 blocks, so writing every commit cut would be far too much;
  the commits tidy leaves are the ones to write.
- **`rejoin` replaces the graph under the store** (`rejoin.rs`,
  `Store::replace`), which returns the store to go on with. The old one and its
  clones then refuse to save (`StoreError::Replaced`), so a save of the old graph
  can't land on the new one, but an edit made to it meanwhile is lost: stop what
  edits first. The new graph
  must not take the old one's node ID: the others hold fewer of its edits, and
  new ones would be given the same names.
