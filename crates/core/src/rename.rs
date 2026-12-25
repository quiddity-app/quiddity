//! Renames made on several devices at once.
//!
//! A rename replaces the name's line whole, line end included, rather than
//! changing the letters that differ. Loro keeps what each device wrote, so two
//! renames made apart leave two lines, each a name somebody chose. The first
//! is the name on every device at once, with nothing left to agree, and the
//! other becomes an alias.

use loro::ID;
use quiddity_syntax::normalise_name;

use crate::{BlockId, Graph, NodeId, Result, Scanned};

/// Makes an alias of each name that lost to another given at the same time,
/// and returns how many there were. `blocks` is a scan of the graph.
///
/// Only a replica that speaks for the node that wrote the losing name does it,
/// its own or one of `writes_as`, or two would each add the alias. That one
/// has the reason to be about, having just renamed something.
///
/// A line under a name might also be text put there on purpose, which history
/// tells apart: whoever wrote it could see the name. Once that has been
/// compacted away the line is left.
pub fn settle_names(graph: &Graph, blocks: &[Scanned], writes_as: &[NodeId]) -> Result<usize> {
    let mut settled = 0;
    for block in blocks {
        if block.parent.is_none() && block.text.trim_end().contains('\n') {
            settled += graph.take_in_names(block.id, |by| {
                by == graph.node_id() || writes_as.contains(&by)
            })?;
        }
    }
    graph.commit();
    Ok(settled)
}

/// A line under an entity's name that was written as its name.
struct Lost {
    name: String,
    /// Where the line is, in UTF-16 code units, and its length with its end.
    at: usize,
    len: usize,
}

impl Graph {
    /// Puts `name` in place of the whole of the entity's name.
    pub(crate) fn replace_name(&self, entity: BlockId, name: &str) -> Result<()> {
        let text = self.text(entity)?;
        let old = text.split_inclusive('\n').next().unwrap_or("");
        self.splice_text(entity, 0, old.encode_utf16().count(), &format!("{name}\n"))
    }

    /// Makes aliases of the names that lost to the entity's own and were
    /// written by a node that `takes` says to take them from.
    pub(crate) fn take_in_names(
        &self,
        entity: BlockId,
        takes: impl Fn(NodeId) -> bool,
    ) -> Result<usize> {
        let lost = self.lost_names(entity, takes)?;
        // From the end, so that the places of the others hold.
        for line in lost.iter().rev() {
            self.splice_text(entity, line.at, line.len, "")?;
        }
        let kept = normalise_name(&self.entity_name(entity)?);
        let count = lost.len();
        for line in lost {
            // Both devices may have chosen the same name.
            if normalise_name(&line.name) != kept {
                self.add_alias(entity, line.name)?;
            }
        }
        Ok(count)
    }

    fn lost_names(&self, entity: BlockId, takes: impl Fn(NodeId) -> bool) -> Result<Vec<Lost>> {
        let Some(name) = self.written_by(entity, 0)? else {
            return Ok(Vec::new());
        };
        let apart = |id: ID| takes(NodeId::new(id.peer)) && self.written_apart(name, id);
        let mut lost = Vec::new();
        let (mut chars, mut at) = (0, 0);
        for line in self.text(entity)?.split_inclusive('\n') {
            let len = line.encode_utf16().count();
            if self.written_by(entity, chars)?.is_some_and(apart) {
                lost.push(Lost {
                    name: line.trim().to_owned(),
                    at,
                    len,
                });
            }
            chars += line.chars().count();
            at += len;
        }
        Ok(lost)
    }
}
