- How `.github/workflows/ci.yml` compiles Rust: once for each target and profile, in one job, which hands what it built to the jobs that use it. Recompiling the same crates in several jobs, and caching each job's copy, was the cost this removes. [[Testing]]
- The compiles, and where each is
	- | What | Job | Passed on as |
		| --- | --- | --- |
		| The host's tests and the node, instrumented for coverage, with the `ci` profile | `build` | `tests`, a nextest archive, and `quiddity-node` |
		| The graph replica, for the browser (`wasm32`, release) | `wasm` | `wasm`, the generated `apps/ui/lib/wasm` |
		| The fuzz targets, under the sanitizer | `fuzz-build` | `fuzzers`, one binary a changed target |
		| The Android library (`aarch64-linux-android`) | `android` | nothing: it is the only job that needs it |
		| Clippy and rustdoc (checks, not builds) | `lint` | nothing: they produce nothing to reuse |
		| The mutants | `mutants` | nothing: each mutant is a build of its own |
- The `ci` profile
	- `build` compiles with `--cargo-profile ci`, defined in the root `Cargo.toml`: `dev` with line tables only (none for dependencies), `opt-level = 1` and no incremental compilation. Nothing in CI reads debug information beyond a panic's backtrace, and an unoptimised build is slow to run and large to cache; full optimisation costs more to compile than it saves. Assertions and overflow checks stay on, so the tests check what they do locally. Its binaries are in `target/ci`, not `target/debug`.
	- Only `build` uses it. `lint` only checks, `mutants` runs `cargo mutants` as it was, and the doctests are compiled by `cargo test --doc`, which uses `dev`.
- The jobs that use them compile nothing
	- `test` and `app` unpack the archive into a directory of their own under `RUNNER_TEMP` and run it with `cargo nextest run --archive-file`, remapped to the checkout. `test` then writes the coverage report with `cargo llvm-cov report --profile ci`, which finds the binaries where they were built ([[cargo-llvm-cov]]). `app` runs the shell's tests, which need the system's WebKit libraries to run as `build` needed them to link.
	- `site` runs the node binary that `build` linked for its own tests, instead of compiling a plain one. It is instrumented, so it writes profiles that nothing reads.
	- `typecheck`, `ui` and `site` unpack `wasm`. `QUIDDITY_WASM_PREBUILT` makes `apps/ui/scripts/build-wasm.sh`, which every `pnpm ui` step that needs the replica runs first, only check that it is there. [[Static build]]
	- `fuzz` runs a fuzz binary directly: libFuzzer's binaries take the corpus directories and options themselves, so the matrix has no toolchain to install and no cache of its own. [[cargo-fuzz]]
- Doctests are the exception to one compile
	- Nextest can't archive them, and rustdoc can't link them against instrumented libraries, so `build` also runs them uninstrumented, in a target directory of their own. The workspace's own crates compile twice there; the dependencies come from [[mbx]], which can't cache the instrumented build beside it, so this step is also what fills `build`'s cache (`mutants` restores it).
- AArch64 where it is reasonable
	- Every job runs on `ubuntu-24.04-arm` except `android`, because the Android NDK has no AArch64 Linux host toolchain, `scripts`, and the small jobs that only read the repository or the merge queue's artifacts.
	- `scripts` stays on x86-64 for its short timeout (three minutes). [[mise]] installs every non-lazy tool in each job, and `cargo-fuzz` and `cargo-mutants` have no prebuilt AArch64 binary, so a run with a cold mise cache (the merge queue's, until `main` has saved one) compiles them. The jobs with longer timeouts absorb that; this one can't.
	- The targets the product ships for are built by [[Releases]], per platform, and are not part of CI's: the node and the replica are not the release's builds.
	- The browser tests run [[Playwright]]'s Chromium on arm64. Nothing in them depends on the architecture.
- Not shared
	- `pages.yml` and `bencher.yml` are separate workflows, and can't read this one's artifacts, so they compile for themselves.
	- The host-side build scripts and proc macros of the Android build are compiled for the runner, but without `-D warnings`, so they differ from `build`'s.
