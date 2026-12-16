alias:: merging

- A [[Journal]] is identified by its date, and is named for it: a page with another name is never merged into the day. When two devices make the same one at once, the graph holds two, and they are merged.
- The copy with the lowest ID is kept, and the content of the others moves into it. Every device makes the same moves, so merges made on several devices at once agree.
- The others are not deleted. A device that hasn't synced yet may still be adding to its copy, and anything added under a deleted block would be lost. Instead the index hides them, and the merge runs after every sync, moving across anything new.
- A copy's properties block stays where it is, because its `##journal` line is what makes it a copy. Every other line in it, whether a property, a tag or a `##` line, is moved into the kept copy's properties block, so nothing a device wrote there is lost or hidden.
	- Only a device that speaks for the node that made the kept copy moves these lines: its own, or one it has claimed, such as an earlier launch of the UI. Moving a line is an edit to text, which two devices doing it at once would each make, and [[Loro]] keeps both, so one device does it for all.
	- Only lines the parser reads as properties move. Prose and code fences stay in the copy, a line is left where it is if taking it out would leave a block that is no longer that day's journal, and nothing is added to a kept block that ends inside an open fence, since it would stop being a property there. A copy with prose in it is exported, not hidden. Until it has, the lines are still in the copy, which an export therefore doesn't leave out, but queries of the kept copy don't see them. If that device never comes back, the move never happens: nothing is lost, but nothing finishes it either, and no other device takes over. That is planned, not built.
	- A line that disagrees with one already there, such as a second `weather::`, is moved too, not chosen between. Choosing which copy to keep by when it was made, rather than by ID, is planned, not built.
- A graph from before that may hold pages that were merged by mistake. The **Consistency check** in Settings lists the pages whose `##journal` line names a day they aren't named for. Nothing moves blocks back: the pages are visible again and flagged, and blocks that were moved stay where they are, which only you can judge. Repair is planned, not built. [[Stats and debug]]
- `quiddity-node serve` merges shortly after every change and tells the devices connected to it, so they needn't merge for themselves. [[quiddity-node]]
- What it means elsewhere
	- A link from a merged copy counts as a link from the one it was merged into, in [[All entities]] and the [[Graph view]].
	- Exports leave out copies that have been fully merged: those whose properties block, `##` lines included, holds nothing the kept copy lacks, `##id` lines included, and which have no other blocks. Importing the same export twice makes two of everything except journals, which merge. [[Export and import]]
	- Deleting a journal deletes the copies merged into it, or they would take its place.
- Property entities are not merged as duplicates: two with one name are ambiguous, and neither defines the property until one is renamed or removed. [[Properties]]
- Other entities may share a name: that is allowed, since an [[Entity]] is identified by its name and properties together. Offering to merge them in the UI is planned, not built.
- The code is `merge_duplicates` in [[quiddity-core]].
