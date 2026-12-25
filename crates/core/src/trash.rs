//! The trash: entities that have been deleted and can still be put back.
//!
//! Deleting an entity marks it rather than removing its blocks, because what
//! another device adds under a removed block is lost without a word: a device
//! that was offline when the page was deleted may have been writing in it.
//! What it wrote arrives in the marked entity, and [`Trashed::changed`] says
//! that something did. Only [`Graph::purge`] removes the blocks.
//!
//! A single block is removed at once, and so is a purged entity. What another
//! device put under one, or typed in it, without knowing is found by
//! [`Graph::rescue`], which makes an entity in the trash of it.
//!
//! The marks are in a map of their own, from the entity's ID, so that an
//! entity's text is the same before and after. [`Graph::scan`] and
//! [`Graph::roots`] leave out what is marked, so nothing built on them (the
//! index, exports, search) sees it. What must see it asks for it:
//! [`Graph::trashed_blob_lines`] keeps its files from being collected.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::Timestamp;
use loro::cursor::Side;
use loro::event::{Diff, DiffBatch};
use loro::{
    Container, ContainerID, ContainerTrait as _, FractionalIndex, Frontiers, ID, LoroText,
    LoroValue, TreeDiff, TreeDiffItem, TreeExternalDiff, TreeID, TreeParentId, ValueOrContainer,
};

use crate::content::chunks;
use crate::graph::{BLOCKS, Scanned, TEXT};
use crate::{Asset, BlockId, Graph, Index, Result};

/// The map in the document from the ID of an entity in the trash to its mark.
const TRASH: &str = "trash";

/// Whether this is the container the marks are in.
pub(crate) fn is_trash(container: &ContainerID) -> bool {
    matches!(container, ContainerID::Root { name, .. } if name.as_str() == TRASH)
}

/// An entity in the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    pub entity: BlockId,
    pub name: String,
    /// When it was deleted, if the mark says.
    pub at: Option<Timestamp>,
    /// Whether it, or a duplicate that went with it, isn't as it was when it
    /// was deleted: another device was still writing in it.
    pub changed: bool,
    /// How it came to be here.
    pub origin: Origin,
}

/// How something came to be in the trash.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Somebody deleted it.
    #[default]
    Deleted,
    /// It was written on one device in or under what another had deleted
    /// ([`Graph::rescue`]).
    Rescued,
}

/// What is written of a deletion. Every part is optional to read: an entity
/// with a mark is in the trash whatever the mark says.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Mark {
    at: Option<Timestamp>,
    /// The hash of the entity's blocks as they were, as history's contents
    /// have it.
    was: Option<String>,
    /// The entity it was a duplicate of, which it goes and comes back with.
    with: Option<BlockId>,
    origin: Origin,
}

impl Mark {
    fn read(value: ValueOrContainer) -> Self {
        let Ok(LoroValue::Map(fields)) = value.into_value() else {
            return Self::default();
        };
        let text = |key| match fields.get(key) {
            Some(LoroValue::String(s)) => Some(s.to_string()),
            _ => None,
        };
        Self {
            at: match fields.get("at") {
                Some(LoroValue::I64(at)) => Timestamp::from_second(*at).ok(),
                _ => None,
            },
            was: text("was"),
            with: text("with").and_then(|id| id.parse().ok()),
            origin: match fields.get("rescued") {
                Some(LoroValue::Bool(true)) => Origin::Rescued,
                _ => Origin::Deleted,
            },
        }
    }

    fn write(&self) -> LoroValue {
        let mut fields: Vec<(String, LoroValue)> = Vec::new();
        if let Some(at) = self.at {
            fields.push(("at".to_owned(), at.as_second().into()));
        }
        if let Some(was) = &self.was {
            fields.push(("was".to_owned(), was.as_str().into()));
        }
        if let Some(with) = self.with {
            fields.push(("with".to_owned(), with.to_string().into()));
        }
        if self.origin == Origin::Rescued {
            fields.push(("rescued".to_owned(), true.into()));
        }
        LoroValue::Map(fields.into_iter().collect::<HashMap<_, _>>().into())
    }
}

impl Graph {
    /// Puts `entities` in the trash, each with any duplicates merged into it,
    /// or one of them would take its place. `index` is of the graph as it is.
    pub fn trash(
        &self,
        index: &Index,
        entities: &BTreeSet<BlockId>,
        now: Option<Timestamp>,
    ) -> Result<()> {
        for &entity in entities {
            self.mark(entity, now, None)?;
        }
        for group in index.duplicates() {
            for &duplicate in group {
                let kept = index.canonical(duplicate);
                if duplicate != kept && entities.contains(&kept) {
                    self.mark(duplicate, now, Some(kept))?;
                }
            }
        }
        Ok(())
    }

    /// Puts one root block in the trash.
    pub(crate) fn mark(
        &self,
        entity: BlockId,
        at: Option<Timestamp>,
        with: Option<BlockId>,
    ) -> Result<()> {
        self.put(
            entity,
            Mark {
                at,
                with,
                ..Mark::default()
            },
        )
    }

