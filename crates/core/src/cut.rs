//! Cutting a node's changes into commits.
//!
//! The op log holds every change a node made, and what each touched. A commit
//! is one block's worth of them, or one change that wasn't an edit to a
//! block's text (a move, a creation, a deletion). The version a commit stands
//! for is rebuilt from the change itself, since Loro records what each change
//! was made on top of, so it is what the device had at that moment, including
//! what it had received from others.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use jiff::Timestamp;
use loro::{ContainerType, ID};

use crate::trash::is_trash;
use crate::{BlockId, Commit, CommitKey, Graph, NodeId, Result, Session, Version};

/// What a change did that history cares about.
#[derive(Debug, PartialEq, Eq)]
enum Touched {
    /// Edits to the text of these blocks only.
    Text(BTreeSet<BlockId>),
    /// Something that changes the tree: a creation, a move or a deletion.
    Structure,
    /// Only bookkeeping, such as the records of history itself. Not a commit,
    /// or recording one would need another.
    Nothing,
}

impl Graph {
    /// The commits for `node`'s changes since the last one recorded for it,
    /// not recorded yet. The first begins a session if `first` says so and
    /// the rest continue it, since the changes arrived together.
    ///
    /// A change that only touched bookkeeping is no commit, and nor is one
    /// whose history was compacted away. Changes in a row that only edited
    /// the text of one block are a single commit. `now` is the time of a
    /// change that recorded none.
    ///
    /// The entity of a commit is read from the tree as it is now, so cut
    /// before importing what others changed: a move that arrived since would
    /// otherwise put an earlier edit in the entity the block went to.
    pub fn cut_commits(&self, node: NodeId, first: Session, now: Timestamp) -> Result<Vec<Commit>> {
        self.cut_commits_after(node, 0, first, now)
    }

    /// [`Graph::cut_commits`], for a caller that knows that there is no commit
    /// left to cut in the first `examined` of `node`'s changes. A run of
    /// changes that only touched bookkeeping is never recorded, so without
    /// this it is looked through again every time, and it only grows.
    pub fn cut_commits_after(
        &self,
        node: NodeId,
        examined: u64,
        first: Session,
        now: Timestamp,
    ) -> Result<Vec<Commit>> {
        let peer = node.get();
        // Compaction can have thrown away changes no record covers. The first
        // commit then starts where the log does, so that a `since` which isn't
        // the last record's count shows the gap.
        let begin = self
            .recorded_count(node)
            .max(self.history_start().count_of(node));
        let mut counter = i32::try_from(begin.max(examined)).unwrap_or(i32::MAX);
        let mut since = begin;
        let mut commits: Vec<Commit> = Vec::new();
        // The commit being built, and the block it is of if it can still grow.
        let mut open: Option<(Commit, Option<BlockId>)> = None;
        while let Some(change) = self.doc().get_change(ID::new(peer, counter)) {
            let until = change.id.counter
                + i32::try_from(change.len).expect("Loro counts operations in an i32");
            // A change can have begun before `counter`, when Loro joined a later edit
            // (the record of a commit, say) onto it: only what follows counts.
            // `until` is past `counter`, which is what makes this loop end.
            let ops = NonZeroUsize::new(
                usize::try_from(until - counter).expect("a change ends after `counter`"),
            )
            .expect("a change has operations after `counter`");
            let touched = self.touched(ID::new(peer, counter), ops.get());
            counter = until;
            let (block, entity) = match &touched {
                Touched::Nothing => continue,
                Touched::Text(blocks) if blocks.len() == 1 => {
                    let block = blocks.first().copied();
                    (block, block.map(|b| self.entity_of(b)))
                }
                _ => (None, None),
            };
            let end = u64::try_from(until).unwrap_or(0);
            let mut version = Version(self.doc().frontiers_to_vv(&change.deps).unwrap_or_default());
            version.0.insert(peer, until);
            if let (Some((commit, Some(open_block))), Some(block)) = (open.as_mut(), block)
                && *open_block == block
            {
                // The same block again, with nothing else in between.
                commit.key.count = end;
                commit.version = version;
                continue;
            }
            if let Some((done, _)) = open.take() {
                since = done.key.count;
                commits.push(done);
            }
            let wall = (change.timestamp > 0)
                .then(|| Timestamp::from_second(change.timestamp).ok())
                .flatten()
                .unwrap_or(now);
            let grows = matches!(touched, Touched::Text(_))
                .then_some(block)
                .flatten();
            open = Some((
                Commit {
                    key: CommitKey { node, count: end },
                    since,
                    version,
                    block,
                    entity,
                    session: if commits.is_empty() {
                        first
                    } else {
                        Session::Continues
                    },
                    content: None,
                    wall,
                },
                grows,
            ));
        }
        commits.extend(open.map(|(commit, _)| commit));
        Ok(commits)
    }

    fn touched(&self, id: ID, len: usize) -> Touched {
        let (blocks, structure) = self.touched_parts(id, len);
        match (structure, blocks.is_empty()) {
            (true, _) => Touched::Structure,
            (false, false) => Touched::Text(blocks),
            (false, true) => Touched::Nothing,
        }
    }

    /// The blocks whose text the operations edited, and whether they also
    /// changed the tree (or a deleted block, which Loro can't place). Loro
    /// joins changes made within a second, so one change can be both.
    pub(crate) fn touched_parts(&self, id: ID, len: usize) -> (BTreeSet<BlockId>, bool) {
        let mut blocks = BTreeSet::new();
        let mut structure = false;
        for container in self.doc().get_changed_containers_in(id, len) {
            // An entity put in the trash, or taken out, is one made or deleted.
            if container.container_type() == ContainerType::Tree || is_trash(&container) {
                structure = true;
            } else if let Some(block) = self.block_with_text(&container) {
                blocks.insert(block);
            } else if self.doc().get_path_to_container(&container).is_none() {
                // Only a deleted block's containers have no path. Loro can't say
                // which block, but the edit was made and is a state the node
                // had: a commit of no one block, rather than none.
                structure = true;
            }
        }
        (blocks, structure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change made while times weren't being recorded has none, so the
    /// commit takes the time it was given.
    #[test]
    fn an_unstamped_change_is_given_the_time_now() -> Result<()> {
        let graph = Graph::blank();
        graph.doc().set_record_timestamp(false);
        graph.create_block(None, None, "x")?;
        graph.commit();
        let now = Timestamp::from_second(1_000_000).expect("a time");
        let commits = graph.cut_commits(graph.node_id(), Session::Begins, now)?;
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].wall, now);
        Ok(())
    }

    /// What compaction threw away isn't covered by any commit, and the first
    /// one cut afterwards says so by starting where the log does.
    #[test]
    fn a_commit_after_compaction_starts_where_the_log_does() -> Result<()> {
        let graph = Graph::new_as(NodeId::new(1));
        graph.create_block(None, None, "x")?;
        graph.commit();
        let compacted = Graph::from_snapshot(&graph.shallow_snapshot(&graph.version())?)?;
        compacted.set_node_id(NodeId::new(1))?;
        let start = compacted.history_start().count_of(NodeId::new(1));
        compacted.create_block(None, None, "y")?;
        compacted.commit();
        let commits =
            compacted.cut_commits(NodeId::new(1), Session::Begins, Timestamp::UNIX_EPOCH)?;
        assert!(start > 0);
        assert_eq!(commits[0].since, start);
        Ok(())
    }
}
