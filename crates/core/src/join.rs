//! Joining properties blocks that devices made for one entity at once.
//!
//! An entity's properties block is its first child, so when two devices that
//! haven't heard from each other each give an entity its first property,
//! there are two, and the second says nothing. Loro puts them side by side.
//!
//! The second might also be a block the user wrote to be ordinary text, a line
//! of tags say, which reads the same. History tells them apart: a block made
//! by someone who could see the properties block was put after it on purpose.

use std::collections::BTreeSet;

use quiddity_syntax::parse_properties_block;

use crate::merge::{active, append_lines, is_id, remove_lines, squash, swallows, writes};
use crate::{BlockId, Graph, Index, NodeId, Result, Scanned};

/// Moves the lines of each properties block that was made without knowing of
/// its entity's first one into that first one, and returns how many moved.
/// `blocks` is a scan of the graph as it is.
///
/// The emptied block stays, as a merged duplicate's does: the device that made
/// it may still be writing in it, and what is added under a deleted block is
/// lost. What arrives in it later is moved in turn. Its prose and its `##id`
/// line, which is about that block, stay in it too.
///
/// As in [`crate::merge_duplicates`], only a replica that speaks for the node
/// that made the first block moves lines, or two would each add them. A block
/// that `open` says someone is in is left until they aren't, so that a line
/// isn't taken from under whoever is typing it.
///
/// Whether one block was made knowing of another is in the history, so once
/// that has been compacted away nothing is moved.
pub fn join_properties_blocks(
    graph: &Graph,
    blocks: &[Scanned],
    writes_as: &[NodeId],
    open: impl Fn(BlockId) -> bool,
) -> Result<usize> {
    let mut moved = 0;
    for (first, second) in rivals(blocks) {
        if writes(graph, first, writes_as)
            && !open(first)
            && !open(second)
            && graph.made_apart(first, second)
        {
            moved += join(graph, first, second)?;
        }
    }
    graph.commit();
    Ok(moved)
}

/// The blocks whose next change could give a merge something more to move,
/// though nothing was made apart by it: the properties blocks and entities
/// that have been merged into others, and any block too broken to merge into,
/// an unclosed fence in it, until it is mended.
pub fn left_to_merge(
    graph: &Graph,
    blocks: &[Scanned],
    index: &Index,
) -> Result<BTreeSet<BlockId>> {
    let mut left = BTreeSet::new();
    let mut into = Vec::new();
    for (first, second) in rivals(blocks) {
        if graph.made_apart(first, second) {
            left.insert(second);
            into.push(first);
        }
    }
    for group in index.duplicates() {
        if let Some((&keep, dups)) = group.split_first() {
            left.extend(dups);
            into.extend(graph.properties_block(keep)?);
        }
    }
    for block in into {
        if swallows(&graph.text(block)?) {
            left.insert(block);
        }
    }
    Ok(left)
}

/// Each entity's properties block, with every block after it that reads as
/// one too, and the blank ones among them, which are what is left of ones
/// joined before.
fn rivals(blocks: &[Scanned]) -> Vec<(BlockId, BlockId)> {
    // The entity being read, until its run of properties blocks ends, and the
    // first of the run.
    let mut entity = None;
    let mut first = None;
    let mut found = Vec::new();
    for block in blocks {
        if block.parent.is_none() {
            (entity, first) = (Some(block.id), None);
        } else if block.parent == entity {
            let reads = parse_properties_block(&block.text).is_some();
            match first {
                None if reads => first = Some(block.id),
                Some(first) if reads => found.push((first, block.id)),
                Some(first) if block.text.trim().is_empty() => found.push((first, block.id)),
                _ => entity = None,
            }
        }
    }
    found
}

fn join(graph: &Graph, first: BlockId, second: BlockId) -> Result<usize> {
    let (kept, text) = (graph.text(first)?, graph.text(second)?);
    let have: Vec<String> = active(&kept)
        .into_iter()
        .map(|(_, line)| squash(line))
        .collect();
    let moving: Vec<(usize, &str)> = active(&text)
        .into_iter()
        .filter(|(_, line)| !is_id(line))
        .collect();
    // A line both devices wrote is said once.
    let added: Vec<&str> = moving
        .iter()
        .filter(|(_, line)| !have.contains(&squash(line)))
        .map(|&(_, line)| line)
        .collect();
    if !added.is_empty() && !append_lines(graph, first, &added)? {
        return Ok(0);
    }
    remove_lines(graph, second, &moving)?;
    Ok(moving.len())
}
