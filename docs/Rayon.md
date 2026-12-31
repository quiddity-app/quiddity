type:: library

- A library for running CPU-bound work on a pool of threads, so that it doesn't hold up an async thread. The app has [[quiddity-contacts]]'s indexing of the graph done there, and the [[MCP server]]'s tools run on it.
- [[quiddity-core]] uses it inside loops over blocks and entities: building an index parses blocks and resolves links in parallel, and records what it found in order, so the number of threads changes nothing. On WASM, which has no threads, the same code runs on the calling thread.
	- Full-text search, content hashing and parsing the files of an import are shared out the same way.
	- Reading text from [[Loro]] is left sequential: every read takes the document's lock, and reading in parallel was about three times slower.
	- Working out effective properties is sequential too: in parallel it made a build slower on four cores or fewer, by up to half with one or two.
- A thread of the pool that is waiting for the others runs whatever is queued, so parallel work done while a lock is held must never leave a job that takes that lock in the queue: it would wait on the thread that holds it, for ever. Merging duplicates indexes the graph under a lock, so the [[quiddity-node]] peer waits its turn to tidy before it goes onto the pool, not on it.
