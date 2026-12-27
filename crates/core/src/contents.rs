//! What one retained change did, block by block: the contents behind a row of
//! [`Graph::audit`].
//!
//! Loro can say how two versions differ, but as steps (keep three characters,
//! drop five) from a state it doesn't give. [`Then`] is that state: a graph as
//! it is now, with the blocks that have changed since laid over it, so that
//! nothing need be read for the blocks that haven't.

use std::collections::{BTreeSet, HashMap};

use loro::event::{Diff, DiffBatch};
use loro::{
    Container, ContainerID, ContainerTrait, ContainerType, ExportMode, ID, TextDelta,
    TreeExternalDiff, TreeID, TreeParentId, ValueOrContainer,
};

use crate::graph::{BLOCKS, TEXT};
use crate::trash::is_trash;
use crate::{BlockId, Error, Graph, NodeId, Result, Version};

/// How many operations may have followed a change for it to be read by going
/// back over them.
const NEAR: u64 = 50_000;

/// How to get at the state a change was made in. Both say the same of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Go back over what has happened since. Milliseconds for a recent change,
    /// but the cost grows faster than the distance: half a minute for a million
    /// operations.
    Back,
    /// Copy the graph as it was. About half a second at 38,000 blocks, whenever
    /// the change was made.
    Copy,
}

impl Route {
    /// The quicker one to a change that `since` operations have followed.
    fn past(since: u64) -> Self {
        if since <= NEAR {
            Self::Back
        } else {
            Self::Copy
        }
    }
}

/// A block as it was at the time, which may since have changed or gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockThen {
    pub id: BlockId,
    pub text: String,
}

/// Where a block was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub entity: BlockThen,
    /// The block it was under, or `None` for an entity.
    pub parent: Option<BlockThen>,
}

/// What a change did to one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockChange {
    Added {
        text: String,
    },
    Removed {
        text: String,
    },
    Edited {
        from: String,
        to: String,
    },
    /// Put somewhere else, or elsewhere among its siblings if `from` and `to`
    /// are the same. The blocks under it went with it, and aren't listed.
    Moved {
        text: String,
        from: Place,
        to: Place,
    },
    /// Put in the trash: how an entity is deleted. Its blocks are still there,
    /// and aren't listed.
    Trashed {
        text: String,
    },
    /// Taken out of the trash.
    Restored {
        text: String,
    },
}

/// A block a change touched, and what it did to it. One both edited and moved
/// is listed for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedBlock {
    pub block: BlockId,
    /// The entity it was in after the change, or before it if it was removed.
    pub entity: BlockThen,
    pub change: BlockChange,
}

/// A block's parent, and its place among its siblings: text that sorts as they
/// do.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Position {
    parent: Option<BlockId>,
    among: String,
}

/// What happened to a block's place.
#[derive(Debug, PartialEq, Eq)]
enum Placed {
    Made,
    Deleted,
    Moved,
}

impl Placed {
    /// What took a block from `was` to `is`, or `None` if nothing did. A diff
    /// names blocks that ended where they began, having been made and deleted
    /// again, or the other way about.
    fn between(was: Option<Position>, is: Option<Position>) -> Option<Self> {
        match (was, is) {
            (None, Some(_)) => Some(Self::Made),
            (Some(_), None) => Some(Self::Deleted),
            (Some(was), Some(is)) if was != is => Some(Self::Moved),
            _ => None,
        }
    }
}

/// Where a block comes in document order: its place and those of the blocks
/// it is under, outermost first.
type Order = Vec<(String, BlockId)>;

/// The graph at some version, as what differs from the graph now.
#[derive(Debug, Clone)]
struct Then<'a> {
    graph: &'a Graph,
    /// The blocks that were somewhere else, or `None` for one that wasn't
    /// there. Blocks under one that wasn't aren't listed.
    positions: HashMap<BlockId, Option<Position>>,
    /// The blocks `positions` has put under each, some of which may have gone
    /// somewhere else after.
    under: HashMap<BlockId, Vec<BlockId>>,
    texts: HashMap<BlockId, String>,
    /// The blocks that have gone since, by the container their text was in.
    /// Loro can place the container of one that is still here.
    gone: HashMap<ContainerID, BlockId>,
}

fn block_id(id: TreeID) -> BlockId {
    BlockId::from_parts(id.peer, id.counter)
}

fn tree_id(id: BlockId) -> TreeID {
    let (peer, counter) = id.parts();
    TreeID::new(peer, counter)
}

