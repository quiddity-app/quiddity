type:: tool

- Source-based code coverage for Rust, as a Cargo subcommand that wraps `cargo nextest`. https://github.com/taiki-e/cargo-llvm-cov
- CI builds the suite once, instrumented, in the `build` job: `cargo llvm-cov show-env` sets up cargo's environment and `cargo nextest archive` builds under it. The `test` job runs the archive under the same environment and `cargo llvm-cov report` writes `lcov.info`, which the job uploads and the `sonarcloud` job hands to [[SonarCloud]]. Both need the `llvm-tools` component, which they add. The archive is unpacked into the checkout's `target`, which is where `report` looks for the binaries. [[CI builds]] The `mutants` job builds without instrumentation, so it shares `build`'s [[mbx]] cache only for the dependencies, which `show-env` leaves uninstrumented.
- Coverage is reported, not required: [[cargo-mutants]] is what checks that tests notice changes. [[Testing]]
