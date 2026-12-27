//! Deleting entities so that they can be put back.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeSet;

use common::{apply, op, sync, tree};
use jiff::Timestamp;
use jiff::civil::Date;
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{BlockId, Graph, Index, NodeId, Origin, create_journal};

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap()
}

fn trash(graph: &Graph, entities: &[BlockId], when: Timestamp) {
    let index = Index::build(graph).unwrap();
    graph
        .trash(&index, &entities.iter().copied().collect(), Some(when))
        .unwrap();
    graph.commit();
}

/// Two devices with the same graph, and a page in it with a block.
fn pair() -> (Graph, Graph, BlockId, BlockId) {
    let here = Graph::new_as(NodeId::new(1));
    let page = here.create_entity("Page", &[]).unwrap();
    let block = here.create_block(Some(page), None, "a block").unwrap();
    here.create_entity("Other", &[]).unwrap();
    here.commit();
    let there = Graph::from_snapshot(&here.snapshot().unwrap()).unwrap();
    there.set_node_id(NodeId::new(2)).unwrap();
    (here, there, page, block)
}

/// What the trash says of the one entity in it.
fn only(graph: &Graph) -> (BlockId, String, Option<Timestamp>, bool) {
    let mut trashed = graph.trashed().unwrap();
    assert_eq!(trashed.len(), 1);
    let t = trashed.remove(0);
    (t.entity, t.name, t.at, t.changed)
}

proptest! {
    /// The rest of the graph reads as if what is in the trash weren't there,
    /// and putting it back makes the graph what it was.
    #[test]
    fn only_what_is_in_the_trash_is_hidden_and_it_comes_back_whole(
        ops in vec(op(), 0..30),
        chosen in vec(any::<bool>(), 30),
    ) {
        let graph = Graph::new();
        for op in &ops {
            apply(&graph, op);
        }
        let before = graph.scan().unwrap();
        let roots = graph.roots();
        let whole: Vec<_> = roots.iter().map(|&r| tree(&graph, r)).collect();
        let gone: BTreeSet<BlockId> = roots
            .iter()
            .zip(&chosen)
            .filter_map(|(&root, &chosen)| chosen.then_some(root))
            .collect();
        trash(&graph, &gone.iter().copied().collect::<Vec<_>>(), at(1));

        let left: Vec<_> = before
            .iter()
            .filter(|b| !gone.contains(&graph.entity_of(b.id)))
            .cloned()
            .collect();
        prop_assert_eq!(graph.scan().unwrap(), left.clone());
        prop_assert_eq!(graph.blocks(), left.iter().map(|b| b.id).collect::<Vec<_>>());
        for block in &before {
            prop_assert_eq!(
                graph.is_trashed(block.id),
                gone.contains(&graph.entity_of(block.id))
            );
        }
        let trashed = graph.trashed().unwrap();
        prop_assert_eq!(trashed.iter().map(|t| t.entity).collect::<BTreeSet<_>>(), gone.clone());
        prop_assert!(trashed.iter().all(|t| !t.changed));

        for &entity in &gone {
            prop_assert!(graph.restore(entity).unwrap());
        }
        prop_assert_eq!(graph.scan().unwrap(), before);
        prop_assert_eq!(roots.iter().map(|&r| tree(&graph, r)).collect::<Vec<_>>(), whole);
    }
}

/// The loss this is for: a device that didn't know went on writing.
#[test]
fn what_another_device_wrote_meanwhile_is_in_the_trash_with_the_page() {
    let (here, there, page, block) = pair();
    trash(&here, &[page], at(5));
    assert_eq!(only(&here), (page, "Page".to_owned(), Some(at(5)), false));
    let late = there.create_block(Some(block), None, "late").unwrap();
    sync(&here, &there).unwrap();
    for graph in [&here, &there] {
        assert!(graph.is_trashed(late));
        assert_eq!(only(graph), (page, "Page".to_owned(), Some(at(5)), true));
    }
    assert!(there.restore(page).unwrap());
    sync(&here, &there).unwrap();
    assert!(here.trashed().unwrap().is_empty());
    assert_eq!(here.children(block), [late]);
    assert_eq!(here.text(late).unwrap(), "late");
}

#[test]
fn a_page_deleted_for_good_is_gone_and_only_from_the_trash() {
    let (here, _, page, block) = pair();
    assert!(!here.purge(page).unwrap(), "it isn't in the trash");
    assert!(!here.restore(page).unwrap());
    assert!(here.contains(block));
    trash(&here, &[page], at(5));
    assert!(here.purge(page).unwrap());
    assert!(!here.contains(page) && !here.contains(block));
    assert!(here.trashed().unwrap().is_empty());
    assert!(!here.purge(page).unwrap());
    assert_eq!(here.roots().len(), 1);
}

