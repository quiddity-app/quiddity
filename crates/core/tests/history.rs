//! History's records: written by replicas editing apart, merged by syncing,
//! and read back the same everywhere.

mod common;

use common::{REPLICAS, commit_of, config, run, step, sync};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{Commit, CommitKey, Digest, Graph, NodeId, Session, parents};

proptest! {
    #![proptest_config(config(48))]

    /// Once the replicas have synced, each reads the same commits back, and
    /// they are exactly the ones that were made.
    #[test]
    fn replicas_read_the_same_commits(steps in vec(step(), 0..24)) {
        let (graphs, mut made) = run(&steps);
        for a in 0..REPLICAS {
            for b in a + 1..REPLICAS {
                sync(&graphs[a], &graphs[b]).unwrap();
            }
        }
        made.sort_by_key(|c| c.key);
        for graph in &graphs {
            prop_assert_eq!(graph.commits(), made.clone());
        }
    }

    /// Folding is a mark that merges: folds made on different replicas, in
    /// either order, leave the same commits, and a fold is never undone by
    /// syncing a record that arrives later.
    #[test]
    fn folds_merge_and_stay(steps in vec(step(), 0..24), pick in vec(any::<prop::sample::Index>(), 0..6)) {
        let (graphs, made) = run(&steps);
        let fold = |graph: &Graph, which: usize| {
            let keys: Vec<CommitKey> = pick
                .iter()
                .skip(which)
                .step_by(2)
                .filter(|_| !made.is_empty())
                .map(|i| made[i.index(made.len())].key)
                .collect();
            graph.fold_commits(&keys).unwrap();
            keys
        };
        let folded: Vec<CommitKey> = [fold(&graphs[0], 0), fold(&graphs[1], 1)].concat();
        for a in 0..REPLICAS {
            for b in a + 1..REPLICAS {
                sync(&graphs[a], &graphs[b]).unwrap();
            }
        }
        for graph in &graphs {
            let live = graph.commits();
            prop_assert!(live.iter().all(|c| !folded.contains(&c.key)));
            prop_assert_eq!(live.len(), made.iter().filter(|c| !folded.contains(&c.key)).count());
        }
    }

    /// A commit's parents are an antichain, and everything before the commit is
    /// a parent or before one.
    #[test]
    fn parents_are_the_newest_commits_before(steps in vec(step(), 0..24)) {
        let (_, made) = run(&steps);
        for commit in &made {
            let ps = parents(&made, commit);
            let found: Vec<&Commit> = made.iter().filter(|c| ps.contains(&c.key)).collect();
            for p in &found {
                prop_assert!(commit.is_after(p));
                prop_assert!(found.iter().all(|q| !p.is_after(q)));
            }
            for before in made.iter().filter(|c| commit.is_after(c)) {
                prop_assert!(found.iter().any(|p| p.key == before.key || p.is_after(before)));
            }
        }
    }
}

#[test]
fn a_record_is_written_once_and_a_fold_counted_once() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "A").unwrap();
    let mut commit = commit_of(&graph, 0);
    assert!(graph.record_commit(&commit).unwrap());
    commit.session = Session::Begins;
    assert!(!graph.record_commit(&commit).unwrap());
    assert_eq!(graph.commits()[0].session, Session::Continues);

    let key = commit.key;
    assert_eq!(graph.fold_commits(&[key, key]).unwrap(), 1);
    assert_eq!(graph.fold_commits(&[key]).unwrap(), 0);
    assert!(graph.commits().is_empty());
}

#[test]
fn a_content_hash_is_recorded_once_and_only_for_a_commit() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "A").unwrap();
    let commit = commit_of(&graph, 0);
    let (first, second) = (Digest::from_bytes([1; 32]), Digest::from_bytes([2; 32]));
    // No record, nothing to put it in.
    assert!(!graph.record_content(commit.key, first).unwrap());
    assert!(graph.record_commit(&commit).unwrap());
    assert_eq!(graph.commits()[0].content, None);
    assert!(graph.record_content(commit.key, first).unwrap());
    assert!(!graph.record_content(commit.key, second).unwrap());
    assert_eq!(graph.commits()[0].content, Some(first));
    // A record that has one from the start keeps it as well.
    graph.create_block(None, None, "B").unwrap();
    let mut other = commit_of(&graph, commit.key.count);
    other.content = Some(first);
    assert!(graph.record_commit(&other).unwrap());
    assert!(!graph.record_content(other.key, second).unwrap());
}

