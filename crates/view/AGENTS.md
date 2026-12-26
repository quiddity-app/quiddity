# quiddity-view

What a UI shows of a graph (queries) and the edits it makes to it (the
outliner's). It owns a `Graph` and an `Index` over it, and returns plain data.
`quiddity-wasm` compiles it for the browser, where the UI holds its own copy
of the graph; nothing here knows about JavaScript or Tauri.

## The index

- **It is rebuilt lazily.** Edits mark the view stale (`changed`); the next
  query rebuilds. Anything done to the graph directly (an import, say) must
  be followed by `View::changed`, or queries answer from the old index.
  After an import, `View::imported` says it more precisely: it reads only
  what arrived (`Graph::arrived_since`), which for records about the graph
  is nothing. A new top-level map that no block read depends on can be added
  to `RECORDS` in `quiddity-core`; anything not listed reads everything.
- **Don't hold the index across a call that may rebuild it.** It sits in a
  `RefCell`, and a rebuild needs the borrow exclusively, so a `Ref` kept while
  another method runs panics once an edit has made it stale. Take it, use it,
  drop it; `block` shows the pattern.
- A rebuild goes through every block, so an edit followed by a query costs
  time in proportion to the graph (about 80 ms at 38,000 blocks, natively).
  The UI therefore asks for fresh answers after a pause in typing, not per
  keystroke. `cargo bench -p quiddity-bench --bench scale` measures
  it; run it before and after a change to anything here. `docs/Performance.md`
  has the numbers and what is still to do.
- **The corpus is what Loro costs, kept.** Reading a block's text from Loro is
  about 7 µs, so a whole-graph answer that asked for each block spent most of
  its time there. `View` keeps every block with its text (`Corpus`, in
  document order, from `Graph::scan`), and the index, `summaries` and
  `search_text` all read that. Don't call `graph.blocks()`, `graph.text()` or
  `graph.entity_of()` in a loop over the whole graph: use the corpus and
  `Index::entity_of`.
- **An edit says what it changed** (`Change`). `splice_text` says `Text(block)`,
  so only that block's text is read again; creating or moving blocks says
  `Structure`; everything else, and `changed()`, says `Anything` and reads
  every text. Saying too little leaves a stale text in every answer, so when
  unsure use `edited`, which says `Anything`. The `revisions` property test
  compares a long-lived view with a fresh one after random edits.
- **`splice_text` says whether it kept every entity as it was**, for a caller
  that holds the list of them: an ordinary block (what `Index::update_text`
  accepts) with the same links without qualifiers, as written and in order,
  as the corpus last read it. Those are what make a virtual entity and what
  it is called. It is worked out from the corpus and the index as they are,
  without bringing either up to date (that is lazy, and would be per
  keystroke), so it is false when the corpus is stale in structure, and false
  is always safe. The `revisions` property test checks that a list read before
  typing that said yes is still the list after.
- **Typing in an ordinary block updates the index where it is** (`Index::update_text`,
  see `quiddity-core`); nothing else does. The corpus keeps a `Log` of what has
  changed since the index last looked: the first text of each block edited, or
  that it was read again. `index()` applies the log, and builds the index again
  when the log says rescanned or `update_text` declines. A debug build checks
  that no block has moved without the log saying so. **A `Text` change
  doesn't mark the corpus restructured**, or every keystroke would read the
  whole tree again. `View::work` counts scans and index builds so that tests can
  see an edit cost what it should; they pin which edits scan and which build.
- Hold a `corpus()` borrow only while nothing can make it stale: it is a
  `RefCell` like the index, and asking for the index first makes both fresh.
- There is no clock. Anything that depends on the date (`journals`,
  `ensure_journal`) takes `today`.

## Wire format

The types in `query.rs` are what crosses to JavaScript and are mirrored by
`apps/ui/lib/model.ts`: change both together. IDs are strings. Names are
camelCase. **Offsets are UTF-16 code units** (`Property::start`/`end`, the
`pos` of `splice_text`, `split`), because that is what JavaScript strings and
CodeMirror count in; Rust's byte offsets never leave the crate. A missing
value is `None` here and `null` in JavaScript (the wasm layer sets that).

## Entities and blocks

- `entity()` accepts the ID of an entity that has been merged into another
  and answers for the one it was merged into, whose ID it reports. Callers
  should use the ID in the answer.
- **Block IDs don't survive an undo** of a deletion or redo of a creation
  (see `quiddity-core`). Tests compare text, not IDs, across an undo.
- `delete_entities` puts entities in the trash. It checks every ID before
  deleting any, and **the duplicates merged into an entity go with it**, or a
  journal's twin would show in its place. It leaves links to the entity alone: they become links to
  nowhere, as if the entity had never been made.
- Links are looked up in `Entity::links` by the text between their brackets as
  the syntax crate writes it (`link_key`). A link written some other way
  isn't found and renders as unresolved.
- Each entry (`ResolvedLink`) also carries the link's `name` and its written
  `qualifiers`, so the UI never parses link text: it shows the name and puts
  the qualifiers in a tooltip.

## Edits

- **Each edit is one commit, so one undo step** (a split is a splice and a
  create). Typing is the exception: `splice_text` opens an undo group, so a
  burst is one step, until `end_typing`.
- **Every other edit must call `structural()` first**, which ends any open
  burst. A new edit that forgets it would be merged into the typing before it.
- Edits that can't apply change nothing: `split` checks the offset is between
  characters before touching the text, and `merge_into_previous` says `None`
  rather than failing when there is nothing to merge into.
- **Journals can't be renamed**: they are identified by their date, so a
  rename would make them a different entity (and `Entity::renamable` says so,
  for the UI). Everything else, a property entity included, keeps its old name
  as an alias; see `quiddity-core`.
- **A virtual entity named for a day is made as that day's journal**
  (`entity_to_write`, through `ensure_journal`), never as a plain page, which
  nothing would identify with the day. So it isn't renamable, and
  `rename_entity` refuses it before making anything. `journals(today)` lists
  today's and earlier days that have words (`written`, as `connections` counts
  them), never a day to come. `journal_days()` lists every day with words, to
  come or not, for the calendar to undim; `journal_day(id)` says which day a page
  is the journal of (a link to a day nobody has written to included) and answers
  `None`, not an error, for an ID it doesn't know.