/// One device deletes for good what another is putting back: it is gone, and
/// a leftover mark is no entity.
#[test]
fn a_mark_without_its_page_is_nothing() {
    let (here, there, page, _) = pair();
    trash(&here, &[page], at(5));
    sync(&here, &there).unwrap();
    here.purge(page).unwrap();
    there.restore(page).unwrap();
    trash(&there, &[page], at(6));
    sync(&here, &there).unwrap();
    for graph in [&here, &there] {
        assert!(graph.trashed().unwrap().is_empty());
        assert_eq!(graph.scan().unwrap().len(), graph.blocks().len());
    }
}

/// A page that another device moved into a block of another page is part of
/// that page, so isn't hidden.
#[test]
fn a_page_moved_into_another_is_not_in_the_trash() {
    let (here, there, page, block) = pair();
    let other = there.roots()[1];
    there.move_block(page, Some(other), None).unwrap();
    trash(&here, &[page], at(5));
    sync(&here, &there).unwrap();
    assert!(!here.is_trashed(block));
    assert!(here.trashed().unwrap().is_empty());
    assert!(here.blocks().contains(&block));
}

#[test]
fn the_latest_deleted_is_first() {
    let graph = Graph::new();
    let pages = ["A", "B", "C"].map(|n| graph.create_entity(n, &[]).unwrap());
    for (page, when) in pages.into_iter().zip([2, 3, 1]) {
        trash(&graph, &[page], at(when));
    }
    let names: Vec<_> = graph
        .trashed()
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["B", "A", "C"]);
}

/// Copies of a day that wasn't deleted stay, though they are copies too.
#[test]
fn only_the_duplicates_of_what_is_deleted_go() {
    let graph = Graph::new();
    let [gone, stays] = ["2026-10-26", "2026-10-27"].map(|day| {
        let day: Date = day.parse().unwrap();
        [(); 2].map(|()| create_journal(&graph, day).unwrap())
    });
    let kept = Index::build(&graph).unwrap().canonical(gone[0]);
    trash(&graph, &[kept], at(1));
    assert_eq!(graph.roots(), stays);
}

/// Two devices made the same day's journal, which is one entity to the user.
#[test]
fn duplicates_go_and_come_back_as_one() {
    let day: Date = "2026-10-26".parse().unwrap();
    let graph = Graph::new();
    let made = [(); 2].map(|()| create_journal(&graph, day).unwrap());
    let kept = Index::build(&graph).unwrap().canonical(made[0]);
    let twin = made.into_iter().find(|&id| id != kept).unwrap();
    trash(&graph, &[kept], at(1));
    assert!(graph.roots().is_empty());
    assert_eq!(only(&graph).0, kept);
    graph.create_block(Some(twin), None, "late").unwrap();
    let (entity, _, _, changed) = only(&graph);
    assert!(entity == kept && changed, "a change to either is a change");

    // The twin can be put back alone, and then the rest is still there.
    assert!(graph.restore(twin).unwrap());
    assert_eq!(graph.roots(), [twin]);
    trash(&graph, &[twin], at(2));
    assert_eq!(graph.trashed().unwrap().len(), 2);
    graph.restore(twin).unwrap();
    graph.restore(kept).unwrap();

    trash(&graph, &[kept], at(3));
    assert!(graph.restore(kept).unwrap());
    assert_eq!(graph.roots().len(), 2);
    trash(&graph, &[kept], at(4));
    assert!(graph.purge(kept).unwrap());
    assert!(!graph.contains(twin));
}

#[test]
fn deleting_and_putting_back_are_undone() {
    let (here, _, page, _) = pair();
    here.enable_undo();
    trash(&here, &[page], at(5));
    assert!(here.undo().unwrap());
    assert!(!here.is_trashed(page));
    assert!(here.redo().unwrap());
    assert!(here.is_trashed(page));
    here.restore(page).unwrap();
    assert!(here.undo().unwrap());
    assert!(here.is_trashed(page));
}

/// What undo changed is named for the UI to show, unless it is out of sight.
#[test]
fn a_page_put_back_has_changed_and_one_in_the_trash_has_not() {
    let (here, _, page, block) = pair();
    let start = here.version();
    here.set_text(block, "changed").unwrap();
    trash(&here, &[page], at(5));
    assert!(here.entities_changed_since(&start).unwrap().is_empty());
    let trashed = here.version();
    here.restore(page).unwrap();
    here.commit();
    assert_eq!(
        here.entities_changed_since(&trashed).unwrap(),
        BTreeSet::from([page])
    );
}

