// Keeps Gradle from running cargo while it builds Tauri's Android library.
//
// That library's project, `:tauri-android`, is a folder of the `tauri` crate,
// so what Gradle makes of it is written into the crate. Each Tauri plugin's
// build script copies that folder and names every file in it as an input, so
// a crate compiled meanwhile has its inputs change under it, and mbx fails the
// build ("build-script inputs changed during compilation").
//
// Gradle can't tell that they share the folder, so here they share a service
// that one task uses at a time. Every other task still runs in parallel.
//
// An init script, because the Tauri CLI generates the project it is about, and
// it isn't kept. Copy it into `~/.gradle/init.d` before building.

abstract class TauriCrateFolder : BuildService<BuildServiceParameters.None>

val crateFolder = gradle.sharedServices.registerIfAbsent("tauriCrateFolder", TauriCrateFolder::class) {
    maxParallelUsages = 1
}

allprojects {
    when (path) {
        ":tauri-android" -> tasks.configureEach { usesService(crateFolder) }
        ":app" -> tasks.matching { it.name.startsWith("rustBuild") }.configureEach { usesService(crateFolder) }
    }
}

// Tauri could rename either, which would bring the failure back now and then
// and say nothing. `buildSrc` is a build of its own, with neither.
if (gradle.parent == null) {
    gradle.projectsEvaluated {
        check(rootProject.findProject(":tauri-android") != null) {
            "there is no :tauri-android project for tauri-android.init.gradle.kts to keep apart"
        }
        check(rootProject.project(":app").tasks.names.any { it.startsWith("rustBuild") }) {
            ":app has no rustBuild task for tauri-android.init.gradle.kts to keep apart"
        }
    }
}
