//! Saving a graph shortly after it changes.

use std::collections::HashSet;
use std::time::Duration;

use quiddity_core::AvailabilityTier;
use quiddity_node::events::Level;
use quiddity_node::keyring::Keyring;
use quiddity_node::store::Store;
use quiddity_node::{Allowed, Peer, save_on_change};

#[tokio::test]
async fn a_change_is_saved_until_the_task_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), Keyring::new(dir.path()));
    let graph = store.init(false).unwrap();
    let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "device");
    let saver = save_on_change(peer.clone(), store.clone());

    peer.graph().create_block(None, None, "Saved").unwrap();
    peer.graph().commit();
    peer.changed();

    let saved = async {
        while !store
            .load()
            .unwrap()
            .version()
            .includes(&peer.graph().version())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), saved)
        .await
        .expect("the change was never saved");

    // Stopping it lets go of the peer, which the app relies on when it
    // switches graphs: nothing else is left holding the graph's files.
    saver.abort();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !saver.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the task was not stopped");
}

/// A device says which tier it is in, once it is listed, and what it said is
/// saved with the graph.
#[tokio::test]
async fn the_tier_is_saved_with_the_device() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), Keyring::new(dir.path()));
    let me = store.key().unwrap().public().to_string();
    let peer = Peer::new(
        store.init(false).unwrap(),
        Allowed::Only(HashSet::new()),
        &me,
    );
    peer.set_tier(AvailabilityTier::Mains);
    let saver = save_on_change(peer.clone(), store.clone());

    peer.graph().create_block(None, None, "Saved").unwrap();
    peer.graph().commit();
    peer.changed();

    let saved = async {
        while !store
            .load()
            .unwrap()
            .devices()
            .iter()
            .any(|d| d.id == me && d.tier == Some(AvailabilityTier::Mains))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), saved)
        .await
        .expect("the tier was never saved");
    saver.abort();
}

#[tokio::test]
async fn a_save_that_fails_is_in_the_network_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), Keyring::new(dir.path()));
    let graph = store.init(false).unwrap();
    let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "device");
    let saver = save_on_change(peer.clone(), store.clone());

    // Take the file's place with a directory, which SQLite can't open.
    let file = dir.path().join("graph.quiddity");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();

    peer.graph().create_block(None, None, "Lost").unwrap();
    peer.graph().commit();
    peer.changed();

    let recorded = async {
        loop {
            if let Some(event) = peer
                .events()
                .into_iter()
                .find(|event| event.message.starts_with("saving failed"))
            {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let event = tokio::time::timeout(Duration::from_secs(10), recorded)
        .await
        .expect("the failure was never recorded");
    assert_eq!(event.level, Level::Problem);
    // The cloud's state says so too: the connection is no evidence of a save.
    assert!(peer.sync_details().save_problem.is_some());
    saver.abort();
}

#[test]
fn watchers_hear_when_saving_starts_or_stops_failing_and_only_then() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), Keyring::new(dir.path()));
    let peer = Peer::new(
        store.init(false).unwrap(),
        Allowed::Only(HashSet::new()),
        "device",
    );
    let mut status = peer.subscribe_status();
    status.mark_unchanged();

    peer.set_save_problem(Some("disk full".to_owned()));
    assert!(status.has_changed().unwrap());
    assert_eq!(
        peer.sync_details().save_problem.as_deref(),
        Some("disk full")
    );

    // The same trouble again is nothing new to say.
    status.mark_unchanged();
    peer.set_save_problem(Some("disk full".to_owned()));
    assert!(!status.has_changed().unwrap());

    peer.set_save_problem(None);
    assert!(status.has_changed().unwrap());
    assert_eq!(peer.sync_details().save_problem, None);
}