- Reading order is depth first; "the block before" a block is the previous one
  in that order, which for a first child is its parent.

## Connections

`connections()` is the whole graph for drawing: every entity (as `entities`)
and one `Edge` per pair of entities where one links to the other from anywhere
in its blocks, however many links there are, including property values. The
source is the entity a link's block belongs to, as merged duplicates go, and an
entity's links to itself and links to nowhere make no edge. It walks every
backlink, so like the other queries it is a whole-graph cost the UI pays once
per revision.

Each edge says whether it is `written`: whether any of its links is outside the
source's properties block (`Index::is_properties_block`), so the page graph can
leave a neighbour's property values out of what it counts. A pair is one edge in
each direction however many links there are, so it is written if any of them is.
A weak edge never is.

Each node (`Node`) is an `EntityRef` that says whether it is a `journal`, so
the graph can leave journals out, and whether it is `empty`, so it can leave
out pages that are only there to be linked to. Empty is as `summaries` counts
words (none outside properties blocks, at any depth) but read straight from the
corpus, since the rest of `summaries` is costly. A virtual entity is never a
journal and always empty.

A reference property's value links whether or not it is bracketed, so
`parent:: Places` makes the same edges as `parent:: [[Places]]`: the strong one
comes from the index's backlinks, the weak one from `value_links`.

**Weak edges** (`Edge::weak`) join each end of a property with a value (the
entity, and each entity its value links to) to the entity that defines the
key, found by name (`Index::property_entity`). A pair already joined by a
strong edge in either direction has no weak one. A key nobody has made an entity
for is joined to its virtual entity (`Index::undefined_keys`). `uses(id)` is the same
relation from the property's side, grouped by entity, for its page; it is
empty for anything that defines no property. Neither is in `references`.

## Summaries

`summaries()` is the list of every entity, in the order of `entities()`, with
what the All entities table shows.

- **Words** are whitespace-separated words in the entity's blocks at any depth,
  not its title and not blocks of nothing but property lines.
- **Incoming** counts blocks in *other* entities that link to it (a duplicate
  merged into the entity counts as the entity), so it is not the number of
  edges `connections()` draws.
- **Tags** are `#tag` written anywhere in the entity and the tags of its
  properties block, in either form (`#a` or `##tag:: [a]`, which the index holds
  as the same valueless property), compared by `normalise_name`. A `tags::`
  property is an ordinary one. They are shown only to tell entities
  with the same title (ignoring case) apart: `distinguishing` picks, greedily,
  the fewest of an entity's tags that every same-titled rival lacks at least
  one of. Entities that are indistinguishable show none.

- **Created and modified** are seconds since the epoch, or `None` when the graph
  has no time for it (see Times in `quiddity-core`). Created is when the entity's
  root was made. Modified is the latest of when any of its blocks was added,
  moved or had its text edited; deleting a block doesn't count. Merging
  duplicate journals moves blocks, so it counts as a move. The text edit times
  are read from history once and then only what is new (`Activity`), kept for
  the life of the `View`.
