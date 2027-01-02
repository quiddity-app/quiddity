# Working on Quiddity

Notes for anyone (person or agent) changing this repository. The design is in
[docs/Design.md](docs/Design.md); the layout and commands are in the
[README](README.md). Crates with non-obvious behaviour have their own
`AGENTS.md`, and so do the apps (`apps/ui`, `apps/app`): read it before
changing that crate or app. Each one has a `CLAUDE.md` beside it that imports
it with `@AGENTS.md`, so Claude Code loads it too.

## Git

- **Stacked pull requests, one commit each.** Every PR is a single,
  self-contained commit that builds and passes on its own. A change that
  depends on another goes in a PR stacked on top of it.
- **Fix-ups are squashed** into the commit (and PR) they fix, not added as
  new commits.
- **Rebase, never merge.** History is linear: no merge commits on branches,
  and PRs are rebase-merged, never squash-merged.
  Fetch `main` immediately before rebasing onto it, since it moves often, and
  push with `--force-with-lease`.
- Commit messages say why, not just what, in plain prose.

## Writing

British English, in code, comments, docs and commit messages. Comments
explain what isn't obvious from the code; doc comments say what a thing is
for.

## Code

- **An enum, not a `bool`, for a flag a function takes.** `f(true, false)`
  says nothing at the call site, and two flags can be swapped without the
  compiler noticing. Define a small enum for each (`Typing::Held`, not
  `held: bool`), so that calls read and mix-ups don't compile. A function
  with more than one flag takes more than one enum, never several bools.
  The enum is usually private, sits beside the function, and derives `Debug`
  and, if it is compared, `PartialEq`, and nothing more: read it with `==`,
  `if let` or `match` rather than `matches!`. Don't add conversions or
  methods to it unless several callers need them. A lone
  `bool` that is the answer to a question (`is_empty`, `holds`) is fine.

## Locks

- **No lock poisoning that isn't recovered from.** `PoisonError::into_inner`
  is forbidden unless what the lock guards is also put right, so that not
  every caller has to pass over the poison for ever.
- **`parking_lot`'s locks** for synchronous code, and **Tokio's** where a
  guard has to be held across an await. Clippy refuses the standard
  library's (`clippy.toml`). A case that needs poisoning, and recovers from
  it, says so with `#[expect(clippy::disallowed_types, reason = "…")]`.
- **Neither says that a panic happened**, so a guard's holder keeps what it
  guards whole at every point it could panic: build the new value aside and
  assign it, rather than clearing and refilling in place.

## Documentation

`docs/` is a graph in Quiddity's own format, and CI publishes it to GitHub
Pages as the UI showing its own documentation (see
[Publishing](docs/Publishing.md)). Keep it current as you change things:

- **Update the pages a change affects in the same commit.** A page per topic,
  named for the topic (`docs/Static build.md`), linking to related pages with
  `[[double brackets]]`. A page that is no longer true is worse than none, so
  say plainly what is planned and not built.
- **Every page is an outline**: `- ` bullets, children indented with a tab,
  and tables or fenced code as continuation lines of a bullet. Prose before
  the first bullet would be read as the entity's name and properties, and a
  heading after it as part of the bullet above.
- **Two hubs**: [User guide](docs/User%20guide.md) is what someone using
  Quiddity needs, and [Developer guide](docs/Developer%20guide.md) is how it
  is built. A page that serves both puts what the user sees first and how it
  works after. Link a new page from the hub it belongs to.
- **A name gets its own page when more than one page needs it.** Otherwise
  say what it is on the page that uses it, and add it there as an `alias::`, so
  that links to it still arrive. Pages for our own crates have
  `type:: crate`; other people's code is `type:: library` or `type:: tool`,
  and inspirations are `type:: prior art`. Each built-in property has a page
  with `type:: property`.
- **A link has to add value where it is.** Link words in the running text,
  once per page for each target, not a list of links after the sentence. If a
  block really needs a link that no words in it can carry, and no other block
  on the page links there, tag it `#Name`.
- **Add a journal entry in the commit message**, not in `docs/journals/`:
  those files are made from commit messages by `scripts/journals.mjs`, and a
  scheduled job saves them, so that changes don't conflict over the day's
  file. Put a `Journal:` block after the prose, with a blank line either
  side: `- ` bullets, children indented with a tab, saying what changed and
  why and what the next person should know, linking to the pages it touches.
  PRs are rebase-merged, so the commit message lands as written; if you
  squash commits yourself, keep the block in the message you write. Don't edit
  `docs/journals/` by hand, except to correct a saved day. The format is in
  [Journal entries](docs/Journal%20entries.md).
