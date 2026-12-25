# quiddity-core

The graph on Loro, the index, schemas, journals, duplicate merging, and the
outline text format.

## Loro

- **Export commits pending edits.** `updates_since` and `snapshot` include
  uncommitted edits, so `Graph::commit` only marks a transaction boundary.
  With undo enabled that boundary matters: each commit is one undo step.
- **`version()` counts uncommitted edits too.**
- **Imports wait for their causes.** Updates whose earlier changes a replica
  hasn't seen are held pending without error. Exporting from a version the
  receiver doesn't have (say, from a fresh `Graph::new()` to a
  `Graph::blank()`) appears to import nothing. Test with replicas that share
  history, or send everything.
- `Graph::blank()` has no schema version until it syncs; `Graph::new()`
  writes one.

- **What `publishable_snapshot` publishes is a list of what may be**
  (`PUBLISHED` in `publish.rs`): a new top-level map is left out of a published
  site until it is added there, so forgetting loses content rather than leaking
  it. A new top-level container that isn't a map stops publishing altogether
  until it is listed or `publishable_snapshot` learns to empty it. Entries
  name a kind too, since a document can hold one container of each kind under
  a name, and reading it shows only one of them.

## The graph's ID

- **`Graph::new` makes one, `Graph::blank` has none.** It is in the `graph` map
  beside the schema version (`graph_id.rs`), so it arrives with the first
  import. Nothing else makes one: a graph made before has none and is
  accepted by any peer, and `assign_graph_id` (the node's `identify`) is for
  one device to do once. Two replicas that each assigned one before meeting
  disagree, and the loser is refused by peers that hold the winner's, so
  never call it from anything that runs on its own.
- **An ID this build can't read is not an absent one.** `graph_id` says
  `None` for both, but `assign_graph_id` refuses to write over either.

## The node ID

- **A replica's node ID is Loro's peer ID** (`node_id.rs`). `Graph::new` and
  `blank` start with a random one; a replica that is kept sets its own with
  `set_node_id`, and `new_as` makes a graph as that node. Loro refuses only
  `u64::MAX`. **Setting an ID that has edits here carries on after them**, which
  is the point and the hazard: two replicas editing as one node make different
  changes with the same ID, and Loro keeps one without a word. Never set one
  that another replica might be using. Don't derive one; use `fresh_node_id`.
- `Version::nodes` and `count_of` say who has edited and how much.
- **Two replicas editing as one node corrupt each other silently**, and Loro
  doesn't help: both imports return `Ok`, the versions say each has the other's,
  and the content differs, with some of one's edits taken and others dropped
  (pinned by `unrefused_twins_would_have_mixed_their_edits` and
  `twins_with_equal_counts_cannot_be_told_apart`: if they fail, Loro changed).
  So `import` calls `refuse_twins` *before applying anything*. A `Graph`
  remembers each node ID it was set to and how much of it the graph held then
  (`nodes`); changes with more under one of them than it holds, after it has
  made edits of its own under it, are `Error::Twin`, and if the ID is the one in
  use it takes a fresh one (`retired_node_ids` says which it gave up; whoever
  keeps the replica must keep the new). **It only sees from the behind side**: a
  twin with as many edits or more is invisible. A replica with nothing of its own
  under the ID takes the changes, which is the crash-after-sending case. Don't
  weaken it to "retire and import anyway": the import is where the damage is.

## Reading the whole graph

- **Loro costs about 7 µs for each block it is asked about**, however it is
  asked, so work over every block must not ask block by block.
  `Graph::scan` reads the structure in one call (`get_nodes`, which is 25
  times faster than walking `children`) and the texts in the order Loro
  stores them, and returns the blocks in document order with their parents.
  `scan_reusing` takes the text of blocks the caller already has and removes
  it from the map it is given, so the caller says which texts are still true.
- `Index::from_scan` builds from that, and `Index::build` is that of a `scan`,
  read as the graph's settings ask (`Reading::of`). **What changes how text is
  read is a field of `Reading`**, handed to the build: nothing in it looks up a
  setting, so an index and one built to check it can be read alike.
  `Index::entity_of(block)` is the entity a block is in, without asking Loro.
  Parsing is cheap (23 ms for 38,000 blocks); don't cache it first.
- **`Index::update_text` brings the index up to date for one block's text
  changing, and says whether it could.** Only an ordinary block's backlinks
  depend on its text: names, properties, schemas and effective properties are
  read from roots and properties blocks. So it declines a root, a block that
  starts like a properties block either side of the edit, a block with an `##id` line (one with an ID) either side
  (`((id))` would refer to another block) and a block it hasn't seen, and
  changes nothing when it does; the caller builds the index again. It keeps each
  list of backlinks in document order (`position`), which is what a fresh build
  gives, so a test compares them as vectors. If the index starts to depend on
  prose, this must decline it.
  `Index::text_edit_keeps_entities` asks the same question of an edit without
  doing it, and adds that the block's links without qualifiers (tags and inline
  properties are links) are the same as written and in order: a qualified link
  makes no virtual entity, and the first written name is a virtual entity's
  title, so each of those can change which entities there are.
