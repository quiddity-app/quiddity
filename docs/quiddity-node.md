type:: crate
alias:: headless node

- Sync over [[iroh]] (`Peer`), a graph on disk (`Store`, one [[SQLite]] file), the bytes of its binaries (`Blobs`), and the `quiddity-node` command line. [[Sync]] [[Storage]]
- `crates/node`.
- The headless node is `quiddity-node serve`, left running: a full peer owned by the user, not a relay, and no different from any other device. Being always on, it lets devices that are never online together sync. It keeps every blob. [[Binaries]] [[Architecture]]
- Commands
	- `init` makes a graph, or with `--blank` an empty replica to sync an existing one into. `id` prints this device's ID (its key is in the device's configuration directory, which `--config-dir` or `QUIDDITY_CONFIG_DIR` changes), and `identify` prints the graph's, giving a graph from before graphs had IDs one first. [[Identity]] `snapshot FILE` writes the graph's snapshot alone, for publishing. [[Storage]]
	- `import` and `export` read and write Markdown, and the files in `assets/` beside it. [[Export and import]]
	- `gc` deletes the files nothing refers to any more, once it is safe to, and `gc --dry-run` says what it would do. The node must not be serving. [[Binaries]]
	- `allow` lists a device in the graph, so it may connect, and `devices` lists the devices holding the graph with when each last saved. [[Device list]]
	- `serve` keeps the graph online until interrupted. Given `--graph` more than once it serves each of them from the one process, each with its own endpoint and device ID: see [[Several graphs]]. With `--export DIR`, SIGUSR1 writes the running graph (each of several, to `DIR/NAME`) and its files to `DIR` as Markdown, replacing an earlier export there (and refusing any other directory with files in it): the pre-backup hook for something like Home Assistant's online backups. [[Export and import]]
	- With `--debug-http ADDR`, `serve` also answers `GET /status` there with JSON: the node's own ID, its [[Sync status]] as a word, the devices connected now, and the devices the graph lists with when each last saved (for several graphs, `/` lists their names and `/NAME/status` is each one's). A running node's store can't be opened by another process, so this is the only way to ask it. It says nothing of the graph's content and has no authentication, so bind it to loopback or behind a trusted proxy.
	- `mcp` is `serve` with an AI assistant attached over standard input and output: it can search and read the graph and add to it. Like `serve` it takes several `--graph`s. [[MCP server]]
	- `sync` syncs with one device until neither has anything more to send. It says `synced` only when this device has all the other said it had, and the other has read all it was sent. If the other goes quiet for a minute before that, `sync` fails and says what is missing.
- Logging
	- The crates log with `tracing`; only the binaries install a subscriber, which writes to stderr. What a command reports (`imported 2 entities`, an ID, the device list) is its output and goes to stdout whatever the log level, so `-q` never hides it.
	- `quiddity-node` takes `-v` and `-q`: warnings by default, `-v` adds info, `-vv` debug and `-vvv` trace. At `-v` the connections coming and going are logged; at `-vv` the store and import and export, with the directory they work on. [[Loro]] logs at info too, so `-v` is noisy while saving.
	- The app logs warnings and errors by default; `QUIDDITY_LOG=debug` (a level) turns up the rest. [[The shell]]
	- Levels: `error` for what the process can't recover from (saving failed), `warn` for what someone should look at (a refused device, a sync that ended in error, an import that found no files), `info` for lifecycle (connected, a peer that went away, an endpoint key created, a graph converted), `debug` for operations and decisions, `trace` for each file or message. A library function returns its error and does not log it; the caller that handles it does. Spans go on operations, never on a function that is called per edit or that takes document text, since a span records its arguments.
	- A missing graph is `StoreError::Missing`, which names the directory, so `import` into a directory that holds no graph says to `init` it.
- The library starts a peer on the network in one call, for the command line and [[The shell]] alike: `serve` binds an endpoint, serves the peer and dials the listed devices, and `save_on_change` saves a few hundred milliseconds after changes.
	- `Peer::trust` lets a device in until the peer stops without listing it, which is how a blank replica lets in the device it joins through. [[Device list]]
	- `mise run node -- --help` runs it from a checkout. [[mise]]
- Saving records this device and compacts what it writes. [[Compaction]]
- It cuts and records the device's [[History]] commits (`Peer::record_history`): before importing others' changes, and after the UI's, claiming the UI's node ID for the device. Sessions are timed by a monotonic clock.
- It can write the contents of commits as blobs (`write_contents`), so that a commit can be read once the op log that rebuilds it is dropped. Nothing calls it yet, and it must not be scheduled until garbage collection keeps these blobs: as it stands it would collect them. [[History]] [[Blob transfer]]
- It also holds the [[Publish gate]], and routes [[Presence]] and [[Habits]] between connections.
- It says how the device stands with the others (`Peer::sync_state`), for [[The shell]] to tell the UI: alone, connecting, offline, behind, synced or present. [[Sync status]]
- A peer given a blob store offers its blobs to the devices that may connect, and fetches the ones the graph names that it lacks. [[Blob transfer]]
