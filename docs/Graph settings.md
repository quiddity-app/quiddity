alias:: [settings, quiddity.toml, toml]

- Settings that belong to the whole [[Graph]] rather than to any [[Entity]]. Every device sees the same ones: they sync with the graph.
- There are three so far. `home` is where the app opens.
	- `"journals"`, the default: today's [[Journal]], then the days before it.
	- `"all"`: [[All entities]].
	- `"graph"`: the [[Graph view]].
	- A link, such as `"[[Quiddity]]"`: that entity. It is written as a [[link]], qualifiers and all, and found the same way. If it finds no entity, or more than one, the app opens on the journals instead.
- `evict_beyond` is how many changes behind what the graph holds a device may fall before it stops holding history back, which [[Compaction]] reads. Unset, it is 50,000. A device that is further behind than this is Compaction's evicted one.
- `journal_aliases` is a list of day formats, such as `"DD/MM/YYYY"`, that every Journal answers to in a link as well as to its name, for links from other software. Unset, there are none. It is edited under Journal titles in the [[Settings page]].
- Most are set from a file, `quiddity.toml`, at the top of a [directory being imported]([[Export and import]]). The app can change only `journal_aliases`, in the Settings page.
	- ```toml
	  # Where the app opens: "journals", "all", "graph", or a link to an entity.
	  home = "[[Quiddity]]"

	  # How many changes behind a device may fall before it is let go.
	  evict_beyond = 50000

	  # Other ways a journal's day may be written in a link.
	  journal_aliases = ["DD/MM/YYYY", "MMMM D, YYYY"]
	  ```
	- A setting the file leaves out keeps whatever the graph had. A key it doesn't know, or a value it can't read, stops the import before anything is added, so a misspelling doesn't quietly do nothing.
	- An export writes the file when anything is set.
	- [This site's own]([[Publishing]]) `docs/quiddity.toml` opens it on [[Quiddity]].
- How it works
	- [[quiddity-core]] keeps them in a map of their own in the graph's [[Loro]] document, beside the blocks rather than in one, one key per setting so that devices changing different settings don't conflict. A value a device can't read (from a newer build, say) counts as unset.
	- [[quiddity-view]]'s `start()` turns `home` into somewhere to go, finding the entity for a link.
	- In [[The UI]], `/` goes wherever that says, replacing itself in the history; the journals have their own address, `/journals/`.
	- The file is read and written with the [toml](https://github.com/toml-rs/toml) crate.
