type:: crate

- Tauri's official plugin for keeping an app's own values, by key, in a JSON file. https://v2.tauri.app/plugin/store/
- [[The shell]] keeps this device's settings with it, such as which graph has the phone's [[Contacts]]. It uses the Rust API only: the UI isn't given the plugin's JavaScript commands. The shell writes the file itself, aside and then renamed, as the plugin writes over the old one, which a failure partway would lose.
