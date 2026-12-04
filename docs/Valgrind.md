type:: tool

- A framework for programs that watch other programs run. Its Callgrind tool counts the instructions a program executes. https://valgrind.org
- [[Gungraun]] runs the `hot` benchmarks under it, so it must be installed to run them: CI installs it with `apt`. It makes a program tens of times slower, which is why those benchmarks use a small graph. [[Benchmarks]]
