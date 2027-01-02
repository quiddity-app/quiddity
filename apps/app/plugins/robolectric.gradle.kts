// Fetches the Android jars Robolectric runs the tests against, through Gradle.
//
// Left to itself Robolectric downloads each one from Maven Central when a test
// first needs it, with its own HTTP client: nothing Gradle caches, retries or
// proxies applies, and a rate limit fails the tests with an `IOException` out
// of `MavenArtifactFetcher`. Resolved here they are ordinary dependencies, so
// they are cached with the rest of Gradle's downloads, and `sync...` puts them
// in one directory that Robolectric reads instead of downloading
// (`robolectric.dependency.dir`; it then never downloads, and a jar that isn't
// there fails the test with "Path is not a file").
//
// They come from Google's copy of Maven Central, with Central itself behind it
// for a jar the copy hasn't got yet. CI's runners share addresses that Central
// answers with "429 Too Many Requests", and Gradle's cache can't be relied on
// to spare the download: the repository's other caches push it out.
//
// Applied by each plugin's `build.gradle.kts`:
//
//     apply(from = "../../robolectric.gradle.kts")

// One for each SDK a test asks for with `@Config(sdk = ...)`, named as
// Robolectric names it: the Android release, Robolectric's build of it, and
// the version of the instrumentation, which is the part to take from
// `DefaultSdkProvider` in the Robolectric jar when Robolectric is updated.
// A test for an SDK that isn't here fails at once, and says which jar.
val androidAllBySdk = mapOf(
    35 to "15-robolectric-12650502-i7", // loaded for every test, whatever its SDK: the newest Robolectric has, and `compileSdk` is newer
    34 to "14-robolectric-10818077-i7", // nearly every test
    28 to "9-robolectric-4913185-2-i7", // the test of Android 9 without a service type
)

// Exclusive, so that the repositories the generated project declares are never
// asked for these, whatever order they come in.
repositories.exclusiveContent {
    forRepositories(
        repositories.maven {
            name = "googleMavenCentralMirror"
            url = uri("https://maven-central.storage-download.googleapis.com/maven2/")
        },
        repositories.mavenCentral(),
    )
    filter { includeModule("org.robolectric", "android-all-instrumented") }
}

// Each in a configuration of its own: they are versions of one module, so
// resolved together Gradle would keep the newest and drop the rest.
val androidAll = androidAllBySdk.map { (sdk, version) ->
    configurations.create("androidAll$sdk") {
        description = "The android-all jar Robolectric loads for SDK $sdk."
        isCanBeConsumed = false
        isCanBeResolved = true
    }.also { dependencies.add(it.name, "org.robolectric:android-all-instrumented:$version") }
}

val androidAllDir = layout.buildDirectory.dir("robolectric-android-all")

val syncAndroidAll by tasks.registering(Sync::class) {
    description = "Gathers the android-all jars Robolectric loads into one directory."
    androidAll.forEach { from(it) }
    into(androidAllDir)
}

tasks.withType<Test>().configureEach {
    dependsOn(syncAndroidAll)
    systemProperty("robolectric.dependency.dir", androidAllDir.get().asFile.path)
}
