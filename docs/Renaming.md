alias:: rename

- Renaming an entity keeps the old name as an `alias`, so links written against it still work, including ones written by a device that was offline. [[alias]]
	- The alias is a line in the entity's properties block, which is made if there is none.
	- No alias is added if the old name already is one (aliases may be a list, matched as names are) or if only the case or spacing changed.
	- Renaming to a name that already is an alias leaves that alias where it is, so the entity answers to its title and to every name it has had.
- Where: the main pane's title is a field when the entity can be renamed. Enter or leaving the field keeps the name and Escape drops it. Side cards and the journals show plain titles. Alt-Enter on the title offers "Rename…" and "Rename to" each alias, which is the same rename as typing the name. [[The UI]] [[Actions menu]]
- **Two devices that each rename an entity while apart** leave it with one of the two names, the same one on both, and the other as an alias.
	- A rename replaces the whole line the name is on, line end included, not the letters that differ. Changing only the letters would let [[Loro]] mix the two: "Jane Smyth" and "Janet Smith" came out as "Janet Smyth", which nobody chose. A page that has been renamed therefore has a line end after its name, which means nothing.
	- After they sync there are two lines, and the first is the name. The other is made an alias by the device that gave it, after its next sync. Until then a link to it goes nowhere, and if that device never comes back it stays that way. `settle_names` in [[quiddity-core]]
	- Text put under a name on purpose is left. History says which is which, and once it has been compacted away the line is left where it is. [[Compaction]]
	- Not covered: a device still on 0.1.0 changes only the letters that differ, so a rename there can still be mixed with one made at the same time, and so can one made again by [[Rejoin]]. Undoing a rename once another device's has arrived can put the old name and the other one on a single line. In each case the title shows it, and typing it again puts it right.
- Journals cannot be renamed.
	- A journal is identified by its date, so a rename would make it a different entity. The index says which, and the view checks. [[Journal]]
	- A property's entity can be renamed: the old name becomes an alias, and an alias finds the entity as a name does, so the property's key still goes to it. [[Properties]]
- The name is one line, the first line of what is given, and cannot be empty. Making an entity holds its name to the same rule, so an entity never has an empty name or text hidden after the first line of its root block.
- A name nobody has made yet is renamed by making it first, so the old name is kept as an alias and links to it still work. [[Links to nowhere]]
- Undoing a rename takes back the name and the alias together. [[Undo]]