fn parent_of(parent: TreeParentId) -> Option<BlockId> {
    match parent {
        TreeParentId::Node(id) => Some(block_id(id)),
        _ => None,
    }
}

/// `text` with `delta`, which counts in characters, applied.
fn edited(text: &str, delta: &[TextDelta]) -> String {
    let mut rest = text.chars();
    let mut out = String::with_capacity(text.len());
    for step in delta {
        match step {
            TextDelta::Retain { retain, .. } => out.extend(rest.by_ref().take(*retain)),
            TextDelta::Insert { insert, .. } => out.push_str(insert),
            TextDelta::Delete { delete } => rest.by_ref().take(*delete).for_each(drop),
        }
    }
    out.extend(rest);
    out
}

impl<'a> Then<'a> {
    fn now(graph: &'a Graph) -> Self {
        Self {
            graph,
            positions: HashMap::new(),
            under: HashMap::new(),
            texts: HashMap::new(),
            gone: HashMap::new(),
        }
    }

    /// This state with `diff`, which begins at it, applied.
    fn with(mut self, diff: &DiffBatch) -> Self {
        // A block that comes back does so with all its text, so what it said
        // before it went is no part of it. The tree comes first in a diff, and
        // a block's map, which names its text, before the text.
        for (container, diff) in diff.iter() {
            match diff {
                Diff::Tree(tree) => {
                    for item in &tree.diff {
                        let block = block_id(item.target);
                        let position = match &item.action {
                            TreeExternalDiff::Create {
                                parent, position, ..
                            } => {
                                self.clear(block);
                                Some((parent, position))
                            }
                            TreeExternalDiff::Move {
                                parent, position, ..
                            } => Some((parent, position)),
                            TreeExternalDiff::Delete { .. } => None,
                        };
                        let position = position.map(|(parent, position)| Position {
                            parent: parent_of(*parent),
                            among: position.to_string(),
                        });
                        if let Some(parent) = position.as_ref().and_then(|p| p.parent) {
                            self.under.entry(parent).or_default().push(block);
                        }
                        self.positions.insert(block, position);
                    }
                }
                Diff::Map(map) => {
                    if let ContainerID::Normal {
                        peer,
                        counter,
                        container_type: ContainerType::Map,
                    } = container
                        && let Some(Some(ValueOrContainer::Container(Container::Text(text)))) =
                            map.updated.get(TEXT)
                    {
                        self.gone
                            .insert(text.id(), BlockId::from_parts(*peer, *counter));
                    }
                }
                Diff::Text(delta) => {
                    if let Some(block) = self.block_of(container) {
                        let text = edited(&self.text(block), delta);
                        self.texts.insert(block, text);
                    }
                }
                _ => {}
            }
        }
        self
    }

    /// Readies a block to be made. It may have been here before: Loro can delete
    /// a block and make it again within one diff, and then what was under it
    /// went when it did, and comes back only if it is made again too.
    fn clear(&mut self, block: BlockId) {
        self.texts.insert(block, String::new());
        for child in self.graph.children(block) {
            self.positions.entry(child).or_insert(None);
        }
        for child in self.under.remove(&block).unwrap_or_default() {
            if let Some(position) = self.positions.get_mut(&child)
                && position.as_ref().is_some_and(|p| p.parent == Some(block))
            {
                *position = None;
            }
        }
    }

    fn block_of(&self, text: &ContainerID) -> Option<BlockId> {
        self.gone
            .get(text)
            .copied()
            .or_else(|| self.graph.block_with_text(text))
    }

    fn text(&self, block: BlockId) -> String {
        self.texts
            .get(&block)
            .cloned()
            .unwrap_or_else(|| self.graph.text(block).unwrap_or_default())
    }

    /// Whether the block was in the graph.
    fn has(&self, block: BlockId) -> bool {
        match self.positions.get(&block) {
            Some(None) => false,
            Some(Some(position)) => position.parent.is_none_or(|parent| self.has(parent)),
            None => {
                self.graph.contains(block)
                    && self
                        .graph
                        .parent(block)
                        .is_none_or(|parent| self.has(parent))
            }
        }
    }

    /// Where a block was, if it was there.
    fn position(&self, block: BlockId) -> Option<Position> {
        if !self.has(block) {
            return None;
        }
        self.positions.get(&block).cloned().unwrap_or_else(|| {
            let among = self
                .graph
                .doc()
                .get_tree(BLOCKS)
                .fractional_index(tree_id(block))?;
            Some(Position {
                parent: self.graph.parent(block),
                among,
            })
        })
    }

