type:: tool

- A service that keeps benchmark results, compares a pull request's with the base branch's and reports when one crosses a threshold. https://bencher.dev
- Quiddity's project is `quiddity`. CI sends it the [[Criterion]] and [[Gungraun]] [results]([[Benchmarks]]), and the account's API key is the `BENCHER_API_KEY` secret.
- Results are kept per branch, testbed and measure. A threshold is a statistical test (here a t-test over recent runs) or a percentage, with a boundary beyond which it raises an alert.
