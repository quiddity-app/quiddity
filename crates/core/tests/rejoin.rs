//! Starting again from the others' latest, keeping a stranded replica's
//! edits. How each kind of edit is replayed is tested in `rebase.rs`.
#![allow(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use quiddity_core::{BlockId, Changes, Error, Graph, NodeId, Version};

/// The others' replica and one that is about to be left behind, with a page
/// both have and a block under it the second has sent.
struct Away {
    others: Graph,
    device: Graph,
    page: BlockId,
}

fn away() -> Away {
    let others = Graph::new_as(NodeId::new(1));
    let page = others.create_block(None, None, "Page").unwrap();
    let device = Graph::from_snapshot(&others.snapshot().unwrap()).unwrap();
    device.set_node_id(NodeId::new(2)).unwrap();
    device.create_block(Some(page), None, "sent").unwrap();
    others
        .import(&device.updates_since(&others.version()).unwrap())
        .unwrap();
    Away {
        others,
        device,
        page,
    }
}

/// A fresh replica of `graph` with none of its history, as a blank device is
/// sent.
fn compacted(graph: &Graph) -> Graph {
    graph.commit();
    Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap()
}

fn texts(graph: &Graph, page: BlockId) -> Vec<String> {
    let mut texts: Vec<_> = graph
        .children(page)
        .into_iter()
        .map(|b| graph.text(b).unwrap())
        .collect();
    texts.sort();
    texts
}

/// What the device had already sent is there once, what it hadn't is made
/// again, and what the others did meanwhile stays.
#[test]
fn a_stranded_replica_keeps_what_it_had_not_sent() {
    let Away {
        others,
        device,
        page,
    } = away();
    others.create_block(Some(page), None, "theirs").unwrap();
    device.create_block(Some(page), None, "not sent").unwrap();
    let was = device.version();
    let latest = compacted(&others);

    let done = latest.rejoin(&device).unwrap();
    assert_eq!(done.changes, Changes::Known);
    assert_eq!(done.rebased.renamed.len(), 1);
    assert_eq!(texts(&latest, page), ["not sent", "sent", "theirs"]);
    assert_eq!(device.version(), was, "the stranded replica is untouched");

    // It can sync with the others now, which get the edit.
    others
        .import(&latest.updates_since(&others.version()).unwrap())
        .unwrap();
    assert_eq!(texts(&others, page), texts(&latest, page));
}

/// The others having all of its edits is not having more of them than it does.
#[test]
fn a_stranded_replica_with_nothing_to_send_changes_nothing() {
    let Away {
        others,
        device,
        page,
    } = away();
    others.create_block(Some(page), None, "theirs").unwrap();
    let latest = compacted(&others);
    let before = latest.version();
    let done = latest.rejoin(&device).unwrap();
    assert_eq!(done.changes, Changes::Known);
    assert!(done.rebased.renamed.is_empty());
    assert_eq!(latest.version(), before);
}

#[test]
fn a_replica_that_can_sync_is_refused() {
    let Away { others, device, .. } = away();
    device.create_block(None, None, "not sent").unwrap();
    // Compacted no further than the device has.
    let latest = compacted(&others);
    let before = latest.version();
    device.import(&others.snapshot().unwrap()).unwrap();
    assert!(matches!(latest.rejoin(&device), Err(Error::NotBehind)));
    assert!(matches!(
        latest.rejoin(&Graph::blank()),
        Err(Error::NotBehind)
    ));
    assert_eq!(latest.version(), before);
}

#[test]
fn another_graph_is_refused() {
    let latest = compacted(&away().others);
    assert!(matches!(
        latest.rejoin(&Graph::new()),
        Err(Error::AnotherGraph)
    ));
}

/// Both sides compacted past what they shared, so there is nothing to compare
/// with.
#[test]
fn a_replica_that_dropped_what_was_shared_is_refused() {
    let Away {
        others,
        device,
        page,
    } = away();
    others.create_block(Some(page), None, "theirs").unwrap();
    device.create_block(Some(page), None, "not sent").unwrap();
    let latest = compacted(&others);
    let before = latest.version();
    assert!(matches!(
        latest.rejoin(&compacted(&device)),
        Err(Error::BeforeHistory)
    ));
    assert_eq!(latest.version(), before);
}

/// A restored backup goes on under a node ID the others know more of. What it
/// makes next has the same names as what it lost, so it says it can't tell.
#[test]
fn a_restored_backup_says_its_changes_are_uncertain() {
    let Away {
        others,
        device,
        page,
    } = away();
    let backup = Graph::from_snapshot(&device.snapshot().unwrap()).unwrap();
    backup.set_node_id(NodeId::new(2)).unwrap();
    device.create_block(Some(page), None, "since").unwrap();
    others
        .import(&device.updates_since(&Version::default()).unwrap())
        .unwrap();

    let latest = compacted(&others);
    let done = latest.rejoin(&backup).unwrap();
    assert_eq!(done.changes, Changes::Uncertain);
    assert_eq!(texts(&latest, page), ["sent", "since"]);
}
