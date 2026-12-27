//! What the graph's retained history says happened, by node and by entity.
//!
//! This reads the op log the replica still holds (everything from
//! [`Graph::history_start`] on) and the records of commits, and changes
//! nothing. Compaction throws the op log away, oldest first, so the report is
//! as fine-grained as what has been kept: it says how much each node lost, and
//! how many commits tidying has folded away, so that a quiet stretch isn't
//! mistaken for a stretch where nothing happened.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

use jiff::Timestamp;
use loro::ID;

use crate::history::{FOLDED, HISTORY};
use crate::{BlockId, CommitKey, Digest, Graph, NodeId, Session};

/// One retained change. Loro joins changes a node makes within the same second,
/// so one can both edit text and change the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub node: NodeId,
    /// The node's counter at the change's first operation.
    pub counter: i32,
    /// How many operations the change holds.
    pub ops: usize,
    /// When it was made, if that was recorded.
    pub at: Option<Timestamp>,
    /// The entities whose blocks' text it edited, in order.
    pub entities: Vec<BlockId>,
    /// Whether it created, moved or deleted blocks. The op log doesn't say
    /// which entity those were in.
    pub structure: bool,
}

/// What a node did, and what has been lost of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAudit {
    pub node: NodeId,
    /// The device that claimed the node, if any has.
    pub device: Option<String>,
    /// How many of its changes the op log still holds, counted as operations.
    pub retained_ops: u64,
    /// How many operations compaction has thrown away from the start.
    pub dropped_ops: u64,
    /// Changes that edited text, changes that changed the tree (a change can
    /// be both) and changes that did neither: the records of history, devices
    /// and settings.
    pub text: usize,
    pub structure: usize,
    pub bookkeeping: usize,
    /// Changes with no time recorded.
    pub untimed: usize,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// Commits of this node still in history, and those tidying has folded.
    pub commits_kept: usize,
    pub commits_folded: usize,
}

/// What the retained history says about one entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityAudit {
    pub entity: BlockId,
    /// Changes that edited the text of its blocks.
    pub edits: usize,
    /// The nodes that made them, in order.
    pub nodes: Vec<NodeId>,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// Commits kept that touched only this entity.
    pub commits_kept: usize,
}

/// A commit still in history, as its record says. This is what survives
/// compaction of the op log: the record lives in the document, and its content,
/// if it has one, in the blob store, so `dropped` commits can still be listed
/// and read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitAudit {
    pub key: CommitKey,
    pub device: Option<String>,
    /// When the device made it, for display.
    pub at: Timestamp,
    /// The entity it touched, if it touched only one.
    pub entity: Option<BlockId>,
    pub session: Session,
    /// The digest of its content in the blob store, once it has been written.
    pub content: Option<Digest>,
    /// Whether the op log no longer holds the commit's own changes, so that
    /// only its record and its content say what it did.
    pub dropped: bool,
}

/// The report: [`Graph::audit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    /// Whether compaction has thrown any of the op log away.
    pub compacted: bool,
    pub nodes: Vec<NodeAudit>,
    /// Entities with at least one retained edit or kept commit, most recently
    /// edited first.
    pub entities: Vec<EntityAudit>,
    /// Every retained change that wasn't only bookkeeping, newest first. Changes
    /// with no time come last.
    pub events: Vec<Event>,
    /// The commits still in history, newest first by the time their device
    /// recorded, then by key.
    pub commits: Vec<CommitAudit>,
}

/// What the retained history says about one entity: [`Graph::entity_audit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityHistory {
    /// Whether compaction has thrown any of the op log away.
    pub compacted: bool,
    /// Operations compaction has thrown away, over every node: what any of
    /// them did to this entity before then is gone.
    pub dropped_ops: u64,
    /// The entity's row of the report, if it has an edit or a kept commit.
    pub entity: Option<EntityAudit>,
    /// The nodes that edited it, with what each lost.
    pub nodes: Vec<NodeAudit>,
    /// Every retained change that edited its text, newest first. Unlike
    /// [`Audit::events`] this isn't cut short.
    pub events: Vec<Event>,
    /// The commits kept that touched only this entity, newest first.
    pub commits: Vec<CommitAudit>,
}