- **What it works out of blocks is kept** (`Facts`): each block's words and
  tags until its text may have changed, and when each block was put where it
  is until blocks may have moved. Typing therefore re-reads one block, and
  `Work::blocks_summed` and `placements_read` say so. Both are dropped where
  the corpus is (`rescan`, `reread`); a new way of changing the corpus must
  drop them too, or `summaries` answers from the old.

## Stats and check

`stats.rs` is the Stats and debug page's two queries (`docs/Stats and debug.md`).

- **`stats()` is cheap and `check()` is not**, so they are separate calls: `check()`
  scans the graph again and builds a second index, and the UI runs it only when
  asked. Don't fold it into `stats()`.
- **`check()` has two lists with different meanings.** *Integrity* compares what
  the view keeps up to date (the corpus, the index) with the graph, so a problem
  is a bug; the `a_view_edited_for_a_while_agrees_with_a_fresh_one` property
  asserts `faults()` is 0 after random edits, so a new integrity check must hold
  for every graph that can be made. *Content* is the entities' flags, which are
  the text's and never a fault.
- **A check is a plain function of its inputs** (`diff_blocks`, `diff_indexes`,
  `dangling`, `malformed`), so the tests hand it inputs that disagree. A check
  nothing can fail (an invariant the index builder guarantees, such as a merged
  duplicate being listed) is redundant and left out, or mutation testing
  can't kill it. `diff_indexes` can only compare what `Index` makes public.
- A virtual entity's **incoming links** are `Virtual::sources`, one per link, as
  `summaries()` counts them. `stats()` and `summaries()` must agree, and a test
  says so.
- Problems are listed up to `LISTED` per check, then say how many were left out.

## Links to nowhere

A name that is linked to (or tagged), or is a property's key, and that no
entity has is a **virtual entity** (`virtual_entity.rs`, `Index::mentions`). It must look in every way
like an empty entity: it is in `entities`, `summaries`, `connections`,
`search_titles`, has a page (`entity`) and references. Its ID is `~` and the
name as names are compared (`id_of`, `name_of`); nothing is stored for it.

- **A property key is not a link**: `Index::undefined_keys` lists the keys
  written in properties blocks that no entity is named for, and `virtuals` joins
  them to the links. A virtual key has no references, only `uses`, and its chip's
  `definition` is its `~` ID. A key in a block that is not a properties block
  makes none.
- **`link_matches(key)` lists what a link matches** (none, one or several) for the disambiguation page, and makes nothing.
- **Reading never makes anything.** `follow_link(key)` answers `~name` for an
  unqualified link that goes nowhere; an ambiguous link is an error.
- **Writing makes it real, in the same edit.** `create_block` and
  `rename_entity` call `entity_to_write`, which makes a root block named as
  the first link wrote it, so it is one undo step. After that the `~` ID goes
  on answering, for the entity it has become. A rename keeps the old name as
  an alias like any other.
- **`delete_entities` does nothing for a virtual entity**: it stays while
  anything links to it. It goes when the last link does.
- **A link with qualifiers still makes an entity**, since they have to be
  written somewhere: when followed, or when `commit_block(id, before)` finds
  a block gained it (`before` is the text when editing began, so a link that
  arrived from another device makes nothing). Saving is one undo step of its
  own. Links without qualifiers make nothing.
- **`follow_block_ref(id)`** answers a `[text](((id)))` link with the entity
  holding the block, or `NoSuchBlockRef`. It makes nothing.

A date property's value goes to the day's journal the same way: `typed_property_value`
shows each day that has a journal as a `Link`, keyed by the day, and
`add_ref_links` puts that key in `links` (a link the block wrote wins).
`value_links` adds the journal so the weak edges see it. A day with no journal
stays text: reading never makes one. The other half, a link to a journal read as
its day, is `Index::read_days` in `quiddity-core`.

A property's key goes to the entity that defines it: `Property::definition` is
that entity's id (found by name as `Index::property_entity` does) or `None`, and
`define_property(key)` makes one, an entity named for the key with an empty
block, when there is none. Like a link to nowhere, the UI makes it on following. A tag's
chip (`inline`) goes to the entity it names instead, and the UI follows it with
`follow_link`: a tag is a link, so `links_in` counts it and saving a block that
gains one makes the entity.

## Meta-properties

`meta.rs` turns what `quiddity-core` works out into what a page shows:

