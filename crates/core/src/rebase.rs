//! Replaying one replica's changes onto another that has moved on, for a
//! device that comes back after the others dropped the history it would need
//! to send its changes as they are. See [History](../../docs/History.md).
//!
//! The three states are plain data: the `base` both sides once shared (a
//! commit both hold, rebuilt from its content), what `ours` has now, and the
//! graph this is called on, which has the others' latest. What `ours` changed
//! since `base` is found by comparing the two, and applied here.

use std::collections::{BTreeMap, HashMap, HashSet};

use loro::{ExportMode, LoroDoc, UpdateOptions};

use crate::error::Result;
use crate::graph::{BlockId, Graph, Scanned};

/// What a rebase did that its caller has to know about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rebased {
    /// Each block `ours` created, and the block made for it here.
    pub renamed: BTreeMap<BlockId, BlockId>,
    /// Blocks `ours` moved that couldn't be put where it put them, because the
    /// place had gone or the move would have made a cycle. They stay where
    /// they were.
    pub unplaced: Vec<BlockId>,
    /// Blocks whose text both sides changed differently, so that it was
    /// merged rather than taken from one side.
    pub merged: Vec<BlockId>,
}

impl Graph {
    /// Replays onto this graph what `ours` changed since `base`.
    ///
    /// - A block `ours` created is created again, under the same parent (or
    ///   the nearest of its ancestors that is still here, or as a root), as a
    ///   new block: [`Rebased::renamed`] says which is which.
    /// - A block `ours` deleted is deleted if it is still here, unless this
    ///   graph has put a block `ours` kept or made under it: the deletion
    ///   would take that with it, so it isn't made, and [`Rebased::renamed`]
    ///   always names blocks that are here.
    /// - A block `ours` moved to another parent is moved there, unless this
    ///   graph has moved it too, which wins.
    /// - Text `ours` changed is changed here too. If this graph changed the
    ///   same text differently as well, the two changes are merged as if
    ///   typed concurrently ([`Rebased::merged`]). Text of a block that is no longer here is lost with it.
    ///
    /// Putting a block in a different place among the same parent's children
    /// isn't replayed yet.
    pub fn rebase(&self, base: &[Scanned], ours: &[Scanned]) -> Result<Rebased> {
        let base_by: HashMap<BlockId, &Scanned> = base.iter().map(|b| (b.id, b)).collect();
        let ours_by: HashMap<BlockId, &Scanned> = ours.iter().map(|b| (b.id, b)).collect();
        let mut done = Rebased::default();
        // How many of a parent's children have been dealt with, and the last.
        let mut seen: HashMap<Option<BlockId>, (usize, Option<BlockId>)> = HashMap::new();

        // In document order, so that a block's parent is dealt with first.
        for block in ours {
            let slot = seen.entry(block.parent).or_default();
            let (index, before) = *slot;
            *slot = (index + 1, Some(block.id));
            let before = before.map(|b| done.renamed.get(&b).copied().unwrap_or(b));
            match base_by.get(&block.id) {
                None => {
                    let parent = self.nearest(block.parent, &ours_by, &done.renamed);
                    let at = self.place(block.id, parent, before, index);
                    let made = self.create_block(parent, Some(at), &block.text)?;
                    done.renamed.insert(block.id, made);
                }
                Some(was) => {
                    if !self.contains(block.id) {
                        continue;
                    }
                    if was.parent != block.parent {
                        self.replay_move(block, was, (before, index), &mut done);
                    }
                    if was.text != block.text {
                        self.replay_text(block.id, &was.text, &block.text, &mut done)?;
                    }
                }
            }
        }
        let made: HashSet<BlockId> = done.renamed.values().copied().collect();
        for was in base {
            if !ours_by.contains_key(&was.id)
                && self.contains(was.id)
                && !self.holds_any(was.id, |b| made.contains(&b) || ours_by.contains_key(&b))
            {
                self.delete_block(was.id)?;
            }
        }
        Ok(done)
    }

