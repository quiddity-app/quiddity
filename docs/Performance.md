- What costs time in a large graph, what has been done about it, and what hasn't. Measured with `cargo bench -p quiddity-bench --bench scale`, which builds a made-up graph and times each whole-graph answer, and tracked on every PR from this repository (not forks'). [[quiddity-view]] [[Benchmarks]]
- The case that prompted it
	- A [[Logseq]] import of 3,150 pages (mostly journals) has a 3.3 MB snapshot. The example's default is the same size: 3,150 pages of 11 blocks, 38,000 blocks, a 3.7 MB snapshot.
	- The app took a while to start, and every pause in typing was followed by a stall.
- Where the time went
	- Not in parsing: reading the text of every block is 23 ms. It is in asking [[Loro]] for blocks one at a time, which costs about 7 µs a block however it is asked: 200 ms to walk the tree with `children`, and 330 ms to read every block's text.
	- Each whole-graph answer did that again for itself: the index, `summaries`, and every `search_text`. An edit made the index stale, and the next query read the whole graph again to rebuild it.
- What was done
	- `Graph::scan` reads the tree's structure in one call (`get_nodes`, 8 ms instead of 200), and `scan_reusing` takes the text of blocks it already has instead of asking again. [[quiddity-core]]
	- `View` keeps what it read (the corpus) between revisions. Typing says which block it changed, so only that block's text is read again; creating or moving blocks changes no text; anything else (an undo, say) reads everything. An import reads again only what arrived: the shell echoes back a record of history for each edit it saves, and other devices send records of what they have seen, and neither changes a block, so nothing is read. A property test checks that a view edited for a while agrees with one made fresh from the same graph. [[quiddity-view]]
	- The index is built from the corpus, and records which entity each block is in, so `summaries`, `connections` and `search_text` stop asking Loro for each block's root. Titles come from the index, not from Loro.
	- **The index is updated in place for typing in an ordinary block.** Only that block's backlinks can change, so `Index::update_text` takes them out and puts the new ones in, in document order, and the view patches that one block's text in the corpus without reading the structure. Typing in a root, a properties block or a block with an `##id` line builds the index again, because what they say is what the index is made of; so does anything that makes, moves or deletes blocks. `View::work` counts the scans and builds, which is how the tests (and the `scale` example) can tell. [[quiddity-core]]
	- **A build of the index parses only the text that changed.** Parsing each block (`read_block`) was 1.4 s of the 3.2 s a build took in a Safari trace of typing in a properties block, which builds the index again after every pause. `View` now keeps a `ReadCache` of what each block read as, keyed by the block and checked against its text and whether it is a properties block, so a build parses the one block that was typed in. A block that has gone is forgotten at the end of the next build. A property test builds an index from a cache that has seen other text and holds it to one built from nothing. [[quiddity-core]]
	- **`summaries()` keeps what it works out.** Reading when the graph's history says each block was edited (`text_edits_since`) was 200 ms of every call, because it first read every block's text container to know which block a changed container was; Loro can say where a container is, so now only the changed ones are asked. What each block's text gives (words, tags) is kept until that text changes, and when each block was put where it is until blocks may have moved, so typing re-reads one block. `View::work` counts both.
	- Listing journals (the feed and the date picker) asks which entities have anything written in them, and takes each block's word count from the same store, rather than parsing every block's text again after each edit.
	- The All entities table draws 200 rows and more as the end is reached, as the journal feed does. [[All entities]]
