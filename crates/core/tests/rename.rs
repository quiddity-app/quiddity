//! One entity renamed on devices that were offline from each other.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use common::{sync, sync_all};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::syntax::normalise_name;
use quiddity_core::{BlockId, Graph, Index, NodeId, settle_names};

const REPLICAS: usize = 3;

/// Names with letters in common, which a merge of letters would mix, one that
/// differs from another only in case, and one wider in UTF-16 than in
/// characters.
const NAMES: [&str; 6] = [
    "Jane Smith",
    "Jane Smyth",
    "Janet Smith",
    "janet smith",
    "J. 🦆 Smith",
    "J. 🦆🦆 Smyth",
];

#[derive(Debug, Clone)]
enum Step {
    Rename { replica: usize, name: usize },
    Sync(usize, usize),
    Settle(usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (0..REPLICAS, 0..NAMES.len()).prop_map(|(replica, name)| Step::Rename { replica, name }),
        2 => (0..REPLICAS, 0..REPLICAS).prop_map(|(a, b)| Step::Sync(a, b)),
        2 => (0..REPLICAS).prop_map(Step::Settle),
    ]
}

fn settle(graph: &Graph, writes_as: &[NodeId]) -> usize {
    settle_names(graph, &graph.scan().unwrap(), writes_as).unwrap()
}

fn rename(graph: &Graph, page: BlockId, name: &str) -> bool {
    let renamed = graph.rename_entity(page, name).unwrap();
    graph.commit();
    renamed
}

/// Two replicas of a graph with one page, each of which has renamed it, and
/// then heard from the other: the one whose name was kept comes first.
fn renamed_apart(one: &str, two: &str) -> (Graph, Graph, BlockId) {
    let (a, b) = (Graph::new(), Graph::blank());
    let page = a.create_entity("Jane Smith", &[]).unwrap();
    a.commit();
    sync(&a, &b).unwrap();
    rename(&a, page, one);
    rename(&b, page, two);
    sync(&a, &b).unwrap();
    if a.entity_name(page).unwrap() == one {
        (a, b, page)
    } else {
        (b, a, page)
    }
}

proptest! {
    #![proptest_config(common::config(64))]

    /// However they are interleaved, the name is always one that somebody
    /// chose, and in the end the page answers to every one of them.
    #[test]
    fn no_name_is_mixed_or_lost(steps in vec(step(), 1..30)) {
        let replicas: Vec<Graph> = (0..REPLICAS).map(|i| if i == 0 { Graph::new() } else { Graph::blank() }).collect();
        let page = replicas[0].create_entity(NAMES[0], &[]).unwrap();
        replicas[0].commit();
        sync_all(&replicas).unwrap();
        let mut chosen = vec![NAMES[0]];
        for step in &steps {
            match *step {
                Step::Rename { replica, name } => {
                    if rename(&replicas[replica], page, NAMES[name]) {
                        chosen.push(NAMES[name]);
                    }
                }
                Step::Sync(a, b) => sync(&replicas[a], &replicas[b]).unwrap(),
                Step::Settle(r) => {
                    settle(&replicas[r], &[]);
                }
            }
            for graph in &replicas {
                let name = graph.entity_name(page).unwrap();
                prop_assert!(chosen.contains(&name.as_str()), "{name:?}");
            }
        }
        // Each settles the names it gave once it has heard of the others.
        sync_all(&replicas).unwrap();
        for graph in &replicas {
            settle(graph, &[]);
        }
        sync_all(&replicas).unwrap();
        for graph in &replicas {
            prop_assert_eq!(settle(graph, &[]), 0, "settled for good");
            prop_assert_eq!(graph.text(page).unwrap(), replicas[0].text(page).unwrap());
            prop_assert_eq!(graph.text(page).unwrap().lines().count(), 1);
        }
        // Two devices can each have made the first properties block.
        let graph = &replicas[0];
        let aliases = graph.children(page).into_iter().map(|b| graph.text(b).unwrap()).collect::<Vec<_>>().join("\n");
        let name = normalise_name(&graph.entity_name(page).unwrap());
        for chosen in chosen.iter().map(|n| normalise_name(n)) {
            prop_assert!(
                name == chosen || aliases.lines().any(|l| normalise_name(l) == format!("alias:: {chosen}")),
                "{chosen:?} is lost: {name:?}, {aliases:?}"
            );
        }
    }
}

