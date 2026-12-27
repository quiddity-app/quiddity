//! What a change is said to have done is what differs between the graph its
//! node had just before it and the one it had just after.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::{BTreeMap, HashMap};

use common::{Step, apply, config, layout, op, replicas, step, sync, sync_all};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{
    BlockChange, BlockId, BlockThen, ChangedBlock, Error, Graph, Index, NodeId, Place, Version,
};

type Layout = Vec<(BlockId, Option<BlockId>, String)>;

/// The layouts each node had, by how many of its own operations it had made:
/// just before the next, and just after the last.
#[derive(Default)]
struct Truth {
    before: BTreeMap<(NodeId, u64), Layout>,
    after: BTreeMap<(NodeId, u64), Layout>,
}

fn run(steps: &[Step]) -> (Vec<Graph>, Truth) {
    let graphs = replicas();
    let mut truth = Truth::default();
    // Making the graph wrote its schema, and no blocks.
    truth.before.insert((graphs[0].node_id(), 0), Vec::new());
    for step in steps {
        match step {
            Step::Edit(r, op) => {
                let graph = &graphs[*r];
                let at = || (graph.node_id(), graph.version().count_of(graph.node_id()));
                let (start, was) = (at(), layout(graph));
                apply(graph, op);
                if at() != start {
                    truth.before.insert(start, was);
                    truth.after.insert(at(), layout(graph));
                }
            }
            Step::Sync(a, b) if a != b => sync(&graphs[*a], &graphs[*b]).unwrap(),
            Step::Sync(..) => {}
        }
    }
    (graphs, truth)
}

/// A layout that can be asked about its blocks.
struct Known<'a> {
    blocks: HashMap<BlockId, (usize, Option<BlockId>, &'a str)>,
}

impl<'a> Known<'a> {
    fn of(layout: &'a Layout) -> Self {
        Self {
            blocks: layout
                .iter()
                .enumerate()
                .map(|(at, (id, parent, text))| (*id, (at, *parent, text.as_str())))
                .collect(),
        }
    }

    fn block(&self, id: BlockId) -> BlockThen {
        BlockThen {
            id,
            text: self.blocks[&id].2.to_owned(),
        }
    }

    fn entity(&self, mut id: BlockId) -> BlockThen {
        while let Some(parent) = self.blocks[&id].1 {
            id = parent;
        }
        self.block(id)
    }

    fn place(&self, id: BlockId) -> Place {
        Place {
            entity: self.entity(id),
            parent: self.blocks[&id].1.map(|p| self.block(p)),
        }
    }

    /// The children of `parent` that `other` also has there, in order.
    fn shared_children(&self, parent: Option<BlockId>, other: &Self) -> Vec<BlockId> {
        let mut found: Vec<_> = self
            .blocks
            .iter()
            .filter(|(id, (_, p, _))| {
                *p == parent && other.blocks.get(id).is_some_and(|(_, p, _)| *p == parent)
            })
            .map(|(id, (at, ..))| (*at, *id))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, id)| id).collect()
    }
}

