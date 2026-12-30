type:: library

- A Rust library of synchronisation primitives whose locks don't poison. https://github.com/Amanieu/parking_lot
- Quiddity uses its `Mutex` in all synchronous code, and [[Tokio]]'s where a guard is held across an await. [[Clippy]] refuses the standard library's (`clippy.toml`).
- A lock that poisons invites each caller to pass over the poison with `PoisonError::into_inner`, which recovers nothing. Neither of these says that a panic happened, so what a lock guards has to be whole at every point its holder could panic.
