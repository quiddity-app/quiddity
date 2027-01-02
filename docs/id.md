type:: property

- A block's name for being [referred to]([[Block references]]): `##id(0198f0c4-…)` in the block is what `((0198f0c4-…))` finds.
- Block IDs inside a graph don't survive export and import, so a reference needs one written in the text.
- It is a [`##` property]([[Built-in properties]]), and the one that goes in any block, since it is about the block it is in. A block's first `##id` line that has an ID is its ID; a line with none says nothing, and is flagged.
- It belongs to the block's beginning. [Splitting the block]([[Editing]]) leaves the line where it was, so a reference still means the block it was written for, and not the one the end of its text went to.
- Two blocks with one ID is a mistake, which copying a block as text or importing an export twice makes. Both are flagged, and a reference means the first in the order the graph lists them.
- `id::` is an ordinary [[property]] now, and refers to nothing.
