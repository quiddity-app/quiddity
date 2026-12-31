type:: crate

- The one way [[quiddity-node]], [[quiddity-contacts]] and the app hand CPU-bound work to [[Rayon]]: `offload(work).await` does `work` on the pool, and a panic in it is the caller's.
- `crates/offload`. A crate of its own so that whatever does heavy work can use it without depending on the node.
- A test that pauses Tokio's clock must turn the `paused-clock` feature on: the runtime can't see the pool, so the clock would otherwise run ahead while the work is being done.
