type:: library
alias:: [tauri-plugin-single-instance, tauri-plugin-store, tauri-plugin-updater]

- A framework for desktop and mobile apps with a Rust core and a web view for the interface. https://tauri.app
- [[The shell]] is a Tauri 2 app. It [was chosen]([[Design]]) so that networking, storage and indexing run natively on every platform.
- Quiddity uses these of Tauri's official plugins, each from the shell through its Rust API only: the UI isn't given their JavaScript commands.
	- [single-instance](https://v2.tauri.app/plugin/single-instance/) keeps one copy of the desktop app running: a second finds the first through D-Bus on Linux, a socket on macOS or a mutex on Windows, tells it, and ends, and the first brings its window forward.
	- [store](https://v2.tauri.app/plugin/store/) keeps this device's settings by key in a JSON file, such as which graph has the phone's contacts. The shell writes the file itself, aside and then renamed, as the plugin writes over the old one, which a failure partway would lose.
	- [updater](https://v2.tauri.app/plugin/updater/) updates the desktop app in place: it reads a JSON feed of releases, downloads the bundle for the platform, checks its minisign signature against a public key, and installs it.
