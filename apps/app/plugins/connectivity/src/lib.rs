//! Connectivity changes on Android. The plugin is its Kotlin (`android/`): this
//! only registers it, so that Tauri starts it with the activity and the Gradle
//! project is built in. Elsewhere it does nothing, since iroh sees the network
//! change for itself on the other systems.
//!
//! What it does and why is `docs/Background.md`.

use tauri::Runtime;
use tauri::plugin::{Builder, TauriPlugin};

/// The Kotlin package, which is also what the JNI name in the app's
/// `android.rs` spells out.
#[cfg(target_os = "android")]
const PACKAGE: &str = "uk.co.aylett.quiddity.connectivity";

/// The plugin, for `tauri::Builder::plugin`.
#[must_use]
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("connectivity")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            _api.register_android_plugin(PACKAGE, "ConnectivityPlugin")?;
            Ok(())
        })
        .build()
}
