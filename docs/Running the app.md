alias:: [IntelliJ, Android Studio]

- `mise run app` builds and launches the desktop app, from a clean checkout. `mise tasks` lists the rest.
- What it takes
	- `scripts/doctor.sh` checks what mise cannot install: Rust, Node and pnpm, the `wasm32-unknown-unknown` target, a `wasm-bindgen` CLI of exactly the version `crates/wasm` pins, and on Linux the system libraries Tauri needs. It is the first step of the tasks that need them.
	- `pnpm app dev` is what the task runs. It builds the WASM for [[the UI]], starts `next dev` and opens the shell on it.
- Other tasks
	- `mise run check` runs what CI does apart from fuzzing and mutation [[testing]].
	- `mise run docs` builds [this site]([[Publishing]]).
	- The tasks are defined in `mise.toml`, and are kept in step with CI when either changes.
- Android
	- `mise run android` generates the project (`apps/app/src-tauri/gen/android`, which isn't committed, because it holds nothing of ours but the launcher icons `tauri icon` writes into it) and runs the app on a connected device or an emulator.
	- `mise run android:project` generates the project without running anything, for an IDE. In [IntelliJ](https://www.jetbrains.com/idea/) or [Android Studio](https://developer.android.com/studio), which is built on it, open `apps/app/src-tauri/gen/android` as a [[Gradle]] project: the four Kotlin plugins (`plugins/back`, `plugins/background-sync`, `plugins/connectivity` and `plugins/contacts`) and their tests are modules of it. Nothing else opens them, because their `build.gradle.kts` files take the Android and Kotlin plugin versions from the generated project's root, which the Tauri CLI owns, so they aren't a project of their own. Regenerating can drop the IDE's settings for it.
	- The project needs one Android build before the IDE can sync it: Tauri writes `tauri.settings.gradle`, which lists the plugins, only when it builds for Android, and building a plugin for an Android target is also what copies the `tauri-android` library into its `.tauri` directory (a host `cargo build` does neither). `pnpm app tauri android build` does that without a device; `mise run android` builds and runs. This hasn't been tried through an IDE yet, so correct this page with what it needs.
	- IntelliJ doesn't bundle Android support: install JetBrains' Android and Android Design Tools plugins before editing the Kotlin plugins in it. Android Studio has them.
	- It needs the Android SDK and NDK (`NDK_HOME`), Java 17 or later and the four Android Rust targets: `aarch64-linux-android`, `armv7-linux-androideabi`, `i686-linux-android` and `x86_64-linux-android`. `scripts/doctor.sh` doesn't check them.
	- There is no iOS build and none is intended: it would need macOS and an Apple developer team and certificates, which nobody working on Quiddity has.
- Release builds keep the web inspector: Tauri's `devtools` feature is on in `apps/app/src-tauri/Cargo.toml`, so right-click and choose Inspect Element. On macOS that rests on a private WebKit API, which the App Store forbids; Quiddity isn't shipped there.
- Browser tests need Playwright's Chromium.
- `next dev` writes its own agent instructions into `AGENTS.md` when it notices an AI agent. `agentRules: false` in the Next config stops that, because the file is written by hand.
