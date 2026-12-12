//! Replaying a replica's changes onto another that has moved on.
#![allow(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::HashMap;

use common::{apply, config, op};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{BlockId, Graph, NodeId, Scanned};

/// A replica of `origin` under each of two other nodes.
fn fork(origin: &Graph) -> (Graph, Graph) {
    origin.commit();
    let snapshot = origin.snapshot().unwrap();
    let make = |node| {
        let graph = Graph::from_snapshot(&snapshot).unwrap();
        graph.set_node_id(NodeId::new(node)).unwrap();
        graph
    };
    (make(2), make(3))
}

/// A graph with some history, and a replica of it under each of two other
/// nodes.
fn replicas_of(base_ops: &[common::Op]) -> (Graph, Graph) {
    let base = Graph::new_as(NodeId::new(1));
    for op in base_ops {
        apply(&base, op);
    }
    fork(&base)
}

/// Whether `ours` put any block in a different place among the children it
/// kept, which isn't replayed.
fn reorders(base: &[Scanned], ours: &[Scanned]) -> bool {
    let kept: HashMap<BlockId, Option<BlockId>> = ours.iter().map(|b| (b.id, b.parent)).collect();
    let order = |blocks: &[Scanned]| {
        let mut by_parent: HashMap<Option<BlockId>, Vec<BlockId>> = HashMap::new();
        for b in blocks {
            if kept.get(&b.id).is_some_and(|p| *p == b.parent) {
                by_parent.entry(b.parent).or_default().push(b.id);
            }
        }
        by_parent
    };
    let (was, now) = (order(base), order(ours));
    // Only blocks that kept their parent, in both.
    let base_parent: HashMap<BlockId, Option<BlockId>> =
        base.iter().map(|b| (b.id, b.parent)).collect();
    now.iter().any(|(parent, now)| {
        let in_both: Vec<_> = now
            .iter()
            .filter(|b| base_parent.get(b).is_some_and(|p| p == parent))
            .collect();
        let before: Vec<_> = was
            .get(parent)
            .into_iter()
            .flatten()
            .filter(|b| in_both.contains(b))
            .collect();
        before != in_both
    })
}

proptest! {
    #![proptest_config(config(64))]

    /// With nothing done meanwhile by the others, replaying leaves this graph
    /// as `ours` is, with the blocks `ours` created under the names it was
    /// told.
    #[test]
    fn replaying_onto_an_unchanged_base_gives_ours(
        history in vec(op(), 0..8),
        edits in vec(op(), 0..8),
    ) {
        let (ours, theirs) = replicas_of(&history);
        let base = ours.scan().unwrap();
        for e in &edits {
            apply(&ours, e);
        }
        let now = ours.scan().unwrap();
        prop_assume!(!reorders(&base, &now));

        let done = theirs.rebase(&base, &now).unwrap();
        prop_assert!(done.unplaced.is_empty());
        prop_assert!(done.merged.is_empty(), "nothing was changed on both sides");
        let named = |id: BlockId| done.renamed.get(&id).copied().unwrap_or(id);
        let expected: Vec<_> = now
            .iter()
            .map(|b| (named(b.id), b.parent.map(named), b.text.clone()))
            .collect();
        let got: Vec<_> = theirs
            .scan()
            .unwrap()
            .into_iter()
            .map(|b| (b.id, b.parent, b.text))
            .collect();
        prop_assert_eq!(got, expected);
        // Coming back again finds what was made, and changes nothing.
        let version = theirs.version();
        let again = theirs.rebase(&base, &now).unwrap();
        prop_assert_eq!(again.renamed, done.renamed.clone());
        prop_assert_eq!(theirs.version(), version);
        prop_assert_eq!(done.renamed.len(), now.iter().filter(|b| !base.iter().any(|o| o.id == b.id)).count());
    }
}

