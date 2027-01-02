- Publish a GitHub release with a tag such as `v1.2.3` and `.github/workflows/release.yml` builds everything for that tag, attaches it to the release, attests it and signs the manifest [[packslip]] reads. Nothing is built until the release is published, and a draft does nothing.
- Making one
	- Tag the commit `vX.Y.Z` (or `vX.Y.Z-rc.1`; the `v` is optional) and publish a release from it. The tag must be a semantic version: the workflow stops at once if it isn't, since packslip reads the version from the tag and consumers don't list a release whose tag it can't read.
	- Re-run the workflow from the Actions tab if a job fails. Files are attached with `--clobber`, so a second run replaces the first's.
- What you get
	- The desktop app ([[The shell]]) named for the version, for Linux, macOS and Windows on x64 and arm64: `.deb`, `.rpm` and `.AppImage`, `.dmg`, and an `.msi` and a `-setup.exe`. And the Android APKs, below.
	- An Android APK for each ABI, and one with them all, which is about four times the size:
	  | File | Android's name for the ABI |
	  | --- | --- |
	  | `quiddity-1.2.3-android-aarch64.apk` | `arm64-v8a`: nearly every phone |
	  | `quiddity-1.2.3-android-armv7.apk` | `armeabi-v7a`: older 32-bit phones |
	  | `quiddity-1.2.3-android-x86_64.apk` | `x86_64`: emulators and some Chromebooks |
	  | `quiddity-1.2.3-android-i686.apk` | `x86`: old emulators |
	  | `quiddity-1.2.3-android.apk` | All of them |
	- `quiddity-node-1.2.3-<target>.tar.gz` for Linux and macOS and `.zip` for Windows, with the executable at the root of each.
	- The same for Alpine: `quiddity-node-1.2.3-x86_64-unknown-linux-musl.tar.gz` and `…-aarch64-unknown-linux-musl.tar.gz`, statically linked, for images such as the Home Assistant app that can't run the glibc build. They are attested like the rest and are in the packslip manifest, as `libc: musl`, so that the Home Assistant app can verify what it downloads against the signed bundle without a token.
	- `packslip.sigstore.json`, the signed manifest.
- Version numbers
	- The tag without its `v` is the version everywhere. `scripts/set-version.sh` writes it into the workspace and the shell's `Cargo.toml` and runs `cargo update --workspace` in both, so the lock files change only in those versions and `--locked` still holds. `quiddity-node --version` therefore says what was released. The checked-in `0.1.0` is a placeholder.
	- The apps get it from `--config`, so `tauri.conf.json` still says `0.1.0`.
	- The Windows `.msi` takes X.Y.Z without any pre-release part, since WiX allows neither, and stops at 255 in the major and minor. Android's version code is major × 1,000,000 + minor × 1,000 + patch, and is the same in every APK of a release, so that a phone can move between the universal APK and its own ABI's without Android calling it a downgrade. The workflow refuses a tag that doesn't fit either.
- Attestations and metadata
	- Every file is given SLSA build provenance with `actions/attest`, so `gh attestation verify <file> --repo quiddity-app/quiddity` works on any of them.
	- The `packslip` job downloads the node's archives and the APKs from the release, so what it signs is what was published, and signs a manifest of their digests with the workflow's identity through Sigstore. There is no key to keep. It runs with only `contents: read`; a later job, with `contents: write`, uploads `packslip.sigstore.json`.
	- Consumers hold each release to the workflow that signed the first one they saw, so every release must come from `release.yml`. Renaming or moving it would look like a change of signer.
	- The node (its glibc and musl archives) and the APKs are in the manifest. The desktop installers are not: packslip installs archives of binaries, and never picks an installer such as `.deb`, `.dmg` or `.msi`.
	- The APKs are there for a client that installs them. Their `format` is `apk`, which isn't one packslip's specification names, so a client that doesn't handle it passes them over. Each says its architecture, and the universal one says only `android`, so a client that follows packslip's rules takes the phone's own APK and falls back to the universal one.
	- The job writes a `release.toml` for the APKs, because the action's inputs can't say that they don't contain `quiddity-node`, nor that the universal one runs on any architecture.