    /// Whether `block`'s descendants here include one that `wanted` picks. A
    /// deletion takes its whole subtree with it, so the blocks `ours` kept
    /// or made that this graph has put under it stop it.
    fn holds_any(&self, block: BlockId, wanted: impl Fn(BlockId) -> bool + Copy) -> bool {
        self.children(block)
            .into_iter()
            .any(|child| wanted(child) || self.holds_any(child, wanted))
    }

    /// Moves `block` to where `ours` put it, if this graph hasn't moved it.
    fn replay_move(
        &self,
        block: &Scanned,
        was: &Scanned,
        (before, index): (Option<BlockId>, usize),
        done: &mut Rebased,
    ) {
        let target = match block.parent {
            None => Some(None),
            Some(p) => done
                .renamed
                .get(&p)
                .copied()
                .or_else(|| self.contains(p).then_some(p))
                .map(Some),
        };
        if self.parent(block.id) != was.parent {
            return;
        }
        let Some(target) = target else {
            done.unplaced.push(block.id);
            return;
        };
        let at = self.place(block.id, target, before, index);
        if self.move_block(block.id, target, Some(at)).is_err() {
            done.unplaced.push(block.id);
        }
    }

    /// Changes a block's text from `base` to `ours`, on top of whatever this
    /// graph has done to it.
    fn replay_text(&self, id: BlockId, base: &str, ours: &str, done: &mut Rebased) -> Result<()> {
        let theirs = self.text(id)?;
        if theirs == ours {
            return Ok(());
        }
        if theirs == base {
            return self.set_text(id, ours);
        }
        done.merged.push(id);
        self.set_text(id, &merge_text(base, ours, &theirs)?)
    }

    /// The block a block under `parent` in `ours` goes under here: the
    /// parent's new block, or the parent if it is still here, or else the
    /// nearest ancestor that is, or none, for a root.
    fn nearest(
        &self,
        mut parent: Option<BlockId>,
        ours: &HashMap<BlockId, &Scanned>,
        renamed: &BTreeMap<BlockId, BlockId>,
    ) -> Option<BlockId> {
        while let Some(p) = parent {
            if let Some(&made) = renamed.get(&p) {
                return Some(made);
            }
            if self.contains(p) {
                return Some(p);
            }
            parent = ours.get(&p).and_then(|b| b.parent);
        }
        None
    }

    /// Where among `parent`'s children, not counting `block` itself, `block`
    /// goes: after the sibling that came before it in `ours` if that is here
    /// under `parent`, and otherwise at `index`, or the end if there are not
    /// that many.
    fn place(
        &self,
        block: BlockId,
        parent: Option<BlockId>,
        before: Option<BlockId>,
        index: usize,
    ) -> usize {
        let mut siblings = parent.map_or_else(|| self.roots(), |p| self.children(p));
        siblings.retain(|&s| s != block);
        before
            .and_then(|b| siblings.iter().position(|&s| s == b))
            .map_or(index.min(siblings.len()), |i| i + 1)
    }
}

/// `base` with both `ours` and `theirs` made to it concurrently. Which of two
/// insertions at one place comes first is fixed by who made them, so the
/// answer doesn't depend on anything but the three texts.
fn merge_text(base: &str, ours: &str, theirs: &str) -> Result<String> {
    let origin = LoroDoc::new();
    origin.set_peer_id(1)?;
    origin.get_text("t").insert(0, base)?;
    origin.commit();
    let snapshot = origin.export(ExportMode::Snapshot)?;
    let fork = |peer: u64, text: &str| -> Result<LoroDoc> {
        let doc = LoroDoc::new();
        doc.set_peer_id(peer)?;
        doc.import(&snapshot)?;
        doc.get_text("t").update(text, UpdateOptions::default())?;
        doc.commit();
        Ok(doc)
    };
    let (a, b) = (fork(2, ours)?, fork(3, theirs)?);
    a.import(&b.export(ExportMode::all_updates())?)?;
    Ok(a.get_text("t").to_string())
}
