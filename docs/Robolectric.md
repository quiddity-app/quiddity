type:: library

- Runs Android code in unit tests on the JVM, without an emulator. https://robolectric.org
- The Kotlin plugins' tests use it, and the `android-all` jars it loads are fetched through [[Gradle]] rather than by its own downloader (`plugins/robolectric.gradle.kts`), from Google's copy of Maven Central. [[Background sync]] [[Testing]]