impl Graph {
    /// Reports what the retained history says about one entity.
    ///
    /// It reads the whole op log, as [`Graph::audit`] does, but keeps only the
    /// entity's changes, so none of them is lost to a limit on how many are
    /// listed.
    #[must_use]
    pub fn entity_audit(&self, id: BlockId) -> EntityHistory {
        let Audit {
            compacted,
            nodes,
            entities,
            events,
            commits,
        } = self.audit();
        let dropped_ops = nodes.iter().map(|n| n.dropped_ops).sum();
        let entity = entities.into_iter().find(|e| e.entity == id);
        let edited_by = entity.as_ref().map(|e| e.nodes.clone()).unwrap_or_default();
        EntityHistory {
            compacted,
            dropped_ops,
            entity,
            nodes: nodes
                .into_iter()
                .filter(|n| edited_by.contains(&n.node))
                .collect(),
            events: events
                .into_iter()
                .filter(|e| e.entities.contains(&id))
                .collect(),
            commits: commits
                .into_iter()
                .filter(|c| c.entity == Some(id))
                .collect(),
        }
    }

    /// Reports the retained history by node and by entity.
    #[must_use]
    pub fn audit(&self) -> Audit {
        let start = self.history_start();
        let end = self.version();
        let (kept, folded) = self.commit_tallies();

        let mut nodes = Vec::new();
        let mut events = Vec::new();
        for node in end.nodes() {
            let peer = node.get();
            let begin = i32::try_from(start.count_of(node)).unwrap_or(i32::MAX);
            let mut audit = NodeAudit {
                node,
                device: self.device_of(node),
                retained_ops: 0,
                dropped_ops: start.count_of(node),
                text: 0,
                structure: 0,
                bookkeeping: 0,
                untimed: 0,
                first: None,
                last: None,
                commits_kept: kept.get(&node).copied().unwrap_or(0),
                commits_folded: folded.get(&node).copied().unwrap_or(0),
            };
            let mut counter = begin;
            while let Some(change) = self.doc().get_change(ID::new(peer, counter)) {
                let until = change.id.counter
                    + i32::try_from(change.len).expect("Loro counts operations in an i32");
                // `until` is past `counter`, which is what makes this loop end.
                let ops = NonZeroUsize::new(
                    usize::try_from(until - counter).expect("a change ends after `counter`"),
                )
                .expect("a change has operations after `counter`")
                .get();
                let at = (change.timestamp > 0)
                    .then(|| Timestamp::from_second(change.timestamp).ok())
                    .flatten();
                let (blocks, structure) = self.touched_parts(ID::new(peer, counter), ops);
                let entities: Vec<BlockId> = blocks
                    .into_iter()
                    .map(|b| self.entity_of(b))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                audit.retained_ops += ops as u64;
                audit.text += usize::from(!entities.is_empty());
                audit.structure += usize::from(structure);
                audit.bookkeeping += usize::from(!structure && entities.is_empty());
                match at {
                    Some(at) => {
                        audit.first = Some(audit.first.map_or(at, |f| f.min(at)));
                        audit.last = Some(audit.last.map_or(at, |l| l.max(at)));
                    }
                    None => audit.untimed += 1,
                }
                if structure || !entities.is_empty() {
                    let event = Event {
                        node,
                        counter,
                        ops,
                        at,
                        entities,
                        structure,
                    };
                    events.push((change.lamport, event));
                }
                counter = until;
            }
            nodes.push(audit);
        }
        // Newest first, the untimed last. Times are to the second, so within
        // one the Lamport clock says which came after which: a change made on
        // top of another has the higher. The node only fixes the order of
        // changes that knew nothing of each other.
        events.sort_by_key(|(lamport, e)| std::cmp::Reverse((e.at, *lamport, e.node)));
        let events: Vec<Event> = events.into_iter().map(|(_, event)| event).collect();

        let mut by_entity: BTreeMap<BlockId, EntityAudit> = BTreeMap::new();
        let fresh = |entity| EntityAudit {
            entity,
            edits: 0,
            nodes: Vec::new(),
            first: None,
            last: None,
            commits_kept: 0,
        };
        for event in &events {
            for &entity in &event.entities {
                let e = by_entity.entry(entity).or_insert_with(|| fresh(entity));
                e.edits += 1;
                if !e.nodes.contains(&event.node) {
                    e.nodes.push(event.node);
                    e.nodes.sort_unstable();
                }
                if let Some(at) = event.at {
                    e.first = Some(e.first.map_or(at, |f| f.min(at)));
                    e.last = Some(e.last.map_or(at, |l| l.max(at)));
                }
            }
        }
        for commit in self.commits() {
            if let Some(entity) = commit.entity {
                by_entity
                    .entry(entity)
                    .or_insert_with(|| fresh(entity))
                    .commits_kept += 1;
            }
        }
        let mut commits: Vec<CommitAudit> = self
            .commits()
            .into_iter()
            .map(|c| CommitAudit {
                device: self.device_of(c.key.node),
                dropped: c.key.count <= start.count_of(c.key.node),
                key: c.key,
                at: c.wall,
                entity: c.entity,
                session: c.session,
                content: c.content,
            })
            .collect();
        commits.sort_by_key(|c| (std::cmp::Reverse(c.at), c.key));
        let mut entities: Vec<_> = by_entity.into_values().collect();
        entities.sort_by_key(|e| std::cmp::Reverse((e.last, e.entity)));

        Audit {
            compacted: start != crate::Version::default(),
            nodes,
            entities,
            events,
            commits,
        }
    }

