- Which operations are timed, how, and where the results go. Why they matter, and what has been done about them, is in [[Performance]].
- What is measured
	- A made-up graph the size of the [[Logseq]] import that [[Performance]] began with: 3,150 pages, 38,000 blocks and a 3.7 MB snapshot. The generator is `quiddity_bench::graph`. [[quiddity-bench]]
	- The `scale` benchmarks time what a person waits for, on that graph, with [[Criterion]]:
		- | Benchmark | What it is |
		  |---|---|
		  | `startup/load snapshot` | `Graph::from_snapshot`: Loro reading the file |
		  | `startup/first index` | `View::new`: reading every block once and building the index |
		  | `after an edit/typing in an ordinary block` | a keystroke, then the first query: the index updated in place, which should stay near free |
		  | `after an edit/making a block` | Enter: the structure is read again and the index rebuilt, the likeliest cause of the lag in adding and indenting blocks |
		  | `after an edit/typing in a name` | the other edit that rebuilds the index |
		  | `queries/summaries after typing` | what [[All entities]] asks for after each edit |
		  | `queries/search text` and `queries/search titles` | [[Text search]] and [[Title matching]] over the whole graph |
		  | `sync/import an update` | a device that is behind taking what another did in a minute of work. [[Sync]] |
	- The `text` benchmarks time the parsers alone, with nothing of Loro or the index in them: a thousand ordinary blocks, a thousand properties blocks, and a page as a file, read and written. [[Syntax]] [[Export and import]]
	- The `hot` benchmarks count instructions with [[Gungraun]]: parsing one block and one outline, and one keystroke in a small graph (100 pages). They are for the paths that take microseconds, where a shared runner's noise is bigger than the change worth noticing. Their setup runs under [[Valgrind]] too, so the graph can't be large; what they show is that typing costs the same in a graph of any size.
- Why two tools
	- Time is what a person feels, but a shared CI runner's clock is noisy, so [[Bencher]] compares it with a statistical threshold, a t-test over the last 64 runs with a 99% upper boundary. It catches a change of tens of percent, not of a few.
	- An instruction count is the same on every run and every machine, so a percentage threshold (5%) can be tight. It measures instructions, not time, so it can miss a change that costs memory traffic rather than work.
- Running them
	- `cargo bench -p quiddity-bench --bench scale` (or `text`) runs the Criterion ones; the `scale` benchmarks take minutes, since each case needs a sample of runs and several of them take over a second. `cargo criterion -p quiddity-bench --bench scale` gives the same through `cargo-criterion`, which is what CI runs (`cargo install --locked cargo-criterion`: it has no prebuilt binary, so mise doesn't install it, or every CI job would compile it).
	- `cargo bench -p quiddity-bench --bench hot` runs the Gungraun ones, and needs `valgrind` installed (`apt install valgrind`). The `gungraun-runner` that `mise install` fetches must be the version of the `gungraun` crate in `Cargo.lock`; Gungraun says so when it isn't.
	- `cargo run --release -p quiddity-bench --example snapshot <path>` saves the graph as a snapshot, to time the WASM build on the same graph.
	- The large graph is built once per run, which takes seconds.
- In CI
	- `.github/workflows/bencher.yml` runs them on every push to `main` and every pull request from this repository. A fork's pull request has no secrets, so is not benchmarked.
	- `main`'s results are the baseline. A pull request's are compared with them, starting from `main`'s thresholds, and Bencher comments on the pull request when one is crossed. The check fails then (`--error-on-alert`), but each harness has its own step, so one's alert doesn't hide the other's results. It is not part of `gate` in `ci.yml`, so it never holds a merge up.
	- The project is `quiddity` on Bencher, and the `BENCHER_API_KEY` repository secret is its API key.
	- Each harness has its own `bencher run`, since Bencher reads one tool's output at a time. The testbed is `ubuntu-latest`, which is what the jobs run on: results from another machine are a different testbed, not a regression.
	- A closed pull request's branch is archived on Bencher, except `main`.
	- Thresholds are set by the flags of each run and never reset by the workflow (`--thresholds-reset` would remove the other harness's), so one that is no longer wanted is removed on Bencher.
	- Not set up: running fork pull requests' benchmarks (Bencher's two-workflow arrangement, which reports from a `workflow_run`), a bare-metal runner for steadier times, and benchmarks of the UI (the `Performance` page's browser measurements are by hand).
- Adding one
	- A benchmark of the whole-graph kind goes in `crates/bench/benches/scale.rs`, using `scale_snapshot`; one of a parser or another pure function in `text.rs`; one of a path that takes microseconds in `hot.rs`.
	- Keep a benchmark's state the same size however often it runs, as the typing ones do by deleting what they typed. Otherwise Criterion's later iterations measure a different graph from its first.
	- Renaming one starts a new series on Bencher: the old name stops being compared.