- Check it imports and builds with `mise run docs`. The scripts in `scripts/`
  are tested with `mise run test:scripts`.

## Testing

Tests should be useful, not numerous: check each behaviour once, at the
layer that owns it.

- **Each layer is tested on its own.** `cargo mutants` runs each mutant
  against its own crate's tests only, so a crate can't lean on another
  crate's tests to catch its bugs.
- **Property tests first**, with generators weighted towards the inputs that
  matter (the characters a parser treats specially, say), so that a few
  dozen cases find the edges. A handful of named examples cover what a
  generator is unlikely to hit.
- **Fuzzing** covers arbitrary input: nothing panics, and formatting
  reaches a fixed point. A fuzz crash becomes a seed in `fuzz/seeds/` and a
  regression test in the crate it's about.
- **Proptest regressions** (`*.proptest-regressions`) are committed: they
  replay past failures.
- Check a new test fails without the fix before trusting it.

```sh
cargo nextest run                               # the suite
PROPTEST_CASES=5000 cargo nextest run --release # deeper
PROPTEST_CASES=32 cargo mutants -p <crate>      # are the tests any good?
cargo +nightly fuzz run --target x86_64-unknown-linux-gnu <target>
```

### Mutants

CI runs `cargo mutants` over the lines each PR changes; nothing may be
missed. When a mutant survives:

1. If it changes behaviour, add the test that notices: usually a stronger
   property or a better-weighted generator rather than one more example.
2. If it can't change behaviour, the code is redundant: simplify it (a
   guard another check already implies, a branch equal to the default).
3. Only if neither applies, exclude it in `.cargo/mutants.toml`, with the
   reason in a comment.

A timeout means the mutant was noticed, but the pull request job still fails
on it (`cargo mutants` exits 3), and it costs the run at least 20 seconds a
time: if a test sends a mutant into a loop, make it fail fast. The weekly run
over the whole tree lists timeouts without failing on them (see
[Testing](docs/Testing.md)).

### Tools

- `mise tasks` lists the project's tasks: `mise run app` builds and launches
  the app, `mise run check` runs what CI does apart from fuzzing and mutation
  testing. They are defined in `mise.toml`; `scripts/doctor.sh` checks what mise
  can't install (Tauri's system libraries on Linux) and is the first step of the
  tasks that need it. Keep the tasks in step with CI when either changes.

- **Cloud environments carry an older Rust than `mise.toml` pins**, and
  `rust-version` in the root `Cargo.toml` (the MSRV) is set to what they have,
  so plain `cargo` works without fetching a toolchain. `mise install` or
  `mise run` would fetch the pinned one each time a session starts. If you are
  running in the cloud and the `rustc` on `PATH` is more recent than the MSRV,
  flag it to the user: the environment has moved on, so the MSRV can be raised
  to match it. Don't fetch the pinned toolchain unasked.

- The UI's TypeScript is linted and formatted by ESLint, with Prettier running
  inside it: `mise run lint:ui` checks and `mise run fmt:ui` fixes. It needs the
  generated `lib/wasm` for its type-aware rules. Prefer fixing what it flags to
  switching a rule off, and give any rule you do switch off a reason in
  `apps/ui/eslint.config.mjs`. See [apps/ui](apps/ui/AGENTS.md).
- The UI embeds the core compiled to WASM, so it needs the
  `wasm32-unknown-unknown` target and a `wasm-bindgen` CLI of exactly the
  version `crates/wasm` pins (`mise install` gets both). Browser tests need
  Playwright's Chromium: see [apps/ui](apps/ui/AGENTS.md).
- `mise install` leaves out the tools marked `lazy` in `mise.toml` (Node,
  pnpm, `jj`, `pinact`, `shellcheck`): they are installed the
  first time you run one, or all at once by `mise install --include-lazy`. The
  Cargo extensions (`cargo mutants`, `cargo fuzz`, `cargo llvm-cov`) are installed
  by default, so they can't be lazy: mbx hides mise's shims from the subcommands
  cargo starts, so nothing would trigger the install (see [mise](docs/mise.md)).
- `cargo mutants` copies the source tree, build output included: delete
  `target` first, or use `-j 1`, if the disk is small.

- `cargo fuzz` installed as a prebuilt binary targets musl; pass
  `--target x86_64-unknown-linux-gnu`.
- The pre-commit hooks include zizmor, which needs the GitHub API: in a
  sandbox without it, it fails without auditing anything. CI runs it.
