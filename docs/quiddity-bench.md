type:: crate

- Benchmarks of the operations that make a large graph feel fast or slow, and the made-up graph they run on. `crates/bench`, not published. [[Benchmarks]]
- It depends on [[quiddity-core]] and [[quiddity-view]], and holds the graph generator that every benchmark shares, so that none of them has its own.
- Excluded from mutation testing, since a mutant in a benchmark changes a number and not a result, and from coverage. [[cargo-mutants]] [[Testing]]
- Uses [[Criterion]] for what is timed and [[Gungraun]] for what is counted.