- Measured at that size, in milliseconds
	- | | native before | native after | WASM before | WASM after |
	  |---|---|---|---|---|
	  | load and first index | 630 | 460 | 650 | 570 |
	  | first read after typing a character | 560 | 80 | 470 | 110 |
	  | the same, in an ordinary block, with the index updated in place | | 2 | | 1 |
	  | the same, in a properties block or an entity's name | | 80 | | 80 |
	  | first read after an undo or import | 560 | 330 | | |
	  | first read after making, moving or deleting a block | | 100 | | |
	  | `summaries()`, the first time | 620 | 250 | 670 | 480 |
	  | `summaries()` after typing | 620 | 30 | 670 | 32 |
	  | `search_text()` | 450 | 60 | 560 | 120 |
	  | `entities()` | 34 | 1 | 38 | 12 |
	  | `connections()` | 50 | 12 | 61 | 50 |
	- Native is the `scale` example that is now the `scale` benchmark (the times below are from that example, on the machine it was run on; another machine gives other times). WASM is the same graph (`cargo run --release -p quiddity-bench --example snapshot <path>` saves it) loaded into the generated `quiddity_wasm` in Node, which is about one and a half to two times slower than native, with the cost of handing results to JavaScript added. Browsers differ; run it in the one you use.
	- **`summaries()` after typing is now mostly handing 3,150 rows to JavaScript**, which a Rust change doesn't touch, and `connections()` is much the same. Only the All entities and graph pages ask for them. The first `summaries()` of a session is the one that reads the whole history for when blocks were edited, once.
- Not done, in the order it would pay
	- **The rest of the index, incrementally.** Typing in a properties block or a name, and anything that makes or moves blocks (Enter, indent), still builds it again: about 100 ms. A properties block changes entities' properties, which feed inherited values and inverse labels, so doing it in place needs to know which entities those reach; the repeat-until-nothing-changes pass in `effective.rs` would have to start from the entities that changed.
	- **Starting without reading everything.** The first index is the cost of reading every block from Loro once, and that is about 330 ms of the 460. Only keeping something derived on disk avoids it. [[Storage]] plans that, in SQLite.
	- **`summaries()`** is still a pass over every block (about 30 ms) after an edit, and 175 ms after one that makes or moves blocks, which read when each block was put where it is again. Keeping totals per entity and redoing the entities an edit touched would take both away, at the price of keeping the incoming-links counts and each title's distinguishing tags right as links change.
	- **An inverted index for full-text search**, kept beside the index. `search_text` now tokenises every block per query, 60 ms, which is fine for a search box and not for anything more.
	- **Recents** asks for every entity's title to look up a few. A call that answers for given IDs would stop it serialising 3,150 objects across WASM after each edit.
	- **The undo history** has not been looked at. [[Undo]]
- The UI's main thread
	- The replica runs in the page's thread, in WASM, so every query, search and edit holds up what the person does next for as long as it takes. The rule is only that a character typed appears without waiting on IPC, and other parts of the screen may update later, so this need not stay so: see [[Optimistic rendering]]. [[The UI]]
	- What was done, so that nothing is made to wait that needn't be
		- **Saving can't be starved, and views are told less often.** Pushing to the shell was a debounce that restarted on every keystroke, so typing that never paused for 300 ms was not saved until it stopped. Telling views of typing was a throttle, every 120 ms, which read the page again and drew it eight times a second while someone typed, though the page the typing is in doesn't need it. `debounce` in `lib/debounce.ts` waits for quiet but never longer than a maximum from the first unanswered call: a second for both. Typing that never pauses is saved and shown every second, and any other typing a moment after it stops. The undo step is not capped: a burst of typing is one step however long it goes on, as in an editor.
		- **A read made again shares what didn't change** (`share` in `lib/share.ts`), so `RenderedBlock`'s `memo` can hold. Every edit clears what the graph has read, and every read makes new objects, so the memo had never once hit: every block of a page was split and drawn as Markdown again after each edit.
			- The answer before is remembered per read (`Handed`), not per generation, and held weakly. Sharing only with the generation before lost a read that was skipped for one edit, and drew it all again when it was next wanted; with nothing holding the old answer any more there is nothing to keep, so a page that was left is not kept for the session.
		- **Leaving a block that was not changed is not an edit** (`commitBlock`): it cleared everything read, told every view and marked the push as structure, which the shell must not hold back, for the sake of nothing.
		- **The sidebar and the references are read after the urgent render** (`useDeferredRead`). Recents asked for every entity's title to look up a few, and the references scan every block, on every edit.
		- **Search, the All entities filter and link completion** do their work after the keystroke has been drawn. [[Search]] [[All entities]] [[Editing]]
	- **Typing in an ordinary block no longer reads the list of entities again.** Each notification after typing cleared every read, so the sidebar's `entities()` (3,150 titles out of WASM, then compared with the last) was made again after every pause. `spliceText` now says whether the typing kept every entity as it was, which it did if the block is ordinary and has the same links as before, and then the reads that only list entities are kept. Typing in a link's name, a properties block or a title says no, as before. [[quiddity-view]]
	- Measured in headless Chromium with the CPU slowed four times, on the graph above (3,150 pages, 38,000 blocks, as a snapshot) with a page of 300 blocks, from the key event's own time to the next paint, so that time spent waiting behind other work counts. Medians, before and after
		- | | before | after |
		  |---|---|---|
		  | Enter (a new block) | 32 to 42 ms | 31 to 39 ms |
		  | Tab (indent) | 42 to 43 ms | 36 to 39 ms |
		  | Shift-Tab (outdent) | 42 to 48 ms | 38 to 39 ms |
		  | long tasks over 50 ms, in total | 3.8 to 4.1 s | 3.3 to 3.5 s |
	- **That is a small change, and the interaction was not slow to begin with** in this setup: about 8 to 12 ms a key on a real CPU. It did not show the stall that makes adding, indenting and outdenting feel slow in the app, so the cause there is not found. The first query after a structural edit rebuilds the index, 219 ms native in the `scale` example above (see "Not done"), which the browser run did not reach; the real shell, a real graph and a webview other than Chromium are all different. Measure there before changing more.
	- Not done, in the order it would pay
		- **Search and completion in a worker**, which has its own replica fed with the updates the page makes, so that a search of 3,150 pages (120 ms of text search) never holds up a keystroke. A facet may already return a promise, and link completion already takes its answer after the key, so neither changes shape. The cost is a second copy of the graph in memory and an answer a moment behind.
		- **The whole replica out of the page** needs every read to be asynchronous, which `useSyncExternalStore` and the kept reads don't yet allow. [[Optimistic rendering]] is the plan for getting there.