/// The hash of a commit's content is only replaced by whoever names the one it
/// replaces, so that two devices correcting it can't undo each other.
#[test]
fn a_content_is_corrected_only_from_the_one_found_wrong() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "A").unwrap();
    let commit = commit_of(&graph, 0);
    let (wrong, right) = (Digest::from_bytes([1; 32]), Digest::from_bytes([2; 32]));
    assert!(!graph.correct_content(commit.key, wrong, right).unwrap());
    graph.record_commit(&commit).unwrap();
    assert!(!graph.correct_content(commit.key, wrong, right).unwrap());
    assert_eq!(graph.commits()[0].content, None);

    graph.record_content(commit.key, wrong).unwrap();
    assert!(graph.correct_content(commit.key, wrong, right).unwrap());
    assert_eq!(graph.commits()[0].content, Some(right));
    assert!(!graph.correct_content(commit.key, wrong, wrong).unwrap());
    assert_eq!(graph.commits()[0].content, Some(right));
}

#[test]
fn undo_leaves_history_alone() {
    let graph = Graph::new_as(NodeId::new(1));
    let block = graph.create_block(None, None, "Page").unwrap();
    graph.commit();
    graph.enable_undo();
    graph.splice_text(block, 4, 0, "!").unwrap();
    let commit = commit_of(&graph, 0);
    graph.record_commit(&commit).unwrap();
    // The edit was committed on its own, so it is the step undone, and the
    // record stays.
    assert!(graph.undo().unwrap());
    assert_eq!(graph.text(block).unwrap(), "Page");
    assert_eq!(graph.commits(), std::slice::from_ref(&commit));
    graph.splice_text(block, 4, 0, "?").unwrap();
    graph.fold_commits(&[commit.key]).unwrap();
    assert!(graph.undo().unwrap());
    assert!(!graph.undo().unwrap(), "history is no step");
    assert!(
        graph.commits().is_empty(),
        "and what is folded stays folded"
    );
}

#[test]
fn folding_nothing_does_not_end_the_edit_in_progress() {
    let graph = Graph::new_as(NodeId::new(1));
    let block = graph.create_block(None, None, "Page").unwrap();
    graph.commit();
    graph.enable_undo();
    graph.splice_text(block, 4, 0, "!").unwrap();
    assert_eq!(graph.fold_commits(&[]).unwrap(), 0);
    graph.splice_text(block, 5, 0, "?").unwrap();
    graph.commit();
    // Both edits were one transaction, so one undo takes both.
    assert!(graph.undo().unwrap());
    assert_eq!(graph.text(block).unwrap(), "Page");
}

/// Compaction is held back to the oldest commit with no content, and no
/// further than where it was going anyway.
#[test]
fn compaction_goes_no_further_than_the_commits_without_content() {
    let graph = Graph::new_as(NodeId::new(1));
    let mut keys = Vec::new();
    let mut versions = Vec::new();
    for text in ["one", "two", "three"] {
        graph.create_block(None, None, text).unwrap();
        graph.commit();
        let since = graph.recorded_count(graph.node_id());
        let mut commit = commit_of(&graph, since);
        commit.content = None;
        graph.record_commit(&commit).unwrap();
        keys.push(commit.key);
        versions.push(commit.version);
    }
    let latest = graph.version();
    // The first commit has no content, so compaction stops at it.
    assert_eq!(
        graph.compaction_point_keeping_contents(&latest),
        versions[0]
    );
    // It was going no further than that anyway.
    assert_eq!(
        graph.compaction_point_keeping_contents(&versions[0]),
        versions[0]
    );
    // With content recorded for it, the second is the oldest without.
    graph
        .record_content(keys[0], Digest::from_bytes([1; 32]))
        .unwrap();
    assert_eq!(
        graph.compaction_point_keeping_contents(&latest),
        versions[1]
    );
    // A commit folded away holds nothing back, and with none left, nothing does.
    graph.fold_commits(&keys[1..2]).unwrap();
    assert_eq!(
        graph.compaction_point_keeping_contents(&latest),
        versions[2]
    );
    graph
        .record_content(keys[2], Digest::from_bytes([2; 32]))
        .unwrap();
    assert_eq!(graph.compaction_point_keeping_contents(&latest), latest);
}

#[test]
fn commit_dates_span_each_entitys_commits_even_when_folded() {
    let at = |s| jiff::Timestamp::from_second(s).unwrap();
    let graph = Graph::new_as(NodeId::new(1));
    let a = graph.create_block(None, None, "A").unwrap();
    let b = graph.create_block(None, None, "B").unwrap();
    let mut keys = Vec::new();
    for (count, entity, wall) in [
        (1, Some(a), 50),
        (2, Some(a), 10),
        (3, Some(b), 30),
        (4, None, 5),
    ] {
        let mut commit = commit_of(&graph, 0);
        commit.key.count = count;
        commit.entity = entity;
        commit.wall = at(wall);
        graph.record_commit(&commit).unwrap();
        keys.push(commit.key);
    }
    graph.fold_commits(&keys[1..2]).unwrap();

    let dates = graph.commit_dates();
    assert_eq!(
        dates.get(&a),
        Some(&(at(10), at(50))),
        "a folded one counts"
    );
    assert_eq!(dates.get(&b), Some(&(at(30), at(30))));
    assert_eq!(dates.len(), 2, "a commit naming no entity counts for none");
}
