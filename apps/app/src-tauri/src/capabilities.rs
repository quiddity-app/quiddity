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
    /// The history this device holds is shown, and what each change in it did.
    /// The UI's own replica answers, but a published site has one too and isn't
    /// offered it.
    AuditLog,
    /// What a commit changed can be read after compaction.
    CommitContents,
    /// A device the others have left behind can start again from their graph
    /// and keep its edits.
    Rejoin,
    /// The app can replace itself with a newer version.
    Updates,
    /// The app can serve the graph to an assistant.
    McpServer,
    /// The system has contacts, which a graph's can be kept in.
    Contacts,
}

/// What can be done here. A phone's app store updates the app, and a phone is
/// not a place to serve an assistant from.
#[tauri::command]
pub fn capabilities() -> Vec<Capability> {
    use Capability::{
        AuditLog, CommitContents, Contacts, Files, McpServer, Pairing, Rejoin, Updates,
    };

    let mut offered = vec![Pairing, Files, AuditLog, CommitContents, Rejoin];
    if cfg!(desktop) {
        offered.extend([Updates, McpServer]);
    }
    if cfg!(target_os = "android") {
        offered.push(Contacts);
    }
    offered
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In the words the UI knows them by.
    #[cfg(desktop)]
    #[test]
    fn the_desktop_app_offers_everything_but_contacts() {
        let json = serde_json::to_string(&capabilities()).unwrap();
        assert_eq!(
            json,
            r#"["pairing","files","audit-log","commit-contents","rejoin","updates","mcp-server"]"#
        );
    }
}
