# quiddity-bench

Benchmarks, and the made-up graph they run on. Nothing else depends on it.
`docs/Benchmarks.md` says what each measures and how CI tracks them with
Bencher; read it before adding or renaming one.

- **Two harnesses, three targets, one `bencher run` for each harness.**
  `scale` and `text` are Criterion, timed, and share a run; `hot` is Gungraun,
  counted, and has its own. Bencher reads one tool's output at a time, so a
  benchmark goes in the target whose tool it suits and the two are never
  mixed in a file.
- **A name is a series.** Bencher keys results by benchmark name, so renaming
  one drops its history and starts a new series.
- **Keep the state the same size on every iteration.** A benchmark that types
  a character deletes it again next time (`Typist`); one that makes a block
  adds one a time, which is fine at 38,000 blocks and not at 380.
- **`hot` runs its setup under Valgrind**, tens of times slower, so its graph
  is small and its setup does only what it must. Warm what the first call
  does once (the first edit does work later ones don't) before the measured
  call, or the count is that and not the edit.
- **`gungraun-runner` must match the `gungraun` crate.** They are pinned
  together in `mise.toml` and `Cargo.toml`; move both.
- The crate is left out of mutation testing and coverage: a mutant in a
  benchmark changes a number, not a result.
