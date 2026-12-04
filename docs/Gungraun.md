type:: library

- A benchmarking harness for Rust that counts instructions, and cache hits and misses, with [[Valgrind]], instead of timing. Its counts are the same on every run, so it suits a shared CI runner. It was Iai-Callgrind. https://github.com/gungraun/gungraun
- Quiddity's `hot` benchmarks use it, and [[Bencher]] reads its JSON. The `gungraun-runner` binary has to be the same version as the crate. [[Benchmarks]] [[quiddity-bench]]
