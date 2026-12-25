type:: crate

- Tauri's official plugin for running one copy of an app at a time: a second finds the first through D-Bus on Linux, a socket on macOS or a mutex on Windows, tells it, and ends. https://v2.tauri.app/plugin/single-instance/
- [[The shell]] uses it on the desktop, where the first copy brings its window forward.