- Loro loads a container's state on first use, so the first read of a graph
  just loaded from a snapshot is slower than the ones after it. Measure the
  second.

## Compaction

`Graph::shallow_snapshot(at)` keeps history only from `at` on. Loading it
gives a replica that:

- **can't update a peer behind `at`.** Loro would export updates that never
  apply, so `updates_since` refuses with `Error::BeforeHistory` instead;
  check `can_update` first. A blank peer can start from the snapshot.
- **can't apply edits made on the history it dropped.** Loro refuses them
  on import, also `Error::BeforeHistory`. So compacting at what every
  replica has is only safe once this replica has everything any replica
  has: an edit made on older history is then already here.
- **A Loro document that has imported anything ignores a compacted
  snapshot**, silently. So `from_snapshot` of a blank graph imports nothing,
  and `import` checks that what it imported shows in the version
  (`Error::NotApplied` if not), so nothing goes missing without a word.
  **Exporting a snapshot counts too**, so `snapshot` of a blank replica is
  exported from a throwaway document: the shell snapshots its graph for the UI
  before anything has synced.

`compaction_point` applies that rule using the device list
(`devices.rs`), which holds what each device has stored. It only works if
every device is in the list: the one that creates a graph records itself,
and a device vouches for each newcomer it hands the graph to
(`vouch_for`). A blank replica must not edit (or vouch) before it joins: an
edit with nothing beneath it can't be applied by a compacted replica.

## History's contents

- **A `Digest` is the plain BLAKE3 hash of the bytes it names**, so a chunk or
  manifest is a blob under its own digest in the node's store. Changing a tag or
  the encoding changes every digest ever recorded.