    fn block(&self, id: BlockId) -> BlockThen {
        BlockThen {
            id,
            text: self.text(id),
        }
    }

    fn place(&self, block: BlockId) -> (Place, Order) {
        let mut order = Vec::new();
        let mut entity = block;
        let mut up = Some(block);
        while let Some(id) = up {
            entity = id;
            let position = self.position(id);
            up = position.as_ref().and_then(|p| p.parent);
            order.push((position.map(|p| p.among).unwrap_or_default(), id));
        }
        order.reverse();
        let parent = self.position(block).and_then(|p| p.parent);
        let place = Place {
            entity: self.block(entity),
            parent: parent.map(|p| self.block(p)),
        };
        (place, order)
    }
}

/// The blocks a diff makes, moves or deletes.
fn tree_targets(diff: &DiffBatch) -> impl Iterator<Item = BlockId> {
    diff.iter()
        .filter_map(|(_, diff)| match diff {
            Diff::Tree(tree) => Some(tree.diff.iter().map(|item| block_id(item.target)).collect()),
            _ => None,
        })
        .flat_map(|targets: Vec<_>| targets)
}

/// The entities a diff puts in the trash (`true`) or takes out of it, whether or
/// not they were there already.
fn trash_marks(diff: &DiffBatch) -> HashMap<BlockId, bool> {
    diff.iter()
        .filter_map(|(container, diff)| match diff {
            Diff::Map(map) if is_trash(container) => Some(&map.updated),
            _ => None,
        })
        .flatten()
        .filter_map(|(id, mark)| Some((id.parse().ok()?, mark.is_some())))
        .collect()
}

impl Graph {
    /// What the change of `ops` operations by `node` from `counter` on did (an
    /// [`Event`](crate::Event) names one so), in document order, an entity at a
    /// time. It is measured from what the node had when it made the change, so
    /// what others did meanwhile is no part of it. A change that undid itself
    /// did nothing. Blocks that two nodes put in one place at once are in the
    /// order of their IDs, which may not be the order Loro gives them.
    ///
    /// This rebuilds a state the graph was in (`Route` says how), so it is for a
    /// change someone asks about, not for every one listed. One made on top of
    /// history that has been compacted away is [`Error::BeforeHistory`].
    pub fn change_contents(
        &self,
        node: NodeId,
        counter: i32,
        ops: usize,
    ) -> Result<Vec<ChangedBlock>> {
        self.commit();
        let (before, after) = self.around(node, counter, ops)?;
        let route = Route::past(self.version().changes_beyond(&after));
        self.changed_by(route, &before, &after)
    }

    /// What `node` has done since it had made `from` operations (a
    /// [`Version::count_of`]), change by change, each as
    /// [`Graph::change_contents`] says it. It is for reading back what has
    /// just been written: what other nodes did meanwhile is no part of it.
    pub fn contents_by(&self, node: NodeId, from: u64) -> Result<Vec<ChangedBlock>> {
        self.commit();
        let to = i32::try_from(self.version().count_of(node)).map_err(|_| Error::NotApplied)?;
        let mut counter = i32::try_from(from).map_err(|_| Error::NotApplied)?;
        let mut changes = Vec::new();
        while counter < to {
            let change = self
                .doc()
                .get_change(ID::new(node.get(), counter))
                .ok_or(Error::NotApplied)?;
            // Loro's changes don't stop where the caller's began or end.
            let end = i32::try_from(change.len)
                .ok()
                .and_then(|len| change.id.counter.checked_add(len))
                .map_or(to, |end| end.min(to));
            let ops = usize::try_from(end - counter).map_err(|_| Error::NotApplied)?;
            changes.extend(self.change_contents(node, counter, ops)?);
            counter = end;
        }
        Ok(changes)
    }

    fn changed_by(
        &self,
        route: Route,
        before: &Version,
        after: &Version,
    ) -> Result<Vec<ChangedBlock>> {
        match route {
            Route::Back => changed(self, before, after),
            Route::Copy => changed(&self.just_after(before, after)?, before, after),
        }
    }

    /// A copy of the graph as it was at `after`, whose history begins at
    /// `before`.
    fn just_after(&self, before: &Version, after: &Version) -> Result<Graph> {
        let doc = self.doc();
        let frontiers = doc.vv_to_frontiers(&before.0);
        let copy = Graph::from_snapshot(&doc.export(ExportMode::state_only(Some(&frontiers)))?)?;
        let spans: Vec<_> = after.0.sub_iter(&before.0).collect();
        copy.import(&doc.export(ExportMode::updates_in_range(spans))?)?;
        Ok(copy)
    }