/// Checks `changes` against the layouts before and after them.
fn check(changes: &[ChangedBlock], was: &Layout, is: &Layout) -> Result<(), TestCaseError> {
    let (before, after) = (Known::of(was), Known::of(is));
    let mut expected = Vec::new();
    for (id, _, text) in is {
        match before.blocks.get(id) {
            None => expected.push(ChangedBlock {
                block: *id,
                entity: after.entity(*id),
                change: BlockChange::Added { text: text.clone() },
            }),
            Some((_, _, from)) if from != text => expected.push(ChangedBlock {
                block: *id,
                entity: after.entity(*id),
                change: BlockChange::Edited {
                    from: (*from).to_owned(),
                    to: text.clone(),
                },
            }),
            Some(_) => {}
        }
        if before
            .blocks
            .get(id)
            .is_some_and(|(_, parent, _)| *parent != after.blocks[id].1)
        {
            expected.push(ChangedBlock {
                block: *id,
                entity: after.entity(*id),
                change: BlockChange::Moved {
                    text: text.clone(),
                    from: before.place(*id),
                    to: after.place(*id),
                },
            });
        }
    }
    for (id, _, text) in was {
        if !after.blocks.contains_key(id) {
            expected.push(ChangedBlock {
                block: *id,
                entity: before.entity(*id),
                change: BlockChange::Removed { text: text.clone() },
            });
        }
    }
    // Which of a block's siblings moved, when their order changed, is for the
    // change to say: only that some did can be told from outside.
    let (reordered, others): (Vec<_>, Vec<_>) = changes.iter().cloned().partition(|c| {
        matches!(&c.change, BlockChange::Moved { from, to, .. }
            if from.parent.as_ref().map(|p| p.id) == to.parent.as_ref().map(|p| p.id))
    });
    let sorted = |mut all: Vec<ChangedBlock>| {
        all.sort_by_key(|c| (c.block, format!("{:?}", c.change)));
        all
    };
    prop_assert_eq!(sorted(others), sorted(expected));
    for change in &reordered {
        let BlockChange::Moved { text, from, to } = &change.change else {
            unreachable!("only moves were kept")
        };
        prop_assert_eq!(text, after.blocks[&change.block].2);
        prop_assert_eq!(from, &before.place(change.block));
        prop_assert_eq!(to, &after.place(change.block));
    }
    let parents = is.iter().map(|(id, ..)| Some(*id)).chain([None]);
    for parent in parents {
        if before.shared_children(parent, &after) != after.shared_children(parent, &before) {
            prop_assert!(
                reordered.iter().any(|c| after.blocks[&c.block].1 == parent),
                "the order under {parent:?} changed and nothing says so"
            );
        }
    }
    // A block comes after the one it is under, if both are listed.
    let first_at = |id| changes.iter().position(|c| c.block == id);
    for change in changes {
        if let Some((_, Some(parent), _)) = after.blocks.get(&change.block) {
            prop_assert!(first_at(*parent) < first_at(change.block));
        }
    }
    Ok(())
}

/// Whether what is there after the changes is listed in the order it is there.
fn in_order(changes: &[ChangedBlock], is: &Layout) -> bool {
    let after = Known::of(is);
    changes
        .iter()
        .filter_map(|c| after.blocks.get(&c.block).map(|(at, ..)| *at))
        .is_sorted()
}

fn end_of(counter: i32, ops: usize) -> u64 {
    u64::try_from(counter).unwrap() + ops as u64
}

proptest! {
    #![proptest_config(config(64))]

    /// Whatever else others did, before it, meanwhile and since.
    #[test]
    fn a_change_did_what_differs_across_it(steps in vec(step(), 0..30)) {
        let (graphs, truth) = run(&steps);
        sync_all(&graphs).unwrap();
        let graph = &graphs[0];
        for event in graph.audit().events {
            let start = (event.node, u64::try_from(event.counter).unwrap());
            let end = (event.node, end_of(event.counter, event.ops));
            let changes = graph.change_contents(event.node, event.counter, event.ops).unwrap();
            check(&changes, &truth.before[&start], &truth.after[&end])?;
        }
        // Loro joins edits made within a second, and part of what it joined
        // can be asked about too.
        for ((node, count), is) in &truth.after {
            let (&(_, start), was) = truth.before.range(..(*node, *count)).next_back().unwrap();
            let counter = i32::try_from(start).unwrap();
            let ops = usize::try_from(count - start).unwrap();
            let changes = graph.change_contents(*node, counter, ops).unwrap();
            check(&changes, was, is)?;
        }
        prop_assert_eq!(layout(graph), layout(&graphs[1]), "asking changed nothing");
    }

    /// One node's blocks each have a place of their own. Two nodes can put
    /// blocks in one place at once, and which comes first is then Loro's to say.
    #[test]
    fn a_change_is_told_in_document_order(ops in vec(op(), 0..20)) {
        let steps: Vec<_> = ops.into_iter().map(|op| Step::Edit(0, op)).collect();
        let (graphs, truth) = run(&steps);
        for event in graphs[0].audit().events {
            let changes = graphs[0]
                .change_contents(event.node, event.counter, event.ops)
                .unwrap();
            let is = &truth.after[&(event.node, end_of(event.counter, event.ops))];
            prop_assert!(in_order(&changes, is), "{changes:?}");
        }
    }
}

fn two_edits() -> (Graph, BlockId) {
    let graph = Graph::new_as(NodeId::new(1));
    let a = graph.create_block(None, None, "A").unwrap();
    graph.commit();
    let other = Graph::new_as(NodeId::new(2));
    other
        .import(&graph.updates_since(&Version::default()).unwrap())
        .unwrap();
    other.set_text(a, "A edited").unwrap();
    other.commit();
    (other, a)
}

