type:: library
alias:: Valgrind

- A benchmarking harness for Rust that counts instructions, and cache hits and misses, with [Valgrind](https://valgrind.org)'s Callgrind, instead of timing. Its counts are the same on every run, so it suits a shared CI runner. It was Iai-Callgrind. https://github.com/gungraun/gungraun
- Quiddity's `hot` [[benchmarks]] use it, and [[Bencher]] reads its JSON. The `gungraun-runner` binary has to be the same version as the crate.
- Valgrind must be installed to run the benchmarks: CI installs it with `apt`. It makes a program tens of times slower, which is why the `hot` benchmarks use a small graph.