- **`Graph::content_at` uses a state-only export, not `fork_at`**: Loro's
  `fork_at` isn't implemented on a shallow document (`Not implemented: fork_at
  on shallow docs`), which is a replica that has compacted, exactly where this
  is needed. `a_commit_after_compaction…` and `compaction_takes_the_states_before_it`
  pin both ends: a version before the history starts is `BeforeHistory`, one
  after it is rebuilt.
- **The readers don't trust their bytes.** A length is checked against what is
  left, and a varint that doesn't fit is refused. A length is never used to
  reserve memory, so what a chunk from another device costs is bounded by its
  own size, and it can't make a reader panic.

## Undo

- **Opt-in.** `enable_undo` binds Loro's `UndoManager` to this replica; the
  shell and the headless node never call it, so they pay nothing. It only ever
  undoes this replica's own edits made after it was enabled, never another
  peer's. `undo`, `redo`, `clear_undo` and the group calls do nothing, and say
  so, until then.
- **One commit is one step.** A multi-block edit done in one commit (a split
  is a splice and a create) undoes as one unit. `begin_undo_group` and
  `end_undo_group` make the commits between them a single step, which is how a
  burst of typing is one step; `quiddity-view` decides where bursts begin and
  end.
- **Loro restores a deleted block under its old ID (since 1.21).** Undoing
  a deletion brings back the text and position, and the block is found by
  the ID held across the undo; before 1.21 it was a new block and that ID was
  dead. Don't rely on either for redoing a creation without checking: the
  tests compare text for that.
- `undo` and `redo` commit first, so edits made but not yet committed are a
  step of their own rather than lost.

## Times

Every replica records commit times (`Graph::blank` turns it on, so `new` and
`from_snapshot` have it too); Loro doesn't sync the setting. `created_at`,
`placed_at` (created or last moved) and `text_edits_since` read them back.

- **Times are to the second, and a change keeps its first edit's time.** Loro
  joins a replica's consecutive edits into one change, so the merge interval is
  0: the default of 1,000 seconds would leave a block's time up to a quarter of
  an hour behind its last edit.
- **Unknown is `None`, not zero.** Edits made before recording was on have a
  timestamp of 0, and history dropped by `shallow_snapshot` has no change to
  ask. **Compacting loses created dates**; modified dates survive only for what
  is edited afterwards.
- **Don't ask Loro for a diff of history from before a compaction.**
  `find_id_spans_between` unwraps a `None` and panics, which in the browser
  is an opaque `unreachable` from WASM. `text_edits_since` walks each peer's
  changes with `get_change` from no earlier than `history_start` instead.
- **`text_edits_since` finds a changed container's block by asking Loro for
  its path** (`block_with_text`), so it costs what the change did. It used to
  read every block's text container first to build a map, which was 200 ms at
  38,000 blocks on every call after an edit. Loro has no path for a deleted
  block's container, which is how an edited-then-deleted block is left out;
  `graph_model` checks it over the whole history.
- **A deletion isn't attributed to anything**: it leaves no block to ask.
- The text of a block is its own container, so a text edit isn't a move: ask
  `text_edits_since` for those and `placed_at` for the others. Reading history
  is the costly part, so callers keep what they read and ask only for what is
  new (`quiddity-view` does).

## Text

`splice_text` counts UTF-16 code units, the unit JavaScript and CodeMirror
use, and refuses an edit that reaches past the end. `set_text` is a diff and
is for whole-text replacement; typing should be a splice so that concurrent
edits merge as the typists meant.

## Renaming

`rename_entity` keeps the old name as an `alias` property line, so links
written against it still resolve, including ones written by a device that was
offline. It appends to the entity's properties block, or makes one first. No
alias is added if the old name is already one (aliases may be a list, and
names are matched as `normalise_name` does), or if only case or spacing
changed. It does not know which entities may be renamed: a journal, identified
by its date, must not be, and that is the index's to say, so `quiddity-view`
checks it. A property entity may be: the alias keeps its key.

## The model

- **Markdown is the source of truth.** Properties, links and block refs are
  parsed from block text. The `Index` is derived, rebuilt from the graph,
  and never synced.
- An entity is a root block; its text is its name. Its first child, if it
  starts with a property, tag or `##` line, is its properties block
  (`parse_properties_block`). Only those lines are read: others are `stray`
  (`EntityInfo::stray`, flagged as `Flag::StrayLine`), and their links aren't
  backlinks. Properties are read only from there. A value that was meant as a
  list and isn't one is still text, and `EntityInfo::broken_lists` says which:
  `Value` has lost how it was written, so only `read_block` can tell.
- **A tag is a link, and a valueless inline property.** `read_block` is the
  one reading of a block's text for the index: `#a` is a link to `a`, and each
  name in a `##tag` line of a properties block (`tags::expand`) becomes the same
  valueless property, so queries, qualifiers and inheritance see both forms
  alike. A `##tag` value that is a link is already one of the block's links, so
  it isn't added twice.
- **A journal is `##journal(day)`** in its properties block (`journal.rs`): the
  day of the first such line is its identity, so duplicates made on two devices
  merge, and a bad, missing or second line is a `BadMeta` flag. `type:: journal`
  and `date::` mean nothing. `create_journal` always makes one, and
  `ensure_journal` only when the index has none.
- **A blob is a block whose first line is `##blob(…)`** (`asset.rs`), read from
  the text by `Asset::in_block` and listed by `Index::assets()` in document
  order, with `blob_lines()` listing every such line as written for garbage
  collection. It is no entity. `parse_properties_block` never takes a block that
  starts with one for a properties block, and `update_text` declines it either
  side. `create_blob` adds one.
- **`move_block`'s index is the final position**, so within the same parent
  it counts the siblings other than the block itself.
- **Deleting an entity marks it** (`trash.rs`), in the `trash` map, for the
  same reason duplicates stay (below). `roots`, `blocks` and `scan` leave
  out what is marked, so the index does too; `contains`, `text` and
  `children` don't look, so anything given a block's ID from outside checks
  `is_trashed`. An index among the roots, as `move_block` takes, counts the
  marked ones: use `all_roots`. Only `purge` calls `delete_block` on a root.
- **`rescue` compares versions, not times**: a block under a deleted one is
  late if the deletion's own change (`get_last_move_id`) hadn't seen the
  block's last move, and so is a block, the deleted one included, with a
  character whose operation the deletion hadn't seen. Loro's `mov` refuses a
  deleted block, so that one is brought back under its own ID with
  `apply_diff` (`revive`), as undo does: a copy would be made twice by two
  devices. Children of a deleted block aren't deleted themselves in
  Loro, so `parent == Deleted` alone doesn't tell the two apart.
