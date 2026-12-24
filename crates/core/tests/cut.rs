//! Cutting commits from what each node changed.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeMap;

use common::{Step, apply, commit_of, config, replicas, step, sync};
use jiff::Timestamp;
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{Graph, NodeId, Session, Version};

fn now() -> Timestamp {
    Timestamp::UNIX_EPOCH
}

/// Runs the steps and returns the replicas, and for each node the versions it
/// really had straight after each of its edits.
fn run(steps: &[Step]) -> (Vec<Graph>, BTreeMap<NodeId, Vec<Version>>) {
    let graphs = replicas();
    let mut truth: BTreeMap<NodeId, Vec<Version>> = BTreeMap::new();
    for step in steps {
        match step {
            Step::Edit(r, op) => {
                let graph = &graphs[*r];
                apply(graph, op);
                truth
                    .entry(graph.node_id())
                    .or_default()
                    .push(commit_of(graph, 0).version);
            }
            Step::Sync(a, b) if a != b => sync(&graphs[*a], &graphs[*b]).unwrap(),
            Step::Sync(..) => {}
        }
    }
    (graphs, truth)
}

proptest! {
    #![proptest_config(config(48))]

    /// Each node's commits follow one another, each is a state the node really
    /// had, and cutting again finds nothing left.
    #[test]
    fn commits_are_the_states_a_node_had(steps in vec(step(), 0..30)) {
        let (graphs, truth) = run(&steps);
        for graph in &graphs {
            let node = graph.node_id();
            let commits = graph.cut_commits(node, Session::Begins, now()).unwrap();
            let mut before = 0;
            for (i, commit) in commits.iter().enumerate() {
                prop_assert_eq!(commit.since, before);
                prop_assert!(commit.key.count > before);
                before = commit.key.count;
                prop_assert_eq!(commit.version.count_of(node), commit.key.count);
                prop_assert!(truth.get(&node).is_some_and(|vs| vs.contains(&commit.version)));
                let expected = if i == 0 { Session::Begins } else { Session::Continues };
                prop_assert_eq!(commit.session, expected);
            }
            for commit in &commits {
                graph.record_commit(commit).unwrap();
            }
            prop_assert!(graph.cut_commits(node, Session::Continues, now()).unwrap().is_empty());
        }
    }
}

/// Two replicas, `x` as node 1 with a page holding two blocks, which `y` has.
fn pair() -> (Graph, Graph, [quiddity_core::BlockId; 3]) {
    let x = Graph::new_as(NodeId::new(1));
    let page = x.create_block(None, None, "Page").unwrap();
    let a = x.create_block(Some(page), None, "a").unwrap();
    let b = x.create_block(Some(page), None, "b").unwrap();
    let y = Graph::from_snapshot(&x.snapshot().unwrap()).unwrap();
    y.set_node_id(NodeId::new(2)).unwrap();
    (x, y, [page, a, b])
}

#[test]
fn edits_to_one_block_are_one_commit_and_another_block_is_another() {
    let (x, y, [page, a, b]) = pair();
    let node = x.node_id();
    for commit in x.cut_commits(node, Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    // Each edit is made on top of something new from `y`, so Loro can't join
    // them into one change.
    let mut after_a = None;
    for (block, text) in [(a, "1"), (a, "2"), (b, "3")] {
        y.create_block(None, None, "other").unwrap();
        sync(&x, &y).unwrap();
        x.splice_text(block, 1, 0, text).unwrap();
        x.commit();
        if text == "2" {
            after_a = Some(x.version());
        }
    }
    let after_a = after_a.unwrap();
    let commits = x.cut_commits(node, Session::Continues, now()).unwrap();
    assert_eq!(
        commits
            .iter()
            .map(|c| (c.block, c.entity))
            .collect::<Vec<_>>(),
        [(Some(a), Some(page)), (Some(b), Some(page))]
    );
    // The first is both edits to `a`, as it was after the second.
    assert_eq!(commits[0].since, x.recorded_count(node));
    assert_eq!(commits[1].since, commits[0].key.count);
    assert!(commits[0].key.count > commits[0].since + 1);
    assert!(commits[0].version.includes(&after_a) && after_a.includes(&commits[0].version));
    assert_eq!(commits[1].key.count, x.version().count_of(node));
    assert!(commits[1].version.includes(&y.version()));
    assert!(commits.iter().all(|c| c.session == Session::Continues));
    // The time shown is when the change was made, not the `now` it was given.
    let made = Timestamp::now();
    assert!(commits.iter().all(|c| (made - c.wall).as_secs().abs() < 60));
}

#[test]
fn a_creation_or_a_move_is_a_commit_of_no_one_block() {
    let (x, y, [page, a, _]) = pair();
    let node = x.node_id();
    for commit in x.cut_commits(node, Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    y.create_block(None, None, "other").unwrap();
    sync(&x, &y).unwrap();
    x.move_block(a, None, None).unwrap();
    x.commit();
    y.create_block(None, None, "another").unwrap();
    sync(&x, &y).unwrap();
    x.create_block(Some(page), None, "new").unwrap();
    x.commit();
    let commits = x.cut_commits(node, Session::Continues, now()).unwrap();
    assert_eq!(commits.len(), 2);
    assert!(
        commits
            .iter()
            .all(|c| c.block.is_none() && c.entity.is_none())
    );
}

#[test]
fn an_edit_to_a_block_deleted_before_cutting_is_still_a_commit() {
    let (x, y, [_, a, _]) = pair();
    let node = x.node_id();
    for commit in x.cut_commits(node, Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    x.splice_text(a, 1, 0, "1").unwrap();
    x.commit();
    sync(&x, &y).unwrap();
    y.delete_block(a).unwrap();
    y.commit();
    sync(&x, &y).unwrap();
    let commits = x.cut_commits(node, Session::Continues, now()).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!((commits[0].block, commits[0].entity), (None, None));
}

#[test]
fn bookkeeping_is_no_commit() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "Page").unwrap();
    graph.commit();
    for commit in graph
        .cut_commits(graph.node_id(), Session::Begins, now())
        .unwrap()
    {
        graph.record_commit(&commit).unwrap();
    }
    // Recording a commit is itself a change by the node.
    assert!(
        graph
            .cut_commits(graph.node_id(), Session::Continues, now())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn one_change_to_two_blocks_is_a_commit_of_neither() {
    let (x, _, [_, a, b]) = pair();
    let node = x.node_id();
    for commit in x.cut_commits(node, Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    x.splice_text(a, 1, 0, "1").unwrap();
    x.splice_text(b, 1, 0, "2").unwrap();
    x.commit();
    let commits = x.cut_commits(node, Session::Continues, now()).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!((commits[0].block, commits[0].entity), (None, None));
}

#[test]
fn what_others_recorded_is_not_ours() {
    let (x, y, _) = pair();
    for commit in x.cut_commits(x.node_id(), Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    sync(&x, &y).unwrap();
    assert!(x.recorded_count(x.node_id()) > 0);
    assert_eq!(y.recorded_count(y.node_id()), 0);
}

/// Putting a page in the trash is an edit like any other, of no one block.
#[test]
fn a_deletion_is_a_commit() {
    let (x, _, [page, ..]) = pair();
    let node = x.node_id();
    for commit in x.cut_commits(node, Session::Begins, now()).unwrap() {
        x.record_commit(&commit).unwrap();
    }
    let index = quiddity_core::Index::build(&x).unwrap();
    x.trash(&index, &[page].into(), Some(now())).unwrap();
    x.commit();
    let commits = x.cut_commits(node, Session::Continues, now()).unwrap();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].block.is_none() && commits[0].entity.is_none());
}
