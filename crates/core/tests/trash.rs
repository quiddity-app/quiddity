//! Deleting entities so that they can be put back.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeSet;

use common::{apply, op, sync, tree};
use jiff::Timestamp;
use jiff::civil::Date;
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{BlockId, Graph, Index, NodeId, create_journal};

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