/// A page with one block, in two replicas.
fn page() -> (Graph, Graph, BlockId, BlockId) {
    let origin = Graph::new_as(NodeId::new(1));
    let page = origin.create_block(None, None, "Page").unwrap();
    let block = origin
        .create_block(Some(page), None, "one two three")
        .unwrap();
    let (ours, theirs) = fork(&origin);
    (ours, theirs, page, block)
}

#[test]
fn text_both_sides_changed_is_merged_as_concurrent_typing() {
    let (ours, theirs, _, block) = page();
    let base = ours.scan().unwrap();
    ours.set_text(block, "one TWO three").unwrap();
    theirs.set_text(block, "one two THREE").unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.text(block).unwrap(), "one TWO THREE");
    assert_eq!(done.merged, [block]);
}

#[test]
fn text_only_ours_changed_is_taken_and_only_theirs_is_kept() {
    let (ours, theirs, _, block) = page();
    let base = ours.scan().unwrap();
    ours.set_text(block, "ours").unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.text(block).unwrap(), "ours");
    assert!(done.merged.is_empty());

    let (ours, theirs, _, block) = page();
    let base = ours.scan().unwrap();
    theirs.set_text(block, "theirs").unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.text(block).unwrap(), "theirs");
    assert!(done.merged.is_empty());
}

#[test]
fn text_both_sides_changed_the_same_way_is_not_a_conflict() {
    let (ours, theirs, _, block) = page();
    let base = ours.scan().unwrap();
    ours.set_text(block, "same").unwrap();
    theirs.set_text(block, "same").unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.text(block).unwrap(), "same");
    assert!(done.merged.is_empty());
}

#[test]
fn a_block_created_under_one_the_others_deleted_goes_under_its_nearest_survivor() {
    let (ours, theirs, page, block) = page();
    let base = ours.scan().unwrap();
    let made = ours.create_block(Some(block), None, "new").unwrap();
    theirs.delete_block(block).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    let new = done.renamed[&made];
    assert_eq!(theirs.parent(new), Some(page));
    assert_eq!(theirs.text(new).unwrap(), "new");
}

/// Two replicas of a graph with the page, the block under it and another
/// root.
fn three_blocks() -> (Graph, Graph, [BlockId; 3]) {
    let origin = Graph::new_as(NodeId::new(1));
    let page = origin.create_block(None, None, "Page").unwrap();
    let block = origin.create_block(Some(page), None, "block").unwrap();
    let other = origin.create_block(None, None, "Other").unwrap();
    let (ours, theirs) = fork(&origin);
    (ours, theirs, [page, block, other])
}

#[test]
fn a_block_both_sides_moved_stays_where_the_others_put_it() {
    let (ours, theirs, [_, block, other]) = three_blocks();
    let base = ours.scan().unwrap();
    ours.move_block(block, Some(other), None).unwrap();
    theirs.move_block(block, None, None).unwrap();
    theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.parent(block), None);
}

#[test]
fn a_block_the_others_deleted_is_not_brought_back_by_an_edit_of_ours() {
    let (ours, theirs, [page, ..]) = three_blocks();
    let base = ours.scan().unwrap();
    ours.set_text(page, "edited").unwrap();
    theirs.delete_block(page).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert!(!theirs.contains(page));
    assert_eq!(done, quiddity_core::Rebased::default());
}

#[test]
fn a_move_that_would_make_a_cycle_is_left_where_it_was() {
    let (ours, theirs, [page, block, other]) = three_blocks();
    let base = ours.scan().unwrap();
    // Ours puts the page under the other root, and theirs puts the other root
    // under the page: doing both would make a loop.
    ours.move_block(page, Some(other), None).unwrap();
    theirs.move_block(other, Some(page), None).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(done.unplaced, [page]);
    assert_eq!(theirs.parent(page), None);
    assert_eq!(theirs.parent(other), Some(page));
    assert_eq!(theirs.parent(block), Some(page));
}

