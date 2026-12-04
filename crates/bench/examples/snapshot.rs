//! Saves the benchmarks' graph as a snapshot, to time the WASM build on the
//! same graph: `cargo run --release -p quiddity-bench --example snapshot <path> [pages] [blocks per page]`.
#![expect(clippy::unwrap_used, reason = "a failure here should panic")]

use quiddity_bench::{PAGES, PER_PAGE, snapshot};

fn argument(n: usize, default: usize) -> usize {
    std::env::args()
        .nth(n)
        .and_then(|a| a.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let path = std::env::args().nth(1).expect("a path to save to");
    let bytes = snapshot(argument(2, PAGES), argument(3, PER_PAGE));
    std::fs::write(&path, &bytes).unwrap();
    println!("{} bytes saved to {path}", bytes.len());
}
