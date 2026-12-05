//! Heads, horizons and the claims of node IDs.

mod common;

use common::{apply, config, op, sync};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{Graph, Heads, NodeId};

proptest! {
    #![proptest_config(config(48))]

    /// Heads are written and read back as they were, and name the version
    /// they were taken at.
    #[test]
    fn heads_name_their_version(ops in vec(op(), 0..12)) {
        let graph = Graph::new();
        for op in &ops { apply(&graph, op); }
        let heads = graph.heads();
        prop_assert_eq!(heads.to_string().parse::<Heads>(), Ok(heads.clone()));
        prop_assert_eq!(graph.version_of_heads(&heads), Some(graph.version()));
    }

    /// What lies beyond some heads is the changes made since, however the
    /// replica came by them.
    #[test]
    fn changes_beyond_counts_what_came_after(first in vec(op(), 0..8), then in vec(op(), 0..8)) {
        let (x, y) = (Graph::new(), Graph::blank());
        sync(&x, &y).unwrap();
        for op in &first { apply(&x, op); }
        sync(&x, &y).unwrap();
        let (heads, before) = (y.heads(), y.version());
        for op in &then { apply(&x, op); }
        let expected: u64 = x.version().nodes().into_iter()
            .map(|n| x.version().count_of(n) - before.count_of(n))
            .sum();
        prop_assert_eq!(x.changes_beyond(&heads), Some(expected));
    }

    /// Heads taken of a version, at any earlier point, place that version
    /// again, and `Version::changes_beyond` says how far the replica has gone.
    #[test]
    fn heads_of_an_earlier_version_place_it_again(first in vec(op(), 0..8), then in vec(op(), 0..8)) {
        let graph = Graph::new();
        for op in &first { apply(&graph, op); }
        let earlier = graph.version();
        for op in &then { apply(&graph, op); }
        let heads = graph.heads_of(&earlier);
        prop_assert_eq!(graph.version_of_heads(&heads), Some(earlier.clone()));
        prop_assert_eq!(graph.version().changes_beyond(&earlier), graph.changes_beyond(&heads).unwrap());
        prop_assert_eq!(earlier.changes_beyond(&graph.version()), 0);
    }

    /// A replica can place heads exactly when it has what they name.
    #[test]
    fn unseen_heads_cannot_be_placed(a in vec(op(), 0..8), b in vec(op(), 0..8)) {
        let (x, y) = (Graph::new(), Graph::blank());
        sync(&x, &y).unwrap();
        for op in &a { apply(&x, op); }
        for op in &b { apply(&y, op); }
        prop_assert_eq!(
            x.changes_beyond(&y.heads()).is_some(),
            x.version().includes(&y.version())
        );
    }
}

#[test]
fn concurrent_edits_make_two_heads() {
    let (x, y) = (Graph::new(), Graph::blank());
    sync(&x, &y).unwrap();
    x.create_block(None, None, "A").unwrap();
    y.create_block(None, None, "B").unwrap();
    sync(&x, &y).unwrap();
    let heads = x.heads();
    assert_eq!(heads.entries().len(), 2);
    assert_eq!(heads.to_string().split(' ').count(), 2);
    assert_eq!(heads.to_string().parse::<Heads>(), Ok(heads.clone()));
    assert_eq!(heads, y.heads());
}

#[test]
fn horizons_are_written_by_one_device_and_sync() {
    let (x, y) = (Graph::new(), Graph::blank());
    x.create_block(None, None, "A").unwrap();
    sync(&x, &y).unwrap();
    let old = x.heads();
    x.record_horizon("laptop", "phone", &old).unwrap();
    x.create_block(None, None, "B").unwrap();
    // Recording a horizon is an edit, so the heads are taken before it.
    let new = x.heads();
    x.record_horizon("laptop", "phone", &new).unwrap();
    assert_eq!(x.horizon("laptop", "phone"), Some(new));
    assert_eq!(x.horizon("phone", "laptop"), None);
    assert_eq!(x.horizon("laptop", "tablet"), None);
    sync(&x, &y).unwrap();
    assert_eq!(y.horizon("laptop", "phone"), x.horizon("laptop", "phone"));
}

#[test]
fn a_node_belongs_to_the_device_that_claimed_it_first() {
    let graph = Graph::new();
    let (one, two) = (NodeId::new(1), NodeId::new(2));
    assert_eq!(graph.device_of(one), None);
    assert!(graph.claim_node(one, "laptop").unwrap());
    assert!(!graph.claim_node(one, "phone").unwrap());
    assert!(graph.claim_node(two, "laptop").unwrap());
    assert!(graph.claim_node(NodeId::new(3), "phone").unwrap());
    assert_eq!(graph.device_of(one).as_deref(), Some("laptop"));
    assert_eq!(graph.nodes_of("laptop"), [one, two]);
    assert_eq!(graph.nodes_of("phone"), [NodeId::new(3)]);
    assert_eq!(graph.nodes_of("tablet"), []);
}

#[test]
fn undo_leaves_claims_and_horizons_alone() {
    let graph = Graph::new_as(NodeId::new(1));
    let block = graph.create_block(None, None, "Page").unwrap();
    graph.commit();
    graph.enable_undo();
    graph.splice_text(block, 4, 0, "!").unwrap();
    let heads = graph.heads();
    assert!(graph.claim_node(NodeId::new(1), "laptop").unwrap());
    graph.record_horizon("laptop", "phone", &heads).unwrap();
    // The edit is the step undone; the claim and the horizon stay.
    assert!(graph.undo().unwrap());
    assert!(!graph.undo().unwrap());
    assert_eq!(graph.text(block).unwrap(), "Page");
    assert_eq!(graph.device_of(NodeId::new(1)).as_deref(), Some("laptop"));
    assert_eq!(graph.horizon("laptop", "phone"), Some(heads));
    assert!(!graph.claim_node(NodeId::new(1), "phone").unwrap());
}

#[test]
fn heads_older_than_a_compacted_history_cannot_be_placed() {
    let graph = Graph::new();
    graph.create_block(None, None, "x").expect("a block");
    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    // No heads at all is before everything, and this replica kept none of that.
    assert_eq!(compacted.changes_beyond(&Heads::default()), None);
    // On a replica that kept everything, it is a version with nothing in it.
    let everything = graph.version().count_of(graph.node_id());
    assert_eq!(graph.changes_beyond(&Heads::default()), Some(everything));
}
