type:: tool

- The build system for the Android side: the three Kotlin plugins are Gradle modules, and the [[Tauri]] CLI generates the Gradle project that includes them and runs the Rust build from it. https://gradle.org
- Quiddity resolves the plugins' dependencies, and fetches the [[Robolectric]] jars its tests need, through it. [[Background sync]] [[Running the app]] [[Testing]]
