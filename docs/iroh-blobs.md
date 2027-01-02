type:: library
alias:: bao-tree

- Content-addressed storage and transfer of files by BLAKE3 hash, from the same project as [[iroh]]. https://github.com/n0-computer/iroh-blobs
- [[quiddity-node]] keeps a graph's [[Binaries]] in the graph's [[SQLite]] file, through a store of its own that serves iroh-blobs' storage protocol (`blob_store`, tested against iroh-blobs' in-memory store). It also [moves them between devices]([[Blob transfer]]), on its own protocol, gated by the device list.
- It is built on [bao-tree](https://github.com/n0-computer/bao-tree), BLAKE3 verified streaming: a file's hash tree, so that any part of it can be sent with a proof and checked on arrival against the file's hash alone. The SQLite blob store in quiddity-node uses it too, and keeps a file's hash tree (its outboard) beside its bytes.
