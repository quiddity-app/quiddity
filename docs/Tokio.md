type:: library

- An async runtime for Rust. https://tokio.rs
- Quiddity runs its networking and the app's background work on it, and uses its `Mutex` where a guard is held across an await: see [[parking_lot]] for the rest.