#[test]
fn files_named_in_the_trash_are_listed() {
    let (here, _, page, block) = pair();
    here.create_block(Some(block), None, "##blob(abc)").unwrap();
    let elsewhere = here.roots()[1];
    here.create_block(Some(elsewhere), None, "##blob(def)")
        .unwrap();
    assert!(here.trashed_blob_lines().unwrap().is_empty());
    trash(&here, &[page], at(5));
    assert_eq!(here.trashed_blob_lines().unwrap(), ["abc"]);
}

/// What is in the trash as text, with how it got there.
fn outline(graph: &Graph) -> Vec<(common::Tree, Origin)> {
    graph
        .trashed()
        .unwrap()
        .into_iter()
        .map(|t| (tree(graph, t.entity), t.origin))
        .collect()
}

/// A block is deleted here while a device that doesn't know writes under it,
/// and under a block below it: both pieces are found, once, on both devices.
#[test]
fn blocks_written_under_a_deleted_block_are_rescued() {
    let (here, there, page, block) = pair();
    let below = here.create_block(Some(block), None, "below").unwrap();
    sync(&here, &there).unwrap();
    here.delete_block(block).unwrap();
    let late = there.create_block(Some(block), None, "late").unwrap();
    there.create_block(Some(late), None, "more").unwrap();
    let deeper = there.create_block(Some(below), None, "deeper").unwrap();
    sync(&here, &there).unwrap();
    assert!(here.trashed().unwrap().is_empty());

    assert_eq!(here.rescue(at(1)).unwrap(), 2);
    assert_eq!(there.rescue(at(2)).unwrap(), 2);
    sync(&here, &there).unwrap();
    for graph in [&here, &there] {
        assert_eq!(graph.rescue(at(3)).unwrap(), 0, "each is found once");
        assert_eq!(graph.children(page), []);
        assert!(!graph.contains(below), "what was deleted stays deleted");
        let mut found: Vec<_> = outline(graph);
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            found,
            [
                (tree(graph, deeper), Origin::Rescued),
                (tree(graph, late), Origin::Rescued),
            ]
        );
        assert_eq!(found[1].0.children.len(), 1, "with what is under it");
        assert!(graph.trashed().unwrap().iter().all(|t| !t.changed));
    }
    here.restore(late).unwrap();
    assert!(here.roots().contains(&late));
}

/// A block that was moved there is as lost as one that was made there.
#[test]
fn a_block_moved_under_a_deleted_one_is_rescued() {
    let (here, there, page, block) = pair();
    let moved = here.create_block(Some(page), None, "moved").unwrap();
    sync(&here, &there).unwrap();
    here.delete_block(block).unwrap();
    there.move_block(moved, Some(block), None).unwrap();
    sync(&here, &there).unwrap();
    assert_eq!(here.rescue(at(1)).unwrap(), 1);
    let (entity, _, when, _) = only(&here);
    assert_eq!((entity, when), (moved, Some(at(1))));
}

/// Text typed into the deleted block itself, or one that went with it, brings
/// that block back to the trash as itself, once, on both devices.
#[test]
fn a_block_typed_in_after_it_was_deleted_is_rescued() {
    for deleter in [0, 1] {
        for typed_below in [false, true] {
            let (a, b, page, block) = pair();
            let below = a.create_block(Some(block), None, "below").unwrap();
            sync(&a, &b).unwrap();
            let (here, there) = if deleter == 0 { (&a, &b) } else { (&b, &a) };
            here.delete_block(block).unwrap();
            let typed = if typed_below { below } else { block };
            there.splice_text(typed, 0, 0, "late, ").unwrap();
            sync(here, there).unwrap();

            assert_eq!(here.rescue(at(1)).unwrap(), 1);
            assert_eq!(there.rescue(at(2)).unwrap(), 1);
            sync(here, there).unwrap();
            for graph in [here, there] {
                assert_eq!(graph.rescue(at(3)).unwrap(), 0, "found once");
                assert_eq!(graph.children(page), []);
                assert_eq!(only(graph).0, typed);
                assert!(graph.text(typed).unwrap().starts_with("late, "));
                let under = if typed_below { vec![] } else { vec![below] };
                assert_eq!(graph.children(typed), under, "with what was under it");
            }
            here.restore(typed).unwrap();
            assert!(here.roots().contains(&typed));
            here.splice_text(typed, 0, 0, "more ").unwrap();
            sync(here, there).unwrap();
            assert_eq!(here.scan().unwrap(), there.scan().unwrap());
        }
    }
}

