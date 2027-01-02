type:: tool
alias:: jactionlint

- A linter for GitHub Actions workflows, the composite actions and the Dependabot configuration, by jdx. It is the successor of jactionlint (itself a rewrite of actionlint), renamed with its third major version. https://github.com/jdx/arbitre
- Quiddity runs it in CI to [lint the workflows]([[Linting and formatting]]): the `arbitre` job in `.github/workflows/pre-commit.yml` uses jdx's own action, pinned by commit like every other action, and its settings are `.github/arbitre.yaml`.
	- It is not a pre-commit hook any more: v3 publishes no `.pre-commit-hooks.yaml`, and the v2 pin failed to set up on a fresh runner. Running it locally means installing it yourself, for example with [[mise]], and running `arbitre` in a checkout.
	- The `init-hooks` hook used to add jactionlint back to the pre-commit config on every run. It stopped at `andrewaylett/pre-commit-hooks` v0.10.0, which the config pins, so don't go back to an older release.