    /// Writes an entity's mark, with its blocks as they are now.
    fn put(&self, entity: BlockId, mark: Mark) -> Result<()> {
        let mark = Mark {
            was: Some(self.hash_of(entity)?),
            ..mark
        };
        self.doc()
            .get_map(TRASH)
            .insert(&entity.to_string(), mark.write())?;
        Ok(())
    }

    /// Finds what was put under a block, or typed into it or one below it, by a
    /// device that didn't know the block had been deleted, and makes each piece
    /// an entity in the trash. Returns how many there were.
    ///
    /// Two devices that both do this make the same change, so it needs no
    /// agreement on which of them does. A block that text was typed into comes
    /// back as itself, with that text and whatever was still under it.
    pub fn rescue(&self, now: Timestamp) -> Result<usize> {
        let tree = self.doc().get_tree(BLOCKS);
        let nodes = tree.get_nodes(true);
        let mut under: HashMap<TreeID, Vec<TreeID>> = HashMap::new();
        for node in &nodes {
            if let TreeParentId::Node(parent) = node.parent {
                under.entry(parent).or_default().push(node.id);
            }
        }
        let mut late = Vec::new();
        let deleted: HashSet<TreeID> = nodes
            .iter()
            .filter(|node| node.parent == TreeParentId::Deleted)
            .map(|node| node.id)
            .collect();
        for node in nodes.iter().filter(|node| deleted.contains(&node.id)) {
            // Everything the deleting device had seen. Compaction drops the
            // deletion once every device it waits for has seen it, and one it
            // doesn't wait for can't have its changes applied here, so then
            // nothing is late.
            let Some(seen) = tree
                .get_last_move_id(&node.id)
                .and_then(|deletion| self.doc().frontiers_to_vv(&Frontiers::from(deletion)))
            else {
                continue;
            };
            let unseen = |op: Option<ID>| op.is_some_and(|op| !seen.includes_id(op));
            // The deletion has seen itself, so of the deleted block only the
            // text can be late.
            let mut unvisited = vec![node.id];
            while let Some(id) = unvisited.pop() {
                if unseen(tree.get_last_move_id(&id))
                    || self.typed_in(id).any(|op| unseen(Some(op)))
                {
                    // It goes with what is under it.
                    late.push(id);
                } else {
                    unvisited.extend(under.get(&id).into_iter().flatten());
                }
            }
        }
        // An empty block is what a device had just begun, or had thought better
        // of. It is found yet if something is written in it.
        late.retain(|&id| self.says_something(id, &under));
        // The same order everywhere.
        late.sort();
        for &id in &late {
            if deleted.contains(&id) {
                self.revive(id)?;
            } else {
                tree.mov(id, TreeParentId::Root)?;
            }
            self.put(
                BlockId(id),
                Mark {
                    at: Some(now),
                    origin: Origin::Rescued,
                    ..Mark::default()
                },
            )?;
        }
        Ok(late.len())
    }

    /// Makes a deleted block a root again, as itself. Loro's own move refuses a
    /// deleted block, but applying a difference that says it moved brings it
    /// back, as undoing the deletion does.
    fn revive(&self, id: TreeID) -> Result<()> {
        let tree = self.doc().get_tree(BLOCKS);
        let mut batch = DiffBatch::default();
        batch
            .push(
                tree.id(),
                Diff::Tree(Cow::Owned(TreeDiff {
                    diff: vec![TreeDiffItem {
                        target: id,
                        action: TreeExternalDiff::Move {
                            parent: TreeParentId::Root,
                            index: 0,
                            position: FractionalIndex::default(),
                            old_parent: TreeParentId::Deleted,
                            old_index: 0,
                        },
                    }],
                })),
            )
            .expect("a new batch has nothing for the tree");
        self.doc().apply_diff(batch)?;
        Ok(())
    }

    /// The operations that wrote the characters of a block's text, whether or
    /// not the block is live.
    fn typed_in(&self, id: TreeID) -> impl Iterator<Item = ID> {
        let text = self.text_of_any(id);
        let len = text.as_ref().map_or(0, LoroText::len_unicode);
        (0..len).filter_map(move |at| text.as_ref()?.get_cursor(at, Side::Middle)?.id)
    }

