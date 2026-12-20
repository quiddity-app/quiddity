//! Applying a log of updates as one import.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use quiddity_core::{Error, Graph};

/// A graph and the chunks of updates saved as it was edited, one per edit.
fn edited(edits: usize) -> (Graph, Vec<u8>, Vec<Vec<u8>>) {
    let graph = Graph::new();
    let block = graph.create_block(None, None, "start").unwrap();
    graph.commit();
    let base = graph.snapshot().unwrap();
    let mut log = Vec::new();
    for i in 0..edits {
        let before = graph.version();
        graph.set_text(block, &format!("edit {i}")).unwrap();
        graph.create_block(Some(block), None, "child").unwrap();
        graph.commit();
        log.push(graph.updates_since(&before).unwrap());
    }
    (graph, base, log)
}

#[test]
fn a_log_applied_at_once_reaches_the_same_graph_as_one_chunk_at_a_time() {
    let (graph, base, log) = edited(12);
    let batched = Graph::from_snapshot(&base).unwrap();
    batched.import_all(&log).unwrap();
    assert_eq!(batched.version(), graph.version());
    assert_eq!(batched.snapshot().unwrap().len(), {
        let one_by_one = Graph::from_snapshot(&base).unwrap();
        for chunk in &log {
            one_by_one.import(chunk).unwrap();
        }
        one_by_one.snapshot().unwrap().len()
    });
}

#[test]
fn an_empty_log_changes_nothing() {
    let (_, base, _) = edited(0);
    let loaded = Graph::from_snapshot(&base).unwrap();
    let before = loaded.version();
    loaded.import_all(&[]).unwrap();
    assert_eq!(loaded.version(), before);
}

#[test]
fn a_chunk_whose_causes_are_missing_is_not_applied() {
    let (_, base, log) = edited(3);
    let loaded = Graph::from_snapshot(&base).unwrap();
    assert!(matches!(
        loaded.import_all(&log[1..]),
        Err(Error::NotApplied)
    ));
}