- **`##` lines are `Property`s with `meta: true`**, the parameter as text.
  Outside an entity's properties block, each is flagged as having no effect.
  So is a `key:: value` line outside it, whose chip stays (`id::` included: a block's ID is
  `##id(…)`, which is allowed in any block and flagged only when it has no ID). In a properties block only its own lines are chips: prose is stray, and
  is flagged under the entity's title.
- **A blob block says what file it is** (`Block::blob`, from `Asset::in_block`),
  and its `##blob` chip stays, unflagged, for the UI to leave out. An unreadable
  line is flagged with why, and one that isn't the block's first line is flagged
  as such. `attach_blob` adds one at the end of a page, as one undo step.
- **Flags go on their chips** (`Property::flags`), matched by normalised key
  and by whether the chip is a meta-property; only the properties block's
  chips are candidates. What has no chip goes in `Entity::flags`. The words
  are here, not in the UI.
- `Entity::inherited` is every effective value with a `from`; its links are
  added to `Entity::links`.
- **Inverse trees stop at `INVERSE_LIMIT` entities**, taking an entity's
  children before any of theirs, and each node counts the children it
  leaves out (`hidden`). An entity isn't repeated beneath itself.

## Ranking

Every list that picks the best few of many candidates (titles, property keys and
values, the keys a block lacks, the ways to qualify a link) goes through
`rank::best` or `rank::best_pruned`. A candidate's key is a tuple of tiers that
compares smaller the better it is (`Reverse` around a tier where more is better),
ending in a name and an ID so the order is total (except the ways to qualify a
link, whose ties stay in normalised-key order, which isn't natural order). A larger limit then gives a
smaller one's answer and more after it, which the UI's "load more" relies on, and
the limit counts candidates, before a title is expanded into its several ways of
qualifying a link. Use `best_pruned` when the key is dear (a collation key): its
`coarse` key, which the full key must refine, sets most candidates aside first.
Don't sort and truncate by hand.

## Completion

`completion.rs` answers what the properties block offers while typing: `property_keys`
are the keys entities write in properties blocks (once for each entity however
often it writes one, most used first) plus property entities with `##` lines,
ranked by `fuzzy_match` on the **lowercased** query (a capital in a query must
start a word, which suits titles and not keys); `property_values` are the values
written for a key, as written, containing what was typed, except that a key
that `property_takes_refs` (a `ref` schema) is completed by the UI with
`search_titles` instead, since its values are rarely repeated. All read the index, so
they are whole-graph work per keystroke; the UI doesn't cache them.

## Search

`fuzzy_match(query, name)` is the one matcher: characters in order, ignoring
case, but **a capital must start a word (or be that same capital)** and so must
anything typed after a space, as an IDE's "go to" does. Of the possible
alignments the best scoring wins (adjacent runs, word starts and the start of
the name count for more). Its ranges are UTF-16 units, for highlighting.
It composes both sides to NFC and folds as `fold` does, so `ß` is `ss` and a
letter can be several characters of the match (`Unit`s); a name that isn't NFC
is composed a group at a time (`compose`) so the ranges stay in the text as
written.
`search_titles` runs it over every entity's title and every alias, and each
name that matches is a hit of its own (`TitleHit::alias` is the alias, `None`
for the title, and the ranges are in whichever it was), so an entity can be
found more than once; an alias equal to the title as names are compared is left
out. Each hit has its properties and the `link` to write: that name, escaped,
plus the greedy fewest qualifiers that rule out every rival `Index::named`
finds for *that name* (none if some can't be told apart), so a completion list
needs nothing else, and choosing an alias writes the alias. Whitespace in a query is
never matched itself. Tests use the weights by name, so retuning them doesn't
break the tests; the ranking tests are the ones to read when changing them.

`search_text` (`fts.rs`) is full-text search over block text: words are runs
of letters, digits and combining marks, compared as `fold` makes them (NFKC, case folded; offsets stay those of the original text); a block is found when every
query word matches one of its words, **the last also as a prefix** (the query
is usually still being typed). Blocks are ranked by BM25 with a bonus when a
multi-word query's words are together and in order. **It tokenises every
block on every query**, from the corpus (about 60 ms at 38,000 blocks); an
inverted index kept beside `Index` is the next step if that gets slow. Entity names
aren't text: `search_titles` has them.

## Tests

`tests.rs` builds graphs in memory with `view_with` and `page`. The queries,
the edits, properties and undo are separate modules. Offsets are checked
against text with emoji and accents, where bytes and UTF-16 units differ.
Mutation testing covers the whole crate and should stay clean.
