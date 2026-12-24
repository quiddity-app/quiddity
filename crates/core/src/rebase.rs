//! Replaying one replica's changes onto another that has moved on, for a
//! device that comes back after the others dropped the history it would need
//! to send its changes as they are. See [History](../../docs/History.md).
//!
//! The three states are plain data: the `base` both sides once shared (a
//! commit both hold, rebuilt from its content), what `ours` has now, and the
//! graph this is called on, which has the others' latest. What `ours` changed
//! since `base` is found by comparing the two, and applied here.

use std::collections::{BTreeMap, HashMap, HashSet};

use loro::{ExportMode, LoroDoc, LoroValue, UpdateOptions, ValueOrContainer};

use crate::error::Result;
use crate::graph::{BlockId, Graph, Scanned};

/// The map in the document from the ID of a block a rebase made again to the
/// block made for it.
pub(crate) const REWRITTEN: &str = "rewritten";

/// What replaying a move did.
#[derive(Debug)]
enum Placement {
    /// The block is now under this parent.
    Moved(Option<BlockId>),
    /// This graph had moved it, which wins.
    Kept,
    /// It couldn't be put there, and was left.
    Failed,
}

/// What a rebase made of a block it replayed, as of the last time it did.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rewrite {
    /// The block made for it.
    made: BlockId,
    /// The parent the source had given it, in the source's own terms, as of
    /// the last move that was replayed or deliberately left.
    parent: Option<BlockId>,
    /// The parent it was put under here, which is where it stood if this
    /// graph hasn't moved it since. It differs from `parent` when the source's
    /// parent wasn't here and the nearest ancestor stood in.
    placed: Option<BlockId>,
    /// Whether `placed` is where the source's parent said.
    standing: Standing,
    /// The text the source had given it.
    text: String,
}

/// Whether a block replayed from `ours` went under the parent `ours` gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It did, or this graph has since moved it, which is as good.
    Placed,
    /// Its parent wasn't here, so the nearest ancestor that was stood in. A
    /// later rebase puts it right if the parent has come back.
    StandIn,
}