    /// How many commits each node has in history, and how many tidying has
    /// folded away.
    fn commit_tallies(&self) -> (BTreeMap<NodeId, usize>, BTreeMap<NodeId, usize>) {
        let folded_map = self.doc().get_map(FOLDED);
        let (mut kept, mut folded) = (BTreeMap::new(), BTreeMap::new());
        self.doc().get_map(HISTORY).for_each(|key, _| {
            let Ok(key) = key.parse::<CommitKey>() else {
                return;
            };
            let tally = if folded_map.get(&key.to_string()).is_some() {
                &mut folded
            } else {
                &mut kept
            };
            *tally.entry(key.node).or_insert(0) += 1;
        });
        (kept, folded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Session, Version};

    fn graph_with_two_edits() -> (Graph, BlockId, BlockId) {
        let graph = Graph::new_as(NodeId::new(1));
        let a = graph.create_block(None, None, "A").unwrap();
        let b = graph.create_block(None, None, "B").unwrap();
        graph.set_text(a, "A edited").unwrap();
        graph.commit();
        (graph, a, b)
    }

    #[test]
    fn edits_are_reported_by_node_and_entity() {
        let (graph, a, b) = graph_with_two_edits();
        let audit = graph.audit();
        assert!(!audit.compacted);
        let node = audit
            .nodes
            .iter()
            .find(|n| n.node == NodeId::new(1))
            .unwrap();
        assert_eq!(node.dropped_ops, 0);
        assert_eq!(
            (node.text, node.structure),
            (1, 1),
            "joined, being in one second"
        );
        let entity = audit.entities.iter().find(|e| e.entity == a).unwrap();
        assert_eq!(entity.nodes, [NodeId::new(1)]);
        assert!(entity.edits >= 1);
        // Making a block writes its text, so it counts as an edit too.
        let created = audit.entities.iter().find(|e| e.entity == b).unwrap();
        assert_eq!(created.edits, 1);
        assert_eq!(audit.events.len(), 1);
        assert!(audit.events[0].structure);
    }

    #[test]
    fn compaction_is_reported_as_dropped_operations() {
        let (graph, a, b) = graph_with_two_edits();
        let before = graph.audit().nodes[0].retained_ops;
        let compacted =
            Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
        let audit = compacted.audit();
        assert!(audit.compacted);
        let node = &audit.nodes[0];
        assert_eq!(node.dropped_ops + node.retained_ops, before);
        assert!(node.dropped_ops > 0);
        // Loro keeps the last operation as the base of what is left.
        assert!(node.retained_ops < before);
        assert!(
            audit.entities.iter().all(|e| e.entity != b),
            "B's edits were dropped"
        );
        assert!(audit.entities.iter().any(|e| e.entity == a));
    }

    #[test]
    fn commits_are_tallied_kept_and_folded() {
        let (graph, ..) = graph_with_two_edits();
        let commits = graph
            .cut_commits(NodeId::new(1), Session::Begins, Timestamp::UNIX_EPOCH)
            .unwrap();
        for commit in &commits {
            graph.record_commit(commit).unwrap();
        }
        graph.fold_commits(&[commits[0].key]).unwrap();
        let audit = graph.audit();
        let node = audit
            .nodes
            .iter()
            .find(|n| n.node == NodeId::new(1))
            .unwrap();
        assert_eq!(node.commits_folded, 1);
        assert_eq!(node.commits_kept, commits.len() - 1);
    }

    /// A commit's record outlives the op log that made it: once compaction has
    /// dropped its changes it is still listed, marked as dropped, with its
    /// entity and time, and a folded one is not listed.
    #[test]
    fn kept_commits_are_listed_and_marked_once_their_changes_are_dropped() {
        let (graph, ..) = graph_with_two_edits();
        let commits = graph
            .cut_commits(NodeId::new(1), Session::Begins, Timestamp::UNIX_EPOCH)
            .unwrap();
        for commit in &commits {
            graph.record_commit(commit).unwrap();
        }
        let live = graph.audit();
        assert_eq!(live.commits.len(), commits.len());
        assert!(live.commits.iter().all(|c| !c.dropped));
        let compacted =
            Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
        let audit = compacted.audit();
        assert_eq!(audit.commits.len(), commits.len());
        assert!(audit.commits.iter().all(|c| c.dropped));
        assert_eq!(
            audit.commits.iter().map(|c| c.entity).collect::<Vec<_>>(),
            live.commits.iter().map(|c| c.entity).collect::<Vec<_>>(),
        );
        compacted.fold_commits(&[commits[0].key]).unwrap();
        assert_eq!(compacted.audit().commits.len(), commits.len() - 1);
    }

    /// Each node's changes are told apart by what they did: a creation edits
    /// text and the tree, an edit alone only text, a record of history only
    /// the books, and a change made while times weren't recorded has none.
    #[test]
    fn each_node_is_tallied_by_what_its_changes_did() {
        let main = Graph::new_as(NodeId::new(1));
        let a = main.create_block(None, None, "A").unwrap();
        main.commit();

        let replica = |node: u64, edit: &dyn Fn(&Graph)| {
            let graph = Graph::new_as(NodeId::new(node));
            graph
                .import(&main.updates_since(&Version::default()).unwrap())
                .unwrap();
            edit(&graph);
            graph.commit();
            main.import(&graph.updates_since(&main.version()).unwrap())
                .unwrap();
        };
        replica(2, &|g| g.set_text(a, "A edited").unwrap());
        replica(3, &|g| {
            g.record_horizon("x", "y", &g.heads()).unwrap();
        });
        let untimed = Graph::blank();
        untimed.doc().set_record_timestamp(false);
        untimed.create_block(None, None, "B").unwrap();
        untimed.commit();
        main.import(&untimed.updates_since(&main.version()).unwrap())
            .unwrap();
        let untimed_node = untimed.node_id();

        let audit = main.audit();
        let tally = |node: u64| {
            let n = audit
                .nodes
                .iter()
                .find(|n| n.node == NodeId::new(node))
                .unwrap();
            (
                n.text,
                n.structure,
                n.bookkeeping,
                n.untimed,
                n.first.is_some(),
            )
        };
        // The graph's first change (its schema) may or may not have been joined
        // to this one, depending on whether a second passed between them.
        let (text, structure, _, untimed, timed) = tally(1);
        assert_eq!((text, structure, untimed, timed), (1, 1, 0, true));
        assert_eq!(
            tally(2),
            (1, 0, 1, 0, true),
            "its edit, and a record the replica made on joining"
        );
        assert_eq!(tally(3), (0, 0, 2, 0, true));
        assert_eq!(
            tally(untimed_node.get()),
            (1, 1, 0, 1, false),
            "nothing it did was timed"
        );
        let ops: u64 = audit.nodes.iter().map(|n| n.retained_ops).sum();
        assert_eq!(ops, main.version().changes_beyond(&Version::default()));
        assert_eq!(audit.events.len(), 3, "bookkeeping is not an event");
        // Untimed events come last.
        assert!(audit.events[2].at.is_none() && audit.events[0].at.is_some());
        let edited = audit.entities.iter().find(|e| e.entity == a).unwrap();
        assert_eq!(edited.nodes, [NodeId::new(1), NodeId::new(2)]);
        assert_eq!(edited.edits, 2);
    }

    /// A commit that touched one entity is counted for it while it is kept,
    /// and not once tidying has folded it.
    #[test]
    fn a_change_made_on_top_of_another_in_the_same_second_is_the_newer() {
        // In the future: Loro never dates a change before those it follows, so
        // a past second would give way to the clock the graph was made at.
        let same = 4_000_000_000;
        // Whichever of the two nodes sorts first.
        for (first, second) in [(1, 2), (2, 1)] {
            let graph = Graph::new_as(NodeId::new(first));
            let a = graph.create_block(None, None, "A").unwrap();
            graph.doc().set_next_commit_timestamp(same);
            graph.commit();
            let other = Graph::new_as(NodeId::new(second));
            other
                .import(&graph.updates_since(&Version::default()).unwrap())
                .unwrap();
            other.commit();
            other.set_text(a, "A edited").unwrap();
            other.doc().set_next_commit_timestamp(same);
            other.commit();

            let events = other.audit().events;
            let at = Timestamp::from_second(same).ok();
            assert_eq!(
                [events[0].at, events[1].at],
                [at; 2],
                "the times say nothing"
            );
            assert_eq!(
                events.iter().map(|e| e.node.get()).collect::<Vec<_>>(),
                [second, first]
            );
        }
    }

    #[test]
    fn a_kept_commit_counts_for_its_entity() {
        let main = Graph::new_as(NodeId::new(1));
        let a = main.create_block(None, None, "A").unwrap();
        main.commit();
        let other = Graph::new_as(NodeId::new(2));
        other
            .import(&main.updates_since(&Version::default()).unwrap())
            .unwrap();
        other.set_text(a, "A edited").unwrap();
        other.commit();
        let commits = other
            .cut_commits(NodeId::new(2), Session::Begins, Timestamp::UNIX_EPOCH)
            .unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].entity, Some(a));
        other.record_commit(&commits[0]).unwrap();

