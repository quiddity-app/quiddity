fn main() {
    // No commands: the plugin is Kotlin, and the page talks to Tauri's own.
    tauri_plugin::Builder::new(&[])
        .android_path("android")
        .build();
}