    /// The versions just before and just after a change.
    fn around(&self, node: NodeId, counter: i32, ops: usize) -> Result<(Version, Version)> {
        let peer = node.get();
        if u64::try_from(counter).is_ok_and(|c| c < self.history_start().count_of(node)) {
            return Err(Error::BeforeHistory);
        }
        let change = self
            .doc()
            .get_change(ID::new(peer, counter))
            .ok_or(Error::NotApplied)?;
        let end = i32::try_from(ops)
            .ok()
            .and_then(|ops| counter.checked_add(ops))
            .filter(|&end| {
                usize::try_from(end - change.id.counter).is_ok_and(|len| len <= change.len)
            })
            .ok_or(Error::NotApplied)?;
        let deps = self
            .doc()
            .frontiers_to_vv(&change.deps)
            .ok_or(Error::BeforeHistory)?;
        let mut before = Version(deps);
        before.0.insert(peer, counter);
        // Compaction keeps the last operations it reached, but the state it
        // keeps already has them in it, so what they did can't be told.
        let start = self.doc().shallow_since_frontiers();
        if !start.iter().all(|id| before.0.includes_id(id)) {
            return Err(Error::BeforeHistory);
        }
        let mut after = before.clone();
        after.0.insert(peer, end);
        Ok((before, after))
    }
}

