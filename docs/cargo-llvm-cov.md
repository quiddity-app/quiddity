type:: tool

- Source-based code coverage for Rust, as a Cargo subcommand that wraps `cargo nextest`. https://github.com/taiki-e/cargo-llvm-cov
- CI runs `cargo llvm-cov nextest` as the `test` job's suite, so that the tests run once. It writes `lcov.info`, which the job uploads and the `sonarcloud` job hands to [[SonarCloud]]. It needs the `llvm-tools` component, which the job adds. The instrumented builds differ from plain ones, so what [[mbx]] caches for this job is little use to the `mutants` job, which shares its cache but builds without instrumentation.
- Coverage is reported, not required: [[cargo-mutants]] is what checks that tests notice changes. [[Testing]]