/// What a rebase did that its caller has to know about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rebased {
    /// Each block `ours` created, and the block here that stands for it: one
    /// made now, or one an earlier rebase of the same state made, which is
    /// found again rather than made twice.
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
    /// - A block `ours` deleted is deleted if it is still here, or put in the
    ///   trash if it is an entity, unless this graph has put a block `ours`
    ///   kept or made under it: the deletion would take that with it, so it
    ///   isn't made, and [`Rebased::renamed`] always names blocks that are
    ///   here.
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
        // What to record, written together once the edits are done: a write
        // to history between a caller's edits would split an undo group.
        let mut records: Vec<(BlockId, Rewrite)> = Vec::new();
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
                    // Two devices that were away together and synced with each
                    // other hold the same new blocks: the second to come back
                    // finds what the first made.
                    let found = self
                        .rewrite_record(block.id)
                        .filter(|record| self.contains(record.made));
                    let made = if let Some(record) = found {
                        let made = record.made;
                        // The second to come back may have moved it or typed
                        // more into it since: bring that over, on top of what
                        // the first left, as for a block that was always
                        // here. Measured from what the last rebase replayed,
                        // so that rebasing the same state again adds nothing.
                        let mut now = record.clone();
                        let retry = record.standing == Standing::StandIn
                            && self.exact(block.parent, &done.renamed).is_some();
                        if record.parent != block.parent || retry {
                            match self.replay_move(
                                made,
                                block.parent,
                                record.placed,
                                (before, index),
                                &mut done,
                            ) {
                                Placement::Moved(to) => {
                                    now.parent = block.parent;
                                    now.placed = to;
                                    now.standing = Standing::Placed;
                                }
                                // This graph's move wins, and is the new
                                // place to measure from.
                                Placement::Kept => {
                                    now.parent = block.parent;
                                    now.placed = self.parent(made);
                                    now.standing = Standing::Placed;
                                }
                                // Left as it was, to be tried again.
                                Placement::Failed => {}
                            }
                        }
                        if record.text != block.text {
                            self.replay_text(made, &record.text, &block.text, &mut done)?;
                            now.text.clone_from(&block.text);
                        }
                        if now != record {
                            records.push((block.id, now));
                        }
                        made
                    } else {
                        let parent = self.nearest(block.parent, &ours_by, &done.renamed);
                        let at = self.place(block.id, parent, before, index);
                        let made = self.create_block(parent, Some(at), &block.text)?;
                        let standing = if block.parent.is_some()
                            && self.exact(block.parent, &done.renamed) != Some(parent)
                        {
                            Standing::StandIn
                        } else {
                            Standing::Placed
                        };
                        let record = Rewrite {
                            made,
                            parent: block.parent,
                            placed: parent,
                            standing,
                            text: block.text.clone(),
                        };
                        records.push((block.id, record));
                        made
                    };
                    done.renamed.insert(block.id, made);
                }
                Some(was) => {
                    if !self.contains(block.id) {
                        continue;
                    }
                    if was.parent != block.parent {
                        self.replay_move(
                            block.id,
                            block.parent,
                            was.parent,
                            (before, index),
                            &mut done,
                        );
                    }
                    if was.text != block.text {
                        self.replay_text(block.id, &was.text, &block.text, &mut done)?;
                    }
                }
            }
        }
        self.record_rewrites(&records)?;
        let made: HashSet<BlockId> = done.renamed.values().copied().collect();
        for was in base {
            if !ours_by.contains_key(&was.id)
                && self.contains(was.id)
                && !self.holds_any(was.id, |b| made.contains(&b) || ours_by.contains_key(&b))
            {
                // An entity goes to the trash, as it does when it is deleted,
                // and the blocks in it after it stay there.
                if self.is_trashed(was.id) {
                    continue;
                }
                if self.parent(was.id).is_none() {
                    self.mark(was.id, None, None)?;
                } else {
                    self.delete_block(was.id)?;
                }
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

    /// Records what a rebase made of each block, replacing earlier records.
    /// The text and parent are what a later rebase of the same block measures
    /// the source's changes from: the source's own, not what this graph has
    /// made of them since, so that this graph's edits are never mistaken for
    /// the source's.
    fn record_rewrites(&self, records: &[(BlockId, Rewrite)]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let id = |b: Option<BlockId>| b.map(|b| b.to_string()).unwrap_or_default();
        // Edits not yet committed are the user's, and stay undoable.
        self.commit();
        let map = self.doc().get_map(REWRITTEN);
        for (old, record) in records {
            let standing = match record.standing {
                Standing::Placed => "",
                Standing::StandIn => "S",
            };
            map.insert(
                &old.to_string(),
                format!(
                    "{}\n{}\n{}\n{standing}\n{}",
                    record.made,
                    id(record.parent),
                    id(record.placed),
                    record.text
                ),
            )?;
        }
        self.commit_history();
        Ok(())
    }

    /// The block a rebase made for `old`, if one has.
    #[must_use]
    pub fn rewrite_of(&self, old: BlockId) -> Option<BlockId> {
        self.rewrite_record(old).map(|record| record.made)
    }

    /// What the last rebase that replayed `old` made of it.
    fn rewrite_record(&self, old: BlockId) -> Option<Rewrite> {
        let Some(ValueOrContainer::Value(LoroValue::String(record))) =
            self.doc().get_map(REWRITTEN).get(&old.to_string())
        else {
            return None;
        };
        let mut parts = record.splitn(5, '\n');
        let made = parts.next()?.parse().ok()?;
        let mut block = || match parts.next()? {
            "" => Some(None),
            p => Some(Some(p.parse().ok()?)),
        };
        let (parent, placed) = (block()?, block()?);
        let standing = match parts.next()? {
            "S" => Standing::StandIn,
            _ => Standing::Placed,
        };
        Some(Rewrite {
            made,
            parent,
            placed,
            standing,
            text: parts.next()?.to_owned(),
        })
    }

    /// Moves `id` under `parent`, a block of `ours`, if it is still under
    /// `was` here: if this graph has moved it, that wins.
    fn replay_move(
        &self,
        id: BlockId,
        parent: Option<BlockId>,
        was: Option<BlockId>,
        (before, index): (Option<BlockId>, usize),
        done: &mut Rebased,
    ) -> Placement {
        let target = self.exact(parent, &done.renamed);
        if self.parent(id) != was {
            return Placement::Kept;
        }
        let Some(target) = target else {
            done.unplaced.push(id);
            return Placement::Failed;
        };
        let at = self.place(id, target, before, index);
        if self.move_block(id, target, Some(at)).is_err() {
            done.unplaced.push(id);
            return Placement::Failed;
        }
        Placement::Moved(target)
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

    /// The block here that stands for `parent`, a block of `ours`: its new
    /// block, or itself if it is still here, or none for a root. `None` if
    /// there is no such block, unlike [`Graph::nearest`], which falls back to
    /// an ancestor.
    fn exact(
        &self,
        parent: Option<BlockId>,
        renamed: &BTreeMap<BlockId, BlockId>,
    ) -> Option<Option<BlockId>> {
        match parent {
            None => Some(None),
            Some(p) => renamed
                .get(&p)
                .copied()
                .or_else(|| self.contains(p).then_some(p))
                .map(Some),
        }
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
        let mut siblings = parent.map_or_else(|| self.all_roots(), |p| self.children(p));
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
