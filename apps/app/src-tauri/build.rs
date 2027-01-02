/// The commands the UI may call. Declaring them as an app manifest makes
/// Tauri check each call against the capabilities (`allow-<name>`), where
/// otherwise an app's own commands are open to every window. A capability
/// grants commands to a window, so a script running in the main window can
/// still call what it grants: the content security policy is what keeps
/// foreign script out.
/// Keep this in step with `invoke_handler` in `src/lib.rs`.
const COMMANDS: &[&str] = &[
    "capabilities",
    "startup_problem",
    "recover",
    "list_graphs",
    "switch_graph",
    "remove_graph",
    "restore_graph",
    "delete_removed_graph",
    "create_graph",
    "rejoin_graph",
    "first_run",
    "start_graph",
    "is_joining",
    "load_graph",
    "push_updates",
    "set_focus",
    "subscribe_updates",
    "subscribe_status",
    "subscribe_picked",
    "pick",
    "network_changed",
    "retry_refused",
    "local_network",
    "allow_local_network",
    "device_id",
    "allow_device",
    "accept_graph",
    "decline_graph",
    "put_blob",
    "get_blob",
    "lacking_blobs",
    "commit_changes",
    "set_entity_open",
    "contacts_status",
    "contacts_enable",
    "contacts_disable",
    "contacts_choose",
    "contacts_accept",
    "contacts_review",
    "flushed",
    "check_for_update",
    "install_update",
    "mcp_settings",
    "set_mcp_settings",
    "regenerate_mcp_key",
    "mcp_activity",
    "clear_mcp_activity",
    "round_trip",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to run the Tauri build script");
}