/// Taking text out of a deleted block, or typing in it and thinking better of
/// it, leaves nothing to lose.
#[test]
fn a_block_that_lost_text_after_it_was_deleted_stays_deleted() {
    let (here, there, _, block) = pair();
    here.delete_block(block).unwrap();
    there.splice_text(block, 0, 0, "x").unwrap();
    there.splice_text(block, 0, 3, "").unwrap();
    sync(&here, &there).unwrap();
    assert_eq!(here.rescue(at(1)).unwrap(), 0);
}

proptest! {
    /// Whatever is deleted here, a block typed in there meanwhile is still to be
    /// had afterwards on both devices, in its page or in the trash.
    #[test]
    fn nothing_typed_elsewhere_is_lost_to_a_deletion(
        ops in vec(op(), 1..30),
        deleted in vec(any::<bool>(), 30),
        typed in vec(any::<bool>(), 30),
    ) {
        let here = Graph::new_as(NodeId::new(1));
        for op in &ops {
            apply(&here, op);
        }
        here.commit();
        let there = Graph::from_snapshot(&here.snapshot().unwrap()).unwrap();
        there.set_node_id(NodeId::new(2)).unwrap();
        let blocks: Vec<_> = here.scan().unwrap().into_iter().map(|b| b.id).collect();
        for (&block, _) in blocks.iter().zip(&deleted).filter(|(_, d)| **d) {
            // It may have gone with the one it was under.
            if here.contains(block) {
                here.delete_block(block).unwrap();
            }
        }
        let typed: Vec<_> = blocks.iter().zip(&typed).filter(|(_, t)| **t).map(|(&b, _)| b).collect();
        for &block in &typed {
            there.splice_text(block, 0, 0, "typed ").unwrap();
        }
        sync(&here, &there).unwrap();
        here.rescue(at(1)).unwrap();
        there.rescue(at(2)).unwrap();
        sync(&here, &there).unwrap();
        for graph in [&here, &there] {
            prop_assert_eq!(graph.rescue(at(3)).unwrap(), 0);
            for &block in &typed {
                prop_assert!(graph.contains(block));
                prop_assert!(graph.text(block).unwrap().starts_with("typed "));
            }
        }
        prop_assert_eq!(here.scan().unwrap(), there.scan().unwrap());
    }
}

/// The last way to lose what another device wrote in a page: it had been
/// deleted for good.
#[test]
fn blocks_written_in_a_purged_page_are_rescued() {
    let (here, there, page, _) = pair();
    trash(&here, &[page], at(1));
    here.purge(page).unwrap();
    let late = there.create_block(Some(page), None, "late").unwrap();
    sync(&here, &there).unwrap();
    assert_eq!(there.rescue(at(2)).unwrap(), 1);
    assert_eq!(only(&there).0, late);
}

/// An empty block is what a device had just begun: there is nothing to lose.
#[test]
fn an_empty_block_is_rescued_only_for_what_is_under_it() {
    let (here, there, _, block) = pair();
    here.delete_block(block).unwrap();
    there.create_block(Some(block), None, "").unwrap();
    sync(&here, &there).unwrap();
    assert_eq!(here.rescue(at(1)).unwrap(), 0);

    let (here, there, _, block) = pair();
    here.delete_block(block).unwrap();
    let empty = there.create_block(Some(block), None, "").unwrap();
    there.create_block(Some(empty), None, "late").unwrap();
    sync(&here, &there).unwrap();
    assert_eq!(here.rescue(at(1)).unwrap(), 1);
    assert_eq!(only(&here).0, empty);
}

/// After compaction the deletion is no longer in the history to compare with.
#[test]
fn nothing_is_rescued_from_a_deletion_that_was_compacted_away() {
    let (here, _, _, block) = pair();
    here.create_block(Some(block), None, "below").unwrap();
    here.delete_block(block).unwrap();
    here.commit();
    let compacted = here.shallow_snapshot(&here.version()).unwrap();
    let after = Graph::from_snapshot(&compacted).unwrap();
    assert_eq!(after.rescue(at(1)).unwrap(), 0);
}

proptest! {
    /// On one device nothing is late, whatever is deleted.
    #[test]
    fn what_one_device_deletes_stays_deleted(ops in vec(op(), 0..40)) {
        let graph = Graph::new();
        for op in &ops {
            apply(&graph, op);
        }
        let before = graph.scan().unwrap();
        prop_assert_eq!(graph.rescue(at(1)).unwrap(), 0);
        prop_assert_eq!(graph.scan().unwrap(), before);
    }
}
