alias:: [MCP, quiddity-node mcp]

- `quiddity-node mcp` brings the node up and serves [[Model Context Protocol]] over its standard input and output, so an AI assistant can read the graph and add to it. [[quiddity-node]]
- Using it
	- Point an MCP client at the command: `quiddity-node --graph ~/notes mcp`. In a client that takes a JSON configuration, that is `{"command": "quiddity-node", "args": ["--graph", "/home/me/notes", "mcp"]}`.
	- It is a node, as `serve` is: it syncs with the devices that may connect (`--allow`, `--allow-any`, or the ones the graph lists, see [[Device list]]), and what the assistant writes reaches the others like any edit. Unlike `serve`, having nobody to talk to is not an error. `--local ADDR` turns off relays and address lookup, as it does for `serve`, but still listens on `ADDR`: `--local 127.0.0.1:0` is loopback only, a LAN address is not.
	- It ends when the client closes its end, or on Ctrl-C or SIGTERM, and saves before it goes.
	- Only one process may have a graph at a time, so it can't run beside `serve` on the same graph: it is the node, with an assistant attached.
	- Standard output is the protocol and nothing else. The log goes to standard error; `-v` raises it.
- The tools
	- Reading: `search` (text, in names and blocks, pages named for it first), `get_page` (a page as Markdown, and the pages that link to it), `get_journal` (a day's journal), `query` (a [[Queries]] expression, such as `#type(person)`) and `list_pages` (alphabetical, a page at a time).
	- Adding: `append_to_journal` (a block at the end of a day's [[Journal]], made if there is none), `append_to_page` (a block at the end of an existing page) and `create_page` (a new page, with an outline if given).
	- By default nothing changes or deletes what is there, and nothing renames. An assistant's mistake in a synced graph is a mistake on every device, so what it can do is only what is easy to see and to undo by hand. A page that more than one entity shares a name with, a name that is already taken and an empty graph that hasn't synced yet are refused with a message the assistant can act on.
	- The tools are read-only or additive and are annotated so: `readOnlyHint` on the five that read.
	- `--editable` offers six more, for using Quiddity as an agent's structured memory: `list_blocks` (a page's blocks, each with its ID, which reads), `edit_block` (replace a block's text, keeping its place and children), `append_to_block` (add a child), `delete_block`, `rename_page` (the old name stays as an alias, and a name another page has is refused) and `delete_page`. Blocks are named by ID, so the assistant lists before it changes. The page's own block can't be edited or deleted as a block, only through the page tools. Without the switch the tools are not offered at all, and a call to one fails as an unknown tool. Deletions have no built-in recovery workflow yet (see [[History]]), so keep a backup, and give `--editable` only to an assistant you would trust with that.
	- A journal's day is UTC if the call doesn't give one, since the node has no time zone database. An assistant that knows the user's date should pass it.
- How it works
	- `crates/node/src/mcp.rs`, on [[rmcp]]. The server works on the running `Peer`'s own graph, so edits are saved by `save_on_change` and sent on by `Peer::changed`, with nothing else holding the store.
	- Each call builds an `Index` of the graph afresh, as the command line's commands do: cheap beside a network round trip, and there is no cache to go stale.
	- Not built: resources and prompts, guarding the first block of a page, which gives a page its identity, against an edit, and serving over HTTP.