- Code: `Graph::scan`, `scan_reusing` and `Index::from_scan` in `quiddity-core`, `Corpus` and `Change` in `crates/view/src/lib.rs`.
- The graph view
	- The [[Graph view]] is janky zoomed out and smooth zoomed in. Measured with the graph benchmark (`pnpm ui bench`, [[Benchmarks]]) in headless Chromium, on 1,000 pages with 2,000 links and on 3,000 with 6,000. Milliseconds a frame, median and 95th percentile
		- | | 1,000 pages | 3,000 pages |
		  |---|---|---|
		  | zoomed out, pan | 6 and 6 | 13 and 25 |
		  | zoomed out, zoom | 5 and 18 | 15 and 62 |
		  | zoomed out, hover over nodes | 4 and 7 | 13 and 17 |
		  | zoomed in, pan | 7 and 11 | 10 and 18 |
		  | zoomed in, zoom | 9 and 28 | 14 and 43 |
		  | zoomed in, hover over nodes | 7 and 8 | 17 and 39 |
		  | settling, from page start | 10 s | 77 s (most of it the benchmark making the graph, below) |
	- What the numbers say
		- **A frame costs by the size of the graph, not by what is on screen.** `paint` builds a path for every link and every node and strokes them, whatever the zoom, so zoomed in on a few nodes costs about what zoomed out does. Nothing is left out for being off screen or too small to see: zoomed out, a node is a fraction of a pixel across and is still an arc, filled and stroked.
		- **Hovering scans the whole graph several times** while a node is focused: two scans of the nodes and the focused node drawn again, and four scans of the links, filtered by weight, so each link is drawn at most twice.
		- **Zoom has spikes of 100 to 400 ms, a frame or two at a time, which pan never has, and a dense display is slow all the time.** Both were how wide a link was. Skia strokes a line of a device pixel or less as a hairline, and anything wider with its full stroker, which for 6,000 links costs about six times as much: a frame was 10 ms one way and 60 ms the other. A link was exactly one CSS pixel wide. At a pixel ratio of 1 that sits on the edge, and as the zoom changed the rounding put some frames on each side (pan never changes the zoom, so it never had them); at a pixel ratio of 2 it is two device pixels, so every frame was the slow kind. Found by turning off one kind of draw call at a time on the 3,000-page graph: only the link stroke's removal took the spikes away, and then a width of 0.98 pixels had none while 1.02 had a median of 60 ms.
		- **The layout took the page's frames while it ran**: `d3-force` ticked in the page, about 30 ms a tick at 3,000 pages (6 ms at 1,000), and it takes about 300 ticks to settle, each one a frame the page could not draw. It only runs for entities with no remembered place.
		- **The 77 seconds above was mostly not the layout.** Split in the browser, 3,000 pages took about 50 s before the first draw, in one task: that is the benchmark's own graph, which `?crowded` makes entity by entity through the WASM replica, and not something a real graph does, since it loads a snapshot. The layout was 16 s of it (6 s at 1,000 pages).
	- What was done, and what it bought. Milliseconds a frame at 3,000 pages, median and 95th percentile, before and after
		- | | before | after |
		  |---|---|---|
		  | zoomed out, pan | 13 and 25 | 8 and 10 |
		  | zoomed out, zoom | 15 and 62 | 10 and 44 |
		  | zoomed out, hover over nodes | 13 and 17 | 7 and 10 |
		  | zoomed in, pan | 10 and 18 | 8 and 12 |
		  | zoomed in, zoom | 14 and 43 | 13 and 33 |
		  | zoomed in, hover over nodes | 17 and 39 | 17 and 35 |
		- **What is off screen is left out** of the paths: links with both ends beyond the same edge, and nodes wholly outside.
		- **A node too small to show a circle is a square** of the outline's colour (a radius under 1.5 pixels on screen, so under 3 across), in one path with no stroke. Zoomed out, that is every node, and an arc costs far more than a rectangle.
		- **Labels are drawn in screen space**, at one font size, positioned from the node's place and rounded to the display's pixels, instead of scaled by the zoom.
		- **Links are sorted by weight and by the entities they join when the data arrives**, so a paint doesn't filter them, and a focused node strokes only its own links.
		- Run to run the same build varies by a few milliseconds, and one run in four had a stretch of slow frames from the machine, so a difference under about 30% is not shown by one run. The before and after at 1,000 pages show the same direction, by less.
	- Links as hairlines. A link is `LINK_DEVICE_PX` (0.98) of a device pixel wide, so it is always a hairline
		- | | before | after |
		  |---|---|---|
		  | pixel ratio 1, 3,000 pages, zoom: frames over 50 ms in 4 s | 6 to 9 | none |
		  | pixel ratio 1, 3,000 pages, zoom: worst frame | about 400 ms | 38 to 47 ms |
		  | pixel ratio 2, 1,000 pages, zoom: median and 95th percentile | 34 and 166 ms | 8 and about 40 ms |
		- **On a dense display a link is half as thick on screen** as it was (one device pixel, not two), so a little fainter. That is the price of the hairline; the nodes' outlines stay a CSS pixel, since they cost almost nothing to stroke.
		- The benchmark runs at a pixel ratio of 1, so it would not have found the dense-display cost, and the Bencher series do not show it. The `links are hairlines` tests in `e2e/graph.spec.ts` hold the width instead, at both ratios.
	- The layout in a worker. `lib/layout.ts` is the simulation with nothing of the page in it, `layout.worker.ts` runs it, and the page copies each frame's positions into its nodes. Measured by loading `?crowded=<n>` in headless Chromium and watching the frames between the first draw and the layout being settled, and the tasks over 50 ms from the page starting to load (so including the benchmark making its graph before the first draw)
		- | | before | after |
		  |---|---|---|
		  | 1,000 pages: frame, median and 95th percentile | 16.7 and 33 ms | 16.7 and 16.7 ms |
		  | 3,000 pages: frame, median and 95th percentile | 50 and 83 ms | 16.7 and 50 ms |
		  | 3,000 pages: tasks over 50 ms, from page start | 166, 60 s in all | 5: one of 50 s, the benchmark making the graph, and four of 0.4 s in all |
		  | 3,000 pages: first draw to settled | 16.4 s | 12.3 s |
		- **The page keeps its frames while the graph settles**, which is what the change is for. It does not make the layout much quicker: it is still about 300 ticks, so 6 to 12 s at these sizes, and a worker is its own thread but no faster than the page's. That also answers whether to run some ticks before the first render: no, the first draw does not wait for the layout, and the graph is drawn as it settles.
		- **A drag goes to the worker as the pointer moves** (the dragged node is held where the pointer is, and drawn there at once), so the rest untangles around it a frame or so behind.
		- **Where there is no worker, or it will not start, the layout runs in the page as it did**, from the problem it was last given; the canvas says which (`data-layout`). The static export's worker is a same-origin script, which the app's content security policy (`script-src 'self'`) allows, but that has not been tried in a built webview.
	- Hover while zoomed in was looked at, and the cause found. It is 17 and 39 ms a frame against 10 and 18 for a pan, so about 7 ms more, and `drawFocused`'s two scans of the nodes are not where it goes: with each of `stroke`, `fill` and `fillText` turned off in turn on the 3,000-page graph, only the links' stroke moved the frame (to about 8 ms), and the nodes' strokes and fills moved it by under a millisecond. Dimming the links is not it either (the same stroke at full alpha costs the same). A hover frame repaints the whole graph, and the stroke of the links is most of what that costs
	- The links are drawn from a picture of them while only the focus changes. `paint` strokes the links into a canvas of its own once they have held still for three paints in a row, and draws that picture, at the strength the focus wants, for as long as the view, the canvas, the colour, the links and every node stay where they were (each node's place is compared exactly with where it was, so every way a node can move is noticed without each having to say so, and the strong and the weak links are kept apart, as they are dimmed apart). **A pan moves the picture rather than making it again**: a pan of up to a quarter of the canvas draws the picture shifted by whole device pixels (`data-linklayer` says `panned`) and strokes only the strip it no longer covers, clipped to that strip; past that, or once the view holds still, a new picture is made where it has got to. The trace of a 3,000-entity, 10,000-link graph on a 2019 retina MacBook in Safari (Tauri's webview) had 120 frames in 37 s, 64% of the time in `composite` (the canvas being rasterised) and under a second in script, so stroking the links again for every pan step was the cost to remove. A first version made the picture wider than the canvas, so a pan never left a gap; it was dropped because stroking into a larger canvas clips each hairline somewhere else, and 135 pixels of the picture differed from the strokes' by more than rounding in CI's Chromium (the test that holds the two the same caught it). A zoom or a layout still running changes the picture every frame, so it never asks for one and pays nothing but the sum. The canvas says what it did in `data-linklayer`: `direct`, `built`, `cached` or `panned`. Not measured in the webview yet. Milliseconds a frame at 3,000 pages, median and 95th percentile, before and after
		- | | before | after |
		  |---|---|---|
		  | zoomed out, hover over nodes | 8.1 and 10.3 | 5.9 and 6.8 |
		  | zoomed in, hover over nodes | 8.3 and 13 | 3.7 and 4.9 |
		- **A hover is now cheaper than a pan**, where it was about 7 ms dearer: it draws a picture and the nodes, and strokes only the focused node's own links. At 1,000 pages, measured with the first version of this change, zoomed in it was 3.6 ms against 7.4.
		- **Pan and zoom are unchanged** within the run to run variation of a few milliseconds (zoomed in at 3,000 pages, pan was 8.9 ms before and 9.7 to 12.6 in three runs after, zoom 16.7 before and 15.6 to 21.9). Two of those runs looked slower, with the picture made on the second paint that held still and its canvas allocated again each time; waiting for three, and resizing only when the size changes, was done on suspicion, and the next run showed no difference. It was not shown that this was the cause.
		- **A picture of the links costs a canvas the size of the graph's own**, and a second when there are weak links, kept for as long as the view is open. The comparison of the nodes' places is a few thousand numbers a paint.
	- Not done, in the order it would pay: **fewer ticks to settle, or each one cheaper**, since the worker only hides the cost; **the same picture for a pan**, which moves it by a few pixels each frame and would draw it offset and strike the edge afresh, as a browser scrolls a layer.
