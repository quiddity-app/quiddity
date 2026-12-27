//! The back gesture on Android, where the app's activity has been made again.
//! The plugin is its Kotlin (`android/`), which says what it is for: this only
//! registers it. What the gesture does is the page's (`apps/ui/lib/back.ts`).

use tauri::Runtime;
use tauri::plugin::{Builder, TauriPlugin};

#[cfg(target_os = "android")]
const PACKAGE: &str = "uk.co.aylett.quiddity.back";

/// The plugin, for `tauri::Builder::plugin`.
#[must_use]
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("back")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            _api.register_android_plugin(PACKAGE, "BackPlugin")?;
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use tauri::test::{mock_builder, mock_context, noop_assets};

    // Tauri refuses to build an app whose plugin fails to start.
    #[test]
    fn starts_where_there_is_no_activity_to_watch() {
        let app = mock_builder()
            .plugin(super::init())
            .build(mock_context(noop_assets()));
        assert!(app.is_ok(), "{:?}", app.err());
    }
}