    /// The text of a block that needn't be live, which [`Graph::text`] refuses.
    fn text_of_any(&self, id: TreeID) -> Option<LoroText> {
        match self.doc().get_tree(BLOCKS).get_meta(id).ok()?.get(TEXT)? {
            ValueOrContainer::Container(Container::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// Whether a block, or any below it in `under`, has text.
    fn says_something(&self, id: TreeID, under: &HashMap<TreeID, Vec<TreeID>>) -> bool {
        let blank = self.text_of_any(id).is_some_and(|text| text.is_empty());
        let mut below = under.get(&id).into_iter().flatten();
        !blank || below.any(|&b| self.says_something(b, under))
    }

    /// Takes an entity out of the trash, with the duplicates that went with
    /// it. False if it isn't there, as when another device has put it back.
    pub fn restore(&self, entity: BlockId) -> Result<bool> {
        let group = self.trashed_with(entity);
        for id in &group {
            self.doc().get_map(TRASH).delete(&id.to_string())?;
        }
        Ok(!group.is_empty())
    }

    /// Deletes an entity in the trash for good, with the duplicates that went
    /// with it. What another device adds to it without knowing is found by
    /// [`Graph::rescue`]. False if it isn't in the trash, and then nothing is
    /// deleted.
    pub fn purge(&self, entity: BlockId) -> Result<bool> {
        let group = self.trashed_with(entity);
        for &id in &group {
            self.delete_block(id)?;
            self.doc().get_map(TRASH).delete(&id.to_string())?;
        }
        Ok(!group.is_empty())
    }

    /// Deletes everything in the trash and its text, for a copy of the graph
    /// that is to be published.
    pub(crate) fn empty_trash(&self) -> Result<()> {
        let trashed = self.trashed_roots();
        for &entity in &trashed {
            for block in self.under(entity)? {
                self.set_text(block.id, "")?;
            }
        }
        // Only once every text has gone, since one can take others with it.
        for entity in trashed {
            self.purge(entity)?;
        }
        Ok(())
    }

    /// Whether the block is in an entity that is in the trash.
    pub fn is_trashed(&self, block: BlockId) -> bool {
        let marks = self.doc().get_map(TRASH);
        // Asked of every block that is typed in, and the trash is mostly empty.
        !marks.is_empty() && marks.get(&self.entity_of(block).to_string()).is_some()
    }

    /// What is in the trash, the latest deleted first. A duplicate is part of
    /// the entity it went with, unless that has been put back without it.
    pub fn trashed(&self) -> Result<Vec<Trashed>> {
        let marks = self.marks();
        let mut out: BTreeMap<BlockId, Trashed> = BTreeMap::new();
        let mut changed: HashSet<BlockId> = HashSet::new();
        for (&entity, mark) in &marks {
            let shown = mark
                .with
                .filter(|kept| marks.contains_key(kept))
                .unwrap_or(entity);
            if mark.was.as_ref() != Some(&self.hash_of(entity)?) {
                changed.insert(shown);
            }
            if shown == entity {
                out.insert(
                    entity,
                    Trashed {
                        entity,
                        name: self.entity_name(entity)?,
                        at: mark.at,
                        changed: false,
                        origin: mark.origin,
                    },
                );
            }
        }
        let mut out: Vec<_> = out.into_values().collect();
        for item in &mut out {
            item.changed = changed.contains(&item.entity);
        }
        out.sort_by_key(|item| std::cmp::Reverse(item.at));
        Ok(out)
    }

    /// The parameter of each `##blob` line in the trash, as
    /// [`Index::blob_lines`] has those outside it: an entity that is put back
    /// needs its files.
    pub fn trashed_blob_lines(&self) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        for entity in self.marks().into_keys() {
            for block in self.under(entity)? {
                lines.extend(Asset::line_of(&block.text).map(Option::unwrap_or_default));
            }
        }
        Ok(lines)
    }

    /// The root blocks in the trash. A mark on a block that isn't here, one
    /// purged on another device, say, is no use, nor is one on a block that
    /// another device has moved into a page: it is part of that page now.
    pub(crate) fn trashed_roots(&self) -> HashSet<BlockId> {
        self.marks().into_keys().collect()
    }

    fn marks(&self) -> BTreeMap<BlockId, Mark> {
        let mut marks = BTreeMap::new();
        self.doc().get_map(TRASH).for_each(|id, value| {
            if let Ok(id) = id.parse::<BlockId>() {
                marks.insert(id, Mark::read(value));
            }
        });
        marks.retain(|&id, _| self.contains(id) && self.parent(id).is_none());
        marks
    }

    /// `entity` and the duplicates that went with it, or nothing if it isn't in
    /// the trash.
    fn trashed_with(&self, entity: BlockId) -> Vec<BlockId> {
        let marks = self.marks();
        if !marks.contains_key(&entity) {
            return Vec::new();
        }
        marks
            .into_iter()
            .filter(|(id, mark)| *id == entity || mark.with == Some(entity))
            .map(|(id, _)| id)
            .collect()
    }

    fn hash_of(&self, entity: BlockId) -> Result<String> {
        Ok(chunks(self.under(entity)?)
            .iter()
            .map(|chunk| chunk.hash().to_hex())
            .collect())
    }

    /// `entity` and every block in it, as a scan has them.
    fn under(&self, entity: BlockId) -> Result<Vec<Scanned>> {
        let mut out = Vec::new();
        let mut stack = vec![(None, entity)];
        while let Some((parent, id)) = stack.pop() {
            out.push(Scanned {
                id,
                parent,
                text: self.text(id)?,
            });
            stack.extend(self.children(id).into_iter().rev().map(|c| (Some(id), c)));
        }
        Ok(out)
    }
}
