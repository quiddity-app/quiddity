//! One copy of the app at a time.
//!
//! Only one process may have a graph open, and a second copy of the app used to
//! find that out once it had a window, which then said that the graph was open
//! elsewhere. Now it ends as it starts, and the copy that is running comes
//! forward.

use tauri::{Manager as _, plugin::TauriPlugin};
use tracing::warn;

/// What gives a copy of the app a graph or a key of its own.
const ITS_OWN: [&str; 2] = ["QUIDDITY_GRAPH", "QUIDDITY_CONFIG_DIR"];

/// Whether this copy of the app would open what any other would. One that has
/// been told of another graph, or another device's key, is started on purpose
/// beside the first, as when trying sync between two on one machine.
pub fn is_ordinary(is_set: impl Fn(&str) -> bool) -> bool {
    !ITS_OWN.into_iter().any(is_set)
}

/// Ends the process if the app is running already, and otherwise listens for
/// another being started. It has to be the first plugin, so that nothing has
/// begun in a process that is about to end.
pub fn only_one() -> TauriPlugin<tauri::Wry> {
    tauri_plugin_single_instance::init(|app, _, _| come_forward(app))
}

/// Brings the window to the front, for someone who has started the app again.
fn come_forward(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    // `set_focus` alone leaves a minimised window where it is.
    let shown = (window.unminimize())
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus());
    if let Err(e) = shown {
        warn!(error = %e, "can't bring the window forward");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_with_a_graph_or_a_key_of_its_own_may_run_beside_another() {
        assert!(is_ordinary(|_| false));
        assert!(is_ordinary(|name| name == "QUIDDITY_LOG"));
        assert!(!is_ordinary(|name| name == "QUIDDITY_GRAPH"));
        assert!(!is_ordinary(|name| name == "QUIDDITY_CONFIG_DIR"));
    }
}
