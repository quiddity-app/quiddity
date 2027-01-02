alias:: GitHub Pages

- This site is built by CI from the Markdown in `docs/`, and hosted on [GitHub Pages](https://pages.github.com).
	- `quiddity-node` creates a graph and imports `docs/` into it. [`docs/quiddity.toml`]([[Graph settings]]) makes the site open on [[Quiddity]] rather than the journals.
	- The UI is built with `QUIDDITY_STATIC_GRAPH` pointing at that graph, which makes it load the graph's snapshot instead of talking to the Tauri shell. [[Static build]] has the details.
	- A reader can edit it, but only in their own page: nothing is sent or kept. The page says that changes aren't saved from the first one, and the browser asks before the page is left.
	- `quiddity-node names` writes the entities' names, and stops the build if two share one. Each page is then also at [`/page/<name>/`]([[Page names]]), which survives a rebuild.
	- `QUIDDITY_BASE_PATH` is where the site is served from.
- Each page is dated from the git history of its file, so the site's Created and Last modified columns say when the page was written and last touched rather than when the site was built.
	- `scripts/git-times.mjs` writes a line per file (seconds made, seconds last changed, path), and `quiddity-node import docs --times <file>` gives those pages those dates, as data in the graph, since the times Loro records are dropped from what is published.
	- It uses author times, since rebase-merging rewrites committer times, and follows renames. A touch is any commit that changes the file, including a rename or a reformat.
	- It needs the whole history: Pages and the docs job in CI check out with `fetch-depth: 0`. In a shallow clone it writes nothing, with a warning, and the pages have no Created date. One `git log` over the history takes a fraction of a second at this size, and grows with the history.
	- Files without history, such as journals written by `scripts/journals.mjs` and not yet committed, have no Created date, since the times Loro records are not published.
- What is in the graph's [[Trash]] is not published, nor any of its text.
- `scripts/check-export.mjs` checks the export: each name has a page whose own heading and title are in its HTML. CI runs it on pull requests, Pages before it deploys, and `mise run docs` locally.
- Without `QUIDDITY_STATIC_GRAPH` the build is the one the desktop app embeds, unchanged.
- To build it yourself, run `mise run docs`; the site lands in `apps/ui/out`.
- Adding to this site is a matter of adding Markdown to `docs/`: a page per topic, and a [`Journal:` block]([[Journal entries]]) in the commit message for each day's work, which CI turns into `docs/journals/` entries.
- Before importing, CI runs `scripts/journals.mjs`, which writes the days since the last saved journal from the commit messages.