- Almost no caches
	- Nothing in the workflow restores a cache, not Rust's, and not the one `setup-node` would make for pnpm: a release builds from clean, so that a poisoned cache entry can't reach the published files. Releases are slower than CI for it.
	- The one exception is the Android build's downloaded Gradle dependencies (`caches/modules-2`), restored read-only from what `main`'s CI saved, because Maven Central rate-limits a build that fetches them all ([[Testing]]). Nothing is saved from a release, and none of Gradle's own output (compiled build scripts, transformed jars, the build cache) is restored.
	- **Those files are not checked against anything.** The plugins' dependency versions are not locked, nor are their checksums held in a `verification-metadata.xml`: a poisoned entry in `main`'s cache would be used as it stands. What is trusted is that only `main`'s CI writes it, and pull requests only read. This was accepted for the rate limits; Gradle's dependency verification is what would close it.
	- zizmor's `cache-poisoning` check only accepts `cache-disabled: true`, so the step carries an inline ignore, with the reason beside it. [[arbitre]]'s check was not run against this one when it was written.
- How it is built
	- The UI is built once, in the first job, and every app embeds it; the platform jobs skip `beforeBuildCommand`.
	- The musl nodes are built on their own job, natively on an x64 and an arm64 runner with `musl-tools`, and checked to be static and to report the release's version.
	- Each desktop platform is a matrix entry that builds the node and then the app. The Linux and Windows arm64 builds run natively on GitHub's arm64 runners (free for public repositories only). Both macOS builds run on one Apple silicon runner, and x64 is cross-compiled.
	- Linux is built in a Debian 12 container, on x64 and arm64, so that Debian 12 is the oldest system it needs: a binary wants the C library of whatever it was linked against, and the AppImage carries the build system's GTK and WebKitGTK, which want it too. `scripts/glibc-floor.mjs` then fails the build if anything bundled, or the node, needs a newer glibc or libstdc++. 0.2.0-alpha.1 and earlier were built on the runner itself: their AppImages don't start on Debian 12, and their `.deb` warns that it has no `GLIBC_2.39`.
	- The container also settles which processors the Linux builds run on. GitHub's Ubuntu 26.04 runner compiles C for x86-64-v3, which is about 2013 and later, so SQLite and the TLS library died with an illegal instruction on anything older: 0.1.0 and 0.2.0-alpha.1 do. Debian's compiler targets every x86-64 processor, so the musl nodes are built in the same image, and `scripts/cpu-baseline.mjs` fails the build if SQLite comes out using newer instructions.
	- The Android job runs `tauri android init`, then `tauri icon` to give the generated project our [launcher icons]([[App icon]]), and builds the unsigned release APKs. Tauri makes either the universal APK or the split ones in a run, so it runs twice, the universal one first.
	- The jobs use the plain setup actions that the [Pages workflow]([[Publishing]]) does, not mise and [[mbx]], so they don't depend on either supporting every runner.
- [[Updates]]
	- The release also makes what the apps' updater needs: a signed update bundle per platform and `latest.json`, which names them. The release fails without the update signing key.
	- A pre-release (`v1.2.3-rc.1`, `v0.1.0-alpha.8`) is for the **[Unstable]([[Release channels]])** channel only, since GitHub's "latest", which Stable reads, skips it. After attaching the files the `assets` job copies `latest.json` to a release tagged `unstable`, which it makes the first time, if this is the newest release. Leave that release alone: it has nothing to download.
- Signing
	- The Android APKs must all be signed with the real key, from the secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS`. A release fails without them: a throwaway key would make the release impossible to update in place.
	- The builds are unsigned. One job, `sign`, signs the update bundles and the APKs, and is the only job that runs in the `release` environment, where the private keys are kept: `TAURI_SIGNING_PRIVATE_KEY` (and its password), `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS`. So nothing else can read them, and the environment's protection rules, required reviewers say, ask for one approval however many builds there are. The environment must allow the release's tag (`v*`) to deploy to it.
	- `UPDATER_PUBKEY` is not in the environment but a plain repository variable, because the builds embed it and they don't run there. It is a public key.
	- The macOS and Windows installers are not signed or notarised. Those need an Apple developer account and a code-signing certificate, which the repository has none of. If they're added, sign before the `assets` job: packslip records digests, and any later change to a file fails verification.