/// A change whose beginning compaction has thrown away can't be measured, and
/// one that never was isn't guessed at.
#[test]
fn a_change_that_is_not_held_is_refused() {
    let (graph, _) = two_edits();
    let event = graph.audit().events[0].clone();
    let whole = |g: &Graph| g.change_contents(event.node, event.counter, event.ops);
    assert_eq!(whole(&graph).unwrap().len(), 1);
    for (node, counter, ops) in [
        (NodeId::new(9), 0, 1),
        (event.node, -1, 1),
        (event.node, event.counter, event.ops + 1000),
        (event.node, event.counter, usize::MAX),
    ] {
        assert!(matches!(
            graph.change_contents(node, counter, ops),
            Err(Error::NotApplied)
        ));
    }
    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    assert!(matches!(whole(&compacted), Err(Error::BeforeHistory)));
    let left = compacted.audit().events;
    assert!(!left.is_empty(), "the last operation is kept");
    for event in left {
        let read = compacted.change_contents(event.node, event.counter, event.ops);
        assert!(matches!(read, Err(Error::BeforeHistory)), "{read:?}");
    }
}

/// What is made after compaction can be told, whoever makes it.
#[test]
fn a_change_made_since_compaction_is_read() {
    let (graph, a) = two_edits();
    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    compacted.set_node_id(NodeId::new(3)).unwrap();
    compacted.delete_block(a).unwrap();
    compacted.commit();
    let event = compacted.audit().events[0].clone();
    assert_eq!(event.node, NodeId::new(3));
    let changes = compacted
        .change_contents(event.node, event.counter, event.ops)
        .unwrap();
    let text = "A edited".to_owned();
    assert_eq!(
        changes,
        [ChangedBlock {
            block: a,
            entity: BlockThen {
                id: a,
                text: text.clone()
            },
            change: BlockChange::Removed { text },
        }]
    );
}

/// Reading a change moves Loro through history and back, which must not cost
/// someone their undo.
#[test]
fn a_change_can_be_read_without_forgetting_what_can_be_undone() {
    let (graph, a) = two_edits();
    graph.enable_undo();
    graph.set_text(a, "A edited again").unwrap();
    graph.commit();
    for event in graph.audit().events {
        graph
            .change_contents(event.node, event.counter, event.ops)
            .unwrap();
    }
    assert!(graph.undo().unwrap());
    assert_eq!(graph.text(a).unwrap(), "A edited");
}

/// Deleting an entity only marks it, so its blocks have nothing to say of it.
#[test]
fn an_entity_put_in_the_trash_and_taken_out_says_so() {
    let (graph, block) = two_edits();
    let page = graph.entity_of(block);
    // What the edit made between two versions did.
    let did = |edit: &dyn Fn()| {
        let start = graph.version().count_of(graph.node_id());
        edit();
        let end = graph.version().count_of(graph.node_id());
        let start = i32::try_from(start).unwrap();
        let ops = usize::try_from(end).unwrap() - usize::try_from(start).unwrap();
        graph
            .change_contents(graph.node_id(), start, ops)
            .unwrap()
            .into_iter()
            .map(|c| (c.block, c.change))
            .collect::<Vec<_>>()
    };
    let trash = |at| {
        let at = jiff::Timestamp::from_second(at).ok();
        let index = Index::build(&graph).unwrap();
        graph.trash(&index, &[page].into(), at).unwrap();
    };
    let text = graph.text(page).unwrap();

    // Dates are another map keyed by block: writing one trashes nothing.
    let then = jiff::Timestamp::UNIX_EPOCH;
    assert_eq!(did(&|| graph.set_dates(page, then, then).unwrap()), []);

    let trashed = vec![(page, BlockChange::Trashed { text: text.clone() })];
    assert_eq!(did(&|| trash(1)), trashed);
    // It is in the trash already.
    assert_eq!(did(&|| trash(2)), []);
    let restored = vec![(page, BlockChange::Restored { text })];
    assert_eq!(did(&|| assert!(graph.restore(page).unwrap())), restored);

    trash(3);
    let purged = did(&|| assert!(graph.purge(page).unwrap()));
    assert!(!purged.is_empty());
    assert!(
        purged
            .iter()
            .all(|(_, change)| matches!(change, BlockChange::Removed { .. })),
        "{purged:?}"
    );
}
