type:: crate

- The [[Graph]] on [[Loro]]: blocks and entities, the index, property schemas, journals, merging [[Duplicates]], and the text format. [[Export and import]]
- `crates/core`. Its `AGENTS.md` has what [[Loro]] does that the code works around.
- The graph's settings, and `quiddity.toml`. [[Graph settings]]
- The index is derived from the text and never synced: names and aliases, properties, and what each link resolves to. [[Links]]
- It also reads each property's schema from its [[Built-in properties]], works out every entity's effective properties (inherited, transitive and symmetric), answers [[Queries]], and flags what doesn't fit a schema.
- It reads the `##blob` line that describes a binary ([[Binaries]]): `Asset` has its hash, MIME type, size and file name, and the index lists the blocks that start with one.
- `Content` writes the graph's state in an encoding of Quiddity's own and hashes it with [[BLAKE3]], the same on every replica that holds the same changes, and `Graph::content_at` makes it for the state at a version. It is the first piece of [[History]], which is planned.
- The records of [[History]] (`Commit`): one device's changes to one block, with the version the device had, kept in the document's sync metadata, which is left out of what is published and of the Markdown export.
- Which node IDs belong to which device, and what each device knows the others have seen (`Heads`, as horizons), for [[History]]. Both are kept in the document's sync metadata, like the [[Device list]].
- `publishable_snapshot` is the graph's content without its sync metadata, with each sync-metadata map emptied, child maps first (deleting a key leaves a mergeable child's state behind, device names included), then compacted to its present so that the history is gone too: what [[Static build]] publishes.
- `cut_commits` cuts a node's changes in the op log into commits: runs of edits to one block are one, and a creation, move or deletion is one of its own. It works from Loro's changes, so it needs no hook in the editor, and ignores changes that only record history. An edit to a block deleted since is a commit of no one block. A commit's entity is read from the tree as it is, so cut before importing others' changes.
- `tidy` says which of [[History]]'s commits to fold away, as a pure function of the commits and their ages.