#[test]
fn the_name_that_loses_is_an_alias() {
    let (kept, lost, page) = renamed_apart("Jane Smyth", "Janet Smith");
    let name = kept.entity_name(page).unwrap();
    assert_eq!(lost.entity_name(page).unwrap(), name);
    assert_eq!(settle(&kept, &[]), 0, "the name isn't this replica's");
    assert_eq!(settle(&lost, &[]), 1);
    let other = ["Jane Smyth", "Janet Smith"]
        .into_iter()
        .find(|n| *n != name)
        .unwrap();
    let index = Index::build(&lost).unwrap();
    assert_eq!(index.named(other), [page]);
}

/// The UI's replica is a new node each time it starts, and the device speaks
/// for the ones before.
#[test]
fn a_device_settles_the_names_its_other_nodes_gave() {
    let (kept, lost, _) = renamed_apart("Jane Smyth", "Janet Smith");
    assert_eq!(settle(&kept, &[lost.node_id()]), 1);
}

#[test]
fn one_name_chosen_twice_is_no_alias() {
    let (_, lost, page) = renamed_apart("Janet Smith", "janet smith");
    assert_eq!(settle(&lost, &[]), 1);
    assert_eq!(lost.text(page).unwrap().lines().count(), 1);
    let aliases = lost.text(lost.children(page)[0]).unwrap();
    assert_eq!(aliases, "alias:: Jane Smith");
}

/// Renaming it again must not leave the other name where nothing says it was
/// one.
#[test]
fn a_rename_takes_in_a_name_that_was_waiting() {
    let (kept, lost, page) = renamed_apart("Jane Smyth", "Janet Smith");
    let waiting = lost.text(page).unwrap();
    rename(&kept, page, "Mrs Smith");
    assert_eq!(kept.text(page).unwrap(), "Mrs Smith\n");
    let index = Index::build(&kept).unwrap();
    for name in waiting.lines() {
        assert_eq!(index.named(name), [page], "{name}");
    }
}

/// Text written under a name by someone who could see it is not a name.
#[test]
fn text_put_under_a_name_is_left() {
    let graph = Graph::new();
    let page = graph.create_entity("Page", &[]).unwrap();
    let end = graph.text_len_utf16(page).unwrap();
    graph.commit();
    graph.splice_text(page, end, 0, "\nand more").unwrap();
    graph.commit();
    assert_eq!(settle(&graph, &[]), 0);
    rename(&graph, page, "New");
    assert_eq!(graph.text(page).unwrap(), "New\nand more");
}

/// Lines that two devices each add to a block are both its text.
#[test]
fn a_block_that_is_not_a_page_is_left() {
    let (a, b) = (Graph::new(), Graph::blank());
    let page = a.create_entity("Page", &[]).unwrap();
    let block = a.create_block(Some(page), None, "").unwrap();
    a.commit();
    sync(&a, &b).unwrap();
    for graph in [&a, &b] {
        graph.splice_text(block, 0, 0, "a line\n").unwrap();
        graph.commit();
    }
    sync(&a, &b).unwrap();
    assert_eq!((settle(&a, &[]), settle(&b, &[])), (0, 0));
    assert_eq!(a.text(block).unwrap(), "a line\na line\n");
}

/// The line end a rename leaves is not part of the name in an export.
#[test]
fn a_renamed_page_is_exported_by_its_name() {
    let graph = Graph::new();
    let page = graph.create_entity("Old", &[]).unwrap();
    rename(&graph, page, "New");
    let text = quiddity_core::outline::export_entity(&graph, page).unwrap();
    assert_eq!(text, "title:: New\nalias:: Old\n\n");
}
