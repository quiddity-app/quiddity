//! What this app can do, which the UI asks once, when it starts.
//!
//! The UI is built once and runs in the desktop app, on a phone and in a
//! browser, so it offers what is named here and nothing else. What a feature
//! needs of the platform is decided here and not in each feature.

use serde::Serialize;

/// Something that is offered in some places the UI runs and not in others. The
/// UI has the same list, in `apps/ui/lib/capabilities.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// This is a device, with an ID, that can let others in.
    Pairing,
    /// The bytes of files are kept, and can be read back.
    Files,
    /// What a commit changed can be read after compaction.
    CommitContents,
    /// The app can replace itself with a newer version.
    Updates,
    /// The app can serve the graph to an assistant.
    McpServer,
}

/// What can be done here. A phone's app store updates the app, and a phone is
/// not a place to serve an assistant from.
#[tauri::command]
pub fn capabilities() -> Vec<Capability> {
    use Capability::{CommitContents, Files, McpServer, Pairing, Updates};

    let mut offered = vec![Pairing, Files, CommitContents];
    if cfg!(desktop) {
        offered.extend([Updates, McpServer]);
    }
    offered
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In the words the UI knows them by.
    #[cfg(desktop)]
    #[test]
    fn the_desktop_app_offers_everything() {
        let json = serde_json::to_string(&capabilities()).unwrap();
        assert_eq!(
            json,
            r#"["pairing","files","commit-contents","updates","mcp-server"]"#
        );
    }
}