#[test]
fn a_move_whose_destination_the_others_deleted_is_reported() {
    let (ours, theirs, [page, block, other]) = three_blocks();
    let base = ours.scan().unwrap();
    ours.move_block(block, Some(other), None).unwrap();
    theirs.delete_block(other).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(done.unplaced, [block]);
    assert_eq!(theirs.parent(block), Some(page));
}

#[test]
fn a_deletion_that_would_take_a_new_block_with_it_is_not_made() {
    let (ours, theirs, [page, _, other]) = three_blocks();
    let base = ours.scan().unwrap();
    // Ours deletes the page and makes a block under the other root, which
    // theirs has put under the page.
    ours.delete_block(page).unwrap();
    let made = ours.create_block(Some(other), None, "new").unwrap();
    theirs.move_block(other, Some(page), None).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert!(theirs.contains(done.renamed[&made]));
    assert!(theirs.contains(other));
    assert!(theirs.contains(page), "kept, with what ours made in it");
}

#[test]
fn a_block_whose_predecessor_has_gone_goes_at_its_old_index_among_what_is_left() {
    let origin = Graph::new_as(NodeId::new(1));
    let page = origin.create_block(None, None, "Page").unwrap();
    let first = origin.create_block(Some(page), None, "first").unwrap();
    let second = origin.create_block(Some(page), None, "second").unwrap();
    let (ours, theirs) = fork(&origin);
    let base = ours.scan().unwrap();
    // Ours adds a third after the second, which the others have deleted.
    let third = ours.create_block(Some(page), None, "third").unwrap();
    theirs.delete_block(second).unwrap();
    let done = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    assert_eq!(theirs.children(page), [first, done.renamed[&third]]);
}

#[test]
fn a_second_device_that_was_away_with_the_first_finds_what_it_made() {
    let (ours, theirs, [_, _, other]) = three_blocks();
    let base = ours.scan().unwrap();
    let made = ours.create_block(Some(other), None, "new").unwrap();
    let now = ours.scan().unwrap();
    // Two devices that held `now` come back one after the other, the second
    // having heard of the first's rebase.
    let first = theirs.rebase(&base, &now).unwrap();
    let blocks = theirs.blocks().len();
    let second = theirs.rebase(&base, &now).unwrap();
    assert_eq!(theirs.blocks().len(), blocks, "nothing was made twice");
    assert_eq!(second.renamed[&made], first.renamed[&made]);
    assert_eq!(theirs.rewrite_of(made), Some(first.renamed[&made]));
}

#[test]
fn a_second_device_that_typed_more_into_what_the_first_made_keeps_it() {
    let (ours, theirs, [_, _, other]) = three_blocks();
    let base = ours.scan().unwrap();
    let made = ours.create_block(Some(other), None, "new").unwrap();
    let first = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    // The second device held the same block, and went on typing into it.
    ours.set_text(made, "new, and more").unwrap();
    let blocks = theirs.blocks().len();
    let second = theirs.rebase(&base, &ours.scan().unwrap()).unwrap();
    let new = first.renamed[&made];
    assert_eq!(second.renamed[&made], new);
    assert_eq!(theirs.blocks().len(), blocks);
    assert_eq!(theirs.text(new).unwrap(), "new, and more");
}

#[test]
fn a_rewrite_whose_block_has_gone_is_made_again() {
    let (ours, theirs, [_, _, other]) = three_blocks();
    let base = ours.scan().unwrap();
    let made = ours.create_block(Some(other), None, "new").unwrap();
    let now = ours.scan().unwrap();
    let first = theirs.rebase(&base, &now).unwrap();
    theirs.delete_block(first.renamed[&made]).unwrap();
    let second = theirs.rebase(&base, &now).unwrap();
    assert!(theirs.contains(second.renamed[&made]));
    assert_ne!(second.renamed[&made], first.renamed[&made]);
    assert_eq!(theirs.rewrite_of(made), Some(second.renamed[&made]));
}
