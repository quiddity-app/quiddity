alias:: block reference

- `((id))` refers to one [[Block]], wherever it is.
- Block IDs are internal to a [[Graph]] and don't survive export and import, so a reference goes through the block's `##id` line instead: a block with `##id(0198f0c4-…)` is the one `((0198f0c4-…))` means. [[id]]
- Built so far: the reference is parsed and resolved by the index, and shown as its text. The `##id` line itself isn't shown when a block is read, only when it is edited, since the ID is for the machine; a line that has no ID is shown and flagged so it can be fixed, and any `##id` line is accepted as written. `[words](((id)))` is a link that opens the entity holding the block. [[Links]]
- Planned
	- Adding the `##id` line when a block is first referred to, as [[Logseq]] does with `id::`. `ensure_ref_id` does it in the core; nothing in the UI asks for it yet.
	- Showing the block referred to in place, which is also how binaries will be embedded. [[Binaries]]