        let kept = |g: &Graph| {
            g.audit()
                .entities
                .iter()
                .find(|e| e.entity == a)
                .unwrap()
                .commits_kept
        };
        assert_eq!(kept(&other), 1);
        other.fold_commits(&[commits[0].key]).unwrap();
        assert_eq!(kept(&other), 0);
    }

    /// One entity's history holds only its own changes and commits, however
    /// many others there are, and the nodes that made them.
    #[test]
    fn an_entity_has_only_its_own_history() {
        let main = Graph::new_as(NodeId::new(1));
        let a = main.create_block(None, None, "A").unwrap();
        let b = main.create_block(None, None, "B").unwrap();
        main.commit();
        let other = Graph::new_as(NodeId::new(2));
        other
            .import(&main.updates_since(&Version::default()).unwrap())
            .unwrap();
        other.set_text(a, "A edited").unwrap();
        other.commit();
        let commits = other
            .cut_commits(NodeId::new(2), Session::Begins, Timestamp::UNIX_EPOCH)
            .unwrap();
        for commit in &commits {
            other.record_commit(commit).unwrap();
        }
        main.import(&other.updates_since(&main.version()).unwrap())
            .unwrap();

        let history = other.entity_audit(a);
        assert!(!history.compacted);
        assert_eq!(history.dropped_ops, 0);
        assert_eq!(history.entity.as_ref().unwrap().entity, a);
        assert_eq!(
            history.nodes.iter().map(|n| n.node).collect::<Vec<_>>(),
            [NodeId::new(1), NodeId::new(2)]
        );
        assert!(!history.events.is_empty());
        assert!(history.events.iter().all(|e| e.entities.contains(&a)));
        assert!(history.commits.iter().all(|c| c.entity == Some(a)));
        assert_eq!(history.commits.len(), 1);

        // B was made by node 1 alone, and no commit of it was kept.
        let history = other.entity_audit(b);
        assert_eq!(history.nodes.len(), 1);
        assert_eq!(history.nodes[0].node, NodeId::new(1));
        assert!(history.events.iter().all(|e| e.entities.contains(&b)));
        assert!(history.commits.is_empty());
    }

    /// An entity with no retained edit has no row, and nothing listed.
    #[test]
    fn an_entity_with_nothing_retained_has_an_empty_history() {
        let (graph, a, _) = graph_with_two_edits();
        let compacted =
            Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
        let history = compacted.entity_audit(BlockId::from_parts(9, 9));
        assert!(history.compacted);
        assert!(history.dropped_ops > 0);
        assert_eq!(history.entity, None);
        assert!(
            history.nodes.is_empty() && history.events.is_empty() && history.commits.is_empty()
        );
        assert!(compacted.entity_audit(a).entity.is_some());
    }
}
