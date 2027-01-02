# apps/app

The Tauri 2 shell. It holds the graph on disk and hands it to the UI; the UI
holds its own replica and answers its own queries (see `apps/ui` and
`crates/wasm`), so there is little here by design.

- **It is a workspace member, but not a default one** (`default-members` in
  the root `Cargo.toml`), because it needs Tauri's system packages (webkit)
  that the core's CI shouldn't. Plain `cargo` from the root leaves it out, so
  `--workspace` or `-p quiddity-app` (or running from `src-tauri`) includes it.
  It shares the root `Cargo.lock` and `target`, and has its own CI job. Cargo
  resolves against the lowest `rust-version` in the workspace, which is why
  there is one, in the root `Cargo.toml`, and the app and `quiddity-node`
  inherit it.
- **Thirty-seven commands.** `load_graph` returns a snapshot and `push_updates`
  takes Loro updates as the request body, imports them, saves and sends them
  to other devices, both as raw bytes rather than JSON arrays. **Android can't send a binary body** (`WebResourceRequest` doesn't expose it, so Tauri's custom-protocol IPC is unavailable there: [tauri#10573](https://github.com/tauri-apps/tauri/issues/10573), closed as a limitation), so a command gets `InvokeBody::Json` and refused it with `NotBytes`. `body_bytes` in `lib.rs` accepts that too, for `push_updates` and `put_blob`. The JSON is an object keyed by index in #10573 (2024) and a number array in [plugins-workspace#3731](https://github.com/tauri-apps/plugins-workspace/issues/3731), so both are read; which one Tauri 2.12 sends is unchecked. A number array is slow to build in the webview for a large body (#3731 measured about 4 s for 16 MiB), which would matter for a big `put_blob` on Android. Not run on a device. Updates that
  arrive out of order are held by Loro until their causes do.
  `push_updates` takes an `x-page` header, the name
  the page gave `load_graph`, and gives the updates to the graph that page
  loaded (`pages.rs`), since the old page outlives a switch by a moment. It
  also takes an `x-typed` header naming the blocks typed in, when
  that is all the updates are: the shell calls `Peer::edited` for them and
  `changed` otherwise. `set_focus` takes the block being edited. The UI sends
  the focus after flushing what it typed, so moving on ends the typing.
  `subscribe_status` takes a `Channel` and sends how this device stands with
  the others (`Session::sync_details`: the state's word and what it rests on, as
  an object, including this device's ID and the network log) each time it changes.
  `pick` counts something the person picked from a list and `subscribe_picked`
  sends the counts to rank by, now and each time they change (`docs/Habits.md`).
  `subscribe_updates` is below. `network_changed` calls the endpoint's
  `network_change` (`Running` keeps the endpoint, filled and emptied by the
  network task so a graph switched away from leaves none): the UI says it when the page is
  shown again or the browser reports `online`, because a phone's sockets and relay connection don't survive the
  screen being off and iroh can't see that on Android. A woken phone was seen
  dialling for minutes without connecting; this is the remedy iroh documents for
  it, and not yet confirmed on a phone. It then calls `Peer::retry_now`, so the
  dialler tries what it was waiting out at once (there is no session until a
  graph is chosen, so it asks with `try_state`). The endpoint is nothing with the
  network off.
  `local_network` and `allow_local_network` say whether Android lets the app use
  the local network and ask the user to (below).
  `device_id` and `allow_device` are for letting
  another device in (see `docs/App sync.md`); the Devices page calls them.
  `list_graphs`, `switch_graph` and `create_graph` are for the UI's graph picker
  (below); `list_graphs` also says how each running graph stands with the other
  devices, which the picker shows. `remove_graph`, `restore_graph` and
  `delete_removed_graph` take a graph off the list, put it back and delete it
  for good (`docs/Several graphs.md`). `set_entity_open` says whether the UI has an entity open, for the macOS
  menu (below). `contacts_status`, `contacts_enable` and `contacts_disable` are
  for the phone's contacts (below). `flushed` is the UI's answer to the `flush` event the shell sends
  when the window or app is asked to close (`leaving.rs`): the shell holds the
  close until it arrives (three seconds at most), then saves and exits. `put_blob` takes a file as the request body and returns its hash, and
  `get_blob` returns the bytes for a hash: the shell only keeps bytes, and the
  UI says in the graph what a file is, with a block that starts with a `##blob`
  line, as an ordinary edit pushed with `push_updates`. `commit_changes` takes a
  commit's key (as the audit log gives it) and returns what that commit changed,
  read from the blobs `write_contents` kept (`Peer::commit_changes`), for
  the audit log's Show changes: it rejects if the content isn't on this device.
- **What runs beside the graph shown, and only that one, is a `Companion`**
  (`companions.rs`): the MCP server is the only one so far. What opens, switches
  and leaves graphs starts and stops them all without naming any; a new one is
  implemented on its own, reads its own settings in `start`, and is added to the
  list in `companions` in `lib.rs`. **Starting and stopping are methods of
  `Change`, which one caller has at a time** (`Companions::change`), held across
  the whole of a change (a settings command with its restart, `replace_session`,
  leaving): without it a restart could start one on the graph being left, or two
  starts race for a port. It isn't reentrant, so `begin` and `shown` are handed
  it. **They are stopped before a graph is saved to be left**, so nothing is
  written after the save; the app leaving `retire`s them, so nothing starts
  again. The network isn't one, as it goes on for a graph no longer shown.
- **What goes on whichever graph is shown is a `Resident`** (`companions.rs`
  too): the phone's contacts. `setup` starts it (`Change::settle`), switching
  graphs leaves it alone, and `retire` stops it, so a window made again doesn't
  leave the last one's running. Its settings change with
  `Change::restart_resident`.
- **What is chosen for this device, and isn't a graph's, is in
  `device_settings.rs`**: `device-settings.json` beside the device's key, kept
  through `tauri-plugin-store`, with a method for each setting. Only the shell
  uses the plugin: the page isn't granted its commands, and asks with one of the
  shell's own. The MCP server's settings are not there, as they hold a key and
  need a file only the user can read.
- **On Android one graph's contacts are kept in the phone's** (`contacts.rs`, a
  resident; `phone.rs` is the real phone, over `plugins/contacts`). The phone
  has one account, so **the device setting `contacts-graph` names the graph that
  has it**, shown or not. `run` is a loop that looks the graph up each time
  (`process::session_in`) and reconciles (`quiddity_contacts::reconcile`) when it is
  first there, when it changes (after a quiet moment), and on a poll that only
  looks for an edit; `step` is one go. **Calls to the phone are async and awaited where they are.
  CPU-bound work goes to Rayon** (`quiddity-offload`: indexing the graph), and
  saving the graph to a blocking thread. `Session` offers only async methods for
  whatever takes time: opening, taking updates in, snapshots and saving. A
  command takes its body as an owned `Vec<u8>`, so the work can move to the
  pool. **It holds no `Session` between goes, and
  leaves out a graph a background run lent** (`Lent::LeftOut`): the run has to
  drop the last of its session for the graph's file lock to be free. `stop`
  waits for a go in progress. **Nothing on the phone says which graph a contact
  is from**, so `keep`, which gives the phone to the graph shown, first has the
  graph that had it take in the edits, and refuses if there are edits and that
  graph isn't open. `turn_off` takes them in if it can. **Both use a lent graph
  too, so their commands hold `process::opening`**, which the run waits for
  before it lets go; it is taken before `Companions::change`, as switching
  does. The user's answer to the permission is waited for in `ask`,
  outside `Companions::change`. `Session::reconcile_contacts` saves and announces
  what reconciling changed, even when the phone failed part-way, since an edit
  already made to the graph is in it. **The graph is saved before a row is
  written, released or removed** (`SavingFirst`), as the phone then stops
  holding what it had; `turn_off` therefore keeps the account while a row is
  still edited. `SavingFirst` also notes the page made for a row made on the
  phone (`Given`, `contact-pages.json`) until the row is written, so that a
  second "new page" for it doesn't make another. It is all tested natively
  against a fake phone; off Android the plugin says there are no contacts, so nothing turns them
  on.
- **The MCP server is `mcp_server.rs`**: `quiddity_node::mcp::serve_http` over the open session's peer, in the app because only one process may edit a graph (`docs/MCP server.md`). It is off by default, binds `127.0.0.1` only, and answers `401` without `Authorization: Bearer KEY` (`Auth::Key`, compared in constant time). `Config` is `mcp-server.json` in the config directory (mode 0600, written aside and renamed), not in the graph; **a file that exists but can't be read or parsed is left as it is** (`Error::Damaged`: the server stays off and every settings command refuses until the user fixes or deletes it), never overwritten with defaults. It is a companion (above), so a background sync never serves. **`Settings::decide` says whether to serve and how (`Serve`)**, and what serves is given only that, so it never sees "off". `Server` holds the config, the task and the status. **The server saves for itself** (`save_on_change`, and a save when it stops), since the network's saver isn't there with `QUIDDITY_NO_SYNC`. **Known gap:** rmcp runs each request in a task of its own, so a tool call from a client that hung up just as the server stopped could still land after the save. What Settings asks of it is `Server::look` and `Server::change`, which the commands only pass on to. A change restarts it, which is how a new key takes hold (the key is captured when it starts). A port that is taken is a `Failed` status for Settings, not an error. Desktop only (`SUPPORTED`). The three commands are in `build.rs` and the capabilities file as any are.
- **A device with no graph is not given one** (`docs/First run.md`).
  `setup` uses `Session::find`, which says there is none instead of making one,
  and manages `FirstRun` (always managed, like `Startup`) holding where it will
  go. The UI asks `first_run` before anything else and shows the choice;
  `start_graph` takes `new` or `join` (`Start`), refuses unless `FirstRun` is
  set, and then does what `setup` would have. `join` is `Session::create(…, blank = true)`, a
  blank replica, and `is_joining` says whether it still has no history, which is
  what the UI's waiting screen asks. **Starting a graph of its own by default is
  the bug this replaced**: two devices that each did it hold graphs that never
  merge. `Session::open` still makes one if there is none, for `recover` and the
  tests; `setup` must not use it.
- **A graph that won't open doesn't stop the app.** `setup` records the
  problem in `Startup` (always managed) and manages no `Session`; the UI asks
  `startup_problem` first and shows the recovery screen instead of calling
  anything else (`docs/Recovery.md`). `recover` takes `retry`, `blank` or
  `fresh`, refuses unless there is a problem (starting again moves the files
  aside, so a graph that opened must never reach it), and then does what `setup`
  would have (`begin`: binaries, then the network) and manages the session.
  The other commands need a `Session` and aren't called while there is none.
  Files are set aside, never deleted.
- **The shell's graph is a `quiddity_node::Peer`, on the network from
  `setup`.** `start_network` binds an endpoint, serves the peer, dials the
  devices the graph lists and saves a moment after any change. It never
  blocks startup: a failure is logged and the app runs without sync.
  `QUIDDITY_NO_SYNC` turns it off and `QUIDDITY_LOCAL` keeps it to one
  address. `QUIDDITY_LOG` sets the log level (default warnings); **on Android tracing goes to logcat, tag `Quiddity`** (`init_logging`, `tracing-android`), since stderr is discarded there. That path compiles only for Android, so only CI's `android` job builds it.
  **`Session::keep_blobs` must come before `serve`**: `serve` offers and
  fetches blobs only if the peer already has a store, and nothing says so if
  it doesn't. A store that won't open is logged as a warning and the app
  runs without binaries.
- **The live session is kept for the life of the process** (`process.rs`,
  `Live`: the `Session` and its `Running`, which is a shared handle). `begin`
  holds it each time a session starts, so switching graphs replaces it, and
  `setup` takes it back with `held_for(dir)` instead of opening the graph again.
  The reason is Android, where the activity can be destroyed and made again
  while the process lives, and the entry point then runs again: a second `Session`
  would find the file, the endpoint and the binaries taken by the first. **This
  is a guard written from how Tauri and Android are documented, not seen
  happening**: the Android build can't be run in the sandbox. The logger is
  initialised with `try_init` for the same reason. The UI's subscriptions from
  the old window stop when they next fail to send.
- **`background::sync_once(dir, keys, timeout)` is a run that syncs and goes**
  (`background.rs`, public so that the Android glue can call it): it uses the
  live session if a window has one (`process::look_for`, only retrying the
  devices that were waiting), and otherwise opens the graph, `start`s it, waits
  for `Peer::settled`, saves, and stops the network gracefully. **It never makes
  a graph** (`NoGraph`), for the reason `first_run` exists. **A session a run
  started is `lend`ed, not `hold`ed**: if a window takes it while the run is
  going (`take_for`), `release(dir)` leaves it to the window, so the run never
  closes a network the window is using. `sync_in` runs `sync_once` for every
  graph in the data directory at once (`Library::all`, `all_of`), and **opening
  any graph, here or at startup (`open_rest`) or on a switch, is done behind
  `process::opening`** after looking for it live, since a graph's file lock and
  endpoint can each be held once. `process.rs` keeps the one shown and the
  others (`shelve`, `lend`): `take_for` makes a graph that is kept the one shown. `start` is `begin` without holding; tests give
  `sync_with` a start that does nothing, so none of them uses the network, and
  the real network path is the app's own, run by `begin`. They share the
  process's held session, so they take `process::TESTING` first.
- **Background sync on Android is `plugins/background-sync` (Kotlin) and
  `android.rs` (the JNI calls it makes)**, with the logic in `background.rs`
  (`docs/Background sync.md` has the whole). **The Kotlin and the Rust name each
  other**: `Java_uk_co_aylett_quiddity_sync_Native_*` is the Kotlin package and
  its `Native` object, and the outcome numbers are in both `Native.kt` and
  `Outcome::code` (a test pins them). **`android.rs` is the only module that
  allows `unsafe_code`**: this crate keeps its own copy of the workspace's lint
  tables to say so, and **they must be kept in step** with the root
  `Cargo.toml`'s. It is compiled by the tests on every platform but can't be
  run, so it stays a shim. (CI's mutation run covers the default members, which
  leave this crate out.) **A run with no
  window must not install iroh's JNI context** (the window's own glue would
  then panic on installing it again). The `android` CI job compiles all of this
  and runs the Kotlin's tests; **nothing has run it on a device**. **The Kotlin
  never calls `Native` except through `Sync.backend`** (`NativeBackend`), so a
  test can replace it with `FakeBackend`; put a decision in `SyncPolicy` or
  `HoldWatcher`, which have no Android in them, before putting it in a class
  that extends one. Robolectric supports up to JDK 21, which is why the job
  isn't on the release's. The tests' coverage is what SonarCloud has for the
  Kotlin (`createDebugUnitTestCoverageReport`, read by the `sonarcloud` job).
  **The plugin's dependencies are not locked**: there is no `gradle.lockfile`,
  as Renovate doesn't keep one current. Each plugin's `build.gradle.kts` makes a
  resolution that couldn't be repeated fail the build
  (`failOnNonReproducibleResolution()`), and a version conflict too on the
  configurations that only declare or only publish (`failOnVersionConflict()`).
  The classpaths keep highest-wins: AGP, Kotlin and the test libraries disagree
  about too many transitive versions to pin by hand.
  Sonar's rule that asks for locking is switched off.
  **Robolectric's `android-all` jars are fetched by Gradle, not by Robolectric**
  (`plugins/robolectric.gradle.kts`, applied by each plugin), because its own
  downloader is rate-limited by Maven Central and isn't cached. Gradle takes
  them from Google's copy of Central, since Central rate-limits CI's runners
  too and Gradle's cache of them is often evicted. Add the SDK to
  the script's list when a test asks for another one (and the newest one
  Robolectric has, which every test loads, when Robolectric moves on), and take the version
  suffix from `DefaultSdkProvider` when Robolectric moves on (it is `i7` for
  4.14.1, not the `i4` in Robolectric's own blog post).
- **The back plugin (`plugins/back`, Kotlin) replaces Tauri's own `app` plugin
  each time Android makes the activity again.** Tauri makes its plugins once a
  process and its `AppPlugin` registers for back with the first activity only,
  so without this the gesture leaves the app in any later one. It relies on
  `PluginManager.load` taking a name again and on `onWebViewCreated` loading
  what isn't loaded yet: check both when Tauri is updated, and delete the plugin
  once tauri-apps/tauri#16855 or its like is released. Any other plugin that
  holds its activity has the same trouble.
- **The connectivity plugin (`plugins/connectivity`, Kotlin) tells the network
  when Android's default network changes** (`docs/Background.md`), through
  `Native.networkChanged`, which `android.rs` exports as
  `Java_uk_co_aylett_quiddity_connectivity_Native_networkChanged` and which does
  what the `network_changed` command does without the page
  (`process::network_changed`: the endpoint's `network_change` and
  `Peer::retry_now`). **Its watch belongs to the process, not the activity**
  (`Connectivity.start` is once; nothing stops it): the network outlives the
  activity, so the watching must. **The decision is `ChangeFilter`**, which has
  no Android in it and is tested on its own (it compiles and runs under plain
  `kotlinc` and JUnit); `NetworkWatcher` only turns the system's callbacks into
  its plain values, and a test calls the callback by hand. The same rules as the
  other plugin apply: the Kotlin never calls `Native` except through
  `Connectivity.backend`, and the plugin's dependencies are not locked (above).
  **Android 17 refuses the local network until the user allows it**, so
  `local_network.rs` has `start_network` bind without mDNS (`LocalLookup::Left`)
  and adds it to the endpoints that are up when the plugin, or `SyncWorker`
  through `syncOnce`, says they may. The plugin's `localNetwork` command tells
  the library as it answers, which is how a change made in the system's settings
  is heard (`network_changed` asks it). Tauri's `denied` means it won't ask again.
  **The multicast lock follows mDNS**: `local_network.rs` calls
  `multicast::up` and `down` as an endpoint starts looking and goes, counting them (two
  can overlap while a graph is switched, and the lock goes with the last), which on Android calls
  `Native.setMulticast` through JNI (`android::set_multicast`) and so
  `Connectivity.setMulticast`. A thread the library made can't look a class up
  by name, so `android::attach` (called by `Connectivity.start`) keeps the JVM
  and a global reference to `Native`; it also pushes the state remembered in
  `multicast.rs`, since the endpoint may be up before the plugin. The Kotlin
  **Lock order: the library's `LISTENING` lock, then Kotlin's `Connectivity`
  monitor, never the other way**: `multicast::up`/`down`/`replay` tell Kotlin
  while holding `LISTENING`, so `Connectivity.start` calls `attach` outside its
  monitor, or the two would wait for each other.
  tests' `ConnectivityRule` installs a fake backend, since `Native` needs the
  library. **A background run has no plugin**, so `SyncWorker` takes its own
  lock around `syncOnce`.
  **None of it has run on a device**, and the tests of the classes that use
  Android had not been run when this was written, only CI's `android` job runs
  them.
- **Changes from other devices reach the UI on a channel.**
  `subscribe_updates` takes a `Channel` and sends raw bytes: the graph's
  updates since what the UI is known to have (`Session::ui_updates`). That
  version is the snapshot's, then everything pushed, then everything sent. A
  UI that asks for the snapshot again has started over, so it replaces the
  version. Saving records the device in the graph, so each push is followed by
  a small update of just that record.
- **A page's subscriptions replace the last page's** (`running::replace`): `subscribe_updates` and `subscribe_status` each keep one task, and a new one stops the old. A reloaded webview leaves its channels behind, and `Channel::send` goes on succeeding for them (the console says `Couldn't find callback id`), so a task can't tell its page has gone. The old page's updates task would take what other devices changed, mark it as the UI's (`Session::ui_updates` has one version for all), and send it nowhere.
- **A push that can't be saved is still sent on** (`Session::apply`): the graph in memory has it, so other devices hear it, and the page gets the error and retries, which saves it. It is also in the network log.
- **Each push saves the updates since the last**, appended to the file's update
  log in one SQLite transaction; the snapshot is only rewritten when the log
  would pass half its size (see `crates/node/AGENTS.md`). The UI pushes a few hundred
  milliseconds after typing stops, and on the window being hidden.
- `session.rs` knows nothing about Tauri, so it is tested on its own.
- **Graphs are directories under `graphs/` in the app's data directory**
  (`library.rs`, which knows nothing of Tauri), and `current-graph` names the
  one to open at startup. The graph from before there could be several
  (`graph/`) is renamed to `graphs/Quiddity`. **Switching opens the new graph
  first**, so one that won't open changes nothing, then saves the old one and
  **shelves** it (`process::shelve`): `Running::shelve` aborts what was the
  page's (the UI's subscriptions) and hands the network (its stop signal, task
  and endpoint slot) to a `Running` of its own, which goes on in the
  background with the `Session`, and the new `Session` goes in the same managed
  state. Switching back finds the graph on the shelf (`process::unshelve`) and
  `Running::adopt`s its network, since a graph's file lock and endpoint can
  each be held only once, so it must never be opened a second time. **Anything
  that looks for "the live session" must look at `process::everyone()`**, not
  only at the one shown (`look_for`, `network_changed`, `outstanding` and
  leaving's save do). **Per-session state is in `Running`**, and is either the
  page's (aborted by `shelve`) or the network's (moved by it): a new kind
  needs to be put in one of them. The UI reloads afterwards. What runs beside
  the graph shown only is a companion, not in `Running`.
- **`QUIDDITY_GRAPH`** names a graph made by `quiddity-node` (a directory, or its
  `.quiddity` file) to work on instead of the graphs in the data directory. It
  is then the only graph: the commands that make or open another refuse.
- **The device's key is in the app's config directory**, not the graph's
  (`QUIDDITY_CONFIG_DIR` overrides it). Two instances on one machine that
  should be two devices need their graphs apart, which gives each its own
  salt and so its own device ID even if the key is shared; they may share the
  key.
- **The window's background follows the system theme** (`appearance.rs`):
  the page's own ground, so a dark window doesn't open with a flash of white,
  repainted on `ThemeChanged`. The two colours are `--surface` in
  `apps/ui/app/globals.css`, and a test reads the stylesheet and fails if they
  drift. On macOS the title bar is drawn over the page (`titleBarStyle: "Overlay"` in `tauri.conf.json`, which other platforms ignore): the UI keeps the top clear and drags the window by a strip of its own, which is why `capabilities/default.json` allows `core:window:allow-start-dragging` and `-toggle-maximize`. **That overlay was written on Linux and not run on a Mac.** Elsewhere the title bar is the system's. Its text is the UI's, through `core:window:allow-set-title` (see `apps/ui`).
- **The macOS menu bar** (`menu.rs`) is Tauri's default with Delete Entity
  added to File, a Go menu after it, and the app menu's About replaced by one
  that emits `about`, which the UI turns into going to `/about/` (the system's
  panel can't hold the licences), and a Preferences… (Cmd-,) after it that emits
  `preferences`, which the UI turns into going to `/settings/` (its own ID, not
  the Go menu's `go:/settings/`, since an ID must name one item). If the first item isn't an About, it is left
  alone. It only emits the item's ID on the
  `menu` event; the UI does the work, since it knows what is open. Delete
  Entity has no shortcut on purpose: Cmd-Backspace is "delete to the start of
  the line" in a block. The File menu is found by its title, as Tauri gives it
  no ID, and made if it isn't there. **The menu code is macOS-only and was
  type-checked on Linux with the cfg lifted, not run**; a test holds the Go
  menu's paths to `entrypoints` in `apps/ui/lib/nav.ts`.
- **Every icon is made from the SVGs in `src-tauri/icons/source`** by
  `mise run icons` (`scripts/icons.sh`): don't edit the generated PNGs, ICNS
  and ICO by hand. **The Q's ring, not the whole glyph, is centred** in the
  square and in the Android foreground, so a circular mask shows a ring in the
  middle; `apps/ui/e2e/icon.spec.ts` measures the sources and the generated
  launcher icons. Tauri composes the older Android icons from the layers with
  the ring off to one side, so the script takes those from the master alone.
  `apps/ui/app/icon.svg` is a copy of `icon.svg`, for the page's favicon.
- **A new command needs two more lines.** `build.rs` declares the app's commands (an app manifest), so that Tauri checks each call against the capabilities instead of leaving them open to every window. A capability grants commands to a window, not to individual scripts: anything running in the main window can call what it grants, so the CSP is what keeps foreign script out. Add the command to `COMMANDS` there and `allow-<name-with-dashes>` to `capabilities/default.json`, or the UI's call is refused. The CSP in `tauri.conf.json` allows only the app's own scripts (plus `wasm-unsafe-eval` for the core), `blob:`/`data:` images and the IPC; widening it needs a reason. Its `connect-src` has `'self'` for the WASM and `licenses.json` fetches, and `style-src` has `'unsafe-inline'` because CodeMirror inserts `<style>` elements at runtime (no nonce is wired up). Neither has been tried in a built WebView.
- **Permissions are in `capabilities/default.json`.** The opener plugin lets the
  UI open `http(s)` and `mailto` links in the system's browser; without it
  following one would replace the UI with the page.
- **The macOS icon has its shape baked in.** iOS rounds an icon itself, but
  macOS draws an `.icns` as it is, so `icon.icns` comes from
  `source/icon-macos.svg` (Apple's 824px squircle on the 1024px canvas, with a
  shadow) and not from the plain master. `scripts/icons.sh` replaces the one
  Tauri made from the master with it, so don't copy the `.icns` from a bare
  `tauri icon` run.
- **`plugins/contacts` is the phone's contacts** (a Tauri plugin with an Android
  library: see its `AGENTS.md`). It is a workspace member like the app. Off
  Android `status` says contacts aren't available, and every other call fails
  with `Unavailable`.
- **Don't run `cargo generate-lockfile`** here: it re-resolves everything.
  Let cargo add only what a new dependency needs.

## Trying it for real

A debug build loads the dev server unless the frontend is embedded:

```sh
pnpm ui build
cargo build --features tauri/custom-protocol      # in src-tauri
```

There is no display in a sandbox. `xvfb-run` with
`WEBKIT_DISABLE_COMPOSITING_MODE=1` runs the window, `xdotool` clicks and
types in it, and `import -window root` takes a screenshot. Check a saved edit
with `quiddity-node -g <graph> export <dir>` once the app has exited. The
`target` directory is large; `cargo mutants` copies the tree, so delete it
first.