- **Duplicates are never deleted.** Entities with the same identity
  (journals, by date) are merged into the one
  with the lowest ID by moving their content. A device that hasn't synced
  may still be writing to a duplicate, and anything under a deleted block
  would be lost. `merge_duplicates` runs after every sync and reports
  whether it moved anything. Spent duplicates are hidden and left out of
  exports.
- **A duplicate's properties lines are moved by one replica only.** The block
  stays (its `##journal` line makes the duplicate), and its other lines are
  appended to the kept entity's block. That is a text edit, so replicas doing
  it at once would each add the line and Loro would keep both (or interleave
  them): only a replica that speaks for the node that made the kept entity
  does it, which is its own node or one in `writes_as` (the node passes the
  device's claimed nodes, since the UI's replica is a new node each launch).
  Only lines the parser reads (`active`) move, so a fenced `##journal` can't
  become real; a transfer that would land in an open fence, or whose removal would change what the duplicate's block is the journal of, is deferred. Lines are added with a splice at the end and taken out by range from the text as it is, never by `set_text` of a whole text read earlier, which would undo an import that landed in between; `Peer::tidy` also holds a lock so two merges don't interleave. Don't
  dedupe afterwards by `set_text`, whose diff picks different characters on
  different replicas. `is_spent_duplicate` compares every line, `##` and stray
  ones included, apart from `##journal`; `##id` stays put but a copy with one the kept copy lacks isn't spent.

- **Two properties blocks made apart are joined** (`join.rs`), under the same
  rule: one replica writes, lines move by splice, and the emptied block stays.
  `Graph::made_apart` asks history whether either was made knowing of the
  other, which is what tells them from a line of tags someone wrote as text.
  It asks Loro for the version at an op, so check `history_start` first.

## Schemas and effective properties

- **A property entity is the only entity with a name or alias**
  (`Index::property_entity`, `defines_property`): nothing marks it, and with
  two of a name neither defines the property, so their `##` lines are
  `Flag::MetaOutsideProperty`. Property entities are not merged as duplicates.
- **`Index::undefined_keys` lists the property keys no entity is named for**,
  read from properties blocks at build, so `update_text` never maintains it.
  Two entities of a name is ambiguous, not undefined.
- **A schema is the built-in one with the property entity's `##` lines over
  it** (`PropertySchema::with_meta`). What can't be read is kept as flags
  for that entity and otherwise ignored. `Index::schema` borrows where it
  can: it is called in the inner loops.
- **Effective properties are worked out at build** (`effective.rs`), by
  repeating until no new value appears, so chains and cycles need no
  special case. Values are deduplicated by the entity they refer to, or by
  their text compared as names are. `from` is the entity a value is
  written on rather than the one it came through, which would depend on
  the order it was found in.
- **Only own properties identify an entity**, and only own properties are
  checked (`check.rs`), except that the minimum of a cardinality counts
  effective values; queries see effective ones, inverse labels included.
- A reference refers to an entity only if it resolves uniquely. Bare text
  refers only in a `ref` property.
  **It is a link in every way**: `Index::from_scan` reads schemas before the
  links, and adds the names in a `ref` property's text to the properties
  block's links (`bare_references`), so they are backlinks and mentions as
  `[[name]]` is. Keep that order: moving `read_schemas` after the links
  would leave them out.

## The outline format

- **`Indent::Tabs` is Quiddity's own format and is lossless.** It splits
  lines on `\n` only, so a `\r` in a block's text survives. `Indent::Auto`
  reads other tools' files (Logseq): it uses `lines()`, nests by width and
  respects code fences.
- **Reading drops a byte-order mark and takes an all-`\r\n` file as `\n`**
  (Tabs mode). That is only unambiguous because Quiddity writes `\n`, so
  `format_outline` starts with a blank line when its output would otherwise
  look all-CRLF (one block ending in `\r`, found by fuzzing).
- Continuation lines are written as the bullet's tabs plus two spaces.
- Logseq sometimes writes page properties as the first bullet; that block
  is lifted into the outline's properties, splitting on `\n` only.

## Tests

`tests/common` has the shared generators (`text()`, `op()`) and replica
helpers. `common::config(n)` reads `PROPTEST_CASES`, so `n` is only the
default.