/// What differs between two versions `graph` holds, as
/// [`Graph::change_contents`] says it.
fn changed(graph: &Graph, before: &Version, after: &Version) -> Result<Vec<ChangedBlock>> {
    let doc = graph.doc();
    let [before, after] = [before, after].map(|v| doc.vv_to_frontiers(&v.0));
    let forwards = doc.diff(&before, &after)?;
    // A block's deletion takes those under it without a word, but going
    // back makes every one of them again.
    let backwards = doc.diff(&after, &before)?;
    let then = Then::now(graph).with(&doc.diff(&doc.state_frontiers(), &before)?);
    let since = then.clone().with(&forwards);

    let mut changes: Vec<(Order, ChangedBlock)> = Vec::new();
    let mut push = |block, (place, order): (Place, Order), change| {
        let entity = place.entity;
        changes.push((
            order,
            ChangedBlock {
                block,
                entity,
                change,
            },
        ));
    };
    let placed: BTreeSet<_> = tree_targets(&forwards)
        .chain(tree_targets(&backwards))
        .collect();
    for block in placed {
        match Placed::between(then.position(block), since.position(block)) {
            Some(Placed::Made) => {
                let text = since.text(block);
                push(block, since.place(block), BlockChange::Added { text });
            }
            Some(Placed::Deleted) => {
                let text = then.text(block);
                push(block, then.place(block), BlockChange::Removed { text });
            }
            Some(Placed::Moved) => {
                let change = BlockChange::Moved {
                    text: since.text(block),
                    from: then.place(block).0,
                    to: since.place(block).0,
                };
                push(block, since.place(block), change);
            }
            None => {}
        }
    }
    for (container, diff) in forwards.iter() {
        if let Diff::Text(_) = diff
            && let Some(block) = since.block_of(container)
            && then.has(block)
            && since.has(block)
        {
            let (from, to) = (then.text(block), since.text(block));
            if from != to {
                push(block, since.place(block), BlockChange::Edited { from, to });
            }
        }
    }
    let unmarked = trash_marks(&backwards);
    for (block, trashed) in trash_marks(&forwards) {
        // One marked again was in the trash already, and one deleted for good
        // has been said to be removed.
        if unmarked.get(&block) != Some(&trashed) && since.has(block) {
            let text = since.text(block);
            let change = if trashed {
                BlockChange::Trashed { text }
            } else {
                BlockChange::Restored { text }
            };
            push(block, since.place(block), change);
        }
    }
    changes.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(changes.into_iter().map(|(_, change)| change).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_gone_back_to_while_it_is_near() {
        assert_eq!(Route::past(0), Route::Back);
        assert_eq!(Route::past(NEAR), Route::Back);
        assert_eq!(Route::past(NEAR + 1), Route::Copy);
    }

    #[test]
    fn what_a_node_has_just_written_is_read_change_by_change() {
        let one = Graph::new_as(NodeId::new(1));
        let page = one.create_block(None, None, "page").unwrap();
        one.commit();
        let two = Graph::from_snapshot(&one.snapshot().unwrap()).unwrap();
        two.set_node_id(NodeId::new(2)).unwrap();
        let from = one.version().count_of(one.node_id());
        assert_eq!(one.contents_by(one.node_id(), from).unwrap(), []);
        one.create_block(Some(page), None, "first").unwrap();
        one.commit();
        // What another writes between splits the node's changes in two.
        two.create_block(Some(page), None, "theirs").unwrap();
        two.commit();
        one.import(&two.updates_since(&one.version()).unwrap())
            .unwrap();
        one.create_block(Some(page), None, "second").unwrap();
        // Not yet committed, which is no reason to leave it out.
        let added: Vec<_> = one
            .contents_by(one.node_id(), from)
            .unwrap()
            .into_iter()
            .map(|c| c.change)
            .collect();
        let text = |text: &str| BlockChange::Added {
            text: text.to_owned(),
        };
        assert_eq!(added, [text("first"), text("second")]);
    }

    #[test]
    fn a_block_that_ends_where_it_began_was_not_placed() {
        let at = |among: &str| {
            Some(Position {
                parent: None,
                among: among.to_owned(),
            })
        };
        assert_eq!(Placed::between(None, None), None);
        assert_eq!(Placed::between(at("80"), at("80")), None);
        assert_eq!(Placed::between(at("80"), at("81")), Some(Placed::Moved));
        assert_eq!(Placed::between(None, at("80")), Some(Placed::Made));
        assert_eq!(Placed::between(at("80"), None), Some(Placed::Deleted));
    }

    /// A block under one that wasn't there wasn't either, though nothing says so
    /// of it.
    #[test]
    fn a_block_goes_with_what_it_is_under() {
        let graph = Graph::new_as(NodeId::new(1));
        let page = graph.create_block(None, None, "page").unwrap();
        let child = graph.create_block(Some(page), None, "child").unwrap();
        let mut then = Then::now(&graph);
        assert!(then.has(page) && then.has(child));
        then.positions.insert(page, None);
        assert!(!then.has(page) && !then.has(child));
    }

    /// A block made again has nothing under it until that is made again too,
    /// but keeps no hold on what has been moved out from under it.
    #[test]
    fn a_block_made_again_is_empty() {
        let graph = Graph::new_as(NodeId::new(1));
        let [page, other, left, stayed] =
            ["page", "other", "left", "stayed"].map(|t| graph.create_block(None, None, t).unwrap());
        let child = graph.create_block(Some(page), None, "child").unwrap();
        let mut then = Then::now(&graph);
        for (block, parent) in [(left, other), (stayed, page)] {
            let position = Position {
                parent: Some(parent),
                among: String::new(),
            };
            then.positions.insert(block, Some(position));
            then.under.entry(page).or_default().push(block);
        }
        then.clear(page);
        assert_eq!(then.text(page), "");
        assert!(then.has(left));
        assert!(!then.has(stayed) && !then.has(child));
    }

    /// The property test (`tests/contents.rs`) is of small graphs, which only
    /// go back, so this holds the other way to the same answers.
    #[test]
    fn both_routes_say_the_same_of_a_change() {
        let one = Graph::new_as(NodeId::new(1));
        let a = one.create_block(None, None, "A").unwrap();
        let b = one.create_block(None, None, "B").unwrap();
        let child = one.create_block(Some(a), None, "child é").unwrap();
        one.create_block(Some(child), None, "grandchild").unwrap();
        one.commit();
        let two = Graph::from_snapshot(&one.snapshot().unwrap()).unwrap();
        two.set_node_id(NodeId::new(2)).unwrap();
        two.set_text(child, "child édited").unwrap();
        two.move_block(child, Some(b), None).unwrap();
        two.commit();
        // Made by the first without having heard of that.
        one.delete_block(b).unwrap();
        one.set_text(a, "A renamed").unwrap();
        one.commit();
        for (to, from) in [(&one, &two), (&two, &one)] {
            to.import(&from.updates_since(&to.version()).unwrap())
                .unwrap();
        }
        two.delete_block(a).unwrap();
        two.commit();

        let events = two.audit().events;
        assert!(events.len() >= 3);
        for event in events {
            let (before, after) = two.around(event.node, event.counter, event.ops).unwrap();
            let by = |route| two.changed_by(route, &before, &after).unwrap();
            assert!(!by(Route::Back).is_empty());
            assert_eq!(by(Route::Back), by(Route::Copy));
        }
    }
}
